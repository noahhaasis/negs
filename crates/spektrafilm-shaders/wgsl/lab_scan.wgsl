// Direct lab-scanner compute pass: mirrors `spektrafilm_core::lab_scan`.
//
// For negatives & B&W negatives (`is_slide == 0`): reads film CMY density from
// `src`, evaluates the 33^3 tetrahedral L1 exposure LUT into scene stops.
// For slides & B&W reversal (`is_slide != 0`): reads linear Rec.709 RGB from
// `src` (output of `scan_spectral`) and converts via `log2(rgb / 0.18)`.
//
// Then applies balance + operator CMYD keys, HyperTone (bilinearly sampled from
// the CPU-computed blurred luma guide at full-frame UV so tiled export matches
// whole-frame renders bit-for-bit), row-normalized 3x3 colour matrix, shadow /
// highlight tints, soft-clip tone curve, and Rec.709 -> output colour space.

struct LabScanUniform {
    // [width, height, full_w, full_h]
    dims: vec4<u32>,
    // [tile_ox, tile_oy, lut_steps, flags] (bit 0 = is_slide, bit 1 = clamp_output)
    tile_flags: vec4<u32>,
    // [guide_w, guide_h, 0, 0]
    guide_dims: vec4<u32>,
    // [lut_min.xyz, guide_mid]
    lut_min_mid: vec4<f32>,
    // [lut_inv.xyz, hypertone]
    lut_inv_ht: vec4<f32>,
    // [total_offset.xyz, gamma]
    offset_gamma: vec4<f32>,
    // [s_white, s_black, p_s, p_t]
    curve: vec4<f32>,
    matrix: array<vec4<f32>, 3>,
    shadow_tint: vec4<f32>,
    highlight_tint: vec4<f32>,
    bw_tint: vec4<f32>,
    to_output: array<vec4<f32>, 3>,
}

@group(0) @binding(0) var<uniform> p: LabScanUniform;
@group(0) @binding(1) var<storage, read> src: array<f32>;
@group(0) @binding(2) var<storage, read_write> dst: array<f32>;
@group(0) @binding(3) var<storage, read> lut: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> guide: array<f32>;

const MIDGRAY: f32 = 0.18;

fn lut_at(size: u32, i: u32, j: u32, k: u32) -> vec3<f32> {
    return lut[(i * size + j) * size + k].xyz;
}

fn tetra_interp(cmy: vec3<f32>) -> vec3<f32> {
    let size = p.tile_flags.z;
    let max_idx = f32(size - 1u);
    let q = clamp((cmy - p.lut_min_mid.xyz) * p.lut_inv_ht.xyz, vec3<f32>(0.0), vec3<f32>(max_idx));
    let i0 = min(u32(floor(q.x)), size - 2u);
    let j0 = min(u32(floor(q.y)), size - 2u);
    let k0 = min(u32(floor(q.z)), size - 2u);
    let fr = q.x - f32(i0);
    let fg = q.y - f32(j0);
    let fb = q.z - f32(k0);

    let c000 = lut_at(size, i0, j0, k0);
    let c111 = lut_at(size, i0 + 1u, j0 + 1u, k0 + 1u);

    if fr > fg {
        if fg > fb {
            let c100 = lut_at(size, i0 + 1u, j0, k0);
            let c110 = lut_at(size, i0 + 1u, j0 + 1u, k0);
            return c000 + fr * (c100 - c000) + fg * (c110 - c100) + fb * (c111 - c110);
        } else if fr > fb {
            let c100 = lut_at(size, i0 + 1u, j0, k0);
            let c101 = lut_at(size, i0 + 1u, j0, k0 + 1u);
            return c000 + fr * (c100 - c000) + fb * (c101 - c100) + fg * (c111 - c101);
        } else {
            let c001 = lut_at(size, i0, j0, k0 + 1u);
            let c101 = lut_at(size, i0 + 1u, j0, k0 + 1u);
            return c000 + fb * (c001 - c000) + fr * (c101 - c001) + fg * (c111 - c101);
        }
    } else if fb > fg {
        let c001 = lut_at(size, i0, j0, k0 + 1u);
        let c011 = lut_at(size, i0, j0 + 1u, k0 + 1u);
        return c000 + fb * (c001 - c000) + fg * (c011 - c001) + fr * (c111 - c011);
    } else if fb > fr {
        let c010 = lut_at(size, i0, j0 + 1u, k0);
        let c011 = lut_at(size, i0, j0 + 1u, k0 + 1u);
        return c000 + fg * (c010 - c000) + fb * (c011 - c010) + fr * (c111 - c011);
    } else {
        let c010 = lut_at(size, i0, j0 + 1u, k0);
        let c110 = lut_at(size, i0 + 1u, j0 + 1u, k0);
        return c000 + fg * (c010 - c000) + fr * (c110 - c010) + fb * (c111 - c110);
    }
}

