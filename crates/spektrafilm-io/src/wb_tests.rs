//! End-to-end RAW loading tests use a generated linear DNG: no proprietary
//! camera fixture, download, or GPU is required.
use super::*;
use rawler::{
    RawImage,
    decoders::Camera,
    dng::{CropMode, DngCompression, DngPhotometricConversion, writer::DngWriter},
    imgop::{
        develop::{ProcessingStep, RawDevelop},
        xyz::Illuminant,
    },
    pixarray::PixU16,
    rawimage::{BlackLevel, RawPhotometricInterpretation, WhiteLevel},
};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicU64, Ordering},
};

struct TempFile(PathBuf);
impl TempFile {
    fn new(ext: &str) -> Self {
        static SEQUENCE: AtomicU64 = AtomicU64::new(0);
        Self(std::env::temp_dir().join(format!(
            "spektrafilm-wb-{}-{}.{}",
            std::process::id(),
            SEQUENCE.fetch_add(1, Ordering::Relaxed),
            ext
        )))
    }
}
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn raw_fixture() -> RawImage {
    let mut camera = Camera::new();
    camera.clean_make = "Spektrafilm".into();
    camera.clean_model = "WB test".into();
    camera.color_matrix.insert(
        Illuminant::D65,
        vec![0.5, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.75],
    );
    RawImage::new(
        camera,
        PixU16::new_with([6000, 9000, 7000].repeat(12), 12, 3),
        3,
        [2.2, 1.0, 1.4, 1.0],
        RawPhotometricInterpretation::LinearRaw,
        Some(BlackLevel::zero(1, 1, 3)),
        Some(WhiteLevel::new_bits(16, 3)),
        false,
    )
}

fn write_fixture() -> TempFile {
    write_dng(&raw_fixture(), None)
}

fn write_dng(raw: &RawImage, analog_balance: Option<[f64; 3]>) -> TempFile {
    let file = TempFile::new("DNG");
    let mut writer = DngWriter::new(std::fs::File::create(&file.0).unwrap(), [1, 4, 0, 0]).unwrap();
    writer.load_base_tags(raw).unwrap();
    if let Some(balance) = analog_balance {
        let balance = balance.map(|v| rawler::formats::tiff::Rational::new_f64(v, 1000));
        writer
            .root_ifd_mut()
            .add_tag(rawler::tags::DngTag::AnalogBalance, &balance[..]);
    }
    writer
        .root_ifd_mut()
        .add_tag(rawler::tags::TiffCommonTag::Orientation, 6_u16);
    let mut frame = writer.subframe_on_root(0);
    frame
        .raw_image(
            raw,
            CropMode::None,
            DngCompression::Uncompressed,
            DngPhotometricConversion::Original,
            1,
        )
        .unwrap();
    frame.finalize().unwrap();
    writer.close().unwrap();
    file
}

#[test]
fn unsupported_tiny_dng_falls_through_to_rawler_with_orientation_intact() {
    let file = write_fixture();
    let options = raw::RawDecodeOptions::default();
    let automatic = raw::decode_raw(&file.0, options, raw::RawDecoderPreference::Auto).unwrap();
    let portable = raw::decode_raw(&file.0, options, raw::RawDecoderPreference::Rawler).unwrap();
    assert_eq!(automatic.decoder, "rawler");
    assert_eq!(automatic.decoder_version, None);
    assert_eq!((automatic.image.width, automatic.image.height), (3, 4));
    assert_eq!(automatic.image.data, portable.image.data);
}

#[test]
fn selection_reloads_raw_and_export_json_reproduces_preview_pixels() {
    let file = write_fixture();
    let default = load_image(&file.0, Formats::Any).unwrap();
    assert_eq!((default.width, default.height), (3, 4)); // EXIF remains applied

    // Independent old loading path: decode, default develop minus gamma.
    let src = rawler::rawsource::RawSource::new(&file.0).unwrap();
    let raw = rawler::decode(&src, &Default::default()).unwrap();
    let mut dev = RawDevelop::default();
    dev.steps.retain(|s| *s != ProcessingStep::SRgb);
    let old = intermediate_to_image_buf(dev.develop_intermediate(&raw).unwrap()).oriented(6);
    assert_eq!(default.data, old.data);

    for mode in RawWhiteBalanceMode::ALL {
        let wb = RawWhiteBalance {
            mode,
            temperature: 3200.0,
            tint: 0.85,
        };
        let preview = load_image_with_wb(&file.0, Formats::Any, wb).unwrap();
        let export_wb = serde_json::from_str(&serde_json::to_string(&wb).unwrap()).unwrap();
        let export = load_image_with_wb(&file.0, Formats::TiffPngRaw, export_wb).unwrap();
        assert_eq!(preview.data, export.data, "{mode:?}");
        assert_eq!(
            (preview.width, preview.height),
            (export.width, export.height)
        );
        if mode == RawWhiteBalanceMode::AsShot {
            assert_eq!(preview.data, default.data);
        } else {
            assert_ne!(
                preview.data, default.data,
                "{mode:?} must affect input pixels"
            );
        }
        assert!(preview.data.iter().all(|v| v.is_finite() && *v >= 0.0));
    }
    // Switching back doesn't compound the previous correction.
    assert_eq!(load_raw(&file.0).unwrap().data, default.data);
    let daylight = load_raw_with_wb(
        &file.0,
        RawWhiteBalance {
            mode: RawWhiteBalanceMode::Daylight,
            ..Default::default()
        },
    )
    .unwrap();
    let custom_daylight = load_raw_with_wb(
        &file.0,
        RawWhiteBalance {
            mode: RawWhiteBalanceMode::Custom,
            temperature: 6504.0,
            tint: 1.0,
        },
    )
    .unwrap();
    assert_eq!(daylight.data, custom_daylight.data);
}

