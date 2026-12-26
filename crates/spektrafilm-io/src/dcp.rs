//! Pure-Rust Adobe DNG Camera Profile (`.dcp`) parser and DNG 1.6 evaluator.
//!
//! `.dcp` files are TIFF-structured containers whose header magic is `0x4352`
//! (`"CR"` for Camera Raw) — standard `42` is also accepted. Evaluation runs
//! camera RGB → XYZ (D50) via `ForwardMatrix` (or Bradford-adapted inverse
//! `ColorMatrix`) → linear ProPhoto RGB (D50) → optional `HueSatMap` →
//! optional `LookTable` → optional `BaselineExposureOffset` → optional
//! `ProfileToneCurve` → Bradford D50→D65 → unclamped linear sRGB (D65).
//!
//! Zero external dependencies beyond `anyhow` and `rayon`.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{Context, Result, bail, ensure};
use rawler::RawImage;
use rawler::imgop::xyz::Illuminant;

use crate::{RawWhiteBalance, RawWhiteBalanceMode};

pub type Mat3 = [[f64; 3]; 3];

const IDENTITY: Mat3 = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];

// Standard TIFF/DNG tag numbers used by `.dcp` profiles.
const TAG_UNIQUE_CAMERA_MODEL: u16 = 0xC614;
const TAG_COLOR_MATRIX_1: u16 = 0xC621;
const TAG_COLOR_MATRIX_2: u16 = 0xC622;
const TAG_CALIBRATION_ILLUMINANT_1: u16 = 0xC65A;
const TAG_CALIBRATION_ILLUMINANT_2: u16 = 0xC65B;
const TAG_PROFILE_NAME: u16 = 0xC6F8;
const TAG_HUE_SAT_MAP_DIMS: u16 = 0xC6F9;
const TAG_HUE_SAT_MAP_DATA_1: u16 = 0xC6FA;
const TAG_HUE_SAT_MAP_DATA_2: u16 = 0xC6FB;
const TAG_PROFILE_TONE_CURVE: u16 = 0xC6FC;
const TAG_FORWARD_MATRIX_1: u16 = 0xC714;
const TAG_FORWARD_MATRIX_2: u16 = 0xC715;
const TAG_LOOK_TABLE_DIMS: u16 = 0xC725;
const TAG_LOOK_TABLE_DATA: u16 = 0xC726;
const TAG_HUE_SAT_MAP_ENCODING: u16 = 0xC7A3;
const TAG_LOOK_TABLE_ENCODING: u16 = 0xC7A4;
const TAG_BASELINE_EXPOSURE_OFFSET: u16 = 0xC7A5;

// D50 reference white (ICC/DNG PCS).
const D50_WHITE: [f64; 3] = [0.96422, 1.0, 0.82521];
// D65 reference white.
const D65_WHITE: [f64; 3] = [0.95047, 1.0, 1.08883];

// Bradford cone-response matrix and its inverse.
const BRADFORD: Mat3 = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];
const BRADFORD_INV: Mat3 = [
    [0.9869929055, -0.1470542564, 0.1599626517],
    [0.4323052697, 0.5183602715, 0.0492912282],
    [-0.0085286646, 0.0400428217, 0.9684866958],
];

// XYZ (D50) <-> linear ProPhoto RGB (ROMM RGB, D50).
const XYZ_D50_TO_PROPHOTO: Mat3 = [
    [1.3459433, -0.2556075, -0.0511118],
    [-0.5445989, 1.5081673, 0.0205351],
    [0.0, 0.0, 1.2118128],
];
const PROPHOTO_TO_XYZ_D50: Mat3 = [
    [0.7976749, 0.1351917, 0.0313534],
    [0.2880402, 0.7118741, 0.0000857],
    [0.0, 0.0, 0.8252100],
];

// XYZ (D65) -> linear sRGB (D65).
const XYZ_D65_TO_SRGB: Mat3 = [
    [3.2404542, -1.5371385, -0.4985314],
    [-0.9692660, 1.8760108, 0.0415560],
    [0.0556434, -0.2040259, 1.0572252],
];

// ProPhoto RGB (D50) -> Bradford D50->D65 -> linear sRGB (D65).
fn prophoto_d50_to_srgb_d65_matrix() -> Mat3 {
    mm(XYZ_D65_TO_SRGB, mm(bradford_adapt(D50_WHITE, D65_WHITE), PROPHOTO_TO_XYZ_D50))
}

#[derive(Clone, Debug)]
pub struct HueSatTable {
    pub hue_divs: usize,
    pub sat_divs: usize,
    pub val_divs: usize,
    /// Flat array of `[delta_hue_deg, sat_scale, val_scale]` triples ordered `[v][h][s]`.
    pub data: Vec<[f32; 3]>,
    /// `0` = linear, `1` = sRGB-encoded value axis.
    pub encoding: u32,
}

impl HueSatTable {
    fn validate(&self) -> Result<()> {
        ensure!(self.hue_divs >= 1 && self.sat_divs >= 1 && self.val_divs >= 1, "Invalid HueSat table dimensions");
        let expected = self
            .hue_divs
            .checked_mul(self.sat_divs)
            .and_then(|n| n.checked_mul(self.val_divs))
            .context("HueSat table dimensions overflow")?;
        ensure!(self.data.len() == expected, "HueSat table length {} does not match dims {}x{}x{}", self.data.len(), self.hue_divs, self.sat_divs, self.val_divs);
        Ok(())
    }

    fn lerp_table(a: &Self, b: &Self, g: f64) -> Option<Self> {
        if a.hue_divs != b.hue_divs || a.sat_divs != b.sat_divs || a.val_divs != b.val_divs || a.data.len() != b.data.len() {
            return None;
        }
        let g = g as f32;
        let inv = 1.0 - g;
        let data = a
            .data
            .iter()
            .zip(&b.data)
            .map(|(x, y)| [x[0] * g + y[0] * inv, x[1] * g + y[1] * inv, x[2] * g + y[2] * inv])
            .collect();
        Some(Self {
            hue_divs: a.hue_divs,
            sat_divs: a.sat_divs,
            val_divs: a.val_divs,
            data,
            encoding: a.encoding,
        })
    }

