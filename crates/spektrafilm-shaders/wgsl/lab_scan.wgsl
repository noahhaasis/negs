// Direct lab-scanner compute pass: mirrors `spektrafilm_core::lab_scan`.
//
// For negatives & B&W negatives (`is_slide == 0`): reads film CMY density from
// `src`, evaluates the 33^3 tetrahedral L1 exposure LUT into scene stops.
// For slides & B&W reversal (`is_slide != 0`): reads linear Rec.709 RGB from
// `src` (output of `scan_spectral`) and converts via `log2(rgb / 0.18)`.
//
// Then applies balance + operator CMYD keys, HyperTone (bilinearly sampled from
// the CPU-computed blurred luma guide at full-frame UV so tiled export matches
// whole-frame renders bit-for-bit), row-normalized 3x3 colour matrix, midtone
// contrast, 3-zone colour timing, soft-clip tone curve, subtractive dye
// saturation (with damping and Oklab skin/blue protection), tone-end colour
// drain, and Rec.709 -> output colour space.

struct LabScanUniform {
    // [width, height, full_w, full_h]
    dims: vec4<u32>,
    // [tile_ox, tile_oy, lut_steps, flags]
    // bit 0 = is_slide, bit 1 = clamp_output, bit 2 = sat_in_film, bit 3 = is_bw,
    // bit 4 = has_color_lut
    tile_flags: vec4<u32>,
    // [guide_w, guide_h, color_lut_steps, 0]
    guide_dims: vec4<u32>,
    // [lut_min.xyz, guide_mid]
    lut_min_mid: vec4<f32>,
    // [lut_inv.xyz, hypertone]
    lut_inv_ht: vec4<f32>,
    // [total_offset.xyz, gamma]
    offset_gamma: vec4<f32>,
    // [s_white, s_black, p_s, p_t]
    curve: vec4<f32>,
    // [midtone_contrast, white, black, subtractive_sat]
    tone_sat: vec4<f32>,
    // [sat_damping, skin_protect, blue_protect, shadow_desat]
    protect_drain: vec4<f32>,
    // [highlight_desat, color_lut_emax, color_lut_scale, 0]
    extra: vec4<f32>,
    matrix: array<vec4<f32>, 3>,
    shadow_tint: vec4<f32>,
    midtone_tint: vec4<f32>,
    highlight_tint: vec4<f32>,
    bw_tint: vec4<f32>,
    to_output: array<vec4<f32>, 3>,
}

@group(0) @binding(0) var<uniform> p: LabScanUniform;
@group(0) @binding(1) var<storage, read> src: array<f32>;
@group(0) @binding(2) var<storage, read_write> dst: array<f32>;
@group(0) @binding(3) var<storage, read> lut: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> guide: array<f32>;
@group(0) @binding(5) var<storage, read> color_lut: array<vec4<f32>>;

const MIDGRAY: f32 = 0.18;
const LOG10_2: f32 = 0.3010299956639812;
const MIDTONE_CONTRAST_WIDTH: f32 = 1.5;
const SAT_DAMPING_REF_STOPS: f32 = 1.2;
const HIGHLIGHT_DRAIN_STOPS: f32 = 1.2;
const SHADOW_DRAIN_START_STOPS: f32 = 2.5;
const SHADOW_DRAIN_FULL_STOPS: f32 = 5.0;
const RAD_TO_DEG: f32 = 57.29577951308232;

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

fn color_lut_at(size: u32, i: u32, j: u32, k: u32) -> vec3<f32> {
    return color_lut[(i * size + j) * size + k].xyz;
}

