//! Universal viewing & cross-device export color proofing and calibration.
//!
//! Strictly **preview-only**: exports never apply `DeviceViewingOffset` or
//! simulated paper-white / ambient adjustments. Both desktop (Rust) and mobile
//! (Android Kotlin) share the exact CIE 1931 primaries, Bradford chromatic
//! adaptation, perceptual gamut-compression knee, calibration card layout, and
//! numeric proof statistics so edits made on a PC monitor can be soft-proofed
//! and visually matched on a phone screen.

use std::path::Path;

use crate::icc;

/// CIE 1931 (x, y) chromaticities for standard viewing colour spaces.
pub const SRGB_PRIMARIES: [[f64; 2]; 4] = [[0.64, 0.33], [0.30, 0.60], [0.15, 0.06], [0.3127, 0.3290]];
pub const DISPLAY_P3_PRIMARIES: [[f64; 2]; 4] = [[0.68, 0.32], [0.265, 0.69], [0.15, 0.06], [0.3127, 0.3290]];
pub const ADOBE_RGB_PRIMARIES: [[f64; 2]; 4] = [[0.64, 0.33], [0.21, 0.71], [0.15, 0.06], [0.3127, 0.3290]];
pub const REC2020_PRIMARIES: [[f64; 2]; 4] = [[0.708, 0.292], [0.170, 0.797], [0.131, 0.046], [0.3127, 0.3290]];
pub const D65_XY: [f64; 2] = [0.3127, 0.3290];
pub const D50_XY: [f64; 2] = [0.34567, 0.35850];
const BRADFORD: [[f64; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];

/// Target viewing environment / colour profile to soft-proof against.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ProofProfile {
    /// Standard web browser & non-wide-gamut phone screen (sRGB, D65).
    Srgb,
    /// Wide-gamut OLED phone / Mac display (Display P3, D65).
    DisplayP3,
    /// Print lab working space (Adobe RGB 1998, D65).
    AdobeRgb,
    /// Wide-gamut Rec. 2020 reference display (D65).
    Rec2020,
    /// Uncoated matte cotton rag print simulation (D50 warm white, soft black lift).
    MattePaper,
    /// Glossy photo paper simulation (D50 white, slight black lift).
    GlossyPaper,
}

impl ProofProfile {
    pub const ALL: [ProofProfile; 6] = [
        ProofProfile::Srgb,
        ProofProfile::DisplayP3,
        ProofProfile::AdobeRgb,
        ProofProfile::Rec2020,
        ProofProfile::MattePaper,
        ProofProfile::GlossyPaper,
    ];

    pub fn id(self) -> &'static str {
        match self {
            ProofProfile::Srgb => "srgb",
            ProofProfile::DisplayP3 => "display_p3",
            ProofProfile::AdobeRgb => "adobe_rgb",
            ProofProfile::Rec2020 => "rec2020",
            ProofProfile::MattePaper => "matte_paper",
            ProofProfile::GlossyPaper => "glossy_paper",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            ProofProfile::Srgb => "sRGB (Web / Standard Phone)",
            ProofProfile::DisplayP3 => "Display P3 (OLED Phone / Mac)",
            ProofProfile::AdobeRgb => "Adobe RGB (Print Lab)",
            ProofProfile::Rec2020 => "Rec. 2020 (Wide Gamut)",
            ProofProfile::MattePaper => "Matte Paper (D50)",
            ProofProfile::GlossyPaper => "Glossy Paper (D50)",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.id() == id)
    }

    /// CIE 1931 primaries `[R, G, B, White]`.
    pub fn primaries(self) -> [[f64; 2]; 4] {
        match self {
            ProofProfile::Srgb | ProofProfile::MattePaper | ProofProfile::GlossyPaper => SRGB_PRIMARIES,
            ProofProfile::DisplayP3 => DISPLAY_P3_PRIMARIES,
            ProofProfile::AdobeRgb => ADOBE_RGB_PRIMARIES,
            ProofProfile::Rec2020 => REC2020_PRIMARIES,
        }
    }

    /// Natural paper black-point elevation in linear light (Dmin simulation).
    pub fn paper_black_lift(self) -> f64 {
        match self {
            ProofProfile::MattePaper => 0.025,
            ProofProfile::GlossyPaper => 0.006,
            _ => 0.0,
        }
    }

    /// Natural paper white warmth / peak reflectance factor in linear light.
    pub fn paper_white_scale(self) -> [f64; 3] {
        match self {
            ProofProfile::MattePaper => [0.955, 0.945, 0.900],
            ProofProfile::GlossyPaper => [0.985, 0.982, 0.962],
            _ => [1.0, 1.0, 1.0],
        }
    }

    pub fn is_paper(self) -> bool {
        matches!(self, ProofProfile::MattePaper | ProofProfile::GlossyPaper)
    }
}