    /// Evaluate the HueSatMap/LookTable on a linear ProPhoto RGB pixel (DNG 1.6 §6).
    #[inline]
    pub fn apply(&self, rgb: [f64; 3]) -> [f64; 3] {
        if self.hue_divs == 0 || self.sat_divs == 0 || self.val_divs == 0 {
            return rgb;
        }
        // DNG 1.6: when encoding == 1 (sRGB), encode all three RGB channels
        // before converting to HSV (scaling down HDR values above 1.0 first),
        // then decode all three channels and restore the HDR scale afterwards.
        let hdr_scale = rgb[0].max(rgb[1]).max(rgb[2]).max(1.0);
        let working = if self.encoding == 1 {
            [
                srgb_encode_f64((rgb[0] / hdr_scale).max(0.0)),
                srgb_encode_f64((rgb[1] / hdr_scale).max(0.0)),
                srgb_encode_f64((rgb[2] / hdr_scale).max(0.0)),
            ]
        } else {
            rgb
        };
        let (mut h, mut s, v) = rgb_to_hsv(working);
        let (dh, ss, vs) = self.sample(h, s, v);
        h = (h + dh).rem_euclid(360.0);
        s = (s * ss).clamp(0.0, 1.0);
        let v_out = (v * vs).max(0.0);
        let out = hsv_to_rgb(h, s, v_out);
        if self.encoding == 1 {
            [
                srgb_decode_f64(out[0].max(0.0)) * hdr_scale,
                srgb_decode_f64(out[1].max(0.0)) * hdr_scale,
                srgb_decode_f64(out[2].max(0.0)) * hdr_scale,
            ]
        } else {
            out
        }
    }

    #[inline]
    fn sample(&self, h_deg: f64, s: f64, v: f64) -> (f64, f64, f64) {
        let hd = self.hue_divs;
        let sd = self.sat_divs;
        let vd = self.val_divs;

        let h_pos = (h_deg.rem_euclid(360.0) / 360.0) * (hd as f64);
        let h0 = (h_pos.floor() as usize) % hd;
        let h1 = (h0 + 1) % hd;
        let hf = h_pos - h_pos.floor();

        let (s0, s1, sf) = if sd <= 1 {
            (0, 0, 0.0)
        } else {
            let sp = s.clamp(0.0, 1.0) * ((sd - 1) as f64);
            let i0 = (sp.floor() as usize).min(sd - 1);
            let i1 = (i0 + 1).min(sd - 1);
            (i0, i1, sp - sp.floor())
        };

        let (v0, v1, vf) = if vd <= 1 {
            (0, 0, 0.0)
        } else {
            let vp = v.clamp(0.0, 1.0) * ((vd - 1) as f64);
            let i0 = (vp.floor() as usize).min(vd - 1);
            let i1 = (i0 + 1).min(vd - 1);
            (i0, i1, vp - vp.floor())
        };

        let at = |vi: usize, hi: usize, si: usize| -> [f32; 3] {
            self.data[(vi * hd + hi) * sd + si]
        };

        let lerp3 = |a: [f32; 3], b: [f32; 3], t: f64| -> [f64; 3] {
            let ti = 1.0 - t;
            [
                f64::from(a[0]) * ti + f64::from(b[0]) * t,
                f64::from(a[1]) * ti + f64::from(b[1]) * t,
                f64::from(a[2]) * ti + f64::from(b[2]) * t,
            ]
        };
        let lerpd = |a: [f64; 3], b: [f64; 3], t: f64| -> [f64; 3] {
            let ti = 1.0 - t;
            [a[0] * ti + b[0] * t, a[1] * ti + b[1] * t, a[2] * ti + b[2] * t]
        };

        let c00 = lerp3(at(v0, h0, s0), at(v0, h0, s1), sf);
        let c01 = lerp3(at(v0, h1, s0), at(v0, h1, s1), sf);
        let c10 = lerp3(at(v1, h0, s0), at(v1, h0, s1), sf);
        let c11 = lerp3(at(v1, h1, s0), at(v1, h1, s1), sf);

        let c0 = lerpd(c00, c01, hf);
        let c1 = lerpd(c10, c11, hf);
        let out = lerpd(c0, c1, vf);
        (out[0], out[1], out[2])
    }
}

/// Monotone Fritsch–Carlson cubic spline for `ProfileToneCurve`.
#[derive(Clone, Debug)]
pub struct ToneCurve {
    xs: Vec<f64>,
    ys: Vec<f64>,
    tangents: Vec<f64>,
}

impl ToneCurve {
    pub fn from_pairs(pairs: &[f32]) -> Result<Self> {
        ensure!(pairs.len() >= 4 && pairs.len() % 2 == 0, "ProfileToneCurve must contain at least 2 (x, y) pairs");
        let mut pts: Vec<(f64, f64)> = pairs
            .chunks_exact(2)
            .map(|c| (f64::from(c[0]), f64::from(c[1])))
            .filter(|(x, y)| x.is_finite() && y.is_finite())
            .collect();
        pts.sort_by(|a, b| a.0.total_cmp(&b.0));
        pts.dedup_by(|a, b| (a.0 - b.0).abs() < 1e-9);
        ensure!(pts.len() >= 2, "ProfileToneCurve requires at least 2 distinct points");

        let n = pts.len();
        let xs: Vec<f64> = pts.iter().map(|p| p.0).collect();
        let ys: Vec<f64> = pts.iter().map(|p| p.1).collect();
        let mut d = vec![0.0; n - 1];
        for i in 0..n - 1 {
            d[i] = (ys[i + 1] - ys[i]) / (xs[i + 1] - xs[i]).max(1e-12);
        }
        let mut m = vec![0.0; n];
        m[0] = d[0];
        m[n - 1] = d[n - 2];
        for i in 1..n - 1 {
            if d[i - 1] * d[i] <= 0.0 {
                m[i] = 0.0;
            } else {
                m[i] = 0.5 * (d[i - 1] + d[i]);
            }
        }
        // Fritsch–Carlson monotonicity clamp.
        for i in 0..n - 1 {
            if d[i].abs() < 1e-12 {
                m[i] = 0.0;
                m[i + 1] = 0.0;
            } else {
                let a = m[i] / d[i];
                let b = m[i + 1] / d[i];
                let s = a * a + b * b;
                if s > 9.0 {
                    let t = 3.0 / s.sqrt();
                    m[i] = t * a * d[i];
                    m[i + 1] = t * b * d[i];
                }
            }
        }
        Ok(Self { xs, ys, tangents: m })
    }

