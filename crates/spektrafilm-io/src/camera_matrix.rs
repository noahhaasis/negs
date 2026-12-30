//! Dual-illuminant RAW camera-to-sRGB calibration (Adobe DNG Specification,
//! Chapter 6: "Mapping Camera Color Space to CIE XYZ Space").
//!
//! When a RAW carries two or more calibration illuminants (e.g. `A` and `D65`
//! from rawler's camera definitions or dual-illuminant DNG `ColorMatrix1/2`),
//! we iteratively solve the scene whitepoint from the active white-balance
//! coefficients, interpolate the XYZ-to-camera matrix linearly in mireds, and
//! Bradford-adapt the scene whitepoint to D65 before converting to linear sRGB.

use rawler::{RawImage, imgop::xyz::Illuminant};

use crate::white_balance::{analog_balance, try_inverse, von_kries};

/// Daylight-first preference order so `A`/`D50` cameras (e.g. Leica) do not
/// select illuminant `A` for daylight calibration.
pub(crate) const DAYLIGHT_ILLUMINANTS: [Illuminant; 9] = [
    Illuminant::D65,
    Illuminant::D55,
    Illuminant::D50,
    Illuminant::D75,
    Illuminant::Daylight,
    Illuminant::Flash,
    Illuminant::C,
    Illuminant::B,
    Illuminant::A,
];

type CameraMatrices = ([[f32; 3]; 4], [[f32; 4]; 3]);

struct Slot {
    cct: f64,
    matrix: [[f64; 3]; 4],
}

/// Dual-illuminant linear sRGB (D65) ↔ white-balanced camera RGB matrices, or
/// `None` when the RAW lacks 2+ distinct-CCT calibration matrices or valid WB.
pub(crate) fn dual_illuminant(raw: &RawImage) -> Option<CameraMatrices> {
    let (channels, mut slots) = calibration_slots(raw)?;
    if !raw.wb_coeffs[..channels].iter().all(|&v| v.is_finite() && v > 0.0) {
        return None;
    }

    // DNG spec: camera neutral = AnalogBalance · ColorMatrix · XYZ white.
    let ab_tag = u16::from(rawler::tags::DngTag::AnalogBalance);
    let ab = analog_balance(raw.dng_tags.get(&ab_tag), channels);
    for slot in &mut slots {
        for (row, &s) in slot.matrix[..channels].iter_mut().zip(&ab) {
            *row = row.map(|v| v * s);
        }
    }

    // 1. Solve scene whitepoint and interpolated XYZ -> camera matrix.
    let neutral: [f64; 4] =
        std::array::from_fn(|c| if c < channels { 1.0 / f64::from(raw.wb_coeffs[c]) } else { 0.0 });
    let white = neutral_to_xy(&slots, channels, neutral)?;
    let xyz2cam = interpolate_matrix(&slots, xy_temperature(white), channels);
    let pinv = pseudo_inverse(&xyz2cam, channels)?;

    // Derive scene white XYZ directly from `pinv · neutral` so white-balanced
    // neutral `[1, 1, 1]` always maps to exact D65 white even on tight iterations.
    let white_xyz = mv(&pinv, neutral);
    if !white_xyz.iter().all(|v| v.is_finite()) || white_xyz[1] <= 0.0 {
        return None;
    }
    let white_xyz = white_xyz.map(|v| v / white_xyz[1]);
    let d65_xyz = mv(&SRGB_TO_XYZ_D65_F64, [1.0; 3]);
    let ca = von_kries(BRADFORD, white_xyz, d65_xyz)?;
    let ca_inv = von_kries(BRADFORD, d65_xyz, white_xyz)?;

    // 2. White-balanced camera RGB -> scene XYZ -> D65 XYZ -> linear sRGB.
    let mut cam_to_xyz = mm(&ca, &pinv);
    for row in &mut cam_to_xyz {
        row.iter_mut().zip(neutral).for_each(|(v, n)| *v *= n);
    }
    let y_white: f64 = cam_to_xyz[1][..channels].iter().sum();
    if !y_white.is_finite() || y_white <= 0.0 {
        return None;
    }
    let scale = y_white / d65_xyz[1];
    cam_to_xyz = cam_to_xyz.map(|row| row.map(|v| v / scale));
    let cam2rgb = mm(&try_inverse(SRGB_TO_XYZ_D65_F64)?, &cam_to_xyz);

    // 3. Linear sRGB (D65) -> scene XYZ -> white-balanced camera RGB (row-normalised).
    let mut rgb2cam = mm(&mm(&xyz2cam, &ca_inv), &SRGB_TO_XYZ_D65_F64);
    for row in &mut rgb2cam[..channels] {
        let sum: f64 = row.iter().sum();
        if !sum.is_finite() || sum.abs() <= 1e-12 {
            return None;
        }
        *row = row.map(|v| v / sum);
    }
    rgb2cam[channels..].fill([0.0; 3]);

    if !cam2rgb.as_flattened().iter().all(|v| v.is_finite())
        || !rgb2cam.as_flattened().iter().all(|v| v.is_finite())
    {
        return None;
    }
    Some((rgb2cam.map(|r| r.map(|v| v as f32)), cam2rgb.map(|r| r.map(|v| v as f32))))
}