/// How colours outside the target gamut are handled during soft-proofing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProofIntent {
    /// Soft knee roll-off compressing out-of-gamut excursions smoothly.
    Perceptual,
    /// Hard clip at target gamut boundaries (shows exact clipping risk).
    RelativeColorimetric,
}

/// Ambient luminance context guide for comparing PC monitors vs phones.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AmbientPreset {
    /// Darkened editing room (~80 cd/m²).
    DimStudio,
    /// Normal indoor office (~120 cd/m²).
    Office,
    /// Bright indoor / smartphone average (~350 cd/m²).
    DaylightPhone,
    /// Outdoor sunlight (~800 cd/m²).
    OutdoorSun,
}

impl AmbientPreset {
    pub const ALL: [AmbientPreset; 4] = [
        AmbientPreset::DimStudio,
        AmbientPreset::Office,
        AmbientPreset::DaylightPhone,
        AmbientPreset::OutdoorSun,
    ];

    pub fn id(self) -> &'static str {
        match self {
            AmbientPreset::DimStudio => "dim_studio",
            AmbientPreset::Office => "office",
            AmbientPreset::DaylightPhone => "daylight_phone",
            AmbientPreset::OutdoorSun => "outdoor_sun",
        }
    }

    pub fn nits(self) -> u32 {
        match self {
            AmbientPreset::DimStudio => 80,
            AmbientPreset::Office => 120,
            AmbientPreset::DaylightPhone => 350,
            AmbientPreset::OutdoorSun => 800,
        }
    }

    /// Subtle viewing-flare shadow adaptation when previewing brighter screens
    /// (preview guidance only; zero effect on exported pixel data).
    pub fn surround_gamma_bias(self) -> f64 {
        match self {
            AmbientPreset::DimStudio => 0.0,
            AmbientPreset::Office => -0.02,
            AmbientPreset::DaylightPhone => -0.05,
            AmbientPreset::OutdoorSun => -0.09,
        }
    }
}

/// Per-device visual-match offset stored in local prefs (preview-only).
/// Dial in against the calibration card while viewing PC and phone side by side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeviceViewingOffset {
    /// Effective midtone gamma shift (`-0.25..=+0.25`). Positive darkens midtones.
    pub gamma_offset: f64,
    /// Display black-floor elevation (`0.0..=0.06` linear).
    pub black_lift: f64,
    /// Relative display white-point shift in Kelvin (`-1500.0..=+1500.0` vs 6504 K).
    pub white_kelvin_shift: f64,
}

impl Default for DeviceViewingOffset {
    fn default() -> Self {
        Self { gamma_offset: 0.0, black_lift: 0.0, white_kelvin_shift: 0.0 }
    }
}

impl DeviceViewingOffset {
    pub fn clamped(self) -> Self {
        Self {
            gamma_offset: if self.gamma_offset.is_finite() { self.gamma_offset.clamp(-0.25, 0.25) } else { 0.0 },
            black_lift: if self.black_lift.is_finite() { self.black_lift.clamp(0.0, 0.06) } else { 0.0 },
            white_kelvin_shift: if self.white_kelvin_shift.is_finite() {
                self.white_kelvin_shift.clamp(-1500.0, 1500.0)
            } else {
                0.0
            },
        }
    }

    pub fn is_identity(self) -> bool {
        let c = self.clamped();
        c.gamma_offset.abs() < 1e-6 && c.black_lift.abs() < 1e-6 && c.white_kelvin_shift.abs() < 1.0
    }
}