    #[inline]
    pub fn eval(&self, x: f64) -> f64 {
        let n = self.xs.len();
        if x <= self.xs[0] {
            return self.ys[0];
        }
        if x >= self.xs[n - 1] {
            // Smooth linear extension above 1.0 preserves highlight headroom.
            return self.ys[n - 1] + (x - self.xs[n - 1]);
        }
        let idx = match self.xs.binary_search_by(|v| v.total_cmp(&x)) {
            Ok(i) => return self.ys[i],
            Err(i) => (i - 1).min(n - 2),
        };
        let h = (self.xs[idx + 1] - self.xs[idx]).max(1e-12);
        let t = ((x - self.xs[idx]) / h).clamp(0.0, 1.0);
        let t2 = t * t;
        let t3 = t2 * t;
        let h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        let h10 = t3 - 2.0 * t2 + t;
        let h01 = -2.0 * t3 + 3.0 * t2;
        let h11 = t3 - t2;
        h00 * self.ys[idx] + h10 * h * self.tangents[idx] + h01 * self.ys[idx + 1] + h11 * h * self.tangents[idx + 1]
    }

    /// DNG/ACR hue-preserving tone curve application in linear ProPhoto RGB.
    #[inline]
    pub fn apply_hue_preserving(&self, rgb: [f64; 3]) -> [f64; 3] {
        let mut idx = [0usize, 1, 2];
        idx.sort_by(|&a, &b| rgb[a].total_cmp(&rgb[b]));
        let (lo, mid, hi) = (idx[0], idx[1], idx[2]);
        let r_lo = rgb[lo].max(0.0);
        let r_mid = rgb[mid].max(0.0);
        let r_hi = rgb[hi].max(0.0);
        let t_lo = self.eval(r_lo);
        let t_hi = self.eval(r_hi);
        let t_mid = if r_hi - r_lo > 1e-12 {
            t_lo + (t_hi - t_lo) * ((r_mid - r_lo) / (r_hi - r_lo))
        } else {
            t_lo
        };
        let mut out = [0.0; 3];
        out[lo] = t_lo;
        out[mid] = t_mid;
        out[hi] = t_hi;
        out
    }
}

/// Parsed Adobe DNG Camera Profile (`.dcp`).
#[derive(Clone, Debug)]
pub struct DcpProfile {
    pub profile_name: Option<String>,
    pub unique_camera_model: Option<String>,
    pub illuminant1: Illuminant,
    pub illuminant2: Option<Illuminant>,
    pub color_matrix1: Option<Mat3>,
    pub color_matrix2: Option<Mat3>,
    pub forward_matrix1: Option<Mat3>,
    pub forward_matrix2: Option<Mat3>,
    pub hue_sat_map1: Option<HueSatTable>,
    pub hue_sat_map2: Option<HueSatTable>,
    pub look_table: Option<HueSatTable>,
    pub tone_curve: Option<ToneCurve>,
    pub baseline_exposure_offset: f64,
}

/// Precomputed per-frame state for evaluating a [`DcpProfile`] fast across pixels.
#[derive(Clone, Debug)]
pub struct PreparedDcp {
    cam_to_prophoto: Mat3,
    prophoto_to_srgb: Mat3,
    hue_sat_map: Option<HueSatTable>,
    look_table: Option<HueSatTable>,
    tone_curve: Option<ToneCurve>,
    exposure_scale: f64,
    wb_gains: [f64; 3],
}

