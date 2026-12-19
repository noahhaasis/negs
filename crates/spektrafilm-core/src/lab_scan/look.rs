//! Lab-scanner looks: Neutral, Frontier, and Noritsu presets across colour
//! negative, B&W, and slide film, plus operator tone controls and sparse
//! custom tuning.
//!
//! Neutral and Noritsu are clean-room parametric models with row-normalized
//! colour matrices (every row sums to 1 so neutral greys stay strictly neutral).
//! Frontier colour-negative rendering uses the bundled 33³ linear Rec.709
//! colour LUT derived from NegPy's `frontier.npz` (GPL-3.0, Fujifilm Frontier
//! 350/370 file-output tables), whose grey axis is strictly neutral and
//! luminance-preserving (`Y(LUT(d, d, d)) = 10^-d`).

use std::f64::consts::LOG10_2;

use super::frontier_lut::FrontierColorLut;
use crate::params::{LabScanParams, LabScannerModel};
use crate::profile::Profile;

/// Mid-grey linear reflectance anchor (18%).
pub const MIDGRAY: f64 = 0.18;

/// Contrast click multiplier (`1.08^contrast` on γ).
pub const CONTRAST_STEP: f64 = 1.08;

/// Midtone contrast shift per click (added to `midtone_contrast`, clamped to
/// `[-0.45, 0.45]` so the variable-gamma curve stays strictly monotone).
pub const MIDTONE_CONTRAST_STEP: f64 = 0.06;

/// Half-width in stops around mid-grey where midtone contrast acts most strongly.
pub const MIDTONE_CONTRAST_WIDTH: f64 = 1.5;

/// Highlight/Shadow Soft↔Hard click multiplier (`1.25^clicks` on `p_s` / `p_t`).
pub const KNEE_STEP: f64 = 1.25;

/// Maximum effective HyperTone base-compression gain at `hypertone = 1.0`.
/// Bounded well below 0.5 so even 100% HyperTone lifts blocked shadows and
/// rescues bright highlights without ever inverting a bright orb or haloing.
pub const HYPERTONE_MAX_GAIN: f64 = 0.35;

/// Reference RMS density-stop spread for saturation damping (vibrance).
const SAT_DAMPING_REF_STOPS: f64 = 1.2;

/// Highlight colour-drain reach in stops below the white ceiling.
const HIGHLIGHT_DRAIN_STOPS: f64 = 1.2;

/// Shadow colour-drain onset and full-strength stops below mid-grey (`0.18`).
/// Anchored to mid-grey rather than `black` so shadow cleanup behaves
/// consistently even when the black floor is very low (`0.0002`–`0.001`).
const SHADOW_DRAIN_START_STOPS: f64 = 2.5;
const SHADOW_DRAIN_FULL_STOPS: f64 = 5.0;

/// Linear Rec.709 (sRGB D65) -> Oklab LMS matrix (`M1_XYZ_TO_LMS * SRGB.rgb_to_xyz`),
/// shared verbatim with `lab_scan.wgsl`.
const REC709_TO_LMS: [[f64; 3]; 3] = [
    [0.4121764592, 0.5362739743, 0.0514403723],
    [0.2119091996, 0.6807178710, 0.1073998439],
    [0.0883448141, 0.2818539631, 0.6302808688],
];

/// Oklab `M2` (cube-root LMS -> `(L, a, b)`), shared verbatim with `lab_scan.wgsl`.
const LMS_TO_OKLAB: [[f64; 3]; 3] = [
    [0.2104542553, 0.7936177850, -0.0040720468],
    [1.9779984951, -2.4285922050, 0.4505937099],
    [0.0259040371, 0.7827717662, -0.8086757660],
];

/// Broad film category for lab scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FilmKind {
    ColorNegative,
    BlackAndWhite { positive: bool },
    Slide,
}

impl FilmKind {
    pub fn of(film: &Profile) -> Self {
        if film.is_bw() {
            Self::BlackAndWhite { positive: film.is_positive() }
        } else if film.is_positive() {
            Self::Slide
        } else {
            Self::ColorNegative
        }
    }

