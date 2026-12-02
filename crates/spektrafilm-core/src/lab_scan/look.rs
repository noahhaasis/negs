//! Parametric lab-scanner looks: Neutral, Frontier, and Noritsu presets across
//! colour negative, B&W, and slide film, plus operator tone controls and sparse
//! custom tuning.
//!
//! All looks are clean-room hand-tuned parametric models (not copied from
//! proprietary scanner tables or unlicensed chart scans). Every colour matrix
//! is row-normalized to sum to 1 so neutral greys stay strictly neutral.

use crate::params::{LabScanParams, LabScannerModel};
use crate::profile::Profile;

/// Mid-grey linear reflectance anchor (18%).
pub const MIDGRAY: f64 = 0.18;

/// Contrast click multiplier (`1.08^contrast` on γ).
pub const CONTRAST_STEP: f64 = 1.08;

/// Highlight/Shadow Soft↔Hard click multiplier (`1.25^clicks` on `p_s` / `p_t`).
pub const KNEE_STEP: f64 = 1.25;

/// Maximum effective HyperTone base-compression gain at `hypertone = 1.0`.
/// Bounded well below 0.5 so even 100% HyperTone lifts blocked shadows and
/// rescues bright highlights without ever inverting a bright orb or haloing.
pub const HYPERTONE_MAX_GAIN: f64 = 0.35;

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

/// Resolved rendering parameters for one scanner on one film type, after
/// combining the scanner preset with operator Contrast/Highlights/Shadows,
/// HyperTone, and any sparse custom tuning overrides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ScannerLook {
    /// Midtone slope γ in stop space.
    pub gamma: f64,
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
    /// Highlight tint in stops `(R, G, B)` applied smoothly above mid-grey.
    pub highlight_tint: [f64; 3],
    /// Subtle overall tint for B&W scans (0 on colour).
    pub bw_tint: [f64; 3],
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

/// Apply a density/stop-domain saturation factor `sat` (`1.0` = identity) on
/// top of a row-normalized matrix: `S(sat) · M`, where every row still sums to 1.
fn apply_saturation(m: [[f64; 3]; 3], sat: f64) -> [[f64; 3]; 3] {
    let a = (1.0 - sat) / 3.0;
    let s = [
        [sat + a, a, a],
        [a, sat + a, a],
        [a, a, sat + a],
    ];
    let mut out = [[0.0; 3]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = s[r][0] * m[0][c] + s[r][1] * m[1][c] + s[r][2] * m[2][c];
        }
    }
    normalize_rows(out)
}