impl DcpProfile {
    pub fn from_file(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).with_context(|| format!("reading DCP profile: {}", path.display()))?;
        Self::from_bytes(&bytes).with_context(|| format!("parsing DCP profile: {}", path.display()))
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        ensure!(bytes.len() >= 8, "DCP file is too short");
        let little = match &bytes[0..2] {
            b"II" => true,
            b"MM" => false,
            _ => bail!("DCP file has invalid TIFF byte-order mark"),
        };
        let u16_at = |at: usize| -> Result<u16> {
            let b: [u8; 2] = bytes.get(at..at + 2).context("truncated DCP")?.try_into().unwrap();
            Ok(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
        };
        let u32_at = |at: usize| -> Result<u32> {
            let b: [u8; 4] = bytes.get(at..at + 4).context("truncated DCP")?.try_into().unwrap();
            Ok(if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
        };
        let magic = u16_at(2)?;
        ensure!(magic == 0x4352 || magic == 42, "Invalid DCP magic number: 0x{magic:04X} (expected 0x4352 or 0x002A)");

        let ifd_off = u32_at(4)? as usize;
        let count = u16_at(ifd_off)? as usize;
        ensure!(ifd_off + 2 + count * 12 <= bytes.len(), "DCP IFD extends past end of file");

        let mut tags: HashMap<u16, (u16, u32, usize)> = HashMap::with_capacity(count);
        for i in 0..count {
            let base = ifd_off + 2 + i * 12;
            let tag = u16_at(base)?;
            let typ = u16_at(base + 2)?;
            let cnt = u32_at(base + 4)?;
            tags.insert(tag, (typ, cnt, base + 8));
        }

        let reader = TiffValueReader { bytes, little, tags };
        let profile_name = reader.read_ascii(TAG_PROFILE_NAME);
        let unique_camera_model = reader.read_ascii(TAG_UNIQUE_CAMERA_MODEL);

        let illuminant1 = reader
            .read_u16(TAG_CALIBRATION_ILLUMINANT_1)
            .and_then(|v| Illuminant::try_from(v).ok())
            .filter(|&i| i != Illuminant::Unknown)
            .unwrap_or(Illuminant::D65);
        let illuminant2 = reader
            .read_u16(TAG_CALIBRATION_ILLUMINANT_2)
            .and_then(|v| Illuminant::try_from(v).ok())
            .filter(|&i| i != Illuminant::Unknown);

        let color_matrix1 = reader.read_mat3(TAG_COLOR_MATRIX_1)?;
        let color_matrix2 = reader.read_mat3(TAG_COLOR_MATRIX_2)?;
        let forward_matrix1 = reader.read_mat3(TAG_FORWARD_MATRIX_1)?;
        let forward_matrix2 = reader.read_mat3(TAG_FORWARD_MATRIX_2)?;

        ensure!(
            color_matrix1.is_some() || forward_matrix1.is_some(),
            "DCP profile must contain at least ColorMatrix1 or ForwardMatrix1"
        );

        let hs_dims = reader.read_u32_vec(TAG_HUE_SAT_MAP_DIMS);
        let hs_enc = reader.read_u32(TAG_HUE_SAT_MAP_ENCODING).unwrap_or(0);
        let read_hs = |data_tag: u16, dims: &Option<Vec<u32>>, enc: u32| -> Result<Option<HueSatTable>> {
            let (Some(d), Some(raw)) = (dims.as_ref(), reader.read_f32_vec(data_tag)?) else {
                return Ok(None);
            };
            if d.len() < 3 || raw.len() % 3 != 0 {
                return Ok(None);
            }
            let table = HueSatTable {
                hue_divs: d[0] as usize,
                sat_divs: d[1] as usize,
                val_divs: d[2] as usize,
                data: raw.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect(),
                encoding: enc,
            };
            table.validate()?;
            Ok(Some(table))
        };

        let hue_sat_map1 = read_hs(TAG_HUE_SAT_MAP_DATA_1, &hs_dims, hs_enc)?;
        let hue_sat_map2 = read_hs(TAG_HUE_SAT_MAP_DATA_2, &hs_dims, hs_enc)?;

        let lt_dims = reader.read_u32_vec(TAG_LOOK_TABLE_DIMS);
        let lt_enc = reader.read_u32(TAG_LOOK_TABLE_ENCODING).unwrap_or(0);
        let look_table = read_hs(TAG_LOOK_TABLE_DATA, &lt_dims, lt_enc)?;

        let tone_curve = match reader.read_f32_vec(TAG_PROFILE_TONE_CURVE)? {
            Some(vals) if vals.len() >= 4 => Some(ToneCurve::from_pairs(&vals)?),
            _ => None,
        };

        let baseline_exposure_offset = reader
            .read_f64_first(TAG_BASELINE_EXPOSURE_OFFSET)
            .filter(|v| v.is_finite())
            .unwrap_or(0.0);

        Ok(Self {
            profile_name,
            unique_camera_model,
            illuminant1,
            illuminant2,
            color_matrix1,
            color_matrix2,
            forward_matrix1,
            forward_matrix2,
            hue_sat_map1,
            hue_sat_map2,
            look_table,
            tone_curve,
            baseline_exposure_offset,
        })
    }

    /// Estimate the illuminant CCT (kelvin) and mired interpolation weight `g`
    /// (`1.0` = illuminant 1, `0.0` = illuminant 2).
    pub fn interpolation_weight(&self, raw: &RawImage, wb: RawWhiteBalance) -> (f64, f64) {
        let cct = match wb.mode {
            RawWhiteBalanceMode::Daylight => 6504.0,
            RawWhiteBalanceMode::Tungsten => 2850.0,
            RawWhiteBalanceMode::Custom => wb.temperature.clamp(1667.0, 25000.0),
            RawWhiteBalanceMode::AsShot => {
                let neutral = if raw.wb_coeffs[..3].iter().all(|v| v.is_finite() && *v > 0.0) {
                    [1.0 / f64::from(raw.wb_coeffs[0]), 1.0 / f64::from(raw.wb_coeffs[1]), 1.0 / f64::from(raw.wb_coeffs[2])]
                } else {
                    [1.0, 1.0, 1.0]
                };
                self.estimate_cct_from_neutral(neutral)
            }
        };
        let t1 = illuminant_cct(self.illuminant1);
        let g = match self.illuminant2 {
            Some(ill2) => {
                let t2 = illuminant_cct(ill2);
                let inv_t1 = 1e6 / t1;
                let inv_t2 = 1e6 / t2;
                let inv_t = 1e6 / cct.clamp(1667.0, 25000.0);
                if (inv_t1 - inv_t2).abs() < 1e-6 {
                    1.0
                } else {
                    ((inv_t - inv_t2) / (inv_t1 - inv_t2)).clamp(0.0, 1.0)
                }
            }
            None => 1.0,
        };
        (cct, g)
    }

    fn estimate_cct_from_neutral(&self, neutral: [f64; 3]) -> f64 {
        let (Some(cm1), Some(cm2)) = (self.color_matrix1, self.color_matrix2) else {
            return illuminant_cct(self.illuminant1);
        };
        let Some(ill2) = self.illuminant2 else {
            return illuminant_cct(self.illuminant1);
        };
        let t1 = illuminant_cct(self.illuminant1);
        let t2 = illuminant_cct(ill2);
        let inv_t1 = 1e6 / t1;
        let inv_t2 = 1e6 / t2;
        if (inv_t1 - inv_t2).abs() < 1e-6 {
            return t1;
        }
        let mut cct = 5000.0;
        for _ in 0..24 {
            let g = ((1e6 / cct - inv_t2) / (inv_t1 - inv_t2)).clamp(0.0, 1.0);
            let cm = lerp_mat3(cm1, cm2, g);
            let Some(cm_inv) = invert_mat3(cm) else {
                break;
            };
            let xyz = mv(cm_inv, neutral);
            let sum = xyz[0] + xyz[1] + xyz[2];
            if !sum.is_finite() || sum <= 1e-9 {
                break;
            }
            let next = xy_to_cct(xyz[0] / sum, xyz[1] / sum).clamp(1667.0, 25000.0);
            if (next - cct).abs() < 1.0 {
                cct = next;
                break;
            }
            cct = next;
        }
        cct
    }

    /// Precompute per-frame matrices and interpolated LUTs for fast pixel evaluation.
    pub fn prepare(
        &self,
        raw: &RawImage,
        wb: RawWhiteBalance,
        apply_look_table: bool,
        apply_tone_curve: bool,
    ) -> Result<PreparedDcp> {
        let (_cct, g) = self.interpolation_weight(raw, wb);
        let wb_gains = if raw.wb_coeffs[..3].iter().all(|v| v.is_finite() && *v > 0.0) {
            [f64::from(raw.wb_coeffs[0]), f64::from(raw.wb_coeffs[1]), f64::from(raw.wb_coeffs[2])]
        } else {
            [1.0, 1.0, 1.0]
        };

        // Build Camera (already white-balanced by rawler!) -> XYZ (D50).
        let cam_to_xyz_d50 = if let Some(fm1) = self.forward_matrix1 {
            let fm = match self.forward_matrix2 {
                Some(fm2) => lerp_mat3(fm1, fm2, g),
                None => fm1,
            };
            // ForwardMatrix maps *white-balanced* camera RGB (where neutral = 1,1,1) to XYZ D50.
            // rawler's demosaiced ThreeColor arrives pre-multiplied by raw.wb_coeffs,
            // so neutral is already [1, 1, 1].
            fm
        } else {
            let cm1 = self.color_matrix1.context("DCP missing both ForwardMatrix1 and ColorMatrix1")?;
            let cm = match self.color_matrix2 {
                Some(cm2) => lerp_mat3(cm1, cm2, g),
                None => cm1,
            };
            // Convert XYZ->camera into camera->XYZ D50 with neutral mapping to D50 white.
            let mut diag_wb = IDENTITY;
            for i in 0..3 {
                diag_wb[i][i] = 1.0 / wb_gains[i].max(1e-6);
            }
            let raw_cam_to_xyz = invert_mat3(cm).context("DCP ColorMatrix is singular")?;
            let unwb_to_xyz = mm(raw_cam_to_xyz, diag_wb);
            let white_xyz = mv(unwb_to_xyz, [1.0, 1.0, 1.0]);
            mm(bradford_adapt(white_xyz, D50_WHITE), unwb_to_xyz)
        };

        let cam_to_prophoto = mm(XYZ_D50_TO_PROPHOTO, cam_to_xyz_d50);
        let prophoto_to_srgb = prophoto_d50_to_srgb_d65_matrix();

        let hue_sat_map = match (&self.hue_sat_map1, &self.hue_sat_map2) {
            (Some(a), Some(b)) => HueSatTable::lerp_table(a, b, g).or_else(|| Some(a.clone())),
            (Some(a), None) => Some(a.clone()),
            (None, Some(b)) => Some(b.clone()),
            (None, None) => None,
        };
        let look_table = if apply_look_table { self.look_table.clone() } else { None };
        let tone_curve = if apply_tone_curve { self.tone_curve.clone() } else { None };
        let exposure_scale = 2.0f64.powf(self.baseline_exposure_offset);

        Ok(PreparedDcp {
            cam_to_prophoto,
            prophoto_to_srgb,
            hue_sat_map,
            look_table,
            tone_curve,
            exposure_scale,
            wb_gains,
        })
    }
}

impl PreparedDcp {
    /// Evaluate on a single demosaiced, white-balanced camera RGB pixel.
    #[inline]
    pub fn apply_pixel(&self, cam: [f32; 3]) -> [f32; 3] {
        let mut rgb = mv(self.cam_to_prophoto, [f64::from(cam[0]), f64::from(cam[1]), f64::from(cam[2])]);
        if let Some(hsm) = &self.hue_sat_map {
            rgb = hsm.apply(rgb);
        }
        if (self.exposure_scale - 1.0).abs() > 1e-9 {
            rgb = [rgb[0] * self.exposure_scale, rgb[1] * self.exposure_scale, rgb[2] * self.exposure_scale];
        }
        if let Some(lt) = &self.look_table {
            rgb = lt.apply(rgb);
        }
        if let Some(tc) = &self.tone_curve {
            rgb = tc.apply_hue_preserving(rgb);
        }
        let srgb = mv(self.prophoto_to_srgb, rgb);
        [srgb[0] as f32, srgb[1] as f32, srgb[2] as f32]
    }