/// The browser's routes (`spektrafilm-wasm` decode/load and the opt-in
/// bounded decode) develop RAW bytes, not paths: they must apply the same
/// shared WB as the path loaders, mode by mode, and validate it.
#[test]
fn byte_loaders_apply_the_same_wb_as_path_loaders() {
    let file = write_fixture();
    let bytes = std::fs::read(&file.0).unwrap();
    let wbs = RawWhiteBalanceMode::ALL.map(|mode| RawWhiteBalance { mode, temperature: 3200.0, tint: 0.85 });
    for wb in wbs {
        let path = load_raw_with_wb(&file.0, wb).unwrap();
        assert_eq!(load_raw_bytes(&bytes, wb).unwrap().data, path.data, "{:?}", wb.mode);
        let (unoriented, orientation) = load_raw_bytes_unoriented(&bytes, wb).unwrap();
        assert_eq!(orientation, 6);
        assert_eq!(unoriented.oriented(orientation).data, path.data, "{:?}", wb.mode);
        for mode in [bounded::Mode::LargeBayer, bounded::Mode::ForceBayer] {
            match bounded::load_raw_bytes_kept(&bytes, wb, LensCorrection::default(), 0, 1e9, mode) {
                Ok(kept) => assert_eq!(kept.image.oriented(kept.orientation).data, path.data, "{:?} {mode:?}", wb.mode),
                // The linear fixture isn't a Bayer mosaic: forcing the banded
                // developer refuses it rather than ignoring the WB.
                Err(e) => assert!(matches!(mode, bounded::Mode::ForceBayer), "{e:#}"),
            }
        }
    }
    let [as_shot, daylight, tungsten, custom] = wbs.map(|wb| load_raw_bytes(&bytes, wb).unwrap().data);
    assert_ne!(daylight, as_shot);
    assert_ne!(tungsten, daylight);
    assert_ne!(custom, daylight);
    let custom_daylight = RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 6504.0, tint: 1.0 };
    assert_eq!(load_raw_bytes(&bytes, custom_daylight).unwrap().data, daylight);
    assert_eq!(load_raw_bytes(&bytes, RawWhiteBalance::default()).unwrap().data, as_shot);
    let invalid = RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 1000.0, tint: 1.0 };
    for error in [
        load_raw_bytes(&bytes, invalid).unwrap_err(),
        load_raw_bytes_unoriented(&bytes, invalid).unwrap_err(),
        bounded::load_raw_bytes_kept(&bytes, invalid, LensCorrection::default(), 0, 1e9, bounded::Mode::LargeBayer).err().unwrap(),
    ] {
        assert!(format!("{error:#}").contains("temperature must be between 1667 and 25000 K"), "{error:#}");
    }
    // Inactive custom values are kept but not validated or applied.
    let inactive = RawWhiteBalance { mode: RawWhiteBalanceMode::Daylight, temperature: f64::NAN, tint: -1.0 };
    assert_eq!(load_raw_bytes(&bytes, inactive).unwrap().data, daylight);
}

/// Issue #31: iPhone 18 ProRAW stores values already scaled by AnalogBalance
/// (AsShotNeutral 1, 1, 1). A WB worked out from ColorMatrix must take that
/// scaling out, or it applies it twice (a strong magenta cast). The same
/// scene stored pre-balanced develops like the unbalanced one, in every mode,
/// with the iPhone's own (non-diagonal) D65 matrix.
#[test]
fn daylight_undoes_analog_balance() {
    let iphone_d65 = vec![0.9964, -0.4368, -0.0925, -0.3132, 1.1573, 0.1753, -0.0161, 0.1066, 0.4823];
    let balance = [2.0, 1.0, 0.5];
    let mut plain = raw_fixture();
    plain.camera.color_matrix.insert(Illuminant::D65, iphone_d65.clone());
    plain.color_matrix.insert(Illuminant::D65, iphone_d65);
    let mut balanced = plain.clone();
    balanced.data = rawler::rawimage::RawImageData::Integer([12000, 9000, 3500].repeat(12));
    balanced.wb_coeffs = [1.1, 1.0, 2.8, 1.0];
    let plain = write_dng(&plain, None);
    let balanced = write_dng(&balanced, Some(balance));
    let bytes = std::fs::read(&balanced.0).unwrap();
    for mode in RawWhiteBalanceMode::ALL {
        let wb = RawWhiteBalance { mode, temperature: 3200.0, tint: 0.85 };
        let expected = load_raw_with_wb(&plain.0, wb).unwrap().data;
        for actual in [load_raw_with_wb(&balanced.0, wb).unwrap().data, load_raw_bytes(&bytes, wb).unwrap().data] {
            assert_eq!(actual.len(), expected.len());
            for (a, e) in actual.iter().zip(&expected) {
                assert!((a - e).abs() <= 1e-5 * e.abs().max(1.0), "{mode:?}: {a} != {e}");
            }
        }
    }
}

