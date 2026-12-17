// Dodging and burning a scan with no paper (`spektrafilm_core::dodge_burn`):
// each pixel's linear RGB times its light, before glare and gamut
// compression. After a lab scan that would have clipped to [0, 1] itself,
// the clip moves here, after the light.

struct Params {
    n_pixels: u32,
    clamp_output: u32,
    _pad0: u32,
    _pad1: u32,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> light: array<f32>;        // [H*W]
@group(0) @binding(2) var<storage, read_write> rgb: array<f32>;    // [H*W*3]

override WORKGROUP_SIZE: u32 = 1024u;

@compute @workgroup_size(WORKGROUP_SIZE)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let i = gid.y * groups.x * WORKGROUP_SIZE + gid.x;
    if i >= params.n_pixels {
        return;
    }
    let base = i * 3u;
    var v = vec3<f32>(rgb[base], rgb[base + 1u], rgb[base + 2u]) * light[i];
    if params.clamp_output != 0u {
        v = clamp(v, vec3<f32>(0.0), vec3<f32>(1.0));
    }
    rgb[base] = v.x;
    rgb[base + 1u] = v.y;
    rgb[base + 2u] = v.z;
}
