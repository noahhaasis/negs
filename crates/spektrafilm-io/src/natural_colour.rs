//! Clean-room mathematical Natural Colour RAW rendering pipeline.
//!
//! Original perceptual formulation (no proprietary manufacturer LUTs):
//! 1. Dual-illuminant matrix interpolation when the RAW carries both
//!    `ColorMatrix1` and `ColorMatrix2` (or `ForwardMatrix1/2`).
//! 2. Scene-linear perceptual refinement in OkLab / OkLCh scaled by `strength`:
//!    - Smooth Reinhard chroma gamut knee preventing harsh clipping & hue twists.
//!    - Gentle Gaussian hue-window skin-tone cohesion (centered at ~48° OkLCh,
//!      modulated by a low-to-medium chroma bell so neutrals and deep reds stay
//!      untouched).
//!    - Subtle foliage (~135° OkLCh) and sky-blue (~258° OkLCh) hue stabilization.
//! 3. Optional hue-preserving rational highlight shoulder roll-off above 0.18
//!    (defaults to `0.0` so film simulations receive strict scene-linear light).
//!
//! Guarantees:
//! - Exact identity at `strength == 0.0 && highlight_rolloff == 0.0`.
//! - Exact neutral-axis invariance (`R == G == B` stays neutral).

use rawler::RawImage;
use rawler::imgop::xyz::Illuminant;

use crate::dcp::{self, Mat3, invert_mat3, lerp_mat3, mm, mv};
use crate::{RawWhiteBalance, RawWhiteBalanceMode};

// Linear sRGB (D65) -> XYZ (D65) and OkLab (Ottosson 2020).
const SRGB_TO_XYZ: Mat3 = [
    [0.4124564, 0.3575761, 0.1804375],
    [0.2126729, 0.7151522, 0.0721750],
    [0.0193339, 0.1191920, 0.9503041],
];
const XYZ_TO_SRGB: Mat3 = [
    [3.2404542, -1.5371385, -0.4985314],
    [-0.9692660, 1.8760108, 0.0415560],
    [0.0556434, -0.2040259, 1.0572252],
];
const XYZ_TO_LMS: Mat3 = [
    [0.8189330101, 0.3618667424, -0.1288597137],
    [0.0329845436, 0.9293118715, 0.0361456387],
    [0.0482003018, 0.2643662691, 0.633851707],
];
const LMS_TO_XYZ: Mat3 = [
    [1.2270138511035211, -0.5577999806518222, 0.2812561489664678],
    [-0.0405801784232806, 1.11225686961683, -0.07167667866560119],
    [-0.0763812845057069, -0.4214819784180127, 1.5861632204407947],
];
const LMS_TO_LAB: Mat3 = [
    [0.2104542553, 0.793617785, -0.0040720468],
    [1.9779984951, -2.428592205, 0.4505937099],
    [0.0259040371, 0.7827717662, -0.808675766],
];
const LAB_TO_LMS: Mat3 = [
    [0.9999999984505196, 0.3963377921737678, 0.21580375806075877],
    [1.0000000088817607, -0.10556134232365633, -0.0638541747717059],
    [1.0000000546724108, -0.08948418209496574, -1.2914855378640917],
];

const D50_WHITE: [f64; 3] = [0.96422, 1.0, 0.82521];
const D65_WHITE: [f64; 3] = [0.95047, 1.0, 1.08883];

// TIFF/DNG tag IDs for dual-illuminant matrix lookup.
const TAG_COLOR_MATRIX_1: u16 = 0xC621;
const TAG_COLOR_MATRIX_2: u16 = 0xC622;
const TAG_CALIBRATION_ILLUMINANT_1: u16 = 0xC65A;
const TAG_CALIBRATION_ILLUMINANT_2: u16 = 0xC65B;
const TAG_FORWARD_MATRIX_1: u16 = 0xC714;
const TAG_FORWARD_MATRIX_2: u16 = 0xC715;