    #[allow(dead_code)]
    pub fn wb_gains(&self) -> [f64; 3] {
        self.wb_gains
    }
}

/// Fast header-only read of a `.dcp` profile's `ProfileName` (falling back to filename stem).
pub fn read_profile_name(path: &Path) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    DcpProfile::from_bytes(&bytes).ok().and_then(|p| p.profile_name)
}

/// EXIF/DNG LightSource illuminant code to approximate CCT in kelvin.
pub fn illuminant_cct(ill: Illuminant) -> f64 {
    match ill {
        Illuminant::A | Illuminant::IsoStudioTungsten => 2856.0,
        Illuminant::Tungsten => 3200.0,
        Illuminant::WhiteFluorescent => 3450.0,
        Illuminant::CoolWhiteFluorescent => 4150.0,
        Illuminant::Fluorescent => 4200.0,
        Illuminant::DaylightWhiteFluorescent => 4600.0,
        Illuminant::B => 4874.0,
        Illuminant::D50 => 5003.0,
        Illuminant::D55 | Illuminant::Daylight | Illuminant::FineWeather | Illuminant::Flash => 5503.0,
        Illuminant::CloudyWeather => 6000.0,
        Illuminant::DaylightFluorescent => 6430.0,
        Illuminant::D65 => 6504.0,
        Illuminant::C => 6774.0,
        Illuminant::D75 | Illuminant::Shade => 7504.0,
        Illuminant::Unknown => 6504.0,
    }
}