/// Interpolated XYZ-to-camera matrix at 6504 K for dual-illuminant RAWs.
pub(crate) fn daylight_matrix(raw: &RawImage) -> Option<Vec<f32>> {
    let (channels, slots) = calibration_slots(raw)?;
    let m = interpolate_matrix(&slots, 6504.0, channels);
    Some(m[..channels].iter().flatten().map(|&v| v as f32).collect())
}

/// Collect at least two distinct-CCT calibration matrices sorted by CCT,
/// each scaled so D50 maps to a largest camera value of 1.0 (as in the DNG SDK).
fn calibration_slots(raw: &RawImage) -> Option<(usize, Vec<Slot>)> {
    let mut entries: Vec<_> = raw
        .color_matrix
        .iter()
        .filter_map(|(&illu, mat)| {
            let (cct, prio) = illuminant_cct(illu)?;
            let channels = matches!(mat.len(), 9 | 12).then_some(mat.len() / 3)?;
            (mat.iter().all(|v| v.is_finite()) && mat.iter().any(|&v| v != 0.0))
                .then_some((cct, prio, u16::from(illu), channels, mat))
        })
        .collect();
    if entries.len() < 2 {
        return None;
    }
    let channels = if entries.iter().filter(|e| e.3 == 3).count() >= 2 { 3 } else { 4 };
    entries.retain(|e| e.3 == channels);
    entries.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));

    let mut slots = Vec::with_capacity(entries.len());
    for (cct, _, _, _, mat) in entries {
        if slots.last().is_some_and(|prev: &Slot| (prev.cct - cct).abs() < 1.0) {
            continue;
        }
        let mut m = [[0.0f64; 3]; 4];
        for (dst, &row) in m[..channels].iter_mut().zip(mat.as_chunks::<3>().0) {
            *dst = row.map(f64::from);
        }
        let max = mv(&m, D50_XYZ)[..channels]
            .iter()
            .copied()
            .fold(f64::NEG_INFINITY, f64::max);
        if !max.is_finite() || max <= 0.0 {
            continue;
        }
        for row in &mut m[..channels] {
            *row = row.map(|v| v / max);
        }
        slots.push(Slot { cct, matrix: m });
    }
    (slots.len() >= 2).then_some((channels, slots))
}