/// Dual-illuminant DNGs (A + D65) interpolate their calibration matrix for
/// As-shot tungsten WB rather than always calibrating with D65, while keeping
/// non-AsShot deferred-WB parity bit-identical.
#[test]
fn dual_illuminant_dng_interpolates_for_tungsten_as_shot() {
    let mat_a = vec![1.20, -0.65, 0.05, -0.40, 1.20, 0.22, -0.02, 0.08, 0.70];
    let mat_d65 = vec![0.95, -0.35, -0.08, -0.40, 1.20, 0.22, -0.02, 0.12, 0.56];
    let decode = |path: &std::path::Path, wb, defer| {
        let opts = raw::RawDecodeOptions { white_balance: wb, defer_wb_adjustment: defer, ..Default::default() };
        raw::decode_raw(path, opts, raw::RawDecoderPreference::Rawler).unwrap()
    };

    let mut d65_only = raw_fixture();
    d65_only.camera.color_matrix.clear();
    d65_only.camera.color_matrix.insert(Illuminant::D65, mat_d65);
    d65_only.color_matrix = d65_only.camera.color_matrix.clone();
    d65_only.wb_coeffs = [1.3, 1.0, 2.7, 1.0];

    let mut dual = d65_only.clone();
    dual.camera.color_matrix.insert(Illuminant::A, mat_a.clone());
    dual.color_matrix.insert(Illuminant::A, mat_a);

    let (d65_file, dual_file) = (write_dng(&d65_only, None), write_dng(&dual, None));
    assert_ne!(
        decode(&dual_file.0, RawWhiteBalance::default(), false).image.data,
        decode(&d65_file.0, RawWhiteBalance::default(), false).image.data,
        "dual-illuminant tungsten As-shot must not ignore Illuminant::A"
    );

    let wb = RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 3200.0, tint: 0.9 };
    let direct = decode(&dual_file.0, wb, false);
    let deferred = decode(&dual_file.0, wb, true);
    assert_eq!(deferred.wb_base, RawWbBase::D65Unadjusted);
    assert_eq!(applied_wb_image(&deferred.image, &wb_adjustment_matrix(wb).unwrap()).data, direct.image.data);
}

#[test]
fn as_shot_keeps_coefficients_and_missing_metadata_fallback() {
    let mut raw = raw_fixture();
    for coeffs in [[2.2, 1.0, 1.4, 1.0], [f32::NAN; 4]] {
        raw.wb_coeffs = coeffs;
        white_balance::prepare(&mut raw, RawWhiteBalance::default()).unwrap();
        assert_eq!(raw.wb_coeffs.map(f32::to_bits), coeffs.map(f32::to_bits));
    }
    raw.color_matrix.clear();
    assert!(white_balance::prepare(&mut raw, RawWhiteBalance::default()).is_ok());
    assert!(
        white_balance::prepare(
            &mut raw,
            RawWhiteBalance {
                mode: RawWhiteBalanceMode::Daylight,
                ..Default::default()
            }
        )
        .is_err()
    );
}

#[test]
fn non_raw_ignores_wb_including_inapplicable_custom_values() {
    for ext in ["png", "tiff"] {
        let file = TempFile::new(ext);
        image::RgbImage::from_pixel(2, 3, image::Rgb([120, 90, 30]))
            .save(&file.0)
            .unwrap();
        let baseline = load_image(&file.0, Formats::Any).unwrap();
        let wb = RawWhiteBalance {
            mode: RawWhiteBalanceMode::Custom,
            temperature: f64::NAN,
            tint: -1.0,
        };
        assert_eq!(
            baseline.data,
            load_image_with_wb(&file.0, Formats::TiffPngRaw, wb)
                .unwrap()
                .data
        );
    }
}

#[test]
fn monochrome_is_not_tinted() {
    let mut raw = raw_fixture();
    raw.photometric = RawPhotometricInterpretation::BlackIsZero;
    raw.color_matrix.clear();
    let wb = RawWhiteBalance {
        mode: RawWhiteBalanceMode::Custom,
        temperature: 2850.0,
        tint: 0.5,
    };
    white_balance::prepare(&mut raw, wb).unwrap();
    assert!(white_balance::is_monochrome(&raw));
    raw.photometric = RawPhotometricInterpretation::LinearRaw;
    raw.cpp = 1; // Leica monochrome DNG layout
    assert!(white_balance::is_monochrome(&raw));
    white_balance::prepare(&mut raw, wb).unwrap();
    let mut image = rawler::imgop::develop::Intermediate::Monochrome(
        rawler::pixarray::PixF32::new_with(vec![0.2], 1, 1),
    );
    white_balance::finish(&mut image, wb, true).unwrap();
    assert_eq!(
        intermediate_to_image_buf(image).data,
        vec![from_f32(0.2); 3]
    );
}

