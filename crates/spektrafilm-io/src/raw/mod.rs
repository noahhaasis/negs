//! Platform-independent RAW development contract. Backends return upright (or
//! explicitly unoriented), full-resolution, scene-linear sRGB, without an upper
//! clamp or photographic tone curve. Preview and export share this entry point.

use std::{fmt, path::Path, str::FromStr};

use anyhow::{Result, bail};
use serde::{Deserialize, Serialize};
use spektrafilm_math::image::ImageBuf;

use crate::RawWhiteBalance;
use crate::lens::Support as LensSupport;

mod dng;
pub use dng::is_dng;
#[cfg(not(target_arch = "wasm32"))]
pub use dng::is_dng_file;

#[cfg(all(target_os = "macos", feature = "apple-raw"))]
mod apple;
#[cfg(all(target_os = "macos", feature = "apple-raw"))]
pub use apple::AppleRawDecoder;

/// Drop any platform RAW decoder cache (e.g. macOS's held `CIRAWFilter`) when
/// switching or closing a photograph.
pub fn clear_decoder_cache() {
    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    apple::clear_cache();
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RawDecoderPreference {
    #[default]
    Auto,
    Apple,
    /// Force one Apple generation for compatibility diagnostics.
    Apple9,
    Apple8,
    Rawler,
    /// LibRaw unpacks the sensor even where rawler could, with rawler's
    /// metadata where it reads it: for comparisons.
    LibRaw,
    /// LibRaw's sensor and metadata, for comparisons.
    LibRawOnly,
}

impl FromStr for RawDecoderPreference {
    type Err = anyhow::Error;

    fn from_str(value: &str) -> Result<Self> {
        match value {
            "auto" => Ok(Self::Auto),
            "apple" => Ok(Self::Apple),
            "apple9" => Ok(Self::Apple9),
            "apple8" => Ok(Self::Apple8),
            "rawler" => Ok(Self::Rawler),
            "libraw" => Ok(Self::LibRaw),
            "libraw-only" => Ok(Self::LibRawOnly),
            _ => bail!("Unknown RAW decoder {value:?}; choose auto, apple, apple9, apple8, rawler, libraw or libraw-only"),
        }
    }
}

/// Lens corrections (distortion, colour fringing and vignetting): what the
/// camera recorded in the RAW, else the lensfun database's for the lens, else
/// Apple's where it decodes the file and has them. Off keeps the lens's own
/// projection; see docs/lens-corrections-plan.md.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct LensCorrection {
    #[serde(default)]
    pub enabled: bool,
    /// Whether the database may be used, and Negs's corrections go before
    /// Apple's. Off for edits from before there was one: many are `enabled`
    /// for a photograph nothing could correct, or have Apple's correction, and
    /// must keep their look. For the same reason a DNG's `OpcodeList2`
    /// vignetting is read only with it on.
    #[serde(default)]
    pub database: bool,
}

impl LensCorrection {
    /// Every correction there is.
    pub const ON: Self = Self { enabled: true, database: true };