/// Iteratively solve the scene whitepoint `xy` for camera `neutral` (DNG Ch. 6).
fn neutral_to_xy(slots: &[Slot], channels: usize, neutral: [f64; 4]) -> Option<[f64; 2]> {
    let mut white = D50_XY;
    for _ in 0..30 {
        let xyz2cam = interpolate_matrix(slots, xy_temperature(white), channels);
        let xyz = mv(&pseudo_inverse(&xyz2cam, channels)?, neutral);
        let sum = xyz[0] + xyz[1] + xyz[2];
        if !sum.is_finite() || sum <= 0.0 || xyz[1] <= 0.0 {
            return None;
        }
        let next = [xyz[0] / sum, xyz[1] / sum];
        let converged = (next[0] - white[0]).abs() + (next[1] - white[1]).abs() < 1e-7;
        white = next;
        if converged {
            break;
        }
    }
    (white[0].is_finite() && white[1].is_finite() && white[1] > 0.0).then_some(white)
}

/// Correlated colour temperature of CIE `xy` chromaticity via Robertson's method.
fn xy_temperature([x, y]: [f64; 2]) -> f64 {
    let denom = 1.5 - x + 6.0 * y;
    if !denom.is_finite() || denom.abs() < 1e-12 {
        return 5000.0;
    }
    let (u, v) = (2.0 * x / denom, 3.0 * y / denom);
    let dist = |[_, lu, lv, slope]: [f64; 4]| ((v - lv) - (u - lu) * slope) / (1.0 + slope * slope).sqrt();
    let mut last_dt = dist(ROBERTSON[0]);
    for (i, &row) in ROBERTSON.iter().enumerate().skip(1) {
        let dt = dist(row);
        if dt <= 0.0 || i == ROBERTSON.len() - 1 {
            let f = if last_dt <= 0.0 {
                1.0
            } else {
                let clamped = dt.min(0.0);
                -clamped / (last_dt - clamped)
            };
            let mired = (ROBERTSON[i - 1][0] * f + row[0] * (1.0 - f)).max(1e-6);
            return 1.0e6 / mired;
        }
        last_dt = dt;
    }
    unreachable!()
}

/// Interpolate linearly in inverse temperature (mireds), clamping outside range.
fn interpolate_matrix(slots: &[Slot], cct: f64, channels: usize) -> [[f64; 3]; 4] {
    if cct <= slots[0].cct {
        return slots[0].matrix;
    }
    let last = &slots[slots.len() - 1];
    if cct >= last.cct {
        return last.matrix;
    }
    let pair = slots
        .windows(2)
        .find(|w| cct <= w[1].cct)
        .unwrap_or(&slots[slots.len() - 2..]);
    let (low, high) = (&pair[0], &pair[1]);
    let g = ((1.0 / cct - 1.0 / high.cct) / (1.0 / low.cct - 1.0 / high.cct)).clamp(0.0, 1.0);
    std::array::from_fn(|c| {
        if c < channels {
            std::array::from_fn(|j| low.matrix[c][j] * g + high.matrix[c][j] * (1.0 - g))
        } else {
            [0.0; 3]
        }
    })
}

/// DNG SDK `LightSourceToColorTemperature` mapping: `(cct_kelvin, tie_priority)`
/// with canonical CIE standard illuminants (`0`) preferred over aliases (`1`).
fn illuminant_cct(illuminant: Illuminant) -> Option<(f64, u8)> {
    match illuminant {
        Illuminant::A => Some((2850.0, 0)),
        Illuminant::Tungsten => Some((2850.0, 1)),
        Illuminant::IsoStudioTungsten => Some((3200.0, 1)),
        Illuminant::WhiteFluorescent => Some((3525.0, 1)),
        Illuminant::CoolWhiteFluorescent | Illuminant::Fluorescent => Some((4150.0, 1)),
        Illuminant::D50 => Some((5000.0, 0)),
        Illuminant::DaylightWhiteFluorescent => Some((5050.0, 1)),
        Illuminant::D55 => Some((5500.0, 0)),
        Illuminant::Daylight | Illuminant::FineWeather | Illuminant::Flash | Illuminant::B => {
            Some((5500.0, 1))
        }
        Illuminant::DaylightFluorescent => Some((6400.0, 1)),
        Illuminant::D65 => Some((6500.0, 0)),
        Illuminant::C | Illuminant::CloudyWeather => Some((6500.0, 1)),
        Illuminant::D75 => Some((7500.0, 0)),
        Illuminant::Shade => Some((7500.0, 1)),
        Illuminant::Unknown => None,
    }
}

