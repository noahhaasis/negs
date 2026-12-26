//! RAW colour profile selection and unified colour-development entry point
//! shared by full-frame (`lib.rs`) and banded/compact (`bounded.rs`) decoders.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::SystemTime;

use anyhow::{Result, ensure};
use rawler::RawImage;
use rawler::imgop::develop::Intermediate;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::dcp::DcpProfile;
use crate::{RawWhiteBalance, natural_colour, white_balance};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RawColorProfileMode {
    /// Negs' existing camera matrix development (byte-identical to main).
    #[default]
    Default,
    /// Clean-room dual-illuminant + OkLab perceptual Natural Colour pipeline.
    Natural,
    /// User-supplied Adobe DNG Camera Profile (`.dcp`).
    Dcp,
}

impl RawColorProfileMode {
    pub const ALL: [Self; 3] = [Self::Default, Self::Natural, Self::Dcp];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Natural => "natural",
            Self::Dcp => "dcp",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Camera default",
            Self::Natural => "Natural Colour",
            Self::Dcp => "DCP profile",
        }
    }
}

/// RAW input colour profile settings (`io.raw_color_profile`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RawColorProfile {
    pub mode: RawColorProfileMode,
    /// Native filesystem path to a `.dcp` profile (ignored on WASM when bytes
    /// are registered via [`register_dcp_bytes`]).
    pub dcp_path: String,
    /// Display name read from `ProfileName` or filename stem.
    pub dcp_name: String,
    /// Apply the `.dcp`'s creative `ProfileLookTableData` when present.
    pub apply_look_table: bool,
    /// Apply the `.dcp`'s `ProfileToneCurve` (off by default so film
    /// simulations receive scene-linear light without double contrast).
    pub apply_tone_curve: bool,
    /// Strength of Natural Colour perceptual refinement (`0.0..=1.0`).
    pub natural_strength: f32,
    /// Optional hue-preserving highlight shoulder roll-off (`0.0..=1.0`,
    /// defaults to `0.0` for strict scene-linear film input).
    pub highlight_rolloff: f32,
}

impl Default for RawColorProfile {
    fn default() -> Self {
        Self {
            mode: RawColorProfileMode::Default,
            dcp_path: String::new(),
            dcp_name: String::new(),
            apply_look_table: true,
            apply_tone_curve: false,
            natural_strength: 1.0,
            highlight_rolloff: 0.0,
        }
    }
}

impl RawColorProfile {
    /// True when the profile leaves Negs' legacy RAW calibration completely untouched.
    pub fn is_default(&self) -> bool {
        self.mode == RawColorProfileMode::Default
    }

    pub fn validate(&self) -> Result<()> {
        ensure!(
            self.natural_strength.is_finite() && (0.0..=1.0).contains(&self.natural_strength),
            "Natural Colour strength must be between 0 and 1"
        );
        ensure!(
            self.highlight_rolloff.is_finite() && (0.0..=1.0).contains(&self.highlight_rolloff),
            "Natural Colour highlight roll-off must be between 0 and 1"
        );
        Ok(())
    }

    /// Canonical value used for cache invalidation: inactive fields of other
    /// modes are normalized so toggling them does not trigger re-decodes.
    pub fn effective(&self) -> Self {
        match self.mode {
            RawColorProfileMode::Default => Self::default(),
            RawColorProfileMode::Natural => Self {
                mode: RawColorProfileMode::Natural,
                natural_strength: self.natural_strength,
                highlight_rolloff: self.highlight_rolloff,
                ..Self::default()
            },
            RawColorProfileMode::Dcp => Self {
                mode: RawColorProfileMode::Dcp,
                dcp_path: self.dcp_path.clone(),
                dcp_name: self.dcp_name.clone(),
                apply_look_table: self.apply_look_table,
                apply_tone_curve: self.apply_tone_curve,
                ..Self::default()
            },
        }
    }
}

// Thread-safe in-memory DCP registry (used by WASM and unit tests) and native
// path cache keyed by (path, modified time, byte length).
type PathKey = (PathBuf, Option<SystemTime>, u64);

fn dcp_path_cache() -> &'static Mutex<HashMap<PathKey, Arc<DcpProfile>>> {
    static CACHE: OnceLock<Mutex<HashMap<PathKey, Arc<DcpProfile>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn dcp_memory_registry() -> &'static Mutex<Option<(String, Arc<DcpProfile>)>> {
    static REG: OnceLock<Mutex<Option<(String, Arc<DcpProfile>)>>> = OnceLock::new();
    REG.get_or_init(|| Mutex::new(None))
}