/// Supply an OS path-list to exercise real decoder/camera matrices without
/// bundling large proprietary fixtures.
#[test]
#[ignore = "requires local camera RAW files in SPEKTRAFILM_TEST_RAWS"]
fn camera_raw_smoke() {
    let paths = std::env::var_os("SPEKTRAFILM_TEST_RAWS").expect("set SPEKTRAFILM_TEST_RAWS");
    for path in std::env::split_paths(&paths) {
        let baseline = load_raw(&path).unwrap();
        for mode in RawWhiteBalanceMode::ALL {
            let wb = RawWhiteBalance {
                mode,
                temperature: 3200.0,
                tint: 0.85,
            };
            let image = load_raw_with_wb(&path, wb).unwrap();
            assert_eq!(
                (image.width, image.height),
                (baseline.width, baseline.height)
            );
            // Colours outside sRGB arrive as negative coordinates on purpose
            // (raw/apple.rs keeps the decode unclamped for the spectral model).
            // A wrong white balance raises their share (Tungsten on a daylight
            // Z 6 frame: 12 %); only a broken decode makes them the majority.
            assert!(image.data.iter().all(|v| v.is_finite()));
            let negative = image.data.iter().filter(|v| **v < 0.0).count();
            let negative_share = negative as f64 / image.data.len() as f64;
            assert!(
                negative_share < 0.25,
                "{}: {mode:?}: {:.1} % negative",
                path.display(),
                100.0 * negative_share
            );
            if mode == RawWhiteBalanceMode::AsShot {
                assert_eq!(image.data, baseline.data);
            }
            eprintln!(
                "{}: {mode:?}, {}x{}, {:.2} % negative, OK",
                path.display(),
                image.width,
                image.height,
                100.0 * negative_share
            );
        }
    }
}

/// An X-Trans DNG, 72 × 72 pixels of a varying mosaic.
fn write_xtrans_fixture() -> TempFile {
    let mut camera = Camera::new();
    camera.clean_make = "Spektrafilm".into();
    camera.clean_model = "X-Trans test".into();
    camera.cfa = rawler::cfa::CFA::new("GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG");
    camera.color_matrix.insert(Illuminant::D65, vec![0.5, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.75]);
    let (width, height) = (72, 72);
    let data = (0..width * height).map(|i| (2000 + (i * 7919) % 50000) as u16).collect();
    let raw = RawImage::new(
        camera.clone(),
        PixU16::new_with(data, width, height),
        1,
        [2.2, 1.0, 1.4, 1.0],
        RawPhotometricInterpretation::Cfa(rawler::rawimage::CFAConfig::new_from_camera(&camera)),
        Some(BlackLevel::zero(1, 1, 1)),
        Some(WhiteLevel::new_bits(16, 1)),
        false,
    );
    let file = TempFile::new("DNG");
    let mut writer = DngWriter::new(std::fs::File::create(&file.0).unwrap(), [1, 4, 0, 0]).unwrap();
    writer.load_base_tags(&raw).unwrap();
    let mut frame = writer.subframe_on_root(0);
    frame
        .raw_image(&raw, CropMode::None, DngCompression::Uncompressed, DngPhotometricConversion::Original, 1)
        .unwrap();
    frame.finalize().unwrap();
    writer.close().unwrap();
    file
}

/// X-Trans develops with Markesteijn unless the byte loader's caller asks
/// for bilinear (the web's reduced copy of a large sensor), which it asks
/// knowing the whole sensor's pixel count.
#[test]
fn xtrans_demosaic_is_markesteijn_unless_asked() {
    let file = write_xtrans_fixture();
    let bytes = std::fs::read(&file.0).unwrap();
    let (default, _) = load_raw_bytes_unoriented(&bytes, RawWhiteBalance::default()).unwrap();
    let mut asked = 0;
    let (markesteijn, _, _) = load_raw_bytes_unoriented_with(&bytes, RawWhiteBalance::default(), LensCorrection::default(), |pixels| {
        asked = pixels;
        XTransDemosaic::Markesteijn
    })
    .unwrap();
    assert_eq!(asked, 72 * 72);
    assert_eq!(markesteijn.data, default.data);
    assert_eq!(load_raw_bytes(&bytes, RawWhiteBalance::default()).unwrap().data, default.data);
    let (bilinear, _, _) = load_raw_bytes_unoriented_with(&bytes, RawWhiteBalance::default(), LensCorrection::default(), |_| XTransDemosaic::Bilinear).unwrap();
    assert_eq!((bilinear.width, bilinear.height), (default.width, default.height));
    assert_ne!(bilinear.data, default.data);

    // The same develop with rawler's own two demosaics, directly.
    let raw = rawler::decode(&rawler::rawsource::RawSource::new_from_slice(&bytes), &Default::default()).unwrap();
    let rgb = |xtrans| match (RawDevelop { xtrans, ..RawDevelop::default() }).develop_intermediate(&raw).unwrap() {
        rawler::imgop::develop::Intermediate::ThreeColor(rgb) => rgb.data,
        _ => panic!("not RGB"),
    };
    assert_ne!(rgb(XTransDemosaic::Markesteijn), rgb(XTransDemosaic::Bilinear));
    assert_eq!(rgb(XTransDemosaic::Markesteijn), rgb(XTransDemosaic::default()));
}