    pub fn is_bw(self) -> bool {
        matches!(self, Self::BlackAndWhite { .. })
    }

    /// Slides and B&W reversal films skip Status M inversion and enter the
    /// scanner back end from colorimetric linear Rec.709 RGB.
    pub fn is_positive(self) -> bool {
        matches!(self, Self::Slide | Self::BlackAndWhite { positive: true })
    }
}

/// Optional bundled 3D colour table applied after the per-channel tone curve.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ScannerColorLut {
    None,
    /// 33³ linear Rec.709 LUT derived from NegPy's Frontier 350/370 table.
    Frontier350,
}

/// Resolved rendering parameters for one scanner on one film type, after
/// combining the scanner preset with operator Contrast/Midtone/Highlights/Shadows,
/// HyperTone, and any sparse custom tuning overrides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScannerLook {
    /// Midtone slope γ in stop space.
    pub gamma: f64,
    /// Variable-gamma midtone contrast pinned at mid-grey (`-0.45..=0.45`).
    pub midtone_contrast: f64,
    /// Upper linear asymptote (white ceiling, e.g. 0.98).
    pub white: f64,
    /// Lower linear asymptote (black floor, e.g. 0.004).
    pub black: f64,
    /// Highlight shoulder hardness exponent `p_s` (lower = softer/creamier roll-off).
    pub p_s: f64,
    /// Shadow toe hardness exponent `p_t` (higher = firmer blacks, lower = open shadows).
    pub p_t: f64,
    /// Row-normalized 3×3 colour matrix in stop space (every row sums to 1).
    pub matrix: [[f64; 3]; 3],
    /// Shadow tint in stops `(R, G, B)` applied smoothly below mid-grey.
    pub shadow_tint: [f64; 3],
    /// Midtone tint in stops `(R, G, B)` applied around mid-grey, easing out at extremes.
    pub midtone_tint: [f64; 3],
    /// Highlight tint in stops `(R, G, B)` applied smoothly above mid-grey.
    pub highlight_tint: [f64; 3],
    /// Subtle overall tint for B&W scans (0 on colour).
    pub bw_tint: [f64; 3],
    /// Subtractive dye saturation (`1.0` = neutral, `0.0..=2.0`).
    pub subtractive_sat: f64,
    /// Saturation damping / density-space vibrance (`0.0..=1.0`).
    pub sat_damping: f64,
    /// Skin-tone saturation protection (`0.0..=1.0`).
    pub skin_protect: f64,
    /// Blue/violet saturation protection (`0.0..=1.0`).
    pub blue_protect: f64,
    /// Deep-shadow colour drain toward neutral (`0.0..=1.0`).
    pub shadow_desat: f64,
    /// Near-white highlight colour drain toward neutral (`0.0..=1.0`).
    pub highlight_desat: f64,
    /// When true and `subtractive_sat > 1.0`, taper subtractive dye expansion
    /// by the highlight shoulder slope so saturated highlights roll off
    /// smoothly into pastels instead of amplifying off the shoulder.
    pub sat_in_film: bool,
    /// Optional bundled 3D colour table applied on post-curve print densities.
    pub color_lut: ScannerColorLut,
    /// True for B&W film (skips colour-only saturation/protection/drain passes).
    pub is_bw: bool,
    /// HyperTone local dynamic-range compression strength (`0..=1`).
    pub hypertone: f64,
}

const IDENTITY: [[f64; 3]; 3] = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

/// Normalize each row of `m` to sum to 1 so uniform greys are invariant.
pub fn normalize_rows(m: [[f64; 3]; 3]) -> [[f64; 3]; 3] {
    m.map(|row| {
        let s = row[0] + row[1] + row[2];
        if s.abs() > 1e-9 {
            [row[0] / s, row[1] / s, row[2] / s]
        } else {
            row
        }
    })
}