const D50_XY: [f64; 2] = [0.34567, 0.35850];
const D50_XYZ: [f64; 3] = [0.96422, 1.0, 0.82521];
const BRADFORD: [[f64; 3]; 3] = [
    [0.8951, 0.2664, -0.1614],
    [-0.7502, 1.7135, 0.0367],
    [0.0389, -0.0685, 1.0296],
];
/// Wyszecki & Stiles / DNG SDK isotemperature lines: `[mired, u, v, slope]`.
const ROBERTSON: [[f64; 4]; 31] = [
    [0.0, 0.18006, 0.26352, -0.24341],
    [10.0, 0.18066, 0.26589, -0.25479],
    [20.0, 0.18133, 0.26846, -0.26876],
    [30.0, 0.18208, 0.27119, -0.28539],
    [40.0, 0.18293, 0.27407, -0.30470],
    [50.0, 0.18388, 0.27709, -0.32675],
    [60.0, 0.18494, 0.28021, -0.35156],
    [70.0, 0.18611, 0.28342, -0.37915],
    [80.0, 0.18740, 0.28668, -0.40955],
    [90.0, 0.18880, 0.28997, -0.44278],
    [100.0, 0.19032, 0.29326, -0.47888],
    [125.0, 0.19462, 0.30141, -0.58204],
    [150.0, 0.19962, 0.30921, -0.70471],
    [175.0, 0.20525, 0.31647, -0.84901],
    [200.0, 0.21142, 0.32312, -1.0182],
    [225.0, 0.21807, 0.32909, -1.2168],
    [250.0, 0.22511, 0.33439, -1.4512],
    [275.0, 0.23247, 0.33904, -1.7298],
    [300.0, 0.24010, 0.34308, -2.0637],
    [325.0, 0.24792, 0.34655, -2.4681],
    [350.0, 0.25591, 0.34951, -2.9641],
    [375.0, 0.26400, 0.35200, -3.5814],
    [400.0, 0.27218, 0.35407, -4.3633],
    [425.0, 0.28039, 0.35577, -5.3762],
    [450.0, 0.28863, 0.35714, -6.7262],
    [475.0, 0.29685, 0.35823, -8.5955],
    [500.0, 0.30505, 0.35907, -11.324],
    [525.0, 0.31320, 0.35968, -15.628],
    [550.0, 0.32129, 0.36011, -23.325],
    [575.0, 0.32931, 0.36038, -40.770],
    [600.0, 0.33724, 0.36051, -116.45],
];

#[allow(clippy::excessive_precision)]
const SRGB_TO_XYZ_D65_F64: [[f64; 3]; 3] = [
    [0.4124564, 0.3575761, 0.1804375],
    [0.2126729, 0.7151522, 0.0721750],
    [0.0193339, 0.1191920, 0.9503041],
];

fn mv<const M: usize, const N: usize>(m: &[[f64; N]; M], v: [f64; N]) -> [f64; M] {
    std::array::from_fn(|i| (0..N).map(|j| m[i][j] * v[j]).sum())
}

fn mm<const M: usize, const K: usize, const N: usize>(
    a: &[[f64; K]; M],
    b: &[[f64; N]; K],
) -> [[f64; N]; M] {
    std::array::from_fn(|i| std::array::from_fn(|j| (0..K).map(|k| a[i][k] * b[k][j]).sum()))
}

