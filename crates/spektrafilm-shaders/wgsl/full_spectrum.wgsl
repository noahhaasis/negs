// Full-spectrum optical filter + receiver transfer pass, in place on linear
// scene RGB (`buf_a`) before `spectral_guard` and `hanatos2025_rgb_to_raw`.
// Transcendental-free f32 arithmetic matching `spektrafilm_math::full_spectrum`.
//
// `mode == 0u`: pure 3x3 optical matrix for unfiltered full-spectrum RAWs.
// `mode == 1u`: estimated 5-band [UV, B, G, R, NIR] material prior integrated
//               through the 127-band 3x5 optical matrix.

struct Params {
    n_pixels: u32,
    mode: u32,
    _pad0: u32,
    _pad1: u32,
    // (wood_effect, sky_ir_darkening, uv_melanin_contrast, 0.0)
    weights: vec4<f32>,
    row0: vec4<f32>,
    row1: vec4<f32>,
    row2: vec4<f32>,
    // Column 4 (NIR) of mat3x5 in .xyz
    col4: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read_write> rgb: array<f32>;

override WORKGROUP_SIZE: u32 = 1024u;

fn smoothstep_poly(e0: f32, e1: f32, x: f32) -> f32 {
    let t = clamp((x - e0) / (e1 - e0), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}

@compute @workgroup_size(WORKGROUP_SIZE)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let idx = gid.y * groups.x * WORKGROUP_SIZE + gid.x;
    if idx >= params.n_pixels {
        return;
    }
    let base = idx * 3u;
    let r = max(rgb[base], 0.0);
    let g = max(rgb[base + 1u], 0.0);
    let b = max(rgb[base + 2u], 0.0);

    if params.mode == 0u {
        let c = vec3<f32>(r, g, b);
        rgb[base] = max(dot(params.row0.xyz, c), 0.0);
        rgb[base + 1u] = max(dot(params.row1.xyz, c), 0.0);
        rgb[base + 2u] = max(dot(params.row2.xyz, c), 0.0);
        return;
    }

    let max_c = max(r, max(g, b));
    if max_c <= 0.0 {
        rgb[base] = 0.0;
        rgb[base + 1u] = 0.0;
        rgb[base + 2u] = 0.0;
        return;
    }
    let min_c = min(r, min(g, b));
    let sum = r + g + b;
    let rn = r / sum;
    let gn = g / sum;
    let bn = b / sum;
    let sat = (max_c - min_c) / max_c;
    let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;

    let g_ex = gn - 0.5 * (rn + bn);
    let foliage_w = smoothstep_poly(0.02, 0.14, g_ex)
        * smoothstep_poly(0.08, 0.35, sat)
        * smoothstep_poly(0.0, 0.10, gn - bn);

    let b_ex = bn - 0.5 * (rn + gn);
    let sky_w = smoothstep_poly(0.04, 0.18, b_ex)
        * smoothstep_poly(0.15, 0.45, sat)
        * smoothstep_poly(-0.04, 0.08, gn - rn);

    let water_w = smoothstep_poly(0.05, 0.18, 0.5 * (bn + gn) - rn)
        * smoothstep_poly(0.20, 0.50, sat)
        * (1.0 - foliage_w)
        * (1.0 - sky_w);

    let skin_w = smoothstep_poly(0.03, 0.12, rn - gn)
        * smoothstep_poly(0.02, 0.10, gn - bn)
        * smoothstep_poly(0.12, 0.28, sat)
        * (1.0 - smoothstep_poly(0.55, 0.78, sat));

    let nir_base = 0.35 * r + 0.45 * g + 0.20 * b;
    let uv_base = 0.10 * r + 0.25 * g + 0.65 * b;

    let wood = clamp(params.weights.x, 0.0, 2.0);
    let sky_k = clamp(params.weights.y, 0.0, 2.0);
    let uv_mel = clamp(params.weights.z, 0.0, 2.0);

    let foliage_ref = max(luma, 0.85 * g);
    var nir = nir_base + 2.2 * wood * foliage_w * foliage_ref + 0.35 * skin_w * r;
    let sky_atten = max(1.0 - min(0.85 * sky_k, 0.98) * sky_w, 0.02);
    let water_atten = 1.0 - 0.72 * water_w;
    nir = max(nir * sky_atten * water_atten, 0.0);

    var uv = uv_base + 0.85 * sky_w * b;
    let uv_skin_atten = 1.0 - min(0.65 * uv_mel, 0.92) * skin_w;
    let uv_fol_atten = 1.0 - 0.45 * foliage_w;
    uv = max(uv * uv_skin_atten * uv_fol_atten, 0.0);

    let v = vec4<f32>(uv, b, g, r);
    rgb[base] = max(dot(params.row0, v) + params.col4.x * nir, 0.0);
    rgb[base + 1u] = max(dot(params.row1, v) + params.col4.y * nir, 0.0);
    rgb[base + 2u] = max(dot(params.row2, v) + params.col4.z * nir, 0.0);
}