    /// Whether these settings apply `profile`.
    pub fn applies(self, profile: &crate::lens::Profile) -> bool {
        self.enabled && (self.database || profile.source != crate::lens::Source::Lensfun)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RawDecodeOptions {
    pub white_balance: RawWhiteBalance,
    pub apply_orientation: bool,
    pub lens_correction: LensCorrection,
    /// Develop no larger than this on the long side where the decoder can do
    /// that quicker than the whole sensor, for small copies; 0 is the whole
    /// sensor. A decoder that can't returns it all, so a caller still reduces
    /// what it gets.
    pub max_long_side: u32,
    /// When true, the decoder may skip the final 3×3 white-balance adjustment
    /// matrix and return the unadjusted D65 base (`wb_base == D65Unadjusted`)
    /// whenever applying that matrix afterwards is proven bit-identical to a
    /// full decode. Defaults to `false`.
    pub defer_wb_adjustment: bool,
}

impl Default for RawDecodeOptions {
    fn default() -> Self {
        Self {
            white_balance: RawWhiteBalance::default(),
            apply_orientation: true,
            lens_correction: LensCorrection::default(),
            max_long_side: 0,
            defer_wb_adjustment: false,
        }
    }
}

/// A decoder may decline an unsupported format or a file it cannot render.
/// I/O, allocation and unsafe image dimensions remain fatal errors.
#[derive(Debug)]
pub struct UnsupportedRaw(pub String);

impl fmt::Display for UnsupportedRaw {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for UnsupportedRaw {}

/// Implement this trait for future platform/vendor decoders. Keep native
/// dependencies and sensor development inside the backend, not the film engine.
pub trait RawDecoder: Send + Sync {
    fn name(&self) -> &'static str;
    fn decode(&self, path: &Path, options: RawDecodeOptions) -> Result<RawImage>;
}

pub struct RawImage {
    pub image: ImageBuf,
    /// The size of the whole read, upright as `image`, when this is a reduced
    /// one ([`RawDecodeOptions::max_long_side`]); None when it is the whole.
    pub reduced_from: Option<(u32, u32)>,
    /// What [`LensCorrection`] can use for this file, whether or not it was
    /// requested.
    pub lens_support: LensSupport,
    /// Actual Apple decoder identifier, including the DNG suffix where used.
    pub decoder_version: Option<String>,
    /// Whether `image` can be re-balanced across white balances without re-decoding.
    pub wb_base: crate::RawWbBase,
}

pub struct RawlerDecoder;

impl RawDecoder for RawlerDecoder {
    fn name(&self) -> &'static str {
        "rawler"
    }
    /// Applies the corrections in DNG opcodes and Sony and Fujifilm
    /// metadata ([`crate::lens`]).
    fn decode(&self, path: &Path, options: RawDecodeOptions) -> Result<RawImage> {
        let raw = crate::load_raw_rawler_with_deferred(
            path,
            options.apply_orientation,
            options.white_balance,
            options.lens_correction,
            crate::Unpacker::Rawler,
            options.defer_wb_adjustment,
        )?;
        Ok(RawImage {
            image: raw.image,
            reduced_from: None,
            lens_support: raw.lens,
            decoder_version: raw.libraw,
            wb_base: raw.wb_base,
        })
    }
}

pub struct DecodedRaw {
    pub image: ImageBuf,
    /// As [`RawImage::reduced_from`].
    pub reduced_from: Option<(u32, u32)>,
    pub decoder: &'static str,
    pub lens_support: LensSupport,
    pub decoder_version: Option<String>,
    pub wb_base: crate::RawWbBase,
}

impl DecodedRaw {
    fn new(raw: RawImage, decoder: &dyn RawDecoder) -> Self {
        Self {
            image: raw.image,
            reduced_from: raw.reduced_from,
            // rawler hands files it can't decode to LibRaw.
            decoder: match &raw.decoder_version {
                #[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
                Some(v) if decoder.name() == "rawler" && v.starts_with(crate::libraw::VERSION_PREFIX) => crate::libraw::NAME,
                _ => decoder.name(),
            },
            lens_support: raw.lens_support,
            decoder_version: raw.decoder_version,
            wb_base: raw.wb_base,
        }
    }
}

/// Ordered compatibility attempts. Every failure is retained if all versions
/// decline; fatal errors stop immediately rather than hiding damaged input or
/// an exhausted allocation behind a different decoder. `AppleRawDecoder`
/// follows this order for RAW 9 and 8 from one filter.
#[cfg(test)]
fn decode_compatible(
    decoders: &[&dyn RawDecoder],
    path: &Path,
    options: RawDecodeOptions,
) -> Result<RawImage> {
    let mut failures = Vec::new();
    for decoder in decoders {
        match decoder.decode(path, options) {
            Ok(raw) => return Ok(raw),
            Err(error) if error.is::<UnsupportedRaw>() => {
                failures.push(format!("{}: {error:#}", decoder.name()));
            }
            Err(error) => return Err(error.context(format!("{} failed", decoder.name()))),
        }
    }
    Err(UnsupportedRaw(failures.join("; ")).into())
}

#[cfg(any(test, all(target_os = "macos", feature = "apple-raw")))]
fn decode_with_fallback(
    primary: &dyn RawDecoder,
    fallback: &dyn RawDecoder,
    path: &Path,
    options: RawDecodeOptions,
) -> Result<DecodedRaw> {
    match primary.decode(path, options) {
        Ok(raw) => Ok(DecodedRaw::new(raw, primary)),
        Err(error) if error.is::<UnsupportedRaw>() => fallback
            .decode(path, options)
            .map(|raw| DecodedRaw::new(raw, fallback))
            .map_err(|other| {
                anyhow::anyhow!(
                    "{error}; {} fallback also failed: {other:#}",
                    fallback.name()
                )
            }),
        Err(error) => Err(error),
    }
}

/// True when [`RawDecoderPreference::Auto`] tries Apple RAW before rawler on
/// this target and feature set.
pub const fn prefers_apple_raw() -> bool {
    cfg!(all(target_os = "macos", feature = "apple-raw"))
}

/// On macOS Auto tries Apple RAW 9, Apple RAW 8, then rawler, per file.
/// Unsupported versions and incompatible renders permit fallback; I/O and
/// resource failures remain errors. Apple stays within those two Apple versions;
/// Apple9/Apple8 force one generation for diagnostics. Elsewhere Auto uses rawler.
pub fn decode_raw(
    path: &Path,
    options: RawDecodeOptions,
    preference: RawDecoderPreference,
) -> Result<DecodedRaw> {
    options.white_balance.validate()?;
    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    if preference == RawDecoderPreference::Auto {
        return decode_with_fallback(&AppleRawDecoder, &RawlerDecoder, path, options);
    } else if preference == RawDecoderPreference::Apple {
        return AppleRawDecoder
            .decode(path, options)
            .map(|raw| DecodedRaw::new(raw, &AppleRawDecoder));
    } else if matches!(preference, RawDecoderPreference::Apple9 | RawDecoderPreference::Apple8) {
        let decoder = apple::AppleRawVersion(if preference == RawDecoderPreference::Apple9 { 9 } else { 8 });
        return decoder.decode(path, options)
            .map(|raw| DecodedRaw::new(raw, &AppleRawDecoder));
    }
    if matches!(preference, RawDecoderPreference::Apple | RawDecoderPreference::Apple9 | RawDecoderPreference::Apple8) {
        bail!("Apple RAW decoding requires macOS and the apple-raw Cargo feature");
    }
    if matches!(preference, RawDecoderPreference::LibRaw | RawDecoderPreference::LibRawOnly) {
        #[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
        {
            let unpacker = if preference == RawDecoderPreference::LibRaw { crate::Unpacker::LibRaw } else { crate::Unpacker::LibRawOnly };
            let raw = crate::load_raw_rawler_with_deferred(path, options.apply_orientation, options.white_balance, options.lens_correction, unpacker, options.defer_wb_adjustment)?;
            let raw = RawImage { image: raw.image, reduced_from: None, lens_support: raw.lens, decoder_version: raw.libraw, wb_base: raw.wb_base };
            return Ok(DecodedRaw::new(raw, &RawlerDecoder));
        }
        #[cfg(not(all(feature = "libraw", not(target_arch = "wasm32"))))]
        bail!("LibRaw decoding requires the libraw Cargo feature");
    }
    RawlerDecoder
        .decode(path, options)
        .map(|raw| DecodedRaw::new(raw, &RawlerDecoder))
}

/// Whether [`decode_first_view`] can develop anything here.
pub const fn has_first_view() -> bool {
    prefers_apple_raw()
}

/// A quick stand-in for [`decode_raw`]'s whole develop, for a photograph's
/// first view only and never for anything kept or exported: Apple RAW 8 with
/// its noise reduction, ~0.4 s where RAW 9 takes over 2 (24 MP, M1 Pro). An
/// error where it would save nothing: files `decode_raw` doesn't develop
/// with RAW 9, and other platforms.
pub fn decode_first_view(path: &Path, options: RawDecodeOptions) -> Result<DecodedRaw> {
    options.white_balance.validate()?;
    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    return apple::decode_first_view(path, options).map(|raw| DecodedRaw::new(raw, &AppleRawDecoder));
    #[cfg(not(all(target_os = "macos", feature = "apple-raw")))]
    {
        let _ = path;
        Err(UnsupportedRaw("Only Apple RAW 9 has a quicker first view".into()).into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    use anyhow::Context;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Backend {
        calls: AtomicUsize,
        mode: u8,
    }
    impl RawDecoder for Backend {
        fn name(&self) -> &'static str {
            "test backend"
        }
        fn decode(&self, _: &Path, _: RawDecodeOptions) -> Result<RawImage> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            match self.mode {
                1 => Err(UnsupportedRaw("unsupported profile".into()).into()),
                2 => bail!("render failed"),
                _ => Ok(RawImage {
                    image: ImageBuf::new(1, 1),
                    reduced_from: None,
                    lens_support: LensSupport::None,
                    decoder_version: None,
                    wb_base: crate::RawWbBase::Fixed,
                }),
            }
        }
    }

    #[test]
    fn fallback_only_for_unsupported_formats_never_for_failed_renders() {
        let fallback = Backend {
            calls: AtomicUsize::new(0),
            mode: 0,
        };
        for mode in [0, 1, 2] {
            let primary = Backend {
                calls: AtomicUsize::new(0),
                mode,
            };
            let result = decode_with_fallback(
                &primary,
                &fallback,
                Path::new("test.nef"),
                RawDecodeOptions::default(),
            );
            assert_eq!(result.is_ok(), mode != 2);
            assert_eq!(primary.calls.load(Ordering::SeqCst), 1);
            assert_eq!(
                fallback.calls.load(Ordering::SeqCst),
                usize::from(mode >= 1)
            );
        }
    }

    #[test]
    fn compatibility_order_stops_after_first_success_or_fatal_error() {
        // 0 success, 1 incompatible, 2 fatal: exercise 9 → 8 → rawler
        // independently of the host OS and installed camera support.
        for (modes, expected_calls, success) in [
            ([0, 0, 0], [1, 0, 0], true),
            ([1, 0, 0], [1, 1, 0], true),
            ([1, 1, 0], [1, 1, 1], true),
            ([1, 1, 1], [1, 1, 1], false),
            ([2, 0, 0], [1, 0, 0], false),
            ([1, 2, 0], [1, 1, 0], false),
        ] {
            let backends = modes.map(|mode| Backend { calls: AtomicUsize::new(0), mode });
            let result = decode_compatible(
                &[&backends[0], &backends[1], &backends[2]],
                Path::new("test.orf"), RawDecodeOptions::default(),
            );
            assert_eq!(result.is_ok(), success, "{modes:?}");
            assert_eq!(backends.each_ref().map(|b| b.calls.load(Ordering::SeqCst)), expected_calls);
            if modes == [1, 1, 1] {
                let error = result.err().unwrap();
                assert!(error.is::<UnsupportedRaw>());
                assert_eq!(error.to_string().matches("unsupported profile").count(), 3);
            }
        }
    }

    #[test]
    fn forced_apple_generations_are_explicit_diagnostic_preferences() {
        assert_eq!("apple9".parse::<RawDecoderPreference>().unwrap(), RawDecoderPreference::Apple9);
        assert_eq!("apple8".parse::<RawDecoderPreference>().unwrap(), RawDecoderPreference::Apple8);
        assert!("apple7".parse::<RawDecoderPreference>().is_err());
    }

    #[test]
    fn invalid_white_balance_is_rejected_before_any_file_is_opened() {
        let options = RawDecodeOptions {
            white_balance: crate::RawWhiteBalance {
                mode: crate::RawWhiteBalanceMode::Custom,
                temperature: f64::NAN,
                tint: 1.0,
            },
            ..Default::default()
        };
        let error = decode_raw(Path::new("absent.nef"), options, RawDecoderPreference::Auto)
            .err()
            .unwrap();
        assert!(error.to_string().contains("temperature"));
    }

    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    #[test]
    #[ignore = "requires a local camera RAW: set SPEKTRAFILM_RAW_TEST_FILE"]
    fn apple_raw_orientation_white_balance_and_highlights() -> Result<()> {
        use crate::{RawWhiteBalanceMode, raw_exif_orientation};
        use rawler::{decoders::RawDecodeParams, rawsource::RawSource};
        let path = std::env::var_os("SPEKTRAFILM_RAW_TEST_FILE")
            .context("SPEKTRAFILM_RAW_TEST_FILE is required")?;
        let path = Path::new(&path);
        let options = RawDecodeOptions::default();
        let upright = AppleRawDecoder.decode(path, options)?.image;
        let sensor = AppleRawDecoder.decode(
            path,
            RawDecodeOptions {
                apply_orientation: false,
                ..options
            },
        )?.image;
        let orientation = raw_exif_orientation(&RawSource::new(path)?, &RawDecodeParams::default());
        let transformed = sensor.oriented(orientation);
        assert_eq!(
            (upright.width, upright.height),
            (transformed.width, transformed.height)
        );
        let error = upright
            .data
            .iter()
            .zip(&transformed.data)
            .map(|(a, b)| (a - b).abs() as f64)
            .fold(0.0, f64::max);
        assert!(error < 2e-5, "orientation difference {error}");
        let daylight = RawDecodeOptions {
            white_balance: RawWhiteBalance {
                mode: RawWhiteBalanceMode::Daylight,
                ..Default::default()
            },
            ..options
        };
        let day = AppleRawDecoder.decode(path, daylight)?.image;
        let identity = AppleRawDecoder.decode(
            path,
            RawDecodeOptions {
                white_balance: RawWhiteBalance {
                    mode: RawWhiteBalanceMode::Custom,
                    temperature: 6504.0,
                    tint: 1.0,
                },
                ..options
            },
        )?.image;
        assert_eq!(
            day.data, identity.data,
            "custom daylight must be exactly daylight"
        );
        let tinted = AppleRawDecoder.decode(
            path,
            RawDecodeOptions {
                white_balance: RawWhiteBalance {
                    mode: RawWhiteBalanceMode::Custom,
                    temperature: 3200.0,
                    tint: 0.8,
                },
                ..options
            },
        )?.image;
        assert!(
            day.data
                .iter()
                .zip(&tinted.data)
                .any(|(a, b)| (a - b).abs() > 0.001)
        );
        assert!(upright.data.iter().all(|v| v.is_finite()));
        // A fixture with exposure metadata can contain values above 1. Their
        // preservation is also measured by raw_decoder_probe, not asserted for
        // a photograph which may have no saturated scene content.
        Ok(())
    }

    /// Negs's correction in Apple's render is the one everything else gets,
    /// less what Apple corrects unasked: RAW 9 the colour fringes, and for
    /// some files the vignetting.
    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    #[test]
    fn apple_raw_corrects_the_lens_as_negs_does() -> Result<()> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/sample/DSC_6028.dng");
        if !path.is_file() {
            return Ok(());
        }
        let fringing = crate::lens::tests::calibrated();
        for major in [8, 9] {
            let unoriented = RawDecodeOptions { apply_orientation: false, ..Default::default() };
            let Ok(plain) = apple::AppleRawVersion(major).decode(&path, unoriented) else { continue };
            let turn = crate::raw_exif_orientation(&rawler::rawsource::RawSource::new(&path)?, &Default::default());
            // Without fringes to fill the frame for, RAW 9's would be a hair
            // larger; it keeps the size other decoders give, so it is asked
            // for a lens without any.
            let lens = if major == 9 { fringing.clone().monochrome() } else { fringing.clone() };
            let expected = [lens.clone(), lens.clone().without_vignetting()].map(|lens| {
                let mut image = plain.image.clone();
                crate::lens::apply(&mut image, &lens, None);
                image
            });
            for apply_orientation in [false, true] {
                let options = RawDecodeOptions { apply_orientation, lens_correction: LensCorrection::ON, ..Default::default() };
                let got = apple::decode_with(major, &path, options, &mut Default::default(), true, Some(lens.clone()), false)?;
                assert_eq!(got.lens_support, LensSupport::of(Some(&lens)));
                let furthest = expected.clone().map(|image| {
                    let image = if apply_orientation { image.oriented(turn) } else { image };
                    assert_eq!((image.width, image.height), (got.image.width, got.image.height));
                    image.data.iter().zip(&got.image.data).map(|(a, b)| (*a as f64 - *b as f64).abs()).fold(0.0, f64::max)
                });
                eprintln!("RAW {major}, oriented {apply_orientation}: furthest {furthest:?}");
                assert!(furthest[0].min(furthest[1]) < 5e-3, "RAW {major}: {furthest:?}");
            }
            if major == 9 {
                let options = RawDecodeOptions { apply_orientation: false, lens_correction: LensCorrection::ON, ..Default::default() };
                let decode = |lens: &crate::lens::Profile| apple::decode_with(9, &path, options, &mut Default::default(), true, Some(lens.clone()), false);
                let (with, without) = (decode(&fringing)?.image, decode(&lens)?.image);
                let apart = with.data.iter().zip(&without.data).map(|(a, b)| (*a as f64 - *b as f64).abs()).sum::<f64>() / with.data.len() as f64;
                eprintln!("RAW 9, with fringes to correct and without: {apart:.2e} apart");
                assert!(apart < 2e-3, "RAW 9 corrected the fringes twice: {apart}");
            }
        }
        Ok(())
    }

    /// Any lens correction keeps the extent, so a crop keeps its size. A
    /// file without correction data is unchanged by the request.
    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    #[test]
    #[ignore = "requires a local camera RAW: set SPEKTRAFILM_RAW_TEST_FILE"]
    fn apple_raw_lens_correction() -> Result<()> {
        let path = std::env::var_os("SPEKTRAFILM_RAW_TEST_FILE")
            .context("SPEKTRAFILM_RAW_TEST_FILE is required")?;
        let path = Path::new(&path);
        let decode = |lens_correction| AppleRawDecoder.decode(path, RawDecodeOptions { lens_correction, ..Default::default() });
        let off = decode(LensCorrection { enabled: false, ..LensCorrection::ON })?;
        let on = decode(LensCorrection::ON)?;
        assert_eq!(off.lens_support, on.lens_support);
        assert_eq!(
            (off.image.width, off.image.height),
            (on.image.width, on.image.height)
        );
        assert_eq!(off.image.data != on.image.data, on.lens_support.any());
        Ok(())
    }

    /// Where Apple cannot correct a file, Negs corrects it unoriented and
    /// orients it itself. That orientation must equal Apple's to the bit, so
    /// the developed photograph is the same as Apple orienting it.
    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    #[test]
    #[ignore = "requires a local camera RAW: set SPEKTRAFILM_RAW_TEST_FILE"]
    fn apple_orientation_matches_negs() -> Result<()> {
        let path = std::env::var_os("SPEKTRAFILM_RAW_TEST_FILE")
            .context("SPEKTRAFILM_RAW_TEST_FILE is required")?;
        let path = Path::new(&path);
        let apple = AppleRawDecoder.decode(path, RawDecodeOptions::default())?.image;
        let upright = AppleRawDecoder.decode(
            path,
            RawDecodeOptions { apply_orientation: false, ..Default::default() },
        )?;
        let src = rawler::rawsource::RawSource::new(path)?;
        let orientation = crate::raw_exif_orientation(&src, &Default::default());
        let ours = upright.image.oriented(orientation);
        assert_eq!((ours.width, ours.height), (apple.width, apple.height));
        assert!(ours.data == apple.data, "orientation {orientation} differs from Apple's");
        Ok(())
    }

    /// A read limited in size is a smaller copy of the same picture: the same
    /// shape and the same colours region by region, and it reports the whole
    /// read's size. No limit, or one the sensor is within, is the whole read.
    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    #[test]
    #[ignore = "requires a local camera RAW: set SPEKTRAFILM_RAW_TEST_FILE"]
    fn apple_raw_reduced_read_matches_the_whole_one() -> Result<()> {
        let path = std::env::var_os("SPEKTRAFILM_RAW_TEST_FILE")
            .context("SPEKTRAFILM_RAW_TEST_FILE is required")?;
        let path = Path::new(&path);
        for lens_correction in [LensCorrection::default(), LensCorrection::ON] {
            let whole = AppleRawDecoder.decode(path, RawDecodeOptions { lens_correction, ..Default::default() })?;
            let full = &whole.image;
            assert!(whole.reduced_from.is_none());
            let reduced = AppleRawDecoder.decode(
                path,
                RawDecodeOptions { lens_correction, max_long_side: 1200, ..Default::default() },
            )?;
            assert_eq!(reduced.lens_support, whole.lens_support);
            let small = &reduced.image;
            if reduced.reduced_from.is_none() {
                // Files Negs lens-corrects itself (Apple unsupported, Negs profile present)
                // stay whole so sensor-coordinate corrections run at native resolution.
                assert!(crate::lens::read_profile(path).is_some(), "unexpected unreduced read");
                assert!(small.data == full.data);
                continue;
            }
            assert_eq!(reduced.reduced_from, Some((full.width, full.height)));
            assert_eq!(small.width.max(small.height), 1200);
            let aspect = |w: u32, h: u32| w as f64 / h as f64;
            assert!((aspect(full.width, full.height) - aspect(small.width, small.height)).abs() < 0.01);
            let region = |image: &ImageBuf, cx: u32, cy: u32| -> [f64; 3] {
                let (x0, x1) = (image.width * cx / 8, image.width * (cx + 1) / 8);
                let (y0, y1) = (image.height * cy / 8, image.height * (cy + 1) / 8);
                let mut total = [0.0f64; 3];
                for y in y0..y1 {
                    for x in x0..x1 {
                        let i = (y as usize * image.width as usize + x as usize) * 3;
                        for (c, total) in total.iter_mut().enumerate() {
                            *total += image.data[i + c] as f64;
                        }
                    }
                }
                let n = ((x1 - x0) * (y1 - y0)) as f64;
                total.map(|t| t / n)
            };
            for cy in 0..8 {
                for cx in 0..8 {
                    let (a, b) = (region(full, cx, cy), region(small, cx, cy));
                    for c in 0..3 {
                        let tol = 0.01f64.max(0.02 * a[c].abs());
                        assert!(
                            (a[c] - b[c]).abs() < tol,
                            "region {cx},{cy} channel {c}: {} and {} (tol {tol})",
                            a[c],
                            b[c]
                        );
                    }
                }
            }
            let wide = AppleRawDecoder.decode(
                path,
                RawDecodeOptions { lens_correction, max_long_side: 100_000, ..Default::default() },
            )?;
            assert!(wide.reduced_from.is_none());
            assert!(wide.image.data == full.data);
        }
        Ok(())
    }

    /// Ticket 39: choosing RAW 9 or 8 from one filter decodes each file as
    /// trying 9 and then 8 did: the same generation, pixels and facts.
    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    #[test]
    #[ignore = "requires local camera RAW files in SPEKTRAFILM_TEST_RAWS"]
    fn apple_raw_chooses_the_generation_trying_9_then_8_did() -> Result<()> {
        let paths = std::env::var_os("SPEKTRAFILM_TEST_RAWS").context("set SPEKTRAFILM_TEST_RAWS")?;
        for path in std::env::split_paths(&paths) {
            for options in [
                RawDecodeOptions::default(),
                RawDecodeOptions { lens_correction: LensCorrection::ON, max_long_side: 1200, ..Default::default() },
            ] {
                let started = std::time::Instant::now();
                let tried = decode_compatible(&[&apple::AppleRawVersion(9), &apple::AppleRawVersion(8)], &path, options)?;
                let tried_time = started.elapsed();
                let started = std::time::Instant::now();
                let chosen = AppleRawDecoder.decode(&path, options)?;
                eprintln!("{}: {:?}, tried 9 then 8 {tried_time:?}, chosen {:?}", path.display(), chosen.decoder_version, started.elapsed());
                assert_eq!(chosen.decoder_version, tried.decoder_version, "{}", path.display());
                assert_eq!((chosen.image.width, chosen.image.height), (tried.image.width, tried.image.height));
                assert!(chosen.image.data == tried.image.data, "{}", path.display());
                assert_eq!(chosen.reduced_from, tried.reduced_from);
                assert_eq!(chosen.lens_support, tried.lens_support);
            }
        }
        Ok(())
    }

    #[cfg(all(target_os = "macos", feature = "apple-raw"))]
    #[test]
    fn apple_raw_filter_cache_is_bit_identical_across_settings() -> Result<()> {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let photo_a = repo.join("web/sample/DSC_6028.dng");
        let photo_b = repo.join("web/sample/DSC_6008.dng");
        if !photo_a.is_file() || !photo_b.is_file() {
            return Ok(());
        }
        let cases = [
            RawDecodeOptions::default(),
            RawDecodeOptions { max_long_side: 512, ..Default::default() },
            RawDecodeOptions {
                white_balance: RawWhiteBalance {
                    mode: crate::RawWhiteBalanceMode::Custom,
                    temperature: 4500.0,
                    tint: 1.15,
                },
                ..Default::default()
            },
            RawDecodeOptions {
                white_balance: RawWhiteBalance {
                    mode: crate::RawWhiteBalanceMode::Daylight,
                    ..Default::default()
                },
                lens_correction: LensCorrection::ON,
                ..Default::default()
            },
            RawDecodeOptions { apply_orientation: false, ..Default::default() },
            RawDecodeOptions::default(), // back to As Shot after WB mutation
        ];
        // Reference: fresh filter per decode.
        let mut refs = Vec::new();
        for &opts in &cases {
            clear_decoder_cache();
            refs.push(AppleRawDecoder.decode(&photo_a, opts)?);
        }
        // Cached sequence, interleaved with a thumbnail read of another photo.
        clear_decoder_cache();
        for (i, (&opts, want)) in cases.iter().zip(&refs).enumerate() {
            let got = AppleRawDecoder.decode(&photo_a, opts)?;
            assert_eq!((got.image.width, got.image.height), (want.image.width, want.image.height), "case {i}");
            assert_eq!(got.image.data, want.image.data, "case {i} pixel mismatch with cached CIRAWFilter");
            assert_eq!(got.reduced_from, want.reduced_from, "case {i}");
            assert_eq!(got.lens_support, want.lens_support, "case {i}");
            if i == 2 {
                let _ = AppleRawDecoder.decode(
                    &photo_b,
                    RawDecodeOptions { max_long_side: 256, ..Default::default() },
                )?;
            }
        }
        clear_decoder_cache();
        Ok(())
    }
}