fn write_bayer_dng_fixture(clipped: bool) -> TempFile {
    let mut camera = Camera::new();
    camera.clean_make = "Spektrafilm".into();
    camera.clean_model = if clipped { "Clipped Bayer" } else { "Unclipped Bayer" }.into();
    camera.cfa = rawler::cfa::CFA::new("RGGB");
    camera.color_matrix.insert(Illuminant::D65, vec![0.55, 0.05, -0.02, -0.03, 1.0, 0.04, 0.01, -0.05, 0.78]);
    let (width, height) = (96, 64);
    let data: Vec<u16> = (0..width * height)
        .map(|i| {
            let (x, y) = (i % width, i / width);
            if clipped && x >= 32 && x < 64 && y >= 16 && y < 48 {
                65535
            } else {
                (2000 + (i * 7919) % 30000) as u16
            }
        })
        .collect();
    let raw = RawImage::new(
        camera.clone(),
        PixU16::new_with(data, width, height),
        1,
        [2.1, 1.0, 1.5, 1.0],
        RawPhotometricInterpretation::Cfa(rawler::rawimage::CFAConfig::new_from_camera(&camera)),
        Some(BlackLevel::zero(1, 1, 1)),
        Some(WhiteLevel::new_bits(16, 1)),
        false,
    );
    let file = TempFile::new("DNG");
    let mut writer = DngWriter::new(std::fs::File::create(&file.0).unwrap(), [1, 4, 0, 0]).unwrap();
    writer.load_base_tags(&raw).unwrap();
    let mut frame = writer.subframe_on_root(0);
    frame
        .raw_image(&raw, CropMode::None, DngCompression::Uncompressed, DngPhotometricConversion::Original, 1)
        .unwrap();
    frame.finalize().unwrap();
    writer.close().unwrap();
    file
}

fn write_monochrome_dng_fixture() -> TempFile {
    let mut camera = Camera::new();
    camera.clean_make = "Spektrafilm".into();
    camera.clean_model = "Mono test".into();
    let (width, height) = (64, 48);
    let data: Vec<u16> = (0..width * height)
        .map(|i| (1000 + (i * 4093) % 50000) as u16)
        .collect();
    let raw = RawImage::new(
        camera,
        PixU16::new_with(data, width, height),
        1,
        [1.0, 1.0, 1.0, 1.0],
        RawPhotometricInterpretation::LinearRaw,
        Some(BlackLevel::zero(1, 1, 1)),
        Some(WhiteLevel::new_bits(16, 1)),
        false,
    );
    let file = TempFile::new("DNG");
    let mut writer = DngWriter::new(std::fs::File::create(&file.0).unwrap(), [1, 4, 0, 0]).unwrap();
    writer.load_base_tags(&raw).unwrap();
    let mut frame = writer.subframe_on_root(0);
    frame
        .raw_image(&raw, CropMode::None, DngCompression::Uncompressed, DngPhotometricConversion::Original, 1)
        .unwrap();
    frame.finalize().unwrap();
    writer.close().unwrap();
    file
}