/// Optional dual-illuminant camera→linear sRGB D65 override matrix when a RAW
/// embeds both `ColorMatrix1/2` (or `ForwardMatrix1/2`). Returns `None` when
/// the file only has a single matrix (caller uses Negs' standard `camera_matrices`).
pub fn dual_illuminant_cam_to_srgb(raw: &RawImage, wb: RawWhiteBalance) -> Option<Mat3> {
    let ill1 = read_illuminant(raw, TAG_CALIBRATION_ILLUMINANT_1).unwrap_or(Illuminant::D65);
    let ill2 = read_illuminant(raw, TAG_CALIBRATION_ILLUMINANT_2)?;
    let t1 = dcp::illuminant_cct(ill1);
    let t2 = dcp::illuminant_cct(ill2);
    let inv_t1 = 1e6 / t1;
    let inv_t2 = 1e6 / t2;
    if (inv_t1 - inv_t2).abs() < 1e-6 {
        return None;
    }

    let cct = match wb.mode {
        RawWhiteBalanceMode::Daylight => 6504.0,
        RawWhiteBalanceMode::Tungsten => 2850.0,
        RawWhiteBalanceMode::Custom => wb.temperature.clamp(1667.0, 25000.0),
        RawWhiteBalanceMode::AsShot => {
            let cm1 = read_mat3(raw, TAG_COLOR_MATRIX_1)?;
            let cm2 = read_mat3(raw, TAG_COLOR_MATRIX_2)?;
            let neutral = if raw.wb_coeffs[..3].iter().all(|v| v.is_finite() && *v > 0.0) {
                [1.0 / f64::from(raw.wb_coeffs[0]), 1.0 / f64::from(raw.wb_coeffs[1]), 1.0 / f64::from(raw.wb_coeffs[2])]
            } else {
                [1.0, 1.0, 1.0]
            };
            estimate_cct(cm1, cm2, inv_t1, inv_t2, neutral)
        }
    };
    let g = ((1e6 / cct - inv_t2) / (inv_t1 - inv_t2)).clamp(0.0, 1.0);

    if let (Some(fm1), Some(fm2)) = (read_mat3(raw, TAG_FORWARD_MATRIX_1), read_mat3(raw, TAG_FORWARD_MATRIX_2)) {
        let fm = lerp_mat3(fm1, fm2, g);
        let d50_to_srgb = mm(XYZ_TO_SRGB, dcp::bradford_adapt(D50_WHITE, D65_WHITE));
        return Some(mm(d50_to_srgb, fm));
    }

    let cm1 = read_mat3(raw, TAG_COLOR_MATRIX_1)?;
    let cm2 = read_mat3(raw, TAG_COLOR_MATRIX_2)?;
    let cm = lerp_mat3(cm1, cm2, g);
    let rgb_to_cam = normalize_rows(mm(cm, SRGB_TO_XYZ));
    invert_mat3(rgb_to_cam)
}