/// McCamy/Hernandez-Andres approximation from CIE `(x, y)` to CCT (kelvin).
fn xy_to_cct(x: f64, y: f64) -> f64 {
    let n = (x - 0.3320) / (0.1858 - y).max(1e-6);
    449.0 * n.powi(3) + 3525.0 * n.powi(2) + 6823.3 * n + 5520.33
}

pub(crate) fn bradford_adapt(src_white: [f64; 3], dst_white: [f64; 3]) -> Mat3 {
    let s = mv(BRADFORD, src_white);
    let d = mv(BRADFORD, dst_white);
    let mut scale = IDENTITY;
    for i in 0..3 {
        scale[i][i] = if s[i].abs() > 1e-12 { d[i] / s[i] } else { 1.0 };
    }
    mm(BRADFORD_INV, mm(scale, BRADFORD))
}

#[inline]
pub(crate) fn mv(m: Mat3, v: [f64; 3]) -> [f64; 3] {
    [
        m[0][0] * v[0] + m[0][1] * v[1] + m[0][2] * v[2],
        m[1][0] * v[0] + m[1][1] * v[1] + m[1][2] * v[2],
        m[2][0] * v[0] + m[2][1] * v[1] + m[2][2] * v[2],
    ]
}

#[inline]
pub(crate) fn mm(a: Mat3, b: Mat3) -> Mat3 {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..3).map(|k| a[i][k] * b[k][j]).sum()))
}

#[inline]
pub(crate) fn lerp_mat3(a: Mat3, b: Mat3, g: f64) -> Mat3 {
    let inv = 1.0 - g;
    std::array::from_fn(|i| std::array::from_fn(|j| a[i][j] * g + b[i][j] * inv))
}

pub(crate) fn invert_mat3(m: Mat3) -> Option<Mat3> {
    let c: Mat3 = std::array::from_fn(|i| {
        std::array::from_fn(|j| {
            m[(i + 1) % 3][(j + 1) % 3] * m[(i + 2) % 3][(j + 2) % 3]
                - m[(i + 1) % 3][(j + 2) % 3] * m[(i + 2) % 3][(j + 1) % 3]
        })
    });
    let det: f64 = (0..3).map(|j| m[0][j] * c[0][j]).sum();
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    Some(std::array::from_fn(|i| std::array::from_fn(|j| c[j][i] / det)))
}

#[inline]
fn rgb_to_hsv(rgb: [f64; 3]) -> (f64, f64, f64) {
    let (r, g, b) = (rgb[0], rgb[1], rgb[2]);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let h = if delta <= 1e-12 {
        0.0
    } else if (max - r).abs() <= 1e-12 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() <= 1e-12 {
        60.0 * ((b - r) / delta + 2.0)
    } else {
        60.0 * ((r - g) / delta + 4.0)
    };
    let s = if max.abs() <= 1e-12 { 0.0 } else { (delta / max).clamp(0.0, 1.0) };
    (h, s, max)
}

#[inline]
fn hsv_to_rgb(h_deg: f64, s: f64, v: f64) -> [f64; 3] {
    if s <= 1e-12 {
        return [v, v, v];
    }
    let h = (h_deg.rem_euclid(360.0)) / 60.0;
    let i = h.floor() as i32;
    let f = h - h.floor();
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));
    match i.rem_euclid(6) {
        0 => [v, t, p],
        1 => [q, v, p],
        2 => [p, v, t],
        3 => [p, q, v],
        4 => [t, p, v],
        _ => [v, p, q],
    }
}

#[inline]
fn srgb_encode_f64(x: f64) -> f64 {
    if x <= 0.0031308 { x * 12.92 } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

#[inline]
fn srgb_decode_f64(x: f64) -> f64 {
    if x <= 0.04045 { x / 12.92 } else { ((x + 0.055) / 1.055).powf(2.4) }
}

struct TiffValueReader<'a> {
    bytes: &'a [u8],
    little: bool,
    tags: HashMap<u16, (u16, u32, usize)>,
}

impl<'a> TiffValueReader<'a> {
    fn type_size(typ: u16) -> Option<usize> {
        match typ {
            1 | 2 | 6 | 7 => Some(1),
            3 | 8 => Some(2),
            4 | 9 | 11 => Some(4),
            5 | 10 | 12 => Some(8),
            _ => None,
        }
    }

