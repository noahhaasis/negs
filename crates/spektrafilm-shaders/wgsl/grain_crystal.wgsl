// Opt-in anisotropic hexagonal crystal-cluster mosaic pass (`film_render.grain.crystal_grain`).
//
// CPU twin: `spektrafilm_model::grain::crystal_layer_draw`.
// Uses only basic f32 arithmetic (+, -, *, /, abs, max, sqrt) and constant
// 16-entry trig lookup tables so CPU and GPU agree tightly without divergent
// transcendentals (`exp`, `sin`, `cos`, `atan2`).
//
// Each lattice cell hashes a deterministic crystal center, algebraic size
// spread driven by `1 - uniformity`, discrete platelet orientation, anisotropy,
// and exact hexagonal SDF. Each platelet carries an independent zero-mean
// unit-variance Irwin-Hall(4) random weight; the normalized weighted sum
// `w_g_sum / sqrt(w2_sum)` has exact E[z] = 0 and Var(z) = 1 at every density.
// The host supplies per-(layer, ch) `cell_um` (scaled to stock granularity) and
// `gain` (post-filter variance match to the default Poisson-binomial model).

struct Params {
    n_pixels: u32,
    n_samples: u32,
    n_layers: u32,
    layer: u32,
    base_seed: u32,
    monochrome: u32,
    accumulate: u32,
    positive: u32,
    density_min: vec4<f32>,
    density_max: vec4<f32>,
    n_particles_per_pixel: vec4<f32>,
    grain_uniformity: vec4<f32>,
    cell_um: vec4<f32>,
    gain: vec4<f32>,
    tile_width: u32,
    tile_origin_x: u32,
    tile_origin_y: u32,
    full_width: u32,
    luma_grain: f32,
    pixel_size_um: f32,
    _pad0: u32,
    _pad1: u32,
}

const COS16: array<f32, 16> = array<f32, 16>(
    1.0,
    0.98078528,
    0.92387953,
    0.83146961,
    0.70710678,
    0.55557023,
    0.38268343,
    0.19509032,
    0.0,
    -0.19509032,
    -0.38268343,
    -0.55557023,
    -0.70710678,
    -0.83146961,
    -0.92387953,
    -0.98078528,
);

const SIN16: array<f32, 16> = array<f32, 16>(
    0.0,
    0.19509032,
    0.38268343,
    0.55557023,
    0.70710678,
    0.83146961,
    0.92387953,
    0.98078528,
    1.0,
    0.98078528,
    0.92387953,
    0.83146961,
    0.70710678,
    0.55557023,
    0.38268343,
    0.19509032,
);

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> density_cmy: array<f32>;
@group(0) @binding(2) var<storage, read> curves: array<f32>;
@group(0) @binding(3) var<storage, read_write> out: array<f32>;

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
    var lo = 0u;
    var hi = k - 1u;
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

