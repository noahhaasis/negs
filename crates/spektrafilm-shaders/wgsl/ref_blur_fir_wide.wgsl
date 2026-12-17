// One direction of a separable FIR Gaussian with a wide kernel (radius up to
// 48, σ up to 16) on an interleaved RGB buffer, the same kernel for every
// channel. The grain's clumps use it: they are copied from darktable's
// recipe, which blurs with exact kernels at every size, where the recursive
// filter of ref_blur_iir_*.wgsl runs a little wide and weakens them.
//
// CPU equivalent: `gaussian_blur_channel_exact` in spektrafilm-math, with the
// same kernel (radius = int(3σ + 0.5)) and the same reflected borders.
//
// A workgroup filters 4 lines × 128 pixels along the blur, two per
// invocation, from a copy of the pixels its taps read: 14 KB of workgroup
// memory, inside WebGPU's guaranteed 16 KB.

struct Params {
    width: u32,
    height: u32,
    vertical: u32,
    accumulate: u32, // 1: output += scale * blur, 0: output = scale * blur
    radius: u32,     // ≤ MAX_RADIUS
    _pad0: u32,
    _pad1: u32,
    _pad2: u32,
    scale: vec4<f32>,
}

@group(0) @binding(0) var<uniform> params: Params;
@group(0) @binding(1) var<storage, read> input: array<f32>;        // [H*W*3]
@group(0) @binding(2) var<storage, read> kernel_buf: array<f32>;   // [2*radius+1]
@group(0) @binding(3) var<storage, read_write> output: array<f32>; // [H*W*3]

const LINES: u32 = 4u;
const ALONG: u32 = 128u;

var<workgroup> tile: array<vec4<f32>, 896>; // LINES × (ALONG + 2·MAX_RADIUS)
var<workgroup> weights: array<f32, 97>;     // 2·MAX_RADIUS + 1

// Same as `reflect_index` in ref_blur_fir_rows.wgsl.
fn reflect_index(i: i32, n: i32) -> u32 {
    if i >= 0 && i < n {
        return u32(i);
    }
    let positive = select(i, -1 - i, i < 0);
    let period = u32(2 * n);
    let m = u32(positive) % period;
    return select(m, period - 1u - m, m >= u32(n));
}

// Index of the first channel of pixel `along` of line `line`.
fn base(line: u32, along: u32) -> u32 {
    if params.vertical != 0u {
        return (along * params.width + line) * 3u;
    }
    return (line * params.width + along) * 3u;
}

@compute @workgroup_size(256)
fn main(
    @builtin(workgroup_id) wid: vec3<u32>,
    @builtin(local_invocation_index) lid: u32,
) {
    let r = params.radius;
    let taps = 2u * r + 1u;
    if lid < taps {
        weights[lid] = kernel_buf[lid];
    }
    let n_along = select(params.width, params.height, params.vertical != 0u);
    let n_lines = select(params.height, params.width, params.vertical != 0u);
    let a0 = wid.x * ALONG;
    let l0 = wid.y * LINES;
    for (var e = lid; e < (ALONG + 2u * r) * LINES; e += 256u) {
        let line = l0 + e % LINES;
        if line < n_lines {
            let b = base(line, reflect_index(i32(a0 + e / LINES) - i32(r), i32(n_along)));
            tile[e] = vec4<f32>(input[b], input[b + 1u], input[b + 2u], 0.0);
        }
    }
    workgroupBarrier();
    let line = l0 + lid % LINES;
    if line >= n_lines {
        return;
    }
    for (var half = 0u; half < 2u; half++) {
        let t = lid / LINES + half * (ALONG / 2u);
        if a0 + t < n_along {
            var sum = vec3<f32>(0.0);
            for (var k = 0u; k < taps; k++) {
                sum += weights[k] * tile[(t + k) * LINES + lid % LINES].xyz;
            }
            sum *= params.scale.xyz;
            let b = base(line, a0 + t);
            if params.accumulate != 0u {
                output[b] += sum.x;
                output[b + 1u] += sum.y;
                output[b + 2u] += sum.z;
            } else {
                output[b] = sum.x;
                output[b + 1u] = sum.y;
                output[b + 2u] = sum.z;
            }
        }
    }
}