    fn slice_for(&self, tag: u16) -> Option<(u16, u32, &'a [u8])> {
        let &(typ, count, vo_pos) = self.tags.get(&tag)?;
        let sz = Self::type_size(typ)?;
        let total = sz.checked_mul(count as usize)?;
        let start = if total <= 4 {
            vo_pos
        } else {
            let b: [u8; 4] = self.bytes.get(vo_pos..vo_pos + 4)?.try_into().ok()?;
            (if self.little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) }) as usize
        };
        let slice = self.bytes.get(start..start.checked_add(total)?)?;
        Some((typ, count, slice))
    }

    fn u16_from(&self, b: &[u8]) -> u16 {
        let arr: [u8; 2] = b[..2].try_into().unwrap();
        if self.little { u16::from_le_bytes(arr) } else { u16::from_be_bytes(arr) }
    }

    fn i32_from(&self, b: &[u8]) -> i32 {
        let arr: [u8; 4] = b[..4].try_into().unwrap();
        if self.little { i32::from_le_bytes(arr) } else { i32::from_be_bytes(arr) }
    }

    fn u32_from(&self, b: &[u8]) -> u32 {
        let arr: [u8; 4] = b[..4].try_into().unwrap();
        if self.little { u32::from_le_bytes(arr) } else { u32::from_be_bytes(arr) }
    }

    fn f32_from(&self, b: &[u8]) -> f32 {
        let arr: [u8; 4] = b[..4].try_into().unwrap();
        if self.little { f32::from_le_bytes(arr) } else { f32::from_be_bytes(arr) }
    }

    fn f64_from(&self, b: &[u8]) -> f64 {
        let arr: [u8; 8] = b[..8].try_into().unwrap();
        if self.little { f64::from_le_bytes(arr) } else { f64::from_be_bytes(arr) }
    }

    fn read_ascii(&self, tag: u16) -> Option<String> {
        let (typ, _, s) = self.slice_for(tag)?;
        if typ != 2 {
            return None;
        }
        let end = s.iter().position(|&b| b == 0).unwrap_or(s.len());
        let text = String::from_utf8_lossy(&s[..end]).trim().to_string();
        (!text.is_empty()).then_some(text)
    }

    fn read_u16(&self, tag: u16) -> Option<u16> {
        let (typ, cnt, s) = self.slice_for(tag)?;
        if cnt < 1 {
            return None;
        }
        match typ {
            3 if s.len() >= 2 => Some(self.u16_from(s)),
            4 if s.len() >= 4 => Some(self.u32_from(s) as u16),
            _ => None,
        }
    }

    fn read_u32(&self, tag: u16) -> Option<u32> {
        let (typ, cnt, s) = self.slice_for(tag)?;
        if cnt < 1 {
            return None;
        }
        match typ {
            3 if s.len() >= 2 => Some(u32::from(self.u16_from(s))),
            4 if s.len() >= 4 => Some(self.u32_from(s)),
            _ => None,
        }
    }

    fn read_u32_vec(&self, tag: u16) -> Option<Vec<u32>> {
        let (typ, cnt, s) = self.slice_for(tag)?;
        let n = cnt as usize;
        match typ {
            3 => Some((0..n).map(|i| u32::from(self.u16_from(&s[i * 2..]))).collect()),
            4 => Some((0..n).map(|i| self.u32_from(&s[i * 4..])).collect()),
            _ => None,
        }
    }

    fn read_f32_vec(&self, tag: u16) -> Result<Option<Vec<f32>>> {
        let Some((typ, cnt, s)) = self.slice_for(tag) else {
            return Ok(None);
        };
        let n = cnt as usize;
        let out = match typ {
            11 => (0..n).map(|i| self.f32_from(&s[i * 4..])).collect(),
            12 => (0..n).map(|i| self.f64_from(&s[i * 8..]) as f32).collect(),
            10 => (0..n)
                .map(|i| {
                    let num = f64::from(self.i32_from(&s[i * 8..]));
                    let den = f64::from(self.i32_from(&s[i * 8 + 4..]));
                    if den.abs() > 1e-12 { (num / den) as f32 } else { 0.0 }
                })
                .collect(),
            5 => (0..n)
                .map(|i| {
                    let num = f64::from(self.u32_from(&s[i * 8..]));
                    let den = f64::from(self.u32_from(&s[i * 8 + 4..]));
                    if den.abs() > 1e-12 { (num / den) as f32 } else { 0.0 }
                })
                .collect(),
            _ => bail!("Unsupported float/rational TIFF type {typ} for tag 0x{tag:04X}"),
        };
        Ok(Some(out))
    }

    fn read_f64_first(&self, tag: u16) -> Option<f64> {
        let (typ, cnt, s) = self.slice_for(tag)?;
        if cnt < 1 {
            return None;
        }
        match typ {
            10 if s.len() >= 8 => {
                let num = f64::from(self.i32_from(s));
                let den = f64::from(self.i32_from(&s[4..]));
                (den.abs() > 1e-12).then_some(num / den)
            }
            5 if s.len() >= 8 => {
                let num = f64::from(self.u32_from(s));
                let den = f64::from(self.u32_from(&s[4..]));
                (den.abs() > 1e-12).then_some(num / den)
            }
            11 if s.len() >= 4 => Some(f64::from(self.f32_from(s))),
            12 if s.len() >= 8 => Some(self.f64_from(s)),
            _ => None,
        }
    }

    fn read_mat3(&self, tag: u16) -> Result<Option<Mat3>> {
        let Some(vals) = self.read_f32_vec(tag)? else {
            return Ok(None);
        };
        if vals.len() != 9 || vals.iter().any(|v| !v.is_finite()) || vals.iter().all(|&v| v == 0.0) {
            return Ok(None);
        }
        Ok(Some(std::array::from_fn(|i| std::array::from_fn(|j| f64::from(vals[i * 3 + j])))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build_synthetic_dcp(little: bool, magic: u16, include_look: bool, include_curve: bool) -> Vec<u8> {
        let mut buf = Vec::new();
        buf.extend_from_slice(if little { b"II" } else { b"MM" });
        let u16b = |v: u16| if little { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() };
        let u32b = |v: u32| if little { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() };
        let i32b = |v: i32| if little { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() };
        let f32b = |v: f32| if little { v.to_le_bytes().to_vec() } else { v.to_be_bytes().to_vec() };

        buf.extend(u16b(magic));
        buf.extend(u32b(8));

        let append = |buf: &mut Vec<u8>, data: &[u8]| -> u32 {
            if buf.len() % 2 == 1 {
                buf.push(0);
            }
            let off = buf.len() as u32;
            buf.extend_from_slice(data);
            off
        };

        let name = b"Test Natural DCP\0";
        let name_off = append(&mut buf, name);

        let mut sr = |vals: &[(i32, i32)]| -> u32 {
            let mut d = Vec::new();
            for &(n, den) in vals {
                d.extend(i32b(n));
                d.extend(i32b(den));
            }
            append(&mut buf, &d)
        };
        let cm1_off = sr(&[
            (6000, 10000), (-1500, 10000), (-500, 10000),
            (-4000, 10000), (12000, 10000), (2000, 10000),
            (-500, 10000), (1500, 10000), (7000, 10000),
        ]);
        let fm_identity_d50_off = sr(&[
            (9642, 10000), (0, 10000), (0, 10000),
            (0, 10000), (10000, 10000), (0, 10000),
            (0, 10000), (0, 10000), (8252, 10000),
        ]);

        let mut entries: Vec<(u16, u16, u32, [u8; 4])> = vec![
            (TAG_PROFILE_NAME, 2, name.len() as u32, u32b(name_off).try_into().unwrap()),
            (TAG_CALIBRATION_ILLUMINANT_1, 3, 1, {
                let mut v = [0u8; 4];
                v[..2].copy_from_slice(&u16b(21)); // D65
                v
            }),
            (TAG_CALIBRATION_ILLUMINANT_2, 3, 1, {
                let mut v = [0u8; 4];
                v[..2].copy_from_slice(&u16b(17)); // A
                v
            }),
            (TAG_COLOR_MATRIX_1, 10, 9, u32b(cm1_off).try_into().unwrap()),
            (TAG_COLOR_MATRIX_2, 10, 9, u32b(cm1_off).try_into().unwrap()),
            (TAG_FORWARD_MATRIX_1, 10, 9, u32b(fm_identity_d50_off).try_into().unwrap()),
            (TAG_FORWARD_MATRIX_2, 10, 9, u32b(fm_identity_d50_off).try_into().unwrap()),
        ];

        if include_look {
            let dims: Vec<u8> = [2u32, 2, 1].iter().flat_map(|&v| u32b(v)).collect();
            let dims_off = append(&mut buf, &dims);
            // Boost saturation by 1.25x everywhere, leave hue/val unchanged.
            let mut lut = Vec::new();
            for _ in 0..4 {
                for f in [0.0f32, 1.25, 1.0] {
                    lut.extend(f32b(f));
                }
            }
            let lut_off = append(&mut buf, &lut);
            entries.push((TAG_LOOK_TABLE_DIMS, 4, 3, u32b(dims_off).try_into().unwrap()));
            entries.push((TAG_LOOK_TABLE_DATA, 11, 12, u32b(lut_off).try_into().unwrap()));
        }

        if include_curve {
            let mut curve = Vec::new();
            for f in [0.0f32, 0.0, 0.25, 0.18, 0.5, 0.55, 1.0, 1.0] {
                curve.extend(f32b(f));
            }
            let curve_off = append(&mut buf, &curve);
            entries.push((TAG_PROFILE_TONE_CURVE, 11, 8, u32b(curve_off).try_into().unwrap()));
        }

        entries.sort_by_key(|e| e.0);
        let ifd_off = buf.len() as u32;
        buf[4..8].copy_from_slice(&u32b(ifd_off));
        buf.extend(u16b(entries.len() as u16));
        for (tag, typ, cnt, val) in entries {
            buf.extend(u16b(tag));
            buf.extend(u16b(typ));
            buf.extend(u32b(cnt));
            buf.extend_from_slice(&val);
        }
        buf.extend(u32b(0));
        buf
    }

    #[test]
    fn parses_dcp_magic_cr_and_tiff_in_both_endians() {
        for little in [true, false] {
            for magic in [0x4352u16, 42u16] {
                let bytes = build_synthetic_dcp(little, magic, true, true);
                let p = DcpProfile::from_bytes(&bytes).expect("parse dcp");
                assert_eq!(p.profile_name.as_deref(), Some("Test Natural DCP"));
                assert_eq!(p.illuminant1, Illuminant::D65);
                assert_eq!(p.illuminant2, Some(Illuminant::A));
                assert!(p.forward_matrix1.is_some());
                assert!(p.look_table.is_some());
                assert!(p.tone_curve.is_some());
            }
        }
    }

    #[test]
    fn rejects_bad_magic_and_preserves_neutral_white() {
        let bad = build_synthetic_dcp(true, 0x1234, false, false);
        assert!(DcpProfile::from_bytes(&bad).is_err());

        let bytes = build_synthetic_dcp(true, 0x4352, false, false);
        let p = DcpProfile::from_bytes(&bytes).unwrap();
        let raw = rawler::RawImage::new(
            rawler::decoders::Camera::new(),
            rawler::pixarray::PixU16::new(2, 2),
            1,
            [1.0, 1.0, 1.0, f32::NAN],
            rawler::rawimage::RawPhotometricInterpretation::LinearRaw,
            Some(rawler::rawimage::BlackLevel::new(&[0u16], 1, 1, 1)),
            Some(rawler::rawimage::WhiteLevel::new(vec![65535])),
            false,
        );
        let prep = p.prepare(&raw, RawWhiteBalance::default(), true, false).unwrap();
        let out = prep.apply_pixel([0.5, 0.5, 0.5]);
        for c in out {
            assert!((c - 0.5).abs() < 2e-3, "neutral shifted: {:?}", out);
        }
    }

    #[test]
    fn look_table_and_tone_curve_flags_take_effect() {
        let bytes = build_synthetic_dcp(true, 0x4352, true, true);
        let p = DcpProfile::from_bytes(&bytes).unwrap();
        let raw = rawler::RawImage::new(
            rawler::decoders::Camera::new(),
            rawler::pixarray::PixU16::new(2, 2),
            1,
            [1.0, 1.0, 1.0, f32::NAN],
            rawler::rawimage::RawPhotometricInterpretation::LinearRaw,
            Some(rawler::rawimage::BlackLevel::new(&[0u16], 1, 1, 1)),
            Some(rawler::rawimage::WhiteLevel::new(vec![65535])),
            false,
        );
        let base = p.prepare(&raw, RawWhiteBalance::default(), false, false).unwrap();
        let with_look = p.prepare(&raw, RawWhiteBalance::default(), true, false).unwrap();
        let with_curve = p.prepare(&raw, RawWhiteBalance::default(), false, true).unwrap();

        let px = [0.4f32, 0.2, 0.1];
        let a = base.apply_pixel(px);
        let b = with_look.apply_pixel(px);
        let c = with_curve.apply_pixel(px);
        assert!((a[0] - b[0]).abs() > 1e-3 || (a[2] - b[2]).abs() > 1e-3, "look table had no effect");
        assert!((a[1] - c[1]).abs() > 1e-3, "tone curve had no effect");
    }
}
