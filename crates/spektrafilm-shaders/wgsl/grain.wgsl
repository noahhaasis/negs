// One emulsion sub-layer of upstream experimental's multilayer grain.
//
// CPU equivalent: `spektrafilm_model::grain`'s `Field::sub_layer`, which draws
// from the same per-pixel PCG32 streams with the same Poisson sampler
// (multiplication of uniforms / PTRS, as numpy), so both draw the same grain
// up to rounding. Same `base_seed` + same image dimensions reproduce it.
//
// Upstream draws `Binomial(Poisson(npp / sat), p)`, which is distributed
// exactly as `Poisson(npp * p / sat)` (Poisson thinning): one draw.
//
// The host dispatches it once per sub-layer. Each pixel locates its density
// on the total curve, reads the sub-layer's density there, adds the
// sub-layer's floor, draws the grain and writes it to `out` (or adds it, with
// `accumulate`). The dye-cloud blur, the micro-structure, the pixel blur, the
// unsharp mask and the floor removal are later passes.

struct Params {
    n_pixels: u32,
    n_samples: u32,
    n_layers: u32,
    layer: u32,
    base_seed: u32,
    // 1 = B&W monochrome grain: all lanes share the channel-0 RNG stream,
    // producing one noise field (upstream n_channels==1 has a single
    // emulsion). 0 = independent per-channel streams (colour).
    monochrome: u32,
    accumulate: u32,
    // 1 = positive film: densities are negated to locate them on the
    // (negated, rising) total curve.
    positive: u32,
    density_min: vec4<f32>,            // this sub-layer's floor, .xyz
    density_max: vec4<f32>,            // this sub-layer's absolute maximum
    n_particles_per_pixel: vec4<f32>,  // 0 = noise-free (RMS granularity 0)
    grain_uniformity: vec4<f32>,
    tile_width: u32,
    tile_origin_x: u32,
    tile_origin_y: u32,
    full_width: u32,
    luma_grain: f32,
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> density_cmy: array<f32>;
// [x (n_samples × 3)] [1/dx (n_samples × 3)] [layers (n_samples × n_layers × 3)]
// [buckets per density (3)] [low, high (BUCKETS × 3 × 2)]
@group(0) @binding(2) var<storage, read> curves: array<f32>;
@group(0) @binding(3) var<storage, read_write> out: array<f32>;

// SplitMix64 finalizer truncated to u32. Used to derive a per-pixel,
// per-channel, per-sublayer seed from the user `base_seed`.
fn splitmix32(x: u32) -> u32 {
    var z: u32 = x;
    z = (z ^ (z >> 16u)) * 0x85ebca6bu;
    z = (z ^ (z >> 13u)) * 0xc2b2ae35u;
    return z ^ (z >> 16u);
}

// PCG32 (32-bit state, RXS-M-XS output). Each pixel gets its own stream via
// an odd increment, so streams never share a sequence.
struct Rng {
    state: u32,
    inc: u32,
}

fn next_u32(rng: ptr<function, Rng>) -> u32 {
    let s = (*rng).state;
    (*rng).state = s * 747796405u + (*rng).inc;
    let word = ((s >> ((s >> 28u) + 4u)) ^ s) * 277803737u;
    return (word >> 22u) ^ word;
}

// Uniform strictly in (0, 1), so logs and the division by the distance to the
// ends stay finite: the largest value would round to 1 (see `hash_uniform`).
fn uniform01(rng: ptr<function, Rng>) -> f32 {
    return min((f32(next_u32(rng) >> 8u) + 0.5) * (1.0 / 16777216.0), 0.99999994);
}

// Stateless hashed uniform strictly in (0, 1), clamped at 1 - 2^-24
// (`0.99999994`, exact in f32) because `(16777215.0 + 0.5) / 16777216.0`
// rounds to 1.0. Matches CPU `hash_uniform` in `spektrafilm_model::grain`.
fn hash_uniform(a: u32, b: u32) -> f32 {
    let raw = (f32(splitmix32(a ^ splitmix32(b)) >> 8u) + 0.5) * (1.0 / 16777216.0);
    return min(raw, 0.99999994);
}

// Acklam's rational approximation to Φ⁻¹(p), matching CPU `norm_inv_cdf`.
fn norm_inv_cdf(p_in: f32) -> f32 {
    let p = clamp(p_in, 1e-7, 1.0 - 1e-7);
    let p_low = 0.02425;
    let p_high = 1.0 - p_low;
    if p < p_low {
        let q = sqrt(-2.0 * log(p));
        let num = (((((-0.007784894002430293 * q - 0.3223964580411365) * q - 2.400758277161838) * q
            - 2.549732539343734) * q + 4.374664141464968) * q + 2.938163982698783);
        let den = ((((0.007784695709041462 * q + 0.3224671290700398) * q + 2.445134137142996) * q
            + 3.754408661907416) * q + 1.0);
        return num / den;
    }
    if p <= p_high {
        let q = p - 0.5;
        let r = q * q;
        let num = (((((-39.69683028665376 * r + 220.9460984245205) * r - 275.9285104469687) * r
            + 138.3577518672690) * r - 30.66479806614716) * r + 2.506628277459239) * q;
        let den = (((((-54.47609879822406 * r + 161.5858368580409) * r - 155.6989798598866) * r
            + 66.80131188771972) * r - 13.28068155288572) * r + 1.0);
        return num / den;
    }
    let q = sqrt(-2.0 * log(1.0 - p));
    let num = (((((-0.007784894002430293 * q - 0.3223964580411365) * q - 2.400758277161838) * q
        - 2.549732539343734) * q + 4.374664141464968) * q + 2.938163982698783);
    let den = ((((0.007784695709041462 * q + 0.3224671290700398) * q + 2.445134137142996) * q
        + 3.754408661907416) * q + 1.0);
    return -num / den;
}

// Comonotonic inverse-CDF Poisson sampler (`Poisson.ppf(u, lam)`), matching
// CPU `poisson_icdf`. Used only for coupled pixels when `luma_grain > 0`.
fn poisson_icdf(u_in: f32, lam: f32) -> f32 {
    if lam <= 0.0 {
        return 0.0;
    }
    let u = clamp(u_in, 1e-7, 0.99999994);
    if lam < 30.0 {
        var p = exp(-lam);
        var cdf = p;
        var k = 0.0;
        let max_k = ceil(lam + 6.0 * sqrt(lam) + 10.0);
        while cdf < u && k < max_k {
            k += 1.0;
            p *= lam / k;
            cdf += p;
            if k >= lam && p < cdf * 6e-8 {
                break;
            }
        }
        return k;
    }
    let z = norm_inv_cdf(u);
    let slam = sqrt(lam);
    let z2 = z * z;
    // 2nd-order Cornish-Fisher expansion for Poisson(λ).
    let cf = lam + slam * z + (z2 - 1.0) * (1.0 / 6.0) + (z - z * z2) / (72.0 * slam);
    return max(floor(cf + 0.5), 0.0);
}

// ln(k!) — exact product below 8, Stirling series above (error < 1e-8).
fn log_factorial(k: f32) -> f32 {
    if k < 8.0 {
        var r = 1.0;
        for (var i = 2.0; i <= k; i += 1.0) {
            r *= i;
        }
        return log(r);
    }
    let x = k + 1.0;
    return (x - 0.5) * log(x) - x + 0.91893853320467274 + 1.0 / (12.0 * x) - 1.0 / (360.0 * x * x * x);
}

// ln(λ^k e^-λ / k!). Its terms grow with λ ln λ and cancel to a few units, which
// f32 loses above λ ≈ 50 000 (grain up to 2 % too weak); the high rates use
// Stirling's series around k = λ, with no cancellation.
fn log_poisson(k: f32, lam: f32, loglam: f32) -> f32 {
    let x = (k - lam) / lam;
    if lam >= 2000.0 && abs(x) < 0.2 {
        // (1 + x) ln(1 + x) - x
        let h = x * x * (1.0 / 2.0 - x * (1.0 / 6.0 - x * (1.0 / 12.0 - x * (1.0 / 20.0
            - x * (1.0 / 30.0 - x * (1.0 / 42.0 - x * (1.0 / 56.0)))))));
        return -lam * h - 0.5 * log(k) - 0.91893853320467274 - 1.0 / (12.0 * k);
    }
    return -lam + k * loglam - log_factorial(k);
}

// numpy `rk_poisson`: multiplication of uniforms below λ = 10, Hörmann's PTRS
// transformed rejection from 10 on. It accepts about nine of ten proposals. The
// limits only end the loops for a rate that is not a number: the host builds
// this shader without naga's own limit (`relaxed_loop_bounding`).
fn sample_poisson(lam: f32, rng: ptr<function, Rng>) -> f32 {
    if !(lam > 0.0) {
        return 0.0;
    }
    if lam < 10.0 {
        let enlam = exp(-lam);
        var x = 0.0;
        var prod = 1.0;
        for (var draws = 0u; draws < 1000u; draws += 1u) {
            prod *= uniform01(rng);
            if prod > enlam {
                x += 1.0;
            } else {
                return x;
            }
        }
        return x;
    }
    let slam = sqrt(lam);
    let loglam = log(lam);
    let b = 0.931 + 2.53 * slam;
    let a = -0.059 + 0.02483 * b;
    let invalpha = 1.1239 + 1.1328 / (b - 3.4);
    let vr = 0.9277 - 3.6224 / (b - 2.0);
    for (var tries = 0u; tries < 1000u; tries += 1u) {
        let u = uniform01(rng) - 0.5;
        let v = uniform01(rng);
        let us = 0.5 - abs(u);
        let k = floor((2.0 * a / us + b) * u + lam + 0.43);
        if us >= 0.07 && v <= vr {
            return k;
        }
        if k < 0.0 || (us < 0.013 && v > us) {
            continue;
        }
        let lhs = log(v) + log(invalpha) - log(a / (us * us) + b);
        if lhs <= log_poisson(k, lam, loglam) {
            return k;
        }
    }
    return 0.0;
}

// The host's `GRAIN_BUCKETS`.
const BUCKETS: u32 = 1024u;

// Upstream `fast_interp`: the end samples outside the curve, else a binary
// search for the last sample at or below `x` (`searchsorted(side='right')`),
// between the samples the host found for `x`'s bucket (`grain_search_table`).
fn layer_density(x: f32, ch: u32) -> f32 {
    let k = params.n_samples;
    let layers_base = 6u * k;
    let stride = params.n_layers * 3u;
    let off = params.layer * 3u + ch;
    if x <= curves[ch] {
        return curves[layers_base + off];
    }
    if x >= curves[(k - 1u) * 3u + ch] {
        return curves[layers_base + (k - 1u) * stride + off];
    }
    let table = layers_base + k * stride;
    let bucket = min(u32(max((x - curves[ch]) * curves[table + ch], 0.0)), BUCKETS - 1u);
    let range = table + 3u + (bucket * 3u + ch) * 2u;
    var lo = u32(curves[range]);
    var hi = u32(curves[range + 1u]);
    while hi - lo > 1u {
        let mid = (lo + hi) / 2u;
        if curves[mid * 3u + ch] <= x {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    let t = (x - curves[lo * 3u + ch]) * curves[3u * k + lo * 3u + ch];
    let y0 = curves[layers_base + lo * stride + off];
    let y1 = curves[layers_base + (lo + 1u) * stride + off];
    return y0 + t * (y1 - y0);
}

// 256, not 1024 like the other per-pixel passes: the rejection samplers
// need enough registers that Metal will not run 1024-thread groups of this
// pipeline, and an oversized dispatch is dropped without an error. The host
// may lower it further on other GPUs (see `WgpuBackend::workgroup_size`).
override WORKGROUP_SIZE: u32 = 256u;

@compute @workgroup_size(WORKGROUP_SIZE)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    // The host spreads the dispatch over y once x would exceed the
    // 65535-workgroup limit (256-thread groups reach it at ~16.7 MP).
    let idx = gid.y * groups.x * WORKGROUP_SIZE + gid.x;
    if idx >= params.n_pixels { return; }
    let lx = idx % params.tile_width;
    let ly = idx / params.tile_width;
    let gidx = (ly + params.tile_origin_y) * params.full_width + (lx + params.tile_origin_x);
    let base = idx * 3u;
    let sign = select(1.0, -1.0, params.positive != 0u);
    let coupled_on = params.luma_grain > 0.0 && params.monochrome == 0u;
    var use_shared = false;
    var u_shared = 0.0;
    if coupled_on {
        use_shared = hash_uniform(gidx, params.base_seed + 500u + params.layer * 10u) < params.luma_grain;
        if use_shared {
            u_shared = hash_uniform(gidx, params.base_seed + 300u + params.layer * 10u);
        }
    }

    for (var ch: u32 = 0u; ch < 3u; ch++) {
        let dmax = params.density_max[ch];
        let npp = params.n_particles_per_pixel[ch];
        let gu = params.grain_uniformity[ch];

        let d_in = layer_density(sign * density_cmy[base + ch], ch) + params.density_min[ch];
        let p = clamp(d_in / dmax, 1e-6, 1.0 - 1e-6);
        var value: f32;
        if npp <= 0.0 {
            // Noise-free limit: infinitely many grains develop the mean.
            value = p * dmax;
        } else {
            let od_particle = dmax / npp;
            let saturation = 1.0 - p * gu * (1.0 - 1e-6);
            let rate = npp * p / saturation;
            var developed: f32;
            if use_shared {
                // Coupled pixel: the inverse CDF of one uniform, so all three
                // channels correlate across differing rates. The other pixels
                // keep their own draws, so moving 0% -> 1% only changes ~1%.
                developed = poisson_icdf(u_shared, rate);
            } else {
                // The CPU's stream split, seed = ch + 10·sub-layer, mixed with
                // the pixel index; SplitMix decorrelates the small integers
                // before they are combined. Monochrome (B&W) shares channel
                // 0's stream.
                var seed_ch = ch;
                if params.monochrome != 0u {
                    seed_ch = 0u;
                }
                let layer_seed = seed_ch + params.layer * 10u + params.base_seed;
                var rng = Rng(splitmix32(layer_seed) ^ splitmix32(gidx), (splitmix32(gidx ^ 0x9e3779b9u) << 1u) | 1u);
                developed = sample_poisson(rate, &rng);
            }
            value = developed * od_particle * saturation;
        }
        if params.accumulate != 0u {
            out[base + ch] = out[base + ch] + value;
        } else {
            out[base + ch] = value;
        }
    }
}