/// Register a `.dcp` profile from raw bytes (for browser/WASM or tests) and
/// return its display name (`ProfileName` or `fallback_name`).
pub fn register_dcp_bytes(fallback_name: &str, bytes: &[u8]) -> Result<String> {
    let parsed = DcpProfile::from_bytes(bytes)?;
    let name = parsed.profile_name.clone().unwrap_or_else(|| fallback_name.to_string());
    *dcp_memory_registry().lock().unwrap() = Some((name.clone(), Arc::new(parsed)));
    Ok(name)
}

/// Clear any in-memory `.dcp` profile registered via [`register_dcp_bytes`].
pub fn clear_dcp_bytes() {
    *dcp_memory_registry().lock().unwrap() = None;
}

/// Load a `.dcp` profile from disk (cached by path, mtime, and size), or from
/// the in-memory registry when `path` is empty (WASM/tests).
pub fn load_dcp_for_profile(profile: &RawColorProfile) -> Result<Option<Arc<DcpProfile>>> {
    if profile.mode != RawColorProfileMode::Dcp {
        return Ok(None);
    }
    if !profile.dcp_path.is_empty() {
        let p = Path::new(&profile.dcp_path);
        let meta = std::fs::metadata(p).ok();
        let key: PathKey = (
            p.to_path_buf(),
            meta.as_ref().and_then(|m| m.modified().ok()),
            meta.as_ref().map(|m| m.len()).unwrap_or(0),
        );
        if let Some(cached) = dcp_path_cache().lock().unwrap().get(&key).cloned() {
            return Ok(Some(cached));
        }
        let parsed = Arc::new(DcpProfile::from_file(p)?);
        let mut cache = dcp_path_cache().lock().unwrap();
        if cache.len() > 16 {
            cache.clear();
        }
        cache.insert(key, parsed.clone());
        return Ok(Some(parsed));
    }
    if let Some((_, mem)) = dcp_memory_registry().lock().unwrap().as_ref() {
        return Ok(Some(mem.clone()));
    }
    // No file chosen yet: gracefully fall back to camera default.
    Ok(None)
}

