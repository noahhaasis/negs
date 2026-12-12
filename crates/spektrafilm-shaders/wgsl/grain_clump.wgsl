// Grain texture mods (sparkle, strength scaling, and multi-scale clumping),
// run on the raw grain residual before `_finalize_grain` (micro-structure,
// pixel blur, multiplicative USM).
//
// CPU equivalent: `apply_grain_mods_channel` in `spektrafilm_model::grain`.
// Mode 0 computes the exact noise-free sub-layer curve sum `clean` (plus
// per-pixel post-dye-cloud variance when `sparkle > 0`), applies sparkle and
// `amount` scaling to `delta = acc - clean`, optionally writes `delta` into
// `band` (when `write_band != 0` for clumping), and writes `clean + k * delta`
// into `acc`.
// Mode 1 adds `k_medium * band` (after `band` has been blurred by the medium
// sigma) into `acc`. The coarse band is then blurred from `band` directly into
// `acc` via `RefBlur` with `accumulate = true` and `scale = k_coarse`.

struct Params {
    n_pixels: u32,
    mode: u32,
    n_samples: u32,
    n_layers: u32,
    tile_width: u32,
    tile_origin_x: u32,
    tile_origin_y: u32,
    full_width: u32,
    positive: u32,
    base_seed: u32,
    write_band: u32,
    _pad0: u32,
    amount: f32,
    sparkle: f32,
    sparkle_lam: f32,
    _pad1: f32,
    density_min: vec4<f32>,
    grain_uniformity: vec4<f32>,
    k: vec4<f32>,
    layer_dmin: array<vec4<f32>, 4>,
    layer_dmax: array<vec4<f32>, 4>,
    layer_npp: array<vec4<f32>, 4>,
    layer_dye_share: array<vec4<f32>, 4>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> den: array<f32>;
// [x (n_samples × 3)] [1/dx (n_samples × 3)] [layers (n_samples × n_layers × 3)]
@group(0) @binding(2) var<storage, read> curves: array<f32>;
@group(0) @binding(3) var<storage, read_write> acc: array<f32>;
@group(0) @binding(4) var<storage, read_write> band: array<f32>;

fn splitmix32(x: u32) -> u32 {
    var z: u32 = x;
    z = (z ^ (z >> 16u)) * 0x85ebca6bu;
    z = (z ^ (z >> 13u)) * 0xc2b2ae35u;
    return z ^ (z >> 16u);
}

fn hash_uniform(a: u32, b: u32) -> f32 {
    let raw = (f32(splitmix32(a ^ splitmix32(b)) >> 8u) + 0.5) * (1.0 / 16777216.0);
    return min(raw, 0.99999994);
}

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
    let cf = lam + slam * z + (z2 - 1.0) * (1.0 / 6.0) + (z - z * z2) / (72.0 * slam);
    return max(floor(cf + 0.5), 0.0);
}

// Returns vec2(clean_layer_sum, post_dye_cloud_variance).
fn clean_and_var(x: f32, ch: u32, want_var: bool) -> vec2<f32> {
    let k = params.n_samples;
    let n_layers = params.n_layers;
    let layers_base = 6u * k;
    let stride = n_layers * 3u;
    let gu = params.grain_uniformity[ch];

    var lo = 0u;
    var t = 0.0;
    var clamp_mode = 0u; // 0 = interp, 1 = first, 2 = last
    if x <= curves[ch] {
        clamp_mode = 1u;
    } else if x >= curves[(k - 1u) * 3u + ch] {
        clamp_mode = 2u;
    } else {
        var hi = k - 1u;
        while hi - lo > 1u {
            let mid = (lo + hi) / 2u;
            if curves[mid * 3u + ch] <= x {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        t = (x - curves[lo * 3u + ch]) * curves[3u * k + lo * 3u + ch];
    }

    var sum = 0.0;
    var variance = 0.0;
    for (var l: u32 = 0u; l < n_layers; l++) {
        var dl: f32;
        if clamp_mode == 1u {
            dl = curves[layers_base + l * 3u + ch];
        } else if clamp_mode == 2u {
            dl = curves[layers_base + (k - 1u) * stride + l * 3u + ch];
        } else {
            let row0 = layers_base + lo * stride;
            let off = l * 3u + ch;
            let y0 = curves[row0 + off];
            let y1 = curves[row0 + stride + off];
            dl = y0 + t * (y1 - y0);
        }
        sum += dl;
        if want_var {
            let npp = params.layer_npp[l][ch];
            if npp > 0.0 {
                let dmax = params.layer_dmax[l][ch];
                let d_abs = dl + params.layer_dmin[l][ch];
                let p = clamp(d_abs / dmax, 1e-6, 1.0 - 1e-6);
                let od = dmax / npp;
                let sat = 1.0 - p * gu * (1.0 - 1e-6);
                variance += p * dmax * od * sat * params.layer_dye_share[l][ch];
            }
        }
    }
    return vec2<f32>(sum, variance);
}

override WORKGROUP_SIZE: u32 = 256u;

@compute @workgroup_size(WORKGROUP_SIZE)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let idx = gid.y * groups.x * WORKGROUP_SIZE + gid.x;
    if idx >= params.n_pixels { return; }
    if params.mode != 0u {
        for (var ch: u32 = 0u; ch < 3u; ch++) {
            let i = idx * 3u + ch;
            acc[i] = acc[i] + params.k[ch] * band[i];
        }
        return;
    }

    let sign = select(1.0, -1.0, params.positive != 0u);
    let sparkle_on = params.sparkle > 0.0;
    var sparkle_x = 0.0;
    var keep = 1.0;
    if sparkle_on {
        let lx = idx % params.tile_width;
        let ly = idx / params.tile_width;
        let gidx = (ly + params.tile_origin_y) * params.full_width + (lx + params.tile_origin_x);
        let u = hash_uniform(gidx, params.base_seed + 700u);
        let k_sp = poisson_icdf(u, params.sparkle_lam);
        sparkle_x = (k_sp - params.sparkle_lam) / sqrt(params.sparkle_lam);
        keep = sqrt(max(1.0 - params.sparkle, 0.0));
    }

    for (var ch: u32 = 0u; ch < 3u; ch++) {
        let i = idx * 3u + ch;
        let cv = clean_and_var(sign * den[i], ch, sparkle_on);
        let clean = cv.x + params.density_min[ch];
        var delta = acc[i] - clean;
        if sparkle_on {
            delta = keep * delta + sign * sqrt(max(params.sparkle * cv.y, 0.0)) * sparkle_x;
        }
        delta *= params.amount;
        if params.write_band != 0u {
            band[i] = delta;
        }
        acc[i] = clean + params.k[ch] * delta;
    }
}