/// Proves rawler's deferred-WB classification and bit-identity on the three
/// critical sensor cases: unclipped Bayer (reusable D65), blown-highlight Bayer
/// (must fall back to Fixed because `highlights::correction` uses temperature/tint),
/// and monochrome (reusable across all modes including As Shot).
#[test]
fn deferred_wb_rawler_special_cases_are_bit_identical() {
    use crate::raw::{RawDecodeOptions, RawDecoderPreference, decode_raw};
    let unclipped = write_bayer_dng_fixture(false);
    let clipped = write_bayer_dng_fixture(true);
    let mono = write_monochrome_dng_fixture();

    let wbs = [
        RawWhiteBalance::default(),
        RawWhiteBalance { mode: RawWhiteBalanceMode::Daylight, temperature: 5500.0, tint: 1.0 },
        RawWhiteBalance { mode: RawWhiteBalanceMode::Tungsten, temperature: 5500.0, tint: 1.0 },
        RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 2500.0, tint: 0.72 },
        RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 10000.0, tint: 1.35 },
    ];

    // 1. Unclipped Bayer: non-AsShot defers to D65Unadjusted and matches bit-for-bit.
    let mut d65_base = None;
    for wb in wbs {
        let direct = decode_raw(
            &unclipped.0,
            RawDecodeOptions { white_balance: wb, defer_wb_adjustment: false, ..Default::default() },
            RawDecoderPreference::Rawler,
        )
        .unwrap();
        let deferred = decode_raw(
            &unclipped.0,
            RawDecodeOptions { white_balance: wb, defer_wb_adjustment: true, ..Default::default() },
            RawDecoderPreference::Rawler,
        )
        .unwrap();
        if wb.mode == RawWhiteBalanceMode::AsShot {
            assert_eq!(deferred.wb_base, RawWbBase::Fixed);
            assert_eq!(deferred.image.data, direct.image.data);
        } else {
            assert_eq!(deferred.wb_base, RawWbBase::D65Unadjusted);
            let base = d65_base.get_or_insert_with(|| deferred.image.clone());
            assert_eq!(deferred.image.data, base.data, "D65 base must not depend on temperature/tint");
            let reconstructed = match wb_adjustment_matrix(wb) {
                Some(m) => applied_wb_image(base, &m),
                None => base.clone(),
            };
            assert_eq!(reconstructed.data, direct.image.data, "unclipped Bayer mismatch for {wb:?}");
        }
    }

    // 2. Blown-highlight Bayer: MUST NOT defer (highlights::correction uses WB).
    for wb in wbs {
        let direct = decode_raw(
            &clipped.0,
            RawDecodeOptions { white_balance: wb, defer_wb_adjustment: false, ..Default::default() },
            RawDecoderPreference::Rawler,
        )
        .unwrap();
        let deferred = decode_raw(
            &clipped.0,
            RawDecodeOptions { white_balance: wb, defer_wb_adjustment: true, ..Default::default() },
            RawDecoderPreference::Rawler,
        )
        .unwrap();
        assert_eq!(deferred.wb_base, RawWbBase::Fixed, "clipped rawler RAW must fall back to Fixed for {wb:?}");
        assert_eq!(deferred.image.data, direct.image.data, "clipped Bayer mismatch for {wb:?}");
    }

    // 3. Monochrome: reusable across every mode including As Shot, zero matrix.
    let mut mono_base = None;
    for wb in wbs {
        let direct = decode_raw(
            &mono.0,
            RawDecodeOptions { white_balance: wb, defer_wb_adjustment: false, ..Default::default() },
            RawDecoderPreference::Rawler,
        )
        .unwrap();
        let deferred = decode_raw(
            &mono.0,
            RawDecodeOptions { white_balance: wb, defer_wb_adjustment: true, ..Default::default() },
            RawDecoderPreference::Rawler,
        )
        .unwrap();
        assert_eq!(deferred.wb_base, RawWbBase::Monochrome);
        let base = mono_base.get_or_insert_with(|| deferred.image.clone());
        assert_eq!(base.data, direct.image.data, "monochrome mismatch for {wb:?}");
    }
}