fn tetra_interp_color(d: vec3<f32>) -> vec3<f32> {
    let size = p.guide_dims.z;
    let max_idx = f32(size - 1u);
    let q = clamp(d * p.extra.z, vec3<f32>(0.0), vec3<f32>(max_idx));
    let i0 = min(u32(floor(q.x)), size - 2u);
    let j0 = min(u32(floor(q.y)), size - 2u);
    let k0 = min(u32(floor(q.z)), size - 2u);
    let fr = q.x - f32(i0);
    let fg = q.y - f32(j0);
    let fb = q.z - f32(k0);

    let c000 = color_lut_at(size, i0, j0, k0);
    let c111 = color_lut_at(size, i0 + 1u, j0 + 1u, k0 + 1u);

    if fr > fg {
        if fg > fb {
            let c100 = color_lut_at(size, i0 + 1u, j0, k0);
            let c110 = color_lut_at(size, i0 + 1u, j0 + 1u, k0);
            return c000 + fr * (c100 - c000) + fg * (c110 - c100) + fb * (c111 - c110);
        } else if fr > fb {
            let c100 = color_lut_at(size, i0 + 1u, j0, k0);
            let c101 = color_lut_at(size, i0 + 1u, j0, k0 + 1u);
            return c000 + fr * (c100 - c000) + fb * (c101 - c100) + fg * (c111 - c101);
        } else {
            let c001 = color_lut_at(size, i0, j0, k0 + 1u);
            let c101 = color_lut_at(size, i0 + 1u, j0, k0 + 1u);
            return c000 + fb * (c001 - c000) + fr * (c101 - c001) + fg * (c111 - c101);
        }
    } else if fb > fg {
        let c001 = color_lut_at(size, i0, j0, k0 + 1u);
        let c011 = color_lut_at(size, i0, j0 + 1u, k0 + 1u);
        return c000 + fb * (c001 - c000) + fg * (c011 - c001) + fr * (c111 - c011);
    } else if fb > fr {
        let c010 = color_lut_at(size, i0, j0 + 1u, k0);
        let c011 = color_lut_at(size, i0, j0 + 1u, k0 + 1u);
        return c000 + fg * (c010 - c000) + fb * (c011 - c010) + fr * (c111 - c011);
    } else {
        let c010 = color_lut_at(size, i0, j0 + 1u, k0);
        let c110 = color_lut_at(size, i0 + 1u, j0 + 1u, k0);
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
    if abs(gx) < 1e-7 {
        return gx;
    }
    if gx > 0.0 {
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

fn shoulder_slope(x: f32) -> f32 {
    let gx = p.offset_gamma.w * x;
    if gx <= 0.0 {
        return 1.0;
    }
    let sw = p.curve.x;
    let ps = p.curve.z;
    let u = min(gx / sw, 100.0);
    let r = pow(u, ps);
    return pow(1.0 + r, -(1.0 + 1.0 / ps));
}

fn cbrt_signed(x: f32) -> f32 {
    if x == 0.0 {
        return 0.0;
    }
    return sign(x) * pow(abs(x), 1.0 / 3.0);
}

fn hue_distance_deg(hue: f32, center: f32) -> f32 {
    let raw = hue - center;
    let wrapped = raw - 360.0 * floor(raw / 360.0);
    return select(wrapped, 360.0 - wrapped, wrapped > 180.0);
}

fn rec709_to_oklab(rgb: vec3<f32>) -> vec3<f32> {
    let l = cbrt_signed(0.4121764592 * rgb.x + 0.5362739743 * rgb.y + 0.0514403723 * rgb.z);
    let m = cbrt_signed(0.2119091996 * rgb.x + 0.6807178710 * rgb.y + 0.1073998439 * rgb.z);
    let s = cbrt_signed(0.0883448141 * rgb.x + 0.2818539631 * rgb.y + 0.6302808688 * rgb.z);
    return vec3<f32>(
        0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s,
        1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s,
        0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s,
    );
}

// Returns vec2(w_skin, w_blue); short-circuits near-greys so atan2(0,0) is never called.
fn protection_weights(rgb: vec3<f32>) -> vec2<f32> {
    let lab = rec709_to_oklab(rgb);
    let chroma = length(lab.yz);
    if chroma <= 1e-6 {
        return vec2<f32>(0.0, 0.0);
    }
    var hue_deg = atan2(lab.z, lab.y) * RAD_TO_DEG;
    if hue_deg < 0.0 {
        hue_deg = hue_deg + 360.0;
    }

    let w_noise = smoothstep(0.004, 0.015, chroma);

    let dh_skin = hue_distance_deg(hue_deg, 50.0);
    let skin_r = dh_skin / 20.0;
    let w_skin_hue = exp(-0.5 * skin_r * skin_r);
    let w_skin_chroma = w_noise * (1.0 - smoothstep(0.095, 0.155, chroma));
    let w_skin_luma = smoothstep(0.10, 0.25, lab.x) * (1.0 - smoothstep(0.85, 0.98, lab.x));
    let w_skin = w_skin_hue * w_skin_chroma * w_skin_luma;

    let dh_blue = hue_distance_deg(hue_deg, 245.0);
    let w_blue_hue = 1.0 - smoothstep(40.0, 65.0, dh_blue);
    let w_blue = w_blue_hue * w_noise;

    return vec2<f32>(w_skin, w_blue);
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
    let clamp_out = (p.tile_flags.w & 2u) != 0u;
    let sat_in_film = (p.tile_flags.w & 4u) != 0u;
    let is_bw = (p.tile_flags.w & 8u) != 0u;
    let has_color_lut = (p.tile_flags.w & 16u) != 0u;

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

    // 1. Row-normalized 3x3 stop-space matrix.
    var s = vec3<f32>(
        dot(p.matrix[0].xyz, e),
        dot(p.matrix[1].xyz, e),
        dot(p.matrix[2].xyz, e),
    );

    // 2. Variable-gamma midtone contrast pinned at mid-grey.
    let mid_c = p.tone_sat.x;
    if mid_c != 0.0 {
        let sc = clamp(s / MIDTONE_CONTRAST_WIDTH, vec3<f32>(-20.0), vec3<f32>(20.0));
        s = s + (mid_c * MIDTONE_CONTRAST_WIDTH) * tanh(sc);
    }

    // 3. Smooth C1 3-zone colour timing offset (kept separate from `s` so
    //    pre-curve `sat_in_film` does not amplify scanner split-toning).
    var tint_off = p.bw_tint.xyz;
    if !is_bw {
        let luma = 0.2126 * s.x + 0.7152 * s.y + 0.0722 * s.z;
        let w_sh = smoothstep(0.0, 2.5, -luma);
        let w_hl = smoothstep(0.0, 2.5, luma);
        let w_mid = 1.0 - w_sh - w_hl;
        tint_off = tint_off
            + w_sh * p.shadow_tint.xyz
            + w_mid * p.midtone_tint.xyz
            + w_hl * p.highlight_tint.xyz;
    }

    // 4. Base soft-clip tone curve -> linear Rec.709 RGB (via bundled colour
    //    LUT when enabled).
    let s_tinted = s + tint_off;
    let f_base = vec3<f32>(
        soft_clip(s_tinted.x),
        soft_clip(s_tinted.y),
        soft_clip(s_tinted.z),
    );
    var y_base = MIDGRAY * exp2(f_base);
    if !is_bw && has_color_lut {
        let d = max((vec3<f32>(p.curve.x) - f_base) * LOG10_2, vec3<f32>(0.0));
        var rgb_rel = tetra_interp_color(d);
        let emax = p.extra.y;
        let beyond = (max(d.x - emax, 0.0) + max(d.y - emax, 0.0) + max(d.z - emax, 0.0)) / 3.0;
        if beyond > 0.0 {
            rgb_rel = rgb_rel * pow(10.0, -beyond);
        }
        y_base = rgb_rel * p.tone_sat.y;
    }

    var rec709 = y_base;
    let white = p.tone_sat.y;
    let black = p.tone_sat.z;
    let subtractive_sat = p.tone_sat.w;
    let sat_damping = p.protect_drain.x;
    let skin_protect = p.protect_drain.y;
    let blue_protect = p.protect_drain.z;
    let shadow_desat = p.protect_drain.w;
    let highlight_desat = p.extra.x;

    let need_sat = abs(subtractive_sat - 1.0) > 1e-6;
    let need_drain = shadow_desat > 0.0 || highlight_desat > 0.0;

    if !is_bw && (need_sat || need_drain) {
        // 5. Subtractive dye saturation with damping + Oklab skin/blue protection.
        if need_sat {
            var k_eff = subtractive_sat;
            if subtractive_sat >= 1.0 {
                let d_base = -log2(max(y_base, vec3<f32>(1e-6)));
                let d01 = d_base.x - d_base.y;
                let d12 = d_base.y - d_base.z;
                let d02 = d_base.x - d_base.z;
                let spread = sqrt((d01 * d01 + d12 * d12 + d02 * d02) / 3.0);
                let r = spread / SAT_DAMPING_REF_STOPS;
                let damp = 1.0 / (1.0 + sat_damping * r * r);
                var excess = (subtractive_sat - 1.0) * damp;
                if skin_protect > 0.0 || blue_protect > 0.0 {
                    let pw = protection_weights(y_base);
                    excess = excess * (1.0 - skin_protect * pw.x);
                    excess = excess * (1.0 - blue_protect * pw.y);
                }
                k_eff = 1.0 + excess;
            }

            if k_eff > 1.0 {
                let d_base = -log2(max(y_base, vec3<f32>(1e-6)));
                let d_white = -log2(max(white, 1e-6));
                let d_black = -log2(max(black, 1e-6));
                if sat_in_film {
                    let f_s = vec3<f32>(
                        soft_clip(s.x),
                        soft_clip(s.y),
                        soft_clip(s.z),
                    );
                    let d_un = d_base + (f_base - f_s);
                    let d_un_min = min(d_un.x, min(d_un.y, d_un.z));
                    let s_max = max(s.x, max(s.y, s.z));
                    let excess_hl = (k_eff - 1.0) * shoulder_slope(s_max);
                    let d_sat = clamp(d_base + excess_hl * (d_un - vec3<f32>(d_un_min)), vec3<f32>(d_white), vec3<f32>(d_black));
                    rec709 = exp2(-d_sat);
                } else {
                    let d_min = min(d_base.x, min(d_base.y, d_base.z));
                    let d_sat = clamp(vec3<f32>(d_min) + k_eff * (d_base - vec3<f32>(d_min)), vec3<f32>(d_white), vec3<f32>(d_black));
                    rec709 = exp2(-d_sat);
                }
            } else if k_eff < 1.0 {
                let y_lum = 0.2126 * y_base.x + 0.7152 * y_base.y + 0.0722 * y_base.z;
                rec709 = mix(vec3<f32>(y_lum), y_base, k_eff);
            }
        }

        // 6. Tone-end colour drain in linear Rec.709 using independent stop thresholds.
        if need_drain {
            let y_lum = max(0.2126 * rec709.x + 0.7152 * rec709.y + 0.0722 * rec709.z, 1e-6);
            var drain = 0.0;
            if highlight_desat > 0.0 {
                let stops_below_white = log2(max(white / y_lum, 1.0));
                let t_hl = 1.0 - smoothstep(0.0, HIGHLIGHT_DRAIN_STOPS, stops_below_white);
                drain = drain + highlight_desat * t_hl * t_hl;
            }
            if shadow_desat > 0.0 {
                let stops_below_mid = log2(max(MIDGRAY / y_lum, 1.0));
                let t_sh = smoothstep(SHADOW_DRAIN_START_STOPS, SHADOW_DRAIN_FULL_STOPS, stops_below_mid);
                drain = drain + shadow_desat * t_sh * t_sh;
            }
            drain = clamp(drain, 0.0, 1.0);
            if drain > 0.0 {
                rec709 = clamp(mix(rec709, vec3<f32>(y_lum), drain), vec3<f32>(black), vec3<f32>(white));
            }
        }
    }

    var out = vec3<f32>(
        dot(p.to_output[0].xyz, rec709),
        dot(p.to_output[1].xyz, rec709),
        dot(p.to_output[2].xyz, rec709),
    );

    if clamp_out {
        out = clamp(out, vec3<f32>(0.0), vec3<f32>(1.0));
    }

    dst[base] = out.x;
    dst[base + 1u] = out.y;
    dst[base + 2u] = out.z;
}