/// Moore–Penrose pseudo-inverse `(A^T A)^-1 A^T` for a 3- or 4-row matrix.
fn pseudo_inverse(a: &[[f64; 3]; 4], channels: usize) -> Option<[[f64; 4]; 3]> {
    let ata: [[f64; 3]; 3] = std::array::from_fn(|i| {
        std::array::from_fn(|j| a[..channels].iter().map(|row| row[i] * row[j]).sum())
    });
    let ata_inv = try_inverse(ata)?;
    Some(std::array::from_fn(|i| {
        std::array::from_fn(|c| {
            if c < channels {
                (0..3).map(|j| ata_inv[i][j] * a[c][j]).sum()
            } else {
                0.0
            }
        })
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rawler::{
        decoders::Camera,
        formats::tiff::{Rational, Value},
        pixarray::PixU16,
        rawimage::{BlackLevel, RawPhotometricInterpretation, WhiteLevel},
        tags::DngTag,
    };

    const SYNTH_A: [f32; 9] = [1.20, -0.65, 0.05, -0.40, 1.20, 0.22, -0.02, 0.08, 0.70];
    const SYNTH_D65: [f32; 9] = [0.95, -0.35, -0.08, -0.40, 1.20, 0.22, -0.02, 0.12, 0.56];
    const LEICA_A: [f32; 9] = [1.2587, -0.5232, -0.1496, -0.361, 1.0841, 0.0277, -0.0911, 0.1674, 0.207];
    const LEICA_D50: [f32; 9] = [0.8389, -0.3198, -0.1019, -0.3834, 1.0222, 0.0661, -0.1122, 0.19, 0.3415];

    fn make_raw(matrices: &[(Illuminant, &[f32])], wb: [f32; 4]) -> RawImage {
        let mut camera = Camera::new();
        for &(illu, mat) in matrices {
            camera.color_matrix.insert(illu, mat.to_vec());
        }
        RawImage::new(
            camera,
            PixU16::new_with(vec![0; 12], 6, 2),
            3,
            wb,
            RawPhotometricInterpretation::LinearRaw,
            Some(BlackLevel::zero(1, 1, 3)),
            Some(WhiteLevel::new_bits(16, 3)),
            false,
        )
    }

    fn dual_fixture(wb: [f32; 4]) -> RawImage {
        make_raw(&[(Illuminant::A, &SYNTH_A), (Illuminant::D65, &SYNTH_D65)], wb)
    }

    fn max_diff(a: &[[f32; 4]; 3], b: &[[f32; 4]; 3]) -> f32 {
        a.as_flattened()
            .iter()
            .zip(b.as_flattened())
            .map(|(x, y)| (x - y).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn dng_sdk_whitepoint_and_daylight_preference() {
        // Adobe DNG SDK 1.7.1 reference vector (A + D50).
        let neutral = [0.5526174, 1.0, 0.589183, 0.0];
        let raw = make_raw(
            &[(Illuminant::A, &LEICA_A), (Illuminant::D50, &LEICA_D50)],
            [1.0 / neutral[0] as f32, 1.0, 1.0 / neutral[2] as f32, 1.0],
        );
        let (channels, slots) = calibration_slots(&raw).unwrap();
        let white = neutral_to_xy(&slots, channels, neutral).unwrap();
        assert!((white[0] - 0.32767).abs() < 1e-4 && (white[1] - 0.33667).abs() < 1e-4, "{white:?}");

        // Daylight WB on an A + D50 camera must select D50, not A.
        let day = daylight_matrix(&raw).unwrap();
        assert!((day[0] / day[4] - LEICA_D50[0] / LEICA_D50[4]).abs() < 1e-4, "{day:?}");
    }

    #[test]
    fn dual_illuminant_interpolates_and_preserves_neutral() {
        // Illuminant A camera neutral (slot 3 NaN, as on Bayer RAWs).
        let m_a: [[f64; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| f64::from(SYNTH_A[i * 3 + j])));
        let n_a = mv(&m_a, [1.09850, 1.0, 0.35585]);
        let wb_a = [(n_a[1] / n_a[0]) as f32, 1.0, (n_a[1] / n_a[2]) as f32, f32::NAN];

        let (rgb2cam, cam2rgb) = crate::camera_matrices(&dual_fixture(wb_a));
        let (_, cam2rgb_d65) = crate::camera_matrices(&make_raw(&[(Illuminant::D65, &SYNTH_D65)], wb_a));

        for i in 0..3 {
            assert!((cam2rgb[i][..3].iter().sum::<f32>() - 1.0).abs() < 1e-5);
            assert_eq!(cam2rgb[i][3], 0.0);
            assert!((rgb2cam[i].iter().sum::<f32>() - 1.0).abs() < 1e-5);
            for (j, want) in (0..3).map(|j| (j, f32::from(u8::from(i == j)))) {
                let prod: f32 = (0..3).map(|k| cam2rgb[i][k] * rgb2cam[k][j]).sum();
                assert!((prod - want).abs() < 1e-5, "({i},{j}) {prod} != {want}");
            }
        }
        assert!(max_diff(&cam2rgb, &cam2rgb_d65) > 0.10);

        // Intermediate WB interpolates strictly between A and D65.
        let wb_mid = [1.4, 1.0, 2.3, 1.0];
        let (_, c_mid) = crate::camera_matrices(&dual_fixture(wb_mid));
        let (_, c_d65) = crate::camera_matrices(&make_raw(&[(Illuminant::D65, &SYNTH_D65)], wb_mid));
        assert!(max_diff(&c_mid, &cam2rgb) > 0.03 && max_diff(&c_mid, &c_d65) > 0.03);
    }

    #[test]
    fn analog_balance_and_unnormalized_slots_cancel_out() {
        let (wb, ab) = ([1.4f32, 1.0, 2.3, 1.0], [2.0f64, 1.0, 0.5]);
        let mut balanced = dual_fixture([(wb[0] as f64 / ab[0]) as f32, 1.0, (wb[2] as f64 / ab[2]) as f32, 1.0]);
        balanced.add_dng_tag(
            DngTag::AnalogBalance,
            Value::Rational(ab.iter().map(|&v| Rational::new_f64(v, 1000)).collect()),
        );
        let scaled_a = SYNTH_A.map(|v| v * 2.5);
        let unnorm = make_raw(&[(Illuminant::A, &scaled_a), (Illuminant::D65, &SYNTH_D65)], wb);

        let (_, c_plain) = crate::camera_matrices(&dual_fixture(wb));
        assert!(max_diff(&c_plain, &crate::camera_matrices(&balanced).1) < 1e-5);
        assert!(max_diff(&c_plain, &crate::camera_matrices(&unnorm).1) < 1e-5);
    }

    #[test]
    fn missing_wb_fallback_and_four_channel_neutral() {
        let no_wb = dual_fixture([f32::NAN; 4]);
        assert!(dual_illuminant(&no_wb).is_none());
        assert_eq!(crate::camera_matrices(&no_wb), crate::camera_matrices(&make_raw(&[(Illuminant::D65, &SYNTH_D65)], [f32::NAN; 4])));

        let a4 = [SYNTH_A.as_slice(), &[-0.2, 0.9, 0.25]].concat();
        let d65_4 = [SYNTH_D65.as_slice(), &[-0.25, 0.95, 0.2]].concat();
        let (rgb2cam, cam2rgb) = crate::camera_matrices(&make_raw(&[(Illuminant::A, &a4), (Illuminant::D65, &d65_4)], [1.4, 1.0, 2.3, 1.1]));
        assert!(cam2rgb.iter().all(|r| (r.iter().sum::<f32>() - 1.0).abs() < 1e-5));
        assert!(rgb2cam.iter().all(|r| (r.iter().sum::<f32>() - 1.0).abs() < 1e-5));
    }
}