fn crystal_field(x_um: f32, y_um: f32, cell_um: f32, gu: f32, seed: u32, mono: bool) -> f32 {
    let inv_cell = 1.0 / max(cell_um, 1.0);
    let u = x_um * inv_cell;
    let v = y_um * inv_cell;
    let ix = i32(floor(u));
    let iy = i32(floor(v));
    let spread = clamp(1.0 - gu, 0.03, 0.85);

    var w_g_sum = 0.0;
    var w2_sum = 0.0;
    var best_dist = 1e9;
    var best_g = 0.0;

    for (var dy: i32 = -1; dy <= 1; dy++) {
        for (var dx: i32 = -1; dx <= 1; dx++) {
            let cx = ix + dx;
            let cy = iy + dy;
            let h0 = splitmix32(seed ^ (bitcast<u32>(cx) * 0x9e3779b1u) ^ (bitcast<u32>(cy) * 0x85ebca77u));
            let jx = 0.14 + 0.72 * ((f32(h0 & 0xffffu) + 0.5) * (1.0 / 65536.0));
            let jy = 0.14 + 0.72 * ((f32(h0 >> 16u) + 0.5) * (1.0 / 65536.0));
            let rx = u - (f32(cx) + jx);
            let ry = v - (f32(cy) + jy);
            if abs(rx) > 1.50 || abs(ry) > 1.50 {
                continue;
            }

            let h1 = splitmix32(h0 ^ 0x27d4eb2fu);
            let size_u = (f32(h1 & 0xffffu) + 0.5) * (1.0 / 65536.0) - 0.5;
            let radius = clamp(0.76 * (1.0 + size_u * spread * 1.35), 0.42, 1.15);

            let rot_idx = (h1 >> 16u) & 15u;
            let ct = COS16[rot_idx];
            let st = SIN16[rot_idx];
            let lx = rx * ct + ry * st;
            let ly = -rx * st + ry * ct;
            let aspect = 1.0 + 0.42 * ((f32((h1 >> 20u) & 0x0fffu) + 0.5) * (1.0 / 4096.0));
            let ax = abs(lx);
            let ay = abs(ly * aspect);
            let hex_d = max(ax * 0.8660254 + ay * 0.5, ay);
            let dist = hex_d / radius;

            let h2 = splitmix32(h1 ^ 0x165667b1u);
            let h3 = splitmix32(h2 ^ 0xd3a2646cu);
            let u0 = (f32(h2 & 0xffffu) + 0.5) * (1.0 / 65536.0);
            let u1 = (f32(h2 >> 16u) + 0.5) * (1.0 / 65536.0);
            let u2 = (f32(h3 & 0xffffu) + 0.5) * (1.0 / 65536.0);
            let u3 = (f32(h3 >> 16u) + 0.5) * (1.0 / 65536.0);
            // Irwin-Hall(4) centered and scaled by sqrt(3): exact E[g]=0, Var[g]=1.
            let g_k = (u0 + u1 + u2 + u3 - 2.0) * 1.7320508;

            if dist < best_dist {
                best_dist = dist;
                best_g = g_k;
            }
            if dist < 1.0 {
                let t = 1.0 - dist;
                let w = select(t * t * (3.0 - 2.0 * t), t * t, mono);
                w_g_sum += w * g_k;
                w2_sum += w * w;
            }
        }
    }
    if w2_sum > 1e-12 {
        return w_g_sum / sqrt(w2_sum);
    }
    return best_g;
}

override WORKGROUP_SIZE: u32 = 256u;

@compute @workgroup_size(WORKGROUP_SIZE)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let idx = gid.y * groups.x * WORKGROUP_SIZE + gid.x;
    if idx >= params.n_pixels { return; }
    let lx = idx % params.tile_width;
    let ly = idx / params.tile_width;
    let gx = lx + params.tile_origin_x;
    let gy = ly + params.tile_origin_y;
    let gidx = gy * params.full_width + gx;
    let x_um = (f32(gx) + 0.5) * params.pixel_size_um;
    let y_um = (f32(gy) + 0.5) * params.pixel_size_um;
    let base = idx * 3u;
    let sign = select(1.0, -1.0, params.positive != 0u);
    let mono = params.monochrome != 0u;
    let coupled_on = params.luma_grain > 0.0 && !mono;
    let use_shared = coupled_on
        && hash_uniform(gidx, params.base_seed + 500u + params.layer * 10u) < params.luma_grain;

    for (var ch: u32 = 0u; ch < 3u; ch++) {
        let dmax = params.density_max[ch];
        let npp = params.n_particles_per_pixel[ch];
        let gu = params.grain_uniformity[ch];
        let d_in = layer_density(sign * density_cmy[base + ch], ch) + params.density_min[ch];
        let p = clamp(d_in / dmax, 1e-6, 1.0 - 1e-6);

        var value: f32;
        if npp <= 0.0 {
            value = p * dmax;
        } else {
            let seed_ch = select(ch, 0u, mono || use_shared);
            let layer_seed = splitmix32(seed_ch + params.layer * 10u + params.base_seed + 0x41a7u);
            let cell = params.cell_um[seed_ch];
            let gain = params.gain[ch];
            let z = crystal_field(x_um, y_um, cell, gu, layer_seed, mono);
            let sat = 1.0 - p * gu * (1.0 - 1e-6);
            let sigma = sqrt(max(p * sat / npp, 0.0)) * dmax;
            value = max(p * dmax + z * gain * sigma, 0.0);
        }
        if params.accumulate != 0u {
            out[base + ch] = out[base + ch] + value;
        } else {
            out[base + ch] = value;
        }
    }
}