impl ScannerLook {
    /// Base parametric look for `(model, kind)` before user controls/tuning.
    pub fn base(model: LabScannerModel, kind: FilmKind) -> Self {
        match kind {
            FilmKind::ColorNegative => match model {
                // Clean, faithful inversion with subtle cross-channel cleanup
                // and balanced filmic roll-off.
                LabScannerModel::Neutral => Self {
                    gamma: 1.32,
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
                    highlight_tint: [0.0, 0.0, 0.0],
                    bw_tint: [0.0, 0.0, 0.0],
                    hypertone: 0.0,
                },
                // Fujifilm Frontier SP-3000-inspired character:
                // Snappier midtone S-curve, creamy highlight roll-off (low p_s),
                // firm deep blacks (high p_t), richer emerald-leaning greens and
                // golden-warm mids/highlights, subtle cool-cyan shadow depth.
                LabScannerModel::Frontier => Self {
                    gamma: 1.50,
                    white: 0.965,
                    black: 0.0010,
                    p_s: 1.5,
                    p_t: 3.2,
                    matrix: normalize_rows([
                        [1.16, -0.10, -0.06],
                        [-0.08, 1.16, -0.08],
                        [-0.04, -0.10, 1.14],
                    ]),
                    shadow_tint: [-0.08, 0.015, 0.065],
                    highlight_tint: [0.045, 0.015, -0.06],
                    bw_tint: [0.0, 0.0, 0.0],
                    hypertone: 0.35,
                },
                // Noritsu HS-1800-inspired character:
                // Airier, editorial open-shadow curve (low p_t, crisp p_s),
                // natural restrained greens, soft peachy skin separation,
                // gentle warm-amber shadow lift and crisp clean highlights.
                LabScannerModel::Noritsu => Self {
                    gamma: 1.24,
                    white: 0.99,
                    black: 0.0045,
                    p_s: 2.6,
                    p_t: 1.45,
                    matrix: normalize_rows([
                        [1.07, -0.06, -0.01],
                        [-0.02, 1.03, -0.01],
                        [0.00, -0.05, 1.05],
                    ]),
                    shadow_tint: [0.045, 0.01, -0.055],
                    highlight_tint: [-0.015, 0.0, 0.015],
                    bw_tint: [0.0, 0.0, 0.0],
                    hypertone: 0.15,
                },
            },
            FilmKind::BlackAndWhite { positive } => {
                let (gamma, white, black, p_s, p_t, bw_tint, hypertone) = match model {
                    LabScannerModel::Neutral => (1.30, 0.985, 0.0020, 2.2, 2.2, [0.0; 3], 0.0),
                    LabScannerModel::Frontier => {
                        (1.48, 0.97, 0.0010, 1.6, 3.0, [-0.01, -0.005, 0.015], 0.30)
                    }
                    LabScannerModel::Noritsu => (1.20, 0.99, 0.0045, 2.5, 1.5, [0.0; 3], 0.15),
                };
                Self {
                    gamma: if positive { 1.0 } else { gamma },
                    white,
                    black,
                    p_s,
                    p_t,
                    matrix: IDENTITY,
                    shadow_tint: [0.0; 3],
                    highlight_tint: [0.0; 3],
                    bw_tint,
                    hypertone: if positive { 0.0 } else { hypertone },
                }
            }
            // Slides are already positive finished images; keep colour matrix
            // near-identity and gentle contrast so slide film keeps its character.
            FilmKind::Slide => match model {
                LabScannerModel::Neutral => Self {
                    gamma: 1.0,
                    white: 0.995,
                    black: 0.001,
                    p_s: 3.0,
                    p_t: 3.0,
                    matrix: IDENTITY,
                    shadow_tint: [0.0; 3],
                    highlight_tint: [0.0; 3],
                    bw_tint: [0.0; 3],
                    hypertone: 0.0,
                },
                LabScannerModel::Frontier => Self {
                    gamma: 1.06,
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
                    highlight_tint: [0.01, 0.0, -0.01],
                    bw_tint: [0.0; 3],
                    hypertone: 0.15,
                },
                LabScannerModel::Noritsu => Self {
                    gamma: 0.98,
                    white: 0.995,
                    black: 0.002,
                    p_s: 2.8,
                    p_t: 2.2,
                    matrix: IDENTITY,
                    shadow_tint: [0.0; 3],
                    highlight_tint: [0.0; 3],
                    bw_tint: [0.0; 3],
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
        if let Some(sat) = t.saturation {
            if !kind.is_bw() {
                look.matrix = apply_saturation(look.matrix, (sat as f64).clamp(0.0, 2.0));
            }
        }
        if let Some(st) = t.shadow_tint {
            if !kind.is_bw() {
                look.shadow_tint = st.map(|v| (v as f64).clamp(-0.3, 0.3));
            }
        }
        if let Some(ht) = t.highlight_tint {
            if !kind.is_bw() {
                look.highlight_tint = ht.map(|v| (v as f64).clamp(-0.3, 0.3));
            }
        }

        // Operator Contrast and Highlight/Shadow Soft↔Hard steppers layer cleanly
        // on top of either the scanner preset or custom base values.
        look.gamma = (look.gamma * CONTRAST_STEP.powf(params.contrast as f64)).clamp(0.3, 3.5);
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

    /// Apply colour matrix, shadow/highlight tints, B&W tint, and soft-clip
    /// tone curve to balanced/hypertone-adjusted scene stops `e` -> linear Rec.709 RGB.
    #[inline]
    pub fn apply(&self, e: [f64; 3]) -> [f64; 3] {
        // 1. Row-normalized 3×3 matrix in stop space (preserves all greys).
        let m = &self.matrix;
        let mut s = [
            m[0][0] * e[0] + m[0][1] * e[1] + m[0][2] * e[2],
            m[1][0] * e[0] + m[1][1] * e[1] + m[1][2] * e[2],
            m[2][0] * e[0] + m[2][1] * e[1] + m[2][2] * e[2],
        ];

        // 2. Smooth shadow & highlight tints weighted by luminance stops (zero at mid-grey).
        let luma = 0.2126 * s[0] + 0.7152 * s[1] + 0.0722 * s[2];
        if luma < 0.0 {
            let t = (-luma / 2.5).clamp(0.0, 1.0);
            let w = t * t;
            for c in 0..3 {
                s[c] += w * self.shadow_tint[c];
            }
        } else if luma > 0.0 {
            let t = (luma / 2.5).clamp(0.0, 1.0);
            let w = t * t;
            for c in 0..3 {
                s[c] += w * self.highlight_tint[c];
            }
        }

        // 3. Optional subtle B&W lab tint.
        for c in 0..3 {
            s[c] += self.bw_tint[c];
        }

        // 4. Soft-clip tone curve -> linear Rec.709 RGB.
        [0, 1, 2].map(|c| {
            let f = self.soft_clip(s[c]);
            MIDGRAY * f.exp2()
        })
    }
}

/// HyperTone compression transfer function: `φ(d) = d - tanh(d)` (`d₀ = 1` stop).
/// Barely touches midtones (`|d| < 1`), compresses tones further than ~1 stop
/// back toward the frame's mid-grey without shifting colour.
#[inline]
pub fn hypertone_phi(d: f64) -> f64 {
    d - d.tanh()
}