/// Exhaustive real-RAW verification across both Auto (Apple RAW) and Rawler,
/// lens on/off, reduced/full reads, and CIRAWFilter cache reuse.
#[test]
#[ignore = "requires local camera RAW files in SPEKTRAFILM_TEST_RAWS"]
fn deferred_wb_and_filter_cache_real_raw_special_cases() {
    use crate::raw::{RawDecodeOptions, RawDecoderPreference, clear_decoder_cache, decode_raw};
    crate::lens::database::use_data_folder(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data"));
    let paths = std::env::var_os("SPEKTRAFILM_TEST_RAWS").expect("set SPEKTRAFILM_TEST_RAWS");
    let wbs = [
        RawWhiteBalance::default(),
        RawWhiteBalance { mode: RawWhiteBalanceMode::Daylight, temperature: 5500.0, tint: 1.0 },
        RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 2500.0, tint: 0.72 },
        RawWhiteBalance { mode: RawWhiteBalanceMode::Custom, temperature: 10000.0, tint: 1.35 },
        RawWhiteBalance { mode: RawWhiteBalanceMode::Tungsten, temperature: 5500.0, tint: 1.0 },
        RawWhiteBalance::default(),
    ];
    for path in std::env::split_paths(&paths) {
        let name = path.file_name().unwrap().to_string_lossy();
        for pref in [RawDecoderPreference::Auto, RawDecoderPreference::Rawler] {
            for lens_enabled in [false, true] {
                let lens = if lens_enabled { LensCorrection::ON } else { LensCorrection::default() };
                let sizes: &[u32] = if pref == RawDecoderPreference::Auto { &[1024, 0] } else { &[0] };
                for &max_long_side in sizes {
                    // First decode fresh uncached references (exact baseline path).
                    let mut refs = Vec::new();
                    for &wb in &wbs {
                        clear_decoder_cache();
                        let opts = RawDecodeOptions {
                            white_balance: wb,
                            apply_orientation: true,
                            lens_correction: lens,
                            max_long_side,
                            defer_wb_adjustment: false,
                        };
                        match decode_raw(&path, opts, pref) {
                            Ok(d) => refs.push(d),
                            Err(e) => {
                                eprintln!("SKIP {name} pref={pref:?} lens={lens_enabled} side={max_long_side}: {e:#}");
                                refs.clear();
                                break;
                            }
                        }
                    }
                    if refs.is_empty() {
                        continue;
                    }
                    // Now run the exact sequence WITH CIRAWFilter cache AND deferred WB reuse!
                    clear_decoder_cache();
                    let mut held_d65: Option<ImageBuf> = None;
                    let mut bases = Vec::new();
                    for (idx, (&wb, want)) in wbs.iter().zip(&refs).enumerate() {
                        let got_img = if let Some(ref base) = held_d65 && wb.mode != RawWhiteBalanceMode::AsShot {
                            match wb_adjustment_matrix(wb) {
                                Some(m) => applied_wb_image(base, &m),
                                None => base.clone(),
                            }
                        } else {
                            let opts = RawDecodeOptions {
                                white_balance: wb,
                                apply_orientation: true,
                                lens_correction: lens,
                                max_long_side,
                                defer_wb_adjustment: true,
                            };
                            let d = decode_raw(&path, opts, pref).unwrap();
                            bases.push(d.wb_base);
                            assert_eq!(d.decoder, want.decoder, "{name}");
                            assert_eq!(d.lens_support, want.lens_support, "{name}");
                            assert_eq!(d.reduced_from, want.reduced_from, "{name}");
                            match d.wb_base {
                                RawWbBase::D65Unadjusted => {
                                    let img = match wb_adjustment_matrix(wb) {
                                        Some(m) => applied_wb_image(&d.image, &m),
                                        None => d.image.clone(),
                                    };
                                    held_d65 = Some(d.image);
                                    img
                                }
                                RawWbBase::Monochrome => {
                                    held_d65 = Some(d.image.clone());
                                    d.image
                                }
                                RawWbBase::Fixed => {
                                    held_d65 = None;
                                    d.image
                                }
                            }
                        };
                        assert_eq!(
                            (got_img.width, got_img.height),
                            (want.image.width, want.image.height),
                            "{name} pref={pref:?} lens={lens_enabled} side={max_long_side} step={idx} wb={wb:?}: dim mismatch"
                        );
                        if got_img.data != want.image.data {
                            let max_diff = got_img
                                .data
                                .iter()
                                .zip(&want.image.data)
                                .map(|(a, b)| (a - b).abs())
                                .fold(0.0f32, f32::max);
                            let diff_count = got_img
                                .data
                                .iter()
                                .zip(&want.image.data)
                                .filter(|(a, b)| a.to_bits() != b.to_bits())
                                .count();
                            panic!(
                                "MISMATCH {name} pref={pref:?} decoder={} lens={lens_enabled} (sup={:?}) side={max_long_side} step={idx} wb={wb:?}: {diff_count} floats differ, max_diff={max_diff:.3e}",
                                want.decoder, want.lens_support
                            );
                        }
                    }
                    eprintln!(
                        "OK {name:<50} pref={pref:?} decoder={} lens={lens_enabled}(sup={:?}) side={max_long_side:<4} bases={bases:?}",
                        refs[0].decoder, refs[0].lens_support
                    );
                }
            }
        }
    }
    clear_decoder_cache();
}

/// Moves rawler's default crop 8 px past the sensor's right edge, as rawler
/// reads a GFX100 II RAF (issue #50). Smaller than the sensor, or the develop
/// skips it.
#[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
fn crop_past_the_width(raw: &mut RawImage) {
    use rawler::imgop::{Dim2, Point, Rect};
    raw.crop_area = Some(Rect::new(Point::new(16, 0), Dim2::new(raw.width - 8, raw.height - 2)));
}

/// Makes rawler's develop panic: an active area on a sensor whose rotation
/// isn't normalised hits its `panic!`.
#[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
fn panics_in_develop(raw: &mut RawImage) {
    use rawler::imgop::{Point, Rect};
    raw.fuji_rotation_width = Some(raw.width);
    raw.active_area = Some(Rect::new(Point::new(0, 0), raw.dim()));
}

/// Applies `hook` to what rawler decodes on this thread until dropped.
#[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
struct RawlerDecodedHook;
#[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
impl RawlerDecodedHook {
    fn set(hook: fn(&mut RawImage)) -> Self {
        RAWLER_DECODED_HOOK.set(Some(hook));
        Self
    }
}
#[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
impl Drop for RawlerDecodedHook {
    fn drop(&mut self) {
        RAWLER_DECODED_HOOK.set(None);
    }
}

