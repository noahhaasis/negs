// Full-spectrum optical filter + receiver transfer pass, in place on linear
// scene RGB (`buf_a`) before `spectral_guard` and `hanatos2025_rgb_to_raw`.
// Transcendental-free f32 arithmetic matching `spektrafilm_math::full_spectrum`.

struct Params {
    n_pixels: u32,
    mode: u32,
    _pad0: u32,
    _pad1: u32,
    row0: vec4<f32>,
    row1: vec4<f32>,
    row2: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read_write> rgb: array<f32>;

override WORKGROUP_SIZE: u32 = 1024u;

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
    let c = vec3<f32>(
        max(rgb[base], 0.0),
        max(rgb[base + 1u], 0.0),
        max(rgb[base + 2u], 0.0),
    );
    rgb[base] = max(dot(params.row0.xyz, c), 0.0);
    rgb[base + 1u] = max(dot(params.row1.xyz, c), 0.0);
    rgb[base + 2u] = max(dot(params.row2.xyz, c), 0.0);
}