/// Complete soft-proof configuration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProofOptions {
    pub enabled: bool,
    pub source_space: ProofProfile,
    pub target_profile: ProofProfile,
    pub intent: ProofIntent,
    pub simulate_paper_white: bool,
    pub simulate_black_ink: bool,
    pub show_gamut_warning: bool,
    pub ambient: AmbientPreset,
    pub device_offset: DeviceViewingOffset,
}

impl Default for ProofOptions {
    fn default() -> Self {
        Self {
            enabled: false,
            source_space: ProofProfile::Srgb,
            target_profile: ProofProfile::Srgb,
            intent: ProofIntent::RelativeColorimetric,
            simulate_paper_white: true,
            simulate_black_ink: true,
            show_gamut_warning: false,
            ambient: AmbientPreset::Office,
            device_offset: DeviceViewingOffset::default(),
        }
    }
}

/// Numeric comparison between the original frame and the soft-proofed view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ProofStats {
    pub pixel_count: usize,
    pub out_of_gamut_count: usize,
    pub out_of_gamut_pct: f64,
    pub clipped_highlight_pct: f64,
    pub crushed_shadow_pct: f64,
    /// Mean absolute luma difference (0..255).
    pub mae: f64,
    /// Signed luma shift `proof - source` (0..255). Negative means target appears darker.
    pub mean_delta: f64,
    /// Mean absolute chroma difference (0..255).
    pub chroma_delta: f64,
    /// Peak signal-to-noise ratio in dB (`f64::INFINITY` when identical).
    pub psnr: f64,
}

pub fn srgb_decode(v: f64) -> f64 {
    let x = v.clamp(0.0, 1.0);
    if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}

pub fn srgb_encode(v: f64) -> f64 {
    let x = v.clamp(0.0, 1.0);
    if x <= 0.0031308 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

fn xy_to_xyz([x, y]: [f64; 2]) -> [f64; 3] {
    [x / y, 1.0, (1.0 - x - y) / y]
}

fn invert3(m: &[[f64; 3]; 3]) -> Option<[[f64; 3]; 3]> {
    let det = m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1])
        - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
        + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0]);
    if det.abs() < 1e-12 {
        return None;
    }
    let c = |a: usize, b: usize, c: usize, d: usize| m[a][b] * m[c][d] - m[a][d] * m[c][b];
    Some([
        [c(1, 1, 2, 2) / det, -c(0, 1, 2, 2) / det, c(0, 1, 1, 2) / det],
        [-c(1, 0, 2, 2) / det, c(0, 0, 2, 2) / det, -c(0, 0, 1, 2) / det],
        [c(1, 0, 2, 1) / det, -c(0, 0, 2, 1) / det, c(0, 0, 1, 1) / det],
    ])
}

fn mul3(a: &[[f64; 3]; 3], b: &[[f64; 3]; 3]) -> [[f64; 3]; 3] {
    let mut out = [[0.0; 3]; 3];
    for i in 0..3 {
        for j in 0..3 {
            out[i][j] = a[i][0] * b[0][j] + a[i][1] * b[1][j] + a[i][2] * b[2][j];
        }
    }
    out
}