/// Unified colour-development step called by both full-frame and bounded/tiled
/// RAW decoders. When `profile.is_default()`, calls the exact legacy
/// `calibrate` + `white_balance::finish` path (byte-identical to main).
pub(crate) fn develop_color(
    raw: &RawImage,
    intermediate: Intermediate,
    wb: RawWhiteBalance,
    mono: bool,
    profile: &RawColorProfile,
) -> Result<Intermediate> {
    profile.validate()?;
    if profile.is_default() || mono {
        let mut out = crate::calibrate(raw, intermediate);
        white_balance::finish(&mut out, wb, mono)?;
        return Ok(out);
    }

    match profile.mode {
        RawColorProfileMode::Default => unreachable!(),
        RawColorProfileMode::Dcp => {
            let Some(dcp) = load_dcp_for_profile(profile)? else {
                let mut out = crate::calibrate(raw, intermediate);
                white_balance::finish(&mut out, wb, mono)?;
                return Ok(out);
            };
            let prepared = dcp.prepare(raw, wb, profile.apply_look_table, profile.apply_tone_curve)?;
            let mut out = match intermediate {
                Intermediate::ThreeColor(mut pixels) => {
                    pixels.data.par_iter_mut().for_each(|p| *p = prepared.apply_pixel(*p));
                    Intermediate::ThreeColor(pixels)
                }
                Intermediate::FourColor(pixels) => {
                    let wb_c = raw.wb_coeffs.map(|v| if v.is_finite() && v > 0.0 { v } else { 1.0 });
                    let white = wb_c.iter().copied().fold(f32::INFINITY, f32::min);
                    let data = pixels
                        .data
                        .par_iter()
                        .map(|p| {
                            prepared.apply_pixel([
                                (p[0] * wb_c[0]).min(white),
                                (p[1] * wb_c[1]).min(white),
                                (p[2] * wb_c[2]).min(white),
                            ])
                        })
                        .collect();
                    Intermediate::ThreeColor(rawler::pixarray::Color2D::new_with(data, pixels.width, pixels.height))
                }
                m @ Intermediate::Monochrome(_) => m,
            };
            white_balance::finish(&mut out, wb, mono)?;
            Ok(out)
        }
        RawColorProfileMode::Natural => {
            let mut out = match (natural_colour::dual_illuminant_cam_to_srgb(raw, wb), intermediate) {
                (Some(cam2srgb), Intermediate::ThreeColor(mut pixels)) => {
                    pixels.data.par_iter_mut().for_each(|p| {
                        let r = (cam2srgb[0][0] * f64::from(p[0]) + cam2srgb[0][1] * f64::from(p[1]) + cam2srgb[0][2] * f64::from(p[2])) as f32;
                        let g = (cam2srgb[1][0] * f64::from(p[0]) + cam2srgb[1][1] * f64::from(p[1]) + cam2srgb[1][2] * f64::from(p[2])) as f32;
                        let b = (cam2srgb[2][0] * f64::from(p[0]) + cam2srgb[2][1] * f64::from(p[1]) + cam2srgb[2][2] * f64::from(p[2])) as f32;
                        *p = [r, g, b];
                    });
                    Intermediate::ThreeColor(pixels)
                }
                (_, other) => crate::calibrate(raw, other),
            };
            white_balance::finish(&mut out, wb, mono)?;
            if profile.natural_strength > 0.0 || profile.highlight_rolloff > 0.0 {
                let s = profile.natural_strength;
                let r = profile.highlight_rolloff;
                if let Intermediate::ThreeColor(ref mut pixels) = out {
                    pixels.data.par_iter_mut().for_each(|p| *p = natural_colour::refine_pixel(*p, s, r));
                }
            }
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawler::imgop::develop::Intermediate;
    use rawler::pixarray::Color2D;

    #[test]
    fn default_profile_is_identity_and_validates_bounds() {
        let p = RawColorProfile::default();
        assert!(p.is_default());
        p.validate().unwrap();
        let bad = RawColorProfile { natural_strength: 1.5, ..Default::default() };
        assert!(bad.validate().is_err());
        let bad_roll = RawColorProfile { highlight_rolloff: -0.1, ..Default::default() };
        assert!(bad_roll.validate().is_err());
    }

    fn make_raw() -> RawImage {
        let mut cam = rawler::decoders::Camera::new();
        cam.color_matrix.insert(
            rawler::imgop::xyz::Illuminant::D65,
            vec![0.6, -0.15, -0.05, -0.4, 1.2, 0.2, -0.05, 0.15, 0.7],
        );
        RawImage::new(
            cam,
            rawler::pixarray::PixU16::new(2, 2),
            1,
            [1.0, 1.0, 1.0, f32::NAN],
            rawler::rawimage::RawPhotometricInterpretation::LinearRaw,
            Some(rawler::rawimage::BlackLevel::new(&[0u16], 1, 1, 1)),
            Some(rawler::rawimage::WhiteLevel::new(vec![65535])),
            false,
        )
    }

    #[test]
    fn default_and_empty_dcp_match_legacy_calibrate_and_natural_differs() {
        clear_dcp_bytes();
        let raw = make_raw();
        let pixels = vec![[0.42f32, 0.24, 0.17], [0.2, 0.5, 0.15], [0.1, 0.2, 0.6], [0.5, 0.5, 0.5]];
        let make_inter = || Intermediate::ThreeColor(Color2D::new_with(pixels.clone(), 2, 2));

        let mut legacy = crate::calibrate(&raw, make_inter());
        white_balance::finish(&mut legacy, RawWhiteBalance::default(), false).unwrap();

        let def = develop_color(&raw, make_inter(), RawWhiteBalance::default(), false, &RawColorProfile::default()).unwrap();
        let empty_dcp = RawColorProfile { mode: RawColorProfileMode::Dcp, ..Default::default() };
        let empty_out = develop_color(&raw, make_inter(), RawWhiteBalance::default(), false, &empty_dcp).unwrap();
        let natural = RawColorProfile { mode: RawColorProfileMode::Natural, natural_strength: 1.0, highlight_rolloff: 0.0, ..Default::default() };
        let nat_out = develop_color(&raw, make_inter(), RawWhiteBalance::default(), false, &natural).unwrap();

        let (Intermediate::ThreeColor(leg), Intermediate::ThreeColor(def), Intermediate::ThreeColor(emp), Intermediate::ThreeColor(nat)) =
            (legacy, def, empty_out, nat_out)
        else {
            panic!("expected ThreeColor");
        };
        assert_eq!(leg.data, def.data);
        assert_eq!(leg.data, emp.data);
        assert_ne!(leg.data[0], nat.data[0]);
        assert!(nat.data.iter().flatten().all(|v| v.is_finite()));
    }
}