/// Apply the clean-room Natural Colour perceptual refinement to a linear sRGB (D65) pixel.
#[inline]
pub fn refine_pixel(rgb: [f32; 3], strength: f32, highlight_rolloff: f32) -> [f32; 3] {
    let s = f64::from(strength.clamp(0.0, 1.0));
    let r_off = f64::from(highlight_rolloff.clamp(0.0, 1.0));
    if s == 0.0 && r_off == 0.0 {
        return rgb;
    }
    let mut c = [f64::from(rgb[0]), f64::from(rgb[1]), f64::from(rgb[2])];
    if c.iter().any(|v| !v.is_finite()) {
        return rgb;
    }

    if s > 0.0 {
        // Exact neutral-axis short-circuit (zero float drift for grays).
        let is_neutral = (c[0] - c[1]).abs() <= 1e-9 && (c[1] - c[2]).abs() <= 1e-9;
        if !is_neutral {
            let lab = srgb_to_oklab(c);
            let l = lab[0];
            let chroma = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
            if chroma > 1e-8 && l > 1e-6 {
                let mut hue_deg = lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0);
                let mut new_c = chroma;

                // 1. Soft Reinhard chroma gamut knee to prevent clipped neon primaries.
                let ref_max = 0.24 * l.max(0.15).powf(0.55);
                let c_norm = chroma / ref_max;
                if c_norm > 0.72 {
                    let excess = c_norm - 0.72;
                    let scale = 0.68; // asymptotic ceiling ~1.40 * ref_max
                    let x = excess / scale;
                    let compressed = 0.72 + scale * (x / (1.0 + x.powi(2)).sqrt());
                    new_c = compressed * ref_max;
                }

                // 2. Smooth skin-tone cohesion (Gaussian around 48° OkLCh, low-to-mid chroma bell).
                let skin_dh = wrapped_hue_diff(hue_deg, 48.0);
                let skin_hw = (-0.5 * (skin_dh / 18.0).powi(2)).exp();
                let skin_cw = smooth_bell(chroma, 0.015, 0.045, 0.13, 0.22);
                let skin_w = skin_hw * skin_cw * s;
                hue_deg = (hue_deg - skin_dh * 0.22 * skin_w).rem_euclid(360.0);
                // Keep skin slightly cleaner and less oversaturated.
                new_c *= 1.0 - 0.06 * skin_w;

                // 3. Subtle foliage green stabilization (~138° OkLCh -> calmer organic olive-green).
                let fol_dh = wrapped_hue_diff(hue_deg, 132.0);
                let fol_w = (-0.5 * (fol_dh / 22.0).powi(2)).exp()
                    * smooth_bell(chroma, 0.02, 0.06, 0.20, 0.30)
                    * s;
                hue_deg = (hue_deg - fol_dh * 0.12 * fol_w).rem_euclid(360.0);
                new_c *= 1.0 - 0.04 * fol_w;

                // 4. Subtle sky blue stabilization (~256° OkLCh -> deeper natural azure without cyan cast).
                let sky_dh = wrapped_hue_diff(hue_deg, 256.0);
                let sky_w = (-0.5 * (sky_dh / 20.0).powi(2)).exp()
                    * smooth_bell(chroma, 0.02, 0.05, 0.20, 0.32)
                    * s;
                hue_deg = (hue_deg - sky_dh * 0.10 * sky_w).rem_euclid(360.0);

                // Blend gently according to strength.
                let final_c = chroma + (new_c - chroma) * s;
                let h_rad = hue_deg.to_radians();
                let refined = oklab_to_srgb([l, final_c * h_rad.cos(), final_c * h_rad.sin()]);
                // Preserve non-negative/scene-linear continuity smoothly.
                c = refined;
            }
        }
    }

    if r_off > 0.0 {
        c = apply_highlight_shoulder(c, r_off);
    }

    [c[0] as f32, c[1] as f32, c[2] as f32]
}

/// Hue-preserving rational highlight shoulder above 0.18 middle grey, with
/// gentle chroma roll-off toward white in the extreme upper stops.
#[inline]
fn apply_highlight_shoulder(rgb: [f64; 3], amount: f64) -> [f64; 3] {
    let peak = rgb[0].max(rgb[1]).max(rgb[2]);
    let knee = 0.18;
    if peak <= knee {
        return rgb;
    }
    // At amount = 1.0, compresses highlights asymptotically toward ~1.8 linear
    // (gentle film-like shoulder while retaining headroom above 1.0).
    let limit = knee + (4.5 - 2.7 * amount);
    let scale = (limit - knee).max(0.5);
    let x = (peak - knee) / scale;
    let mapped_peak = knee + scale * (x / (1.0 + x.powf(1.0 + 0.8 * amount)).powf(1.0 / (1.0 + 0.8 * amount)));
    let gain = mapped_peak / peak;
    // Slight chroma softening in high highlights (white-point convergence).
    let desat = (amount * ((peak - knee) / (peak + 2.5)).clamp(0.0, 0.35)).clamp(0.0, 0.5);
    let luma = (0.2126729 * rgb[0] + 0.7151522 * rgb[1] + 0.0721750 * rgb[2]) * gain;
    [
        rgb[0] * gain * (1.0 - desat) + luma * desat,
        rgb[1] * gain * (1.0 - desat) + luma * desat,
        rgb[2] * gain * (1.0 - desat) + luma * desat,
    ]
}

#[inline]
fn wrapped_hue_diff(hue_deg: f64, center_deg: f64) -> f64 {
    (hue_deg - center_deg + 540.0).rem_euclid(360.0) - 180.0
}

#[inline]
fn smooth_bell(x: f64, e0: f64, e1: f64, e2: f64, e3: f64) -> f64 {
    if x <= e0 || x >= e3 {
        0.0
    } else if x < e1 {
        let t = (x - e0) / (e1 - e0).max(1e-9);
        t * t * (3.0 - 2.0 * t)
    } else if x <= e2 {
        1.0
    } else {
        let t = (e3 - x) / (e3 - e2).max(1e-9);
        t * t * (3.0 - 2.0 * t)
    }
}