fn apply3(m: &[[f64; 3]; 3], v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

fn rgb_to_xyz_matrix(primaries: [[f64; 2]; 4]) -> [[f64; 3]; 3] {
    let (r, g, b, w) = (xy_to_xyz(primaries[0]), xy_to_xyz(primaries[1]), xy_to_xyz(primaries[2]), xy_to_xyz(primaries[3]));
    let p = [[r[0], g[0], b[0]], [r[1], g[1], b[1]], [r[2], g[2], b[2]]];
    let inv = invert3(&p).expect("standard primaries are invertible");
    let s = apply3(&inv, w);
    [[p[0][0] * s[0], p[0][1] * s[1], p[0][2] * s[2]], [p[1][0] * s[0], p[1][1] * s[1], p[1][2] * s[2]], [p[2][0] * s[0], p[2][1] * s[1], p[2][2] * s[2]]]
}

/// Bradford chromatic adaptation matrix mapping `from_xy` white to `to_xy`.
pub fn bradford_adapt_matrix(from_xy: [f64; 2], to_xy: [f64; 2]) -> [[f64; 3]; 3] {
    let (src, dst) = (apply3(&BRADFORD, xy_to_xyz(from_xy)), apply3(&BRADFORD, xy_to_xyz(to_xy)));
    let scale = [[dst[0] / src[0], 0.0, 0.0], [0.0, dst[1] / src[1], 0.0], [0.0, 0.0, dst[2] / src[2]]];
    let inv = invert3(&BRADFORD).expect("Bradford invertible");
    mul3(&inv, &mul3(&scale, &BRADFORD))
}

/// Linear matrix mapping `from` colour space into `to` colour space.
pub fn conversion_matrix(from: ProofProfile, to: ProofProfile) -> [[f64; 3]; 3] {
    let src_xyz = rgb_to_xyz_matrix(from.primaries());
    let dst_xyz = rgb_to_xyz_matrix(to.primaries());
    let dst_inv = invert3(&dst_xyz).expect("target primaries invertible");
    mul3(&dst_inv, &src_xyz)
}

/// Approximate CIE daylight chromaticity `(x, y)` for CCT in `4000..=10000 K`.
pub fn daylight_xy(kelvin: f64) -> [f64; 2] {
    let t = kelvin.clamp(4000.0, 10000.0);
    let x = if t <= 7000.0 {
        -4.6070e9 / (t * t * t) + 2.9678e6 / (t * t) + 0.09911e3 / t + 0.244063
    } else {
        -2.0064e9 / (t * t * t) + 1.9018e6 / (t * t) + 0.24748e3 / t + 0.237040
    };
    let y = -3.0 * x * x + 2.87 * x - 0.275;
    [x, y]
}

/// Soft perceptual compression knee for values outside `[0, 1]`.
fn soft_compress_channel(v: f64) -> f64 {
    if v > 1.0 {
        let over = v - 1.0;
        1.0 - 0.04 * (1.0 - (-over * 4.0).exp())
    } else if v < 0.0 {
        let under = -v;
        0.02 * (1.0 - (-under * 4.0).exp())
    } else {
        v
    }
}

/// Validate a custom ICC profile path using `negs_app::icc` (desktop helper).
pub fn inspect_custom_icc(path: &Path) -> Option<icc::Transform> {
    let bytes = std::fs::read(path).ok()?;
    icc::parse(&bytes)?.transform(path)
}

fn luma(rgb: [f64; 3]) -> f64 {
    0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
}

fn chroma_pair(rgb: [f64; 3]) -> (f64, f64) {
    let y = luma(rgb);
    (rgb[2] - y, rgb[0] - y)
}

/// Soft-proof an RGBA8 buffer (in `options.source_space` encoding) for viewing
/// under `options.target_profile`, returning the proofed RGBA8 buffer and exact
/// numeric proof diagnostics. Alpha is preserved untouched.
pub fn proof_rgba8(rgba: &[u8], width: usize, height: usize, options: ProofOptions) -> (Vec<u8>, ProofStats) {
    let px = width.saturating_mul(height);
    if px == 0 || rgba.len() < px * 4 {
        return (
            rgba.to_vec(),
            ProofStats {
                pixel_count: 0,
                out_of_gamut_count: 0,
                out_of_gamut_pct: 0.0,
                clipped_highlight_pct: 0.0,
                crushed_shadow_pct: 0.0,
                mae: 0.0,
                mean_delta: 0.0,
                chroma_delta: 0.0,
                psnr: f64::INFINITY,
            },
        );
    }

    let src_to_dst = conversion_matrix(options.source_space, options.target_profile);
    let dst_to_src = conversion_matrix(options.target_profile, options.source_space);
    let offset = options.device_offset.clamped();
    let white_adapt = if offset.white_kelvin_shift.abs() >= 1.0 {
        let src_xyz = rgb_to_xyz_matrix(options.source_space.primaries());
        let src_inv = invert3(&src_xyz).expect("source invertible");
        let adapt = bradford_adapt_matrix(D65_XY, daylight_xy(6504.0 + offset.white_kelvin_shift));
        Some(mul3(&src_inv, &mul3(&adapt, &src_xyz)))
    } else {
        None
    };

    let paper_black = if options.target_profile.is_paper() && options.simulate_black_ink {
        options.target_profile.paper_black_lift()
    } else {
        0.0
    };
    let paper_white = if options.target_profile.is_paper() && options.simulate_paper_white {
        options.target_profile.paper_white_scale()
    } else {
        [1.0, 1.0, 1.0]
    };
    let total_gamma = (1.0 + offset.gamma_offset + options.ambient.surround_gamma_bias()).clamp(0.65, 1.45);
    let total_black_lift = (paper_black + offset.black_lift).clamp(0.0, 0.12);

    let mut out = rgba.to_vec();
    let mut out_of_gamut = 0usize;
    let mut clipped_hi = 0usize;
    let mut crushed_lo = 0usize;
    let mut sum_abs = 0.0f64;
    let mut sum_signed = 0.0f64;
    let mut sum_sq = 0.0f64;
    let mut sum_chroma = 0.0f64;

    for i in 0..px {
        let idx = i * 4;
        let orig_rgb8 = [rgba[idx] as f64, rgba[idx + 1] as f64, rgba[idx + 2] as f64];
        let src_lin = [srgb_decode(orig_rgb8[0] / 255.0), srgb_decode(orig_rgb8[1] / 255.0), srgb_decode(orig_rgb8[2] / 255.0)];

        let mut dst_lin = apply3(&src_to_dst, src_lin);
        let oog = dst_lin.iter().any(|&v| v < -0.002 || v > 1.002);
        if oog {
            out_of_gamut += 1;
        }
        if dst_lin.iter().any(|&v| v > 0.996) {
            clipped_hi += 1;
        }
        if dst_lin.iter().all(|&v| v < 0.004) {
            crushed_lo += 1;
        }

        dst_lin = match options.intent {
            ProofIntent::RelativeColorimetric => dst_lin.map(|v| v.clamp(0.0, 1.0)),
            ProofIntent::Perceptual => dst_lin.map(soft_compress_channel),
        };

        // Round-trip back into the preview canvas's working primaries (sRGB) so
        // the viewer accurately simulates target gamut clipping/compression.
        let mut proof_lin = apply3(&dst_to_src, dst_lin);
        for c in 0..3 {
            let mut v = proof_lin[c].clamp(0.0, 1.0);
            v = total_black_lift + v * (paper_white[c] - total_black_lift).max(0.0);
            if (total_gamma - 1.0).abs() > 1e-6 {
                v = v.powf(total_gamma);
            }
            proof_lin[c] = v.clamp(0.0, 1.0);
        }
        if let Some(m) = white_adapt {
            proof_lin = apply3(&m, proof_lin).map(|v| v.clamp(0.0, 1.0));
        }

        let prgb8 = proof_lin.map(|v| (srgb_encode(v) * 255.0).round().clamp(0.0, 255.0));
        let delta = luma(prgb8) - luma(orig_rgb8);
        sum_abs += delta.abs();
        sum_signed += delta;
        sum_sq += delta * delta;
        let (cb0, cr0) = chroma_pair(orig_rgb8);
        let (cb1, cr1) = chroma_pair(prgb8);
        sum_chroma += 0.5 * ((cb1 - cb0).abs() + (cr1 - cr0).abs());

        if options.show_gamut_warning && oog {
            // Unmistakable soft-proof gamut overlay tint (high-chroma magenta).
            out[idx] = 235;
            out[idx + 1] = 36;
            out[idx + 2] = 178;
        } else {
            out[idx] = prgb8[0] as u8;
            out[idx + 1] = prgb8[1] as u8;
            out[idx + 2] = prgb8[2] as u8;
        }
        out[idx + 3] = rgba[idx + 3];
    }

    let n = px as f64;
    let mse = sum_sq / n;
    let psnr = if mse <= 1e-12 { f64::INFINITY } else { 10.0 * ((255.0 * 255.0) / mse).log10() };
    let stats = ProofStats {
        pixel_count: px,
        out_of_gamut_count: out_of_gamut,
        out_of_gamut_pct: out_of_gamut as f64 * 100.0 / n,
        clipped_highlight_pct: clipped_hi as f64 * 100.0 / n,
        crushed_shadow_pct: crushed_lo as f64 * 100.0 / n,
        mae: sum_abs / n,
        mean_delta: sum_signed / n,
        chroma_delta: sum_chroma / n,
        psnr,
    };
    (out, stats)
}

/// Exact RGBA reference swatches in the deterministic PC↔Phone calibration card.
pub const CALIBRATION_PATCHES: [[u8; 3]; 8] = [
    [119, 119, 119], // ~18% middle grey (sRGB encoded 0.466)
    [194, 150, 130], // light skin reference
    [115, 82, 68],   // deep skin reference
    [224, 52, 46],   // red edge probe
    [56, 178, 76],   // green edge probe
    [42, 92, 210],   // blue edge probe
    [0, 172, 198],   // cyan P3->sRGB risk probe
    [242, 198, 64],  // warm highlight probe
];

/// Generate a deterministic universal RGBA8 calibration card for matching PC and
/// phone screens side by side:
/// - Row 0 (top 30%): 16-step neutral greyscale wedge (`0..255`).
/// - Row 1 (20%): Shadow separation strip (`1, 2, 4, 8%`) & highlight strip (`92, 96, 98, 99%`).
/// - Row 2 (20%): 18% middle-grey anchor band.
/// - Row 3 (bottom 30%): Skin-tone + primary + gamut-boundary reference patches.
pub fn generate_calibration_card(width: usize, height: usize) -> Vec<u8> {
    let w = width.max(16);
    let h = height.max(16);
    let mut buf = vec![255u8; w * h * 4];
    let shadow_hi: [u8; 8] = [3, 5, 10, 20, 235, 245, 250, 252];
    for y in 0..h {
        let yf = y as f64 / h as f64;
        for x in 0..w {
            let xf = x as f64 / w as f64;
            let [r, g, b] = if yf < 0.30 {
                let step = ((xf * 16.0).floor() as usize).min(15);
                let v = (step as f64 * 255.0 / 15.0).round() as u8;
                [v, v, v]
            } else if yf < 0.50 {
                let step = ((xf * 8.0).floor() as usize).min(7);
                let v = shadow_hi[step];
                [v, v, v]
            } else if yf < 0.70 {
                [119, 119, 119]
            } else {
                let step = ((xf * 8.0).floor() as usize).min(7);
                CALIBRATION_PATCHES[step]
            };
            let i = (y * w + x) * 4;
            buf[i] = r;
            buf[i + 1] = g;
            buf[i + 2] = b;
            buf[i + 3] = 255;
        }
    }
    buf
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srgb_identity_with_zero_offset_is_exact() {
        let src = vec![
            0, 0, 0, 255,
            119, 119, 119, 255,
            224, 52, 46, 255,
            255, 255, 255, 128,
        ];
        let opts = ProofOptions {
            enabled: true,
            source_space: ProofProfile::Srgb,
            target_profile: ProofProfile::Srgb,
            intent: ProofIntent::RelativeColorimetric,
            ambient: AmbientPreset::DimStudio,
            ..Default::default()
        };
        let (out, stats) = proof_rgba8(&src, 2, 2, opts);
        assert_eq!(out, src);
        assert_eq!(stats.out_of_gamut_count, 0);
        assert!(stats.mae < 1e-6);
        assert!(stats.psnr.is_infinite());
    }

    #[test]
    fn wide_gamut_p3_red_flags_out_of_gamut_in_srgb() {
        // Pure red in Display P3 leaves sRGB primaries when converted to sRGB.
        let src = vec![255, 0, 0, 255, 119, 119, 119, 255];
        let opts = ProofOptions {
            enabled: true,
            source_space: ProofProfile::DisplayP3,
            target_profile: ProofProfile::Srgb,
            intent: ProofIntent::RelativeColorimetric,
            show_gamut_warning: true,
            ambient: AmbientPreset::DimStudio,
            ..Default::default()
        };
        let (out, stats) = proof_rgba8(&src, 2, 1, opts);
        assert_eq!(stats.out_of_gamut_count, 1);
        assert!((stats.out_of_gamut_pct - 50.0).abs() < 1e-6);
        assert_eq!(&out[0..4], &[235, 36, 178, 255]); // warning overlay
        assert_eq!(&out[4..8], &[119, 119, 119, 255]); // neutral grey untouched
    }

    #[test]
    fn matte_paper_lifts_blacks_and_warms_white() {
        let src = vec![0, 0, 0, 255, 255, 255, 255, 255];
        let opts = ProofOptions {
            enabled: true,
            source_space: ProofProfile::Srgb,
            target_profile: ProofProfile::MattePaper,
            ambient: AmbientPreset::DimStudio,
            ..Default::default()
        };
        let (out, stats) = proof_rgba8(&src, 2, 1, opts);
        // Black is lifted above 0.
        assert!(out[0] > 30, "expected lifted black, got {}", out[0]);
        // Warm paper white lowers blue relative to red.
        assert!(out[4] > out[6], "expected warm white r={} > b={}", out[4], out[6]);
        assert!(stats.mae > 1.0);
    }

    #[test]
    fn device_offset_gamma_and_kelvin_are_monotonic_and_clamped() {
        let mid = vec![119, 119, 119, 255];
        let (darker, _) = proof_rgba8(
            &mid,
            1,
            1,
            ProofOptions {
                enabled: true,
                ambient: AmbientPreset::DimStudio,
                device_offset: DeviceViewingOffset { gamma_offset: 0.20, black_lift: 0.0, white_kelvin_shift: 0.0 },
                ..Default::default()
            },
        );
        let (brighter, _) = proof_rgba8(
            &mid,
            1,
            1,
            ProofOptions {
                enabled: true,
                ambient: AmbientPreset::DimStudio,
                device_offset: DeviceViewingOffset { gamma_offset: -0.20, black_lift: 0.0, white_kelvin_shift: 0.0 },
                ..Default::default()
            },
        );
        assert!(darker[0] < 119 && brighter[0] > 119);
        assert_eq!(
            DeviceViewingOffset { gamma_offset: f64::NAN, black_lift: 99.0, white_kelvin_shift: -9999.0 }.clamped(),
            DeviceViewingOffset { gamma_offset: 0.0, black_lift: 0.06, white_kelvin_shift: -1500.0 }
        );
    }

    #[test]
    fn calibration_card_is_deterministic_with_exact_bands() {
        let a = generate_calibration_card(160, 100);
        let b = generate_calibration_card(160, 100);
        assert_eq!(a, b);
        assert_eq!(a.len(), 160 * 100 * 4);
        // Row 0 step 0 is pure black, step 15 is pure white.
        assert_eq!(&a[0..4], &[0, 0, 0, 255]);
        assert_eq!(&a[(155 * 4)..(155 * 4 + 4)], &[255, 255, 255, 255]);
        // Row 2 (y=60) is 18% middle grey (119, 119, 119).
        let mid_i = (60 * 160 + 80) * 4;
        assert_eq!(&a[mid_i..mid_i + 4], &[119, 119, 119, 255]);
    }

    #[test]
    fn cross_platform_golden_vector() {
        // Shared deterministic check verified identically by Android SoftProofTest.kt.
        let src = vec![200, 90, 40, 255, 20, 180, 210, 255, 119, 119, 119, 255];
        let opts = ProofOptions {
            enabled: true,
            source_space: ProofProfile::DisplayP3,
            target_profile: ProofProfile::Srgb,
            intent: ProofIntent::RelativeColorimetric,
            ambient: AmbientPreset::Office,
            device_offset: DeviceViewingOffset { gamma_offset: 0.05, black_lift: 0.01, white_kelvin_shift: -300.0 },
            ..Default::default()
        };
        let (out, stats) = proof_rgba8(&src, 3, 1, opts);
        assert_eq!(out, vec![200, 91, 45, 255, 86, 180, 205, 255, 120, 119, 116, 255]);
        assert_eq!(stats.out_of_gamut_count, 1);
        assert!((stats.mae - 4.9169).abs() < 1e-3, "mae={}", stats.mae);
        assert!((stats.mean_delta - 4.9143).abs() < 1e-3, "delta={}", stats.mean_delta);
    }
}