#[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
#[test]
fn a_raw_rawler_decodes_but_cannot_develop_develops_with_libraw() {
    let file = write_bayer_dng_fixture(false);
    let options = raw::RawDecodeOptions::default();
    assert_eq!(raw::decode_raw(&file.0, options, raw::RawDecoderPreference::Rawler).unwrap().decoder, "rawler");

    // rawler alone: the develop rejects the crop (it used to panic).
    let src = rawler::rawsource::RawSource::new(&file.0).unwrap();
    let mut decoded = rawler::decode(&src, &Default::default()).unwrap();
    crop_past_the_width(&mut decoded);
    let error = format!("{:#}", develop_decoded(decoded, RawWhiteBalance::default()).unwrap_err());
    assert!(error.contains("lies outside the active area"), "{error}");

    let _hook = RawlerDecodedHook::set(crop_past_the_width);
    let fallback = raw::decode_raw(&file.0, options, raw::RawDecoderPreference::Rawler).unwrap();
    let libraw = raw::decode_raw(&file.0, options, raw::RawDecoderPreference::LibRawOnly).unwrap();
    assert_eq!(fallback.decoder, libraw::NAME);
    assert_eq!(fallback.decoder_version, libraw.decoder_version);
    assert!(fallback.decoder_version.as_deref().is_some_and(|v| v.starts_with(libraw::VERSION_PREFIX)));
    assert!(!fallback.lens_support.any());
    assert_eq!((fallback.image.width, fallback.image.height), (libraw.image.width, libraw.image.height));
    assert!(fallback.image.data == libraw.image.data);

    // The thumbnail path too.
    let bytes = std::fs::read(&file.0).unwrap();
    let (thumbnail, _) = load_raw_bytes_unoriented(&bytes, RawWhiteBalance::default()).unwrap();
    let unoriented = raw::RawDecodeOptions { apply_orientation: false, ..options };
    let libraw = raw::decode_raw(&file.0, unoriented, raw::RawDecoderPreference::LibRawOnly).unwrap();
    assert!(thumbnail.data == libraw.image.data);
}

#[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
#[test]
fn a_failed_libraw_fallback_names_rawlers_develop_error_then_libraws() {
    // A tiny linear DNG, which LibRaw doesn't read.
    let file = write_fixture();
    let _hook = RawlerDecodedHook::set(crop_past_the_width);
    let error = raw::decode_raw(&file.0, raw::RawDecodeOptions::default(), raw::RawDecoderPreference::Rawler).err().unwrap();
    let error = format!("{error:#}");
    let rawler = error.find("RAW develop failed").unwrap_or_else(|| panic!("{error}"));
    let libraw = error.find("; LibRaw: ").unwrap_or_else(|| panic!("{error}"));
    assert!(rawler < libraw, "{error}");
}

#[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
#[test]
fn a_raw_whose_develop_panics_develops_with_libraw() {
    let file = write_bayer_dng_fixture(false);
    let src = rawler::rawsource::RawSource::new(&file.0).unwrap();
    let mut decoded = rawler::decode(&src, &Default::default()).unwrap();
    panics_in_develop(&mut decoded);
    let error = format!("{:#}", develop_decoded(decoded, RawWhiteBalance::default()).unwrap_err());
    assert!(error.contains("panicked: ActiveArea is not possible"), "{error}");

    let _hook = RawlerDecodedHook::set(panics_in_develop);
    let options = raw::RawDecodeOptions::default();
    let fallback = raw::decode_raw(&file.0, options, raw::RawDecoderPreference::Rawler).unwrap();
    let libraw = raw::decode_raw(&file.0, options, raw::RawDecoderPreference::LibRawOnly).unwrap();
    assert_eq!(fallback.decoder, libraw::NAME);
    assert!(fallback.image.data == libraw.image.data);
}

/// The bounded loaders (Android's previews, the web app's) retry with LibRaw
/// as the main path does, whether rawler's develop errors or panics.
#[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
#[test]
fn bounded_loaders_develop_with_libraw_when_rawler_cannot() {
    let file = write_bayer_dng_fixture(false);
    let bytes = std::fs::read(&file.0).unwrap();
    let wb = RawWhiteBalance::default();
    let upright = raw::decode_raw(&file.0, raw::RawDecodeOptions::default(), raw::RawDecoderPreference::LibRawOnly).unwrap().image;
    let unoriented = raw::RawDecodeOptions { apply_orientation: false, ..Default::default() };
    let unoriented = raw::decode_raw(&file.0, unoriented, raw::RawDecoderPreference::LibRawOnly).unwrap().image;
    for hook in [crop_past_the_width as fn(&mut RawImage), panics_in_develop] {
        let _hook = RawlerDecodedHook::set(hook);
        for mode in [bounded::Mode::AutoBayer, bounded::Mode::ForceBayer] {
            let kept = bounded::load_raw_path_kept(&file.0, wb, LensCorrection::default(), 0, 1e9, mode).unwrap();
            assert_eq!(kept.decoder, libraw::NAME, "{mode:?}");
            assert_eq!((kept.image.width, kept.image.height), (upright.width, upright.height), "{mode:?}");
            assert!(kept.image.data == upright.data, "{mode:?}");

            let kept = bounded::load_raw_bytes_kept(&bytes, wb, LensCorrection::default(), 0, 1e9, mode).unwrap();
            assert!(kept.image.data == unoriented.data, "{mode:?}");
        }
        // The compact sensor leaves such a RAW to the full-frame develop.
        assert!(bounded::CompactRawSensor::try_open_path(&file.0, wb, LensCorrection::default(), 1).unwrap().is_none());
    }
}