#[inline]
fn srgb_to_oklab(rgb: [f64; 3]) -> [f64; 3] {
    let xyz = mv(SRGB_TO_XYZ, rgb);
    let lms = mv(XYZ_TO_LMS, xyz);
    let lms_ = [lms[0].cbrt(), lms[1].cbrt(), lms[2].cbrt()];
    mv(LMS_TO_LAB, lms_)
}

#[inline]
fn oklab_to_srgb(lab: [f64; 3]) -> [f64; 3] {
    let lms_ = mv(LAB_TO_LMS, lab);
    let lms = [lms_[0].powi(3), lms_[1].powi(3), lms_[2].powi(3)];
    let xyz = mv(LMS_TO_XYZ, lms);
    mv(XYZ_TO_SRGB, xyz)
}

fn read_illuminant(raw: &RawImage, tag: u16) -> Option<Illuminant> {
    let val = raw.dng_tags.get(&tag)?;
    Illuminant::try_from(val.force_u16(0)).ok().filter(|&i| i != Illuminant::Unknown)
}

fn read_mat3(raw: &RawImage, tag: u16) -> Option<Mat3> {
    let val = raw.dng_tags.get(&tag)?;
    if val.count() != 9 {
        return None;
    }
    let vals: Vec<f64> = (0..9).map(|i| f64::from(val.force_f32(i))).collect();
    if vals.iter().any(|v| !v.is_finite()) || vals.iter().all(|&v| v == 0.0) {
        return None;
    }
    Some(std::array::from_fn(|i| std::array::from_fn(|j| vals[i * 3 + j])))
}

fn normalize_rows(mut m: Mat3) -> Mat3 {
    for row in &mut m {
        let s: f64 = row.iter().sum();
        if s.abs() > 1e-12 {
            for v in row.iter_mut() {
                *v /= s;
            }
        }
    }
    m
}

fn estimate_cct(cm1: Mat3, cm2: Mat3, inv_t1: f64, inv_t2: f64, neutral: [f64; 3]) -> f64 {
    let mut cct = 5000.0;
    for _ in 0..24 {
        let g = ((1e6 / cct - inv_t2) / (inv_t1 - inv_t2)).clamp(0.0, 1.0);
        let cm = lerp_mat3(cm1, cm2, g);
        let Some(inv) = invert_mat3(cm) else { break };
        let xyz = mv(inv, neutral);
        let sum = xyz[0] + xyz[1] + xyz[2];
        if !sum.is_finite() || sum <= 1e-9 {
            break;
        }
        let n = (xyz[0] / sum - 0.3320) / (0.1858 - xyz[1] / sum).max(1e-6);
        let next = (449.0 * n.powi(3) + 3525.0 * n.powi(2) + 6823.3 * n + 5520.33).clamp(1667.0, 25000.0);
        if (next - cct).abs() < 1.0 {
            return next;
        }
        cct = next;
    }
    cct
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zero_strength_and_rolloff_are_exact_identity() {
        for px in [[0.18f32, 0.12, 0.08], [0.95, 0.2, 0.1], [2.4, 1.1, 0.3], [-0.05, 0.4, 0.7]] {
            assert_eq!(refine_pixel(px, 0.0, 0.0), px);
        }
    }

    #[test]
    fn neutral_axis_is_strictly_invariant() {
        for v in [0.0f32, 0.02, 0.18, 0.5, 1.0, 2.5] {
            let out = refine_pixel([v, v, v], 1.0, 0.0);
            assert_eq!(out, [v, v, v]);
            let rolled = refine_pixel([v, v, v], 1.0, 0.8);
            assert!((rolled[0] - rolled[1]).abs() < 1e-5 && (rolled[1] - rolled[2]).abs() < 1e-5);
        }
    }

    #[test]
    fn skin_tone_cohesion_and_highlight_shoulder_behave_smoothly() {
        let skin = [0.42f32, 0.24, 0.17];
        let refined = refine_pixel(skin, 1.0, 0.0);
        assert!(refined.iter().all(|v| v.is_finite()));
        assert_ne!(refined, skin);

        let bright = [3.0f32, 1.5, 0.6];
        let shoulder = refine_pixel(bright, 0.5, 1.0);
        assert!(shoulder[0] < bright[0] && shoulder[0] > 0.5, "got {:?}", shoulder);
        assert!(shoulder.iter().all(|v| v.is_finite()));
    }
}