fn sample_guide(u: f32, v: f32) -> f32 {
    let gw = p.guide_dims.x;
    let gh = p.guide_dims.y;
    if gw == 0u || gh == 0u {
        return p.lut_min_mid.w;
    }
    let fx_coord = clamp(u * f32(gw) - 0.5, 0.0, max(f32(gw) - 1.0, 0.0));
    let fy_coord = clamp(v * f32(gh) - 0.5, 0.0, max(f32(gh) - 1.0, 0.0));
    let x0 = u32(floor(fx_coord));
    let y0 = u32(floor(fy_coord));
    let x1 = min(x0 + 1u, gw - 1u);
    let y1 = min(y0 + 1u, gh - 1u);
    let fx = fx_coord - f32(x0);
    let fy = fy_coord - f32(y0);

    let g00 = guide[y0 * gw + x0];
    let g10 = guide[y0 * gw + x1];
    let g01 = guide[y1 * gw + x0];
    let g11 = guide[y1 * gw + x1];
    let top = mix(g00, g10, fx);
    let bot = mix(g01, g11, fx);
    return mix(top, bot, fy);
}

fn soft_clip(x: f32) -> f32 {
    let gx = p.offset_gamma.w * x;
    if gx >= 0.0 {
        let sw = p.curve.x;
        let ps = p.curve.z;
        let r = pow(gx / sw, ps);
        return gx / pow(1.0 + r, 1.0 / ps);
    } else {
        let sb = p.curve.y;
        let pt = p.curve.w;
        let a = -gx;
        let r = pow(a / sb, pt);
        return -a / pow(1.0 + r, 1.0 / pt);
    }
}

override WORKGROUP_SIZE: u32 = 1024u;

@compute @workgroup_size(WORKGROUP_SIZE)
fn main(
    @builtin(global_invocation_id) gid: vec3<u32>,
    @builtin(num_workgroups) groups: vec3<u32>,
) {
    let idx = gid.y * groups.x * WORKGROUP_SIZE + gid.x;
    let w = p.dims.x;
    let h = p.dims.y;
    if idx >= w * h {
        return;
    }

    let base = idx * 3u;
    let inp = vec3<f32>(src[base], src[base + 1u], src[base + 2u]);

    let is_slide = (p.tile_flags.w & 1u) != 0u;
    var raw_stops: vec3<f32>;
    if is_slide {
        raw_stops = log2(max(inp, vec3<f32>(1e-6)) / MIDGRAY);
    } else {
        raw_stops = tetra_interp(inp);
    }

    var ht = 0.0;
    let ht_strength = p.lut_inv_ht.w;
    if ht_strength > 0.0 {
        let px = idx % w;
        let py = idx / w;
        let u = (f32(px + p.tile_flags.x) + 0.5) / max(f32(p.dims.z), 1.0);
        let v = (f32(py + p.tile_flags.y) + 0.5) / max(f32(p.dims.w), 1.0);
        let d = sample_guide(u, v) - p.lut_min_mid.w;
        ht = ht_strength * (d - tanh(d));
    }

    let e = raw_stops - p.offset_gamma.xyz - vec3<f32>(ht);

    var s = vec3<f32>(
        dot(p.matrix[0].xyz, e),
        dot(p.matrix[1].xyz, e),
        dot(p.matrix[2].xyz, e),
    );

    let luma = 0.2126 * s.x + 0.7152 * s.y + 0.0722 * s.z;
    if luma < 0.0 {
        let t = clamp(-luma / 2.5, 0.0, 1.0);
        s = s + (t * t) * p.shadow_tint.xyz;
    } else if luma > 0.0 {
        let t = clamp(luma / 2.5, 0.0, 1.0);
        s = s + (t * t) * p.highlight_tint.xyz;
    }
    s = s + p.bw_tint.xyz;

    let rec709 = vec3<f32>(
        MIDGRAY * exp2(soft_clip(s.x)),
        MIDGRAY * exp2(soft_clip(s.y)),
        MIDGRAY * exp2(soft_clip(s.z)),
    );

    var out = vec3<f32>(
        dot(p.to_output[0].xyz, rec709),
        dot(p.to_output[1].xyz, rec709),
        dot(p.to_output[2].xyz, rec709),
    );

    let clamp_out = (p.tile_flags.w & 2u) != 0u;
    if clamp_out {
        out = clamp(out, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    dst[base] = out.x;
    dst[base + 1u] = out.y;
    dst[base + 2u] = out.z;
}