/// Safe `smoothstep(lo, hi, x)` requiring `lo < hi` (matching WGSL constraints).
#[inline]
fn smoothstep(lo: f64, hi: f64, x: f64) -> f64 {
    let t = ((x - lo) / (hi - lo)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Shortest angular distance in degrees on the 360° circle (`0..=180`).
#[inline]
fn hue_distance_deg(hue: f64, target: f64) -> f64 {
    let d = (hue - target).rem_euclid(360.0);
    if d > 180.0 { 360.0 - d } else { d }
}

/// Linear Rec.709 RGB -> Oklab `(L, a, b)`.
#[inline]
fn rec709_to_oklab(rgb: [f64; 3]) -> [f64; 3] {
    let mut lms = [0.0; 3];
    for r in 0..3 {
        let v = REC709_TO_LMS[r][0] * rgb[0]
            + REC709_TO_LMS[r][1] * rgb[1]
            + REC709_TO_LMS[r][2] * rgb[2];
        lms[r] = v.cbrt();
    }
    [
        LMS_TO_OKLAB[0][0] * lms[0] + LMS_TO_OKLAB[0][1] * lms[1] + LMS_TO_OKLAB[0][2] * lms[2],
        LMS_TO_OKLAB[1][0] * lms[0] + LMS_TO_OKLAB[1][1] * lms[1] + LMS_TO_OKLAB[1][2] * lms[2],
        LMS_TO_OKLAB[2][0] * lms[0] + LMS_TO_OKLAB[2][1] * lms[1] + LMS_TO_OKLAB[2][2] * lms[2],
    ]
}

/// Oklab skin-tone and blue/violet protection weights in `[0, 1]`.
/// Short-circuits cleanly for near-achromatic pixels so `atan2(0, 0)` is never called.
#[inline]
fn protection_weights(rgb: [f64; 3]) -> (f64, f64) {
    let [l, a, b] = rec709_to_oklab(rgb);
    let chroma = a.hypot(b);
    if chroma <= 1e-6 {
        return (0.0, 0.0);
    }
    let hue_deg = b.atan2(a).to_degrees().rem_euclid(360.0);

    // Common noise-floor chroma ramp so near-greys never pick up noisy hue angles.
    let w_noise = smoothstep(0.004, 0.015, chroma);

    // Skin: Gaussian around Oklab ~50° (σ = 20°), moderate chroma window so vivid
    // oranges/reds keep full saturation, smooth lightness window across skin tones.
    let dh_skin = hue_distance_deg(hue_deg, 50.0);
    let w_skin_hue = (-0.5 * (dh_skin / 20.0).powi(2)).exp();
    let w_skin_chroma = w_noise * (1.0 - smoothstep(0.095, 0.155, chroma));
    let w_skin_luma = smoothstep(0.10, 0.25, l) * (1.0 - smoothstep(0.85, 0.98, l));
    let w_skin = w_skin_hue * w_skin_chroma * w_skin_luma;

    // Blue/violet: full across Oklab 205°..285° (covering film cyan-blue skies,
    // cobalt blues, pure Rec.709 blue, and violets), fading smoothly out over
    // 180°..205° and 285°..310° so foliage greens (~140°–155°) are untouched.
    let dh_blue = hue_distance_deg(hue_deg, 245.0);
    let w_blue_hue = 1.0 - smoothstep(40.0, 65.0, dh_blue);
    let w_blue = w_blue_hue * w_noise;

    (w_skin, w_blue)
}

impl ScannerLook {
    /// Base parametric look for `(model, kind)` before user controls/tuning.
    pub fn base(model: LabScannerModel, kind: FilmKind) -> Self {
        match kind {
            FilmKind::ColorNegative => match model {
                // Clean, faithful reference with subtle cross-channel cleanup
                // and balanced filmic roll-off.
                LabScannerModel::Neutral => Self {
                    gamma: 1.32,
                    midtone_contrast: 0.0,
                    white: 0.98,
                    black: 0.0020,
                    p_s: 2.2,
                    p_t: 2.2,
                    matrix: normalize_rows([
                        [1.05, -0.04, -0.01],
                        [-0.03, 1.05, -0.02],
                        [-0.01, -0.04, 1.05],
                    ]),
                    shadow_tint: [0.0, 0.0, 0.0],
                    midtone_tint: [0.0, 0.0, 0.0],
                    highlight_tint: [0.0, 0.0, 0.0],
                    bw_tint: [0.0, 0.0, 0.0],
                    subtractive_sat: 1.0,
                    sat_damping: 0.0,
                    skin_protect: 0.0,
                    blue_protect: 0.0,
                    shadow_desat: 0.0,
                    highlight_desat: 0.0,
                    sat_in_film: false,
                    color_lut: ScannerColorLut::None,
                    is_bw: false,
                    hypertone: 0.0,
                },
                // Fujifilm Frontier 350/370 look (derived from NegPy's `frontier.npz`
                // and Frontier tone profile, GPL-3.0):
                // Neutral grey axis, soft creamy highlight shoulder (`p_s = 1.45`,
                // `d_min ≈ 0.005` -> `white = 0.988`), firm crisp blacks (`p_t = 3.4`,
                // `d_max ≈ 2.52` -> `black = 0.003`), punchy midtones, and the full
                // 33³ Frontier 350/370 linear Rec.709 colour LUT for authentic hue
                // separation (golden skin, emerald greens, restrained chroma) without
                // artificial split-toning or post-curve saturation boost.
                LabScannerModel::Frontier => Self {
                    gamma: 1.40,
                    midtone_contrast: 0.08,
                    white: 0.988,
                    black: 0.0030,
                    p_s: 1.45,
                    p_t: 3.4,
                    matrix: IDENTITY,
                    shadow_tint: [0.0, 0.0, 0.0],
                    midtone_tint: [0.0, 0.0, 0.0],
                    highlight_tint: [0.0, 0.0, 0.0],
                    bw_tint: [0.0, 0.0, 0.0],
                    subtractive_sat: 1.0,
                    sat_damping: 0.45,
                    skin_protect: 0.55,
                    blue_protect: 0.45,
                    shadow_desat: 0.0,
                    highlight_desat: 0.0,
                    sat_in_film: true,
                    color_lut: ScannerColorLut::Frontier350,
                    is_bw: false,
                    hypertone: 0.35,
                },
                // Noritsu HS-1800-inspired character:
                // Airier editorial open-shadow curve (low p_t, crisp p_s), gentle
                // midtone snap, restrained subtractive saturation with strong skin
                // protection, gentle warm-amber shadow lift, and crisp clean highlights.
                LabScannerModel::Noritsu => Self {
                    gamma: 1.24,
                    midtone_contrast: 0.04,
                    white: 0.99,
                    black: 0.0045,
                    p_s: 2.6,
                    p_t: 1.45,
                    matrix: normalize_rows([
                        [1.05, -0.04, -0.01],
                        [-0.02, 1.03, -0.01],
                        [0.00, -0.04, 1.04],
                    ]),
                    shadow_tint: [0.04, 0.01, -0.05],
                    midtone_tint: [0.0, 0.0, 0.0],
                    highlight_tint: [-0.015, 0.0, 0.015],
                    bw_tint: [0.0, 0.0, 0.0],
                    subtractive_sat: 1.10,
                    sat_damping: 0.35,
                    skin_protect: 0.65,
                    blue_protect: 0.35,
                    shadow_desat: 0.15,
                    highlight_desat: 0.10,
                    sat_in_film: false,
                    color_lut: ScannerColorLut::None,
                    is_bw: false,
                    hypertone: 0.15,
                },
            },
            FilmKind::BlackAndWhite { positive } => {
                let (gamma, midtone_contrast, white, black, p_s, p_t, bw_tint, hypertone) = match model {
                    LabScannerModel::Neutral => (1.30, 0.0, 0.985, 0.0020, 2.2, 2.2, [0.0; 3], 0.0),
                    LabScannerModel::Frontier => {
                        (1.44, 0.10, 0.97, 0.0010, 1.6, 3.0, [-0.01, -0.005, 0.015], 0.30)
                    }
                    LabScannerModel::Noritsu => (1.20, 0.03, 0.99, 0.0045, 2.5, 1.5, [0.0; 3], 0.15),
                };
                Self {
                    gamma: if positive { 1.0 } else { gamma },
                    midtone_contrast: if positive { 0.0 } else { midtone_contrast },
                    white,
                    black,
                    p_s,
                    p_t,
                    matrix: IDENTITY,
                    shadow_tint: [0.0; 3],
                    midtone_tint: [0.0; 3],
                    highlight_tint: [0.0; 3],
                    bw_tint,
                    subtractive_sat: 1.0,
                    sat_damping: 0.0,
                    skin_protect: 0.0,
                    blue_protect: 0.0,
                    shadow_desat: 0.0,
                    highlight_desat: 0.0,
                    sat_in_film: false,
                    color_lut: ScannerColorLut::None,
                    is_bw: true,
                    hypertone: if positive { 0.0 } else { hypertone },
                }
            }
            // Slides are already positive finished images; keep colour matrix
            // near-identity and gentle contrast so slide film keeps its character.
            FilmKind::Slide => match model {
                LabScannerModel::Neutral => Self {
                    gamma: 1.0,
                    midtone_contrast: 0.0,
                    white: 0.995,
                    black: 0.001,
                    p_s: 3.0,
                    p_t: 3.0,
                    matrix: IDENTITY,
                    shadow_tint: [0.0; 3],
                    midtone_tint: [0.0; 3],
                    highlight_tint: [0.0; 3],
                    bw_tint: [0.0; 3],
                    subtractive_sat: 1.0,
                    sat_damping: 0.0,
                    skin_protect: 0.0,
                    blue_protect: 0.0,
                    shadow_desat: 0.0,
                    highlight_desat: 0.0,
                    sat_in_film: false,
                    color_lut: ScannerColorLut::None,
                    is_bw: false,
                    hypertone: 0.0,
                },
                LabScannerModel::Frontier => Self {
                    gamma: 1.06,
                    midtone_contrast: 0.0,
                    white: 0.985,
                    black: 0.0015,
                    p_s: 2.2,
                    p_t: 2.8,
                    matrix: normalize_rows([
                        [1.03, -0.02, -0.01],
                        [-0.01, 1.03, -0.02],
                        [-0.01, -0.02, 1.03],
                    ]),
                    shadow_tint: [-0.015, 0.0, 0.015],
                    midtone_tint: [0.0; 3],
                    highlight_tint: [0.01, 0.0, -0.01],
                    bw_tint: [0.0; 3],
                    subtractive_sat: 1.0,
                    sat_damping: 0.25,
                    skin_protect: 0.40,
                    blue_protect: 0.30,
                    shadow_desat: 0.10,
                    highlight_desat: 0.08,
                    sat_in_film: false,
                    color_lut: ScannerColorLut::None,
                    is_bw: false,
                    hypertone: 0.15,
                },
                LabScannerModel::Noritsu => Self {
                    gamma: 0.98,
                    midtone_contrast: 0.0,
                    white: 0.995,
                    black: 0.002,
                    p_s: 2.8,
                    p_t: 2.2,
                    matrix: IDENTITY,
                    shadow_tint: [0.0; 3],
                    midtone_tint: [0.0; 3],
                    highlight_tint: [0.0; 3],
                    bw_tint: [0.0; 3],
                    subtractive_sat: 1.0,
                    sat_damping: 0.0,
                    skin_protect: 0.0,
                    blue_protect: 0.0,
                    shadow_desat: 0.0,
                    highlight_desat: 0.0,
                    sat_in_film: false,
                    color_lut: ScannerColorLut::None,
                    is_bw: false,
                    hypertone: 0.05,
                },
            },
        }
    }

    /// Default HyperTone value for `(model, kind)`.
    pub fn default_hypertone(model: LabScannerModel, kind: FilmKind) -> f64 {
        Self::base(model, kind).hypertone
    }

    /// Resolve the final look for `params` and `kind`.
    pub fn resolve(params: &LabScanParams, kind: FilmKind) -> Self {
        let mut look = Self::base(params.scanner, kind);
        let t = &params.tuning;

        if let Some(g) = t.gamma {
            look.gamma = (g as f64).clamp(0.4, 2.8);
        }
        if let Some(w) = t.white {
            look.white = (w as f64).clamp(0.5, 0.999);
        }
        if let Some(b) = t.black {
            look.black = (b as f64).clamp(0.0002, 0.08);
        }
        if let Some(ps) = t.shoulder {
            look.p_s = (ps as f64).clamp(0.6, 8.0);
        }
        if let Some(pt) = t.toe {
            look.p_t = (pt as f64).clamp(0.6, 8.0);
        }
        if !kind.is_bw() {
            if let Some(sat) = t.saturation {
                look.subtractive_sat = (sat as f64).clamp(0.0, 2.0);
            }
            if let Some(d) = t.sat_damping {
                look.sat_damping = (d as f64).clamp(0.0, 1.0);
            }
            if let Some(sp) = t.skin_protect {
                look.skin_protect = (sp as f64).clamp(0.0, 1.0);
            }
            if let Some(bp) = t.blue_protect {
                look.blue_protect = (bp as f64).clamp(0.0, 1.0);
            }
            if let Some(sd) = t.shadow_desat {
                look.shadow_desat = (sd as f64).clamp(0.0, 1.0);
            }
            if let Some(hd) = t.highlight_desat {
                look.highlight_desat = (hd as f64).clamp(0.0, 1.0);
            }
            if let Some(sif) = t.sat_in_film {
                look.sat_in_film = sif;
            }
            if let Some(st) = t.shadow_tint {
                look.shadow_tint = st.map(|v| (v as f64).clamp(-0.3, 0.3));
            }
            if let Some(mt) = t.midtone_tint {
                look.midtone_tint = mt.map(|v| (v as f64).clamp(-0.3, 0.3));
            }
            if let Some(ht) = t.highlight_tint {
                look.highlight_tint = ht.map(|v| (v as f64).clamp(-0.3, 0.3));
            }
        }

        // Operator Contrast, Midtone Contrast, and Highlight/Shadow Soft↔Hard
        // steppers layer cleanly on top of either the scanner preset or custom base.
        look.gamma = (look.gamma * CONTRAST_STEP.powf(params.contrast as f64)).clamp(0.3, 3.5);
        look.midtone_contrast =
            (look.midtone_contrast + params.midtone_contrast as f64 * MIDTONE_CONTRAST_STEP)
                .clamp(-0.45, 0.45);
        look.p_s = (look.p_s * KNEE_STEP.powf(params.highlights as f64)).clamp(0.5, 10.0);
        look.p_t = (look.p_t * KNEE_STEP.powf(params.shadows as f64)).clamp(0.5, 10.0);

        if let Some(h) = params.hypertone {
            look.hypertone = (h as f64).clamp(0.0, 1.0);
        }

        look
    }

    /// Stops above mid-grey to the white ceiling (`S_w > 0`).
    #[inline]
    pub fn s_white(&self) -> f64 {
        (self.white / MIDGRAY).log2().max(0.25)
    }

    /// Stops below mid-grey to the black floor (`S_b > 0`).
    #[inline]
    pub fn s_black(&self) -> f64 {
        (MIDGRAY / self.black).log2().max(0.5)
    }

    /// Smooth soft-clip tone curve in stop space, C1-continuous at `x = 0`
    /// (mid-grey maps to `0.0` → linear `0.18`).
    #[inline]
    pub fn soft_clip(&self, x: f64) -> f64 {
        if !x.is_finite() {
            return x;
        }
        let gx = self.gamma * x;
        if gx >= 0.0 {
            let sw = self.s_white();
            let r = (gx / sw).powf(self.p_s);
            gx / (1.0 + r).powf(1.0 / self.p_s)
        } else {
            let sb = self.s_black();
            let a = -gx;
            let r = (a / sb).powf(self.p_t);
            -a / (1.0 + r).powf(1.0 / self.p_t)
        }
    }

    /// Normalized highlight shoulder slope `f'(x) / gamma` in `(0, 1]`.
    /// Equals `1.0` at and below mid-grey (`x <= 0`) and decays smoothly to
    /// `0` as `x` climbs onto the highlight shoulder (`x > 0`), matching the
    /// derivative of `soft_clip`.
    #[inline]
    fn shoulder_slope(&self, x: f64) -> f64 {
        let gx = self.gamma * x;
        if !gx.is_finite() {
            return 0.0;
        }
        if gx <= 0.0 {
            return 1.0;
        }
        let u = (gx / self.s_white()).min(100.0);
        let r = u.powf(self.p_s);
        (1.0 + r).powf(-(1.0 + 1.0 / self.p_s))
    }

    /// Apply colour matrix, midtone contrast, 3-zone colour timing, soft-clip
    /// tone curve, subtractive saturation (with damping + skin/blue protection),
    /// and tone-end colour drain -> linear Rec.709 RGB.
    #[inline]
    pub fn apply(&self, e: [f64; 3]) -> [f64; 3] {
        // 1. Row-normalized 3×3 matrix in stop space (preserves all greys).
        let m = &self.matrix;
        let mut s = [
            m[0][0] * e[0] + m[0][1] * e[1] + m[0][2] * e[2],
            m[1][0] * e[0] + m[1][1] * e[1] + m[1][2] * e[2],
            m[2][0] * e[0] + m[2][1] * e[1] + m[2][2] * e[2],
        ];

        // 2. Variable-gamma midtone contrast pinned at mid-grey (strictly monotone).
        if self.midtone_contrast != 0.0 {
            let mc = self.midtone_contrast * MIDTONE_CONTRAST_WIDTH;
            for c in 0..3 {
                s[c] += mc * (s[c] / MIDTONE_CONTRAST_WIDTH).tanh();
            }
        }

        // 3. Smooth C1 3-zone colour timing offset (computed separately so
        //    pre-curve `sat_in_film` never amplifies scanner split-toning).
        let mut tint_off = self.bw_tint;
        if !self.is_bw {
            let luma = 0.2126 * s[0] + 0.7152 * s[1] + 0.0722 * s[2];
            let w_sh = smoothstep(0.0, 2.5, -luma);
            let w_hl = smoothstep(0.0, 2.5, luma);
            let w_mid = 1.0 - w_sh - w_hl;
            for c in 0..3 {
                tint_off[c] += w_sh * self.shadow_tint[c]
                    + w_mid * self.midtone_tint[c]
                    + w_hl * self.highlight_tint[c];
            }
        }

        // 4. Base soft-clip tone curve -> linear Rec.709 RGB (via bundled colour
        //    LUT when enabled).
        let f_base = [0, 1, 2].map(|c| self.soft_clip(s[c] + tint_off[c]));
        let y_base = if !self.is_bw && self.color_lut == ScannerColorLut::Frontier350 {
            let sw = self.s_white();
            let d = [0, 1, 2].map(|c| ((sw - f_base[c]) * LOG10_2).max(0.0));
            let rgb_rel = FrontierColorLut::global().lookup(d);
            [rgb_rel[0] * self.white, rgb_rel[1] * self.white, rgb_rel[2] * self.white]
        } else {
            f_base.map(|f| MIDGRAY * f.exp2())
        };

        if self.is_bw {
            return y_base;
        }

        let need_sat = (self.subtractive_sat - 1.0).abs() > 1e-6;
        let need_drain = self.shadow_desat > 0.0 || self.highlight_desat > 0.0;
        if !need_sat && !need_drain {
            return y_base;
        }

        // 5. Subtractive dye saturation with damping and Oklab skin/blue protection.
        let mut rec709 = y_base;
        if need_sat {
            let k_raw = self.subtractive_sat;
            let k_eff = if k_raw >= 1.0 {
                let d_base = y_base.map(|v| -v.max(1e-6).log2());
                let d01 = d_base[0] - d_base[1];
                let d12 = d_base[1] - d_base[2];
                let d02 = d_base[0] - d_base[2];
                let spread = ((d01 * d01 + d12 * d12 + d02 * d02) / 3.0).sqrt();
                let r = spread / SAT_DAMPING_REF_STOPS;
                let damp = 1.0 / (1.0 + self.sat_damping * r * r);
                let mut excess = (k_raw - 1.0) * damp;
                if self.skin_protect > 0.0 || self.blue_protect > 0.0 {
                    let (w_skin, w_blue) = protection_weights(y_base);
                    excess *= 1.0 - self.skin_protect * w_skin;
                    excess *= 1.0 - self.blue_protect * w_blue;
                }
                1.0 + excess
            } else {
                k_raw
            };

            if k_eff > 1.0 {
                let d_base = y_base.map(|v| -v.max(1e-6).log2());
                let d_white = -self.white.max(1e-6).log2();
                let d_black = -self.black.max(1e-6).log2();
                if self.sat_in_film {
                    // Subtractive dye deepening on untinted post-curve stops,
                    // tapered by the highlight shoulder slope at `s_max`.
                    // Subtracting `f_base - f_s` cancels split-toning on neutral
                    // greys while preserving exact post-curve parity in shadows
                    // both with and without a 3D colour LUT.
                    let f_s = [0, 1, 2].map(|c| self.soft_clip(s[c]));
                    let d_un = [0, 1, 2].map(|c| d_base[c] + (f_base[c] - f_s[c]));
                    let d_un_min = d_un[0].min(d_un[1]).min(d_un[2]);
                    let s_max = s[0].max(s[1]).max(s[2]);
                    let excess_hl = (k_eff - 1.0) * self.shoulder_slope(s_max);
                    rec709 = [0, 1, 2].map(|c| {
                        let d_sat =
                            (d_base[c] + excess_hl * (d_un[c] - d_un_min)).clamp(d_white, d_black);
                        (-d_sat).exp2()
                    });
                } else {
                    // Post-curve subtractive dye deepening from the lightest channel.
                    let d_min = d_base[0].min(d_base[1]).min(d_base[2]);
                    rec709 = [0, 1, 2].map(|c| {
                        let d_sat = (d_min + k_eff * (d_base[c] - d_min)).clamp(d_white, d_black);
                        (-d_sat).exp2()
                    });
                }
            } else if k_eff < 1.0 {
                // Intentional desaturation in linear Rec.709 preserves true luminance.
                let y_lum = 0.2126 * y_base[0] + 0.7152 * y_base[1] + 0.0722 * y_base[2];
                rec709 = [0, 1, 2].map(|c| y_lum + k_eff * (y_base[c] - y_lum));
            }
        }

        // 6. Tone-end colour drain in linear Rec.709 using independent stop thresholds
        //    so highlight drain never couples to `black` and preserves luminance.
        if need_drain {
            let y_lum = (0.2126 * rec709[0] + 0.7152 * rec709[1] + 0.0722 * rec709[2]).max(1e-6);
            let mut drain = 0.0;
            if self.highlight_desat > 0.0 {
                let stops_below_white = (self.white / y_lum).max(1.0).log2();
                let t_hl = 1.0 - smoothstep(0.0, HIGHLIGHT_DRAIN_STOPS, stops_below_white);
                drain += self.highlight_desat * t_hl * t_hl;
            }
            if self.shadow_desat > 0.0 {
                let stops_below_mid = (MIDGRAY / y_lum).max(1.0).log2();
                let t_sh = smoothstep(SHADOW_DRAIN_START_STOPS, SHADOW_DRAIN_FULL_STOPS, stops_below_mid);
                drain += self.shadow_desat * t_sh * t_sh;
            }
            drain = drain.clamp(0.0, 1.0);
            if drain > 0.0 {
                for c in 0..3 {
                    rec709[c] = (rec709[c] + drain * (y_lum - rec709[c])).clamp(self.black, self.white);
                }
            }
        }

        rec709
    }
}

/// HyperTone compression transfer function: `φ(d) = d - tanh(d)` (`d₀ = 1` stop).
/// Barely touches midtones (`|d| < 1`), compresses tones further than ~1 stop
/// back toward the frame's mid-grey without shifting colour.
#[inline]
pub fn hypertone_phi(d: f64) -> f64 {
    d - d.tanh()
}
