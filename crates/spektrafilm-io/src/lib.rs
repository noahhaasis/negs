//! Image and camera-RAW loading shared by the GUI, the CLI and
//! `decode_raw_gui`.
//!
//! Every loader returns an [`ImageBuf`] in the engine's input representation:
//! linear light, unclamped, in sRGB (BT.709) primaries with a D65 white.
//! - RAW files use the platform decoder (scene-referred).
//! - JPEG, PNG and TIFF are read through their embedded profile or colour
//!   metadata, with documented fallbacks for untagged files ([`colour`]).
//!
//! [`load_image_colour`] also reports what the file was read as
//! ([`InputColour`]), and takes the input interpretation override.
//!
//! [`save_image`] writes the rendered result as TIFF/PNG/JPEG, carrying
//! over the source file's camera metadata read by [`read_metadata`].

pub mod border;
pub mod brightness;
pub mod bounded;
pub mod colour;
pub mod crop;
pub mod encoding;
pub mod film120;
pub mod film35;
mod gain_map;
mod highlights;
pub mod icc;
pub mod image_size;
mod jpeg;
pub mod lens;
#[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
mod libraw;
pub mod metadata;
pub mod raw;
pub mod resize;
pub mod save;
pub mod vignette;
mod white_balance;

pub use colour::{InputColour, InputInterpretation, InputMode};
pub use metadata::{ImageMetadata, read_metadata};
pub use save::save_image;
pub use raw::LensCorrection;
pub use rawler::imgop::develop::XTransDemosaic;
pub use white_balance::{
    RawWbBase, RawWhiteBalance, RawWhiteBalanceMode, adjustment_matrix_for as wb_adjustment_matrix,
    applied_image as applied_wb_image, apply_image as apply_wb_image,
    apply_pixel as apply_wb_pixel,
};

use std::path::Path;

use anyhow::{Context, Result, bail};
use rayon::prelude::*;
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{Scalar, from_f32};

/// Which non-RAW formats [`load_image`] accepts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Formats {
    /// Any format the `image` crate can decode (GUI).
    Any,
    /// Only TIFF, PNG and camera RAW; anything else is an error (CLI).
    TiffPngRaw,
}

/// Lower-cased file extension of `path`, or `""` when it has none.
fn extension(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_lowercase()
}

/// True if `ext` (lower case, without the dot) is a camera RAW
/// extension. The list only decides when to use the RAW decoder.
pub fn is_raw_extension(ext: &str) -> bool {
    matches!(
        ext,
        "dng"
            | "cr2"
            | "cr3"
            | "nef"
            | "nrw"
            | "arw"
            | "srf"
            | "sr2"
            | "raf"
            | "orf"
            | "rw2"
            | "pef"
            | "ptx"
            | "srw"
            | "x3f"
            | "iiq"
            | "3fr"
            | "ari"
            | "bay"
            | "crw"
            | "dcr"
            | "drf"
            | "erf"
            | "fff"
            | "k25"
            | "kdc"
            | "mef"
            | "mos"
            | "mrw"
            | "rwl"
    )
}

/// Whether the file extension selects the RAW decoder (case-insensitive).
pub fn is_raw(path: &Path) -> bool {
    is_raw_extension(&extension(path))
}

/// Load an image in the engine's representation, applying its EXIF
/// orientation. RAW extensions go to [`load_raw`] in both modes.
pub fn load_image(path: &Path, formats: Formats) -> Result<ImageBuf> {
    load_image_with_wb(path, formats, RawWhiteBalance::default())
}

/// [`load_image_colour`] with automatic input interpretation, without the report.
pub fn load_image_with_wb(path: &Path, formats: Formats, wb: RawWhiteBalance) -> Result<ImageBuf> {
    Ok(load_image_colour(path, formats, wb, LensCorrection::default(), &InputInterpretation::default())?.image)
}

/// An input in the engine's representation, and what it was read as.
pub struct LoadedImage {
    pub image: ImageBuf,
    pub colour: InputColour,
    /// What [`LensCorrection`] can use for a RAW; none for other files.
    pub lens_support: lens::Support,
    /// The size of the whole photograph: `image`'s, unless a reduced read
    /// ([`load_image_colour_limited`]) returned less.
    pub full_size: (u32, u32),
    /// Whether `image` is a reusable WB base (`D65Unadjusted` / `Monochrome`)
    /// or `Fixed`. Always `Fixed` unless requested via
    /// [`load_image_colour_bounded_deferred_wb`].
    pub wb_base: RawWbBase,
}

/// Shared preview/export loader. RAW WB applies to RAW files only, and the
/// input interpretation to non-RAW files only: a RAW is always developed by
/// its decoder. A non-RAW file's white balance is already in its pixels, as
/// are its lens corrections.
pub fn load_image_colour(
    path: &Path,
    formats: Formats,
    wb: RawWhiteBalance,
    lens: LensCorrection,
    interpretation: &InputInterpretation,
) -> Result<LoadedImage> {
    load_image_colour_limited(path, formats, wb, lens, interpretation, 0)
}

/// As [`load_image_colour`], with a RAW developed no larger than `max_long_side`
/// on the long side where the decoder can do that, for small copies; 0 is all of
/// it. Other files, and RAWs the decoder can't reduce, are read whole.
pub fn load_image_colour_limited(
    path: &Path,
    formats: Formats,
    wb: RawWhiteBalance,
    lens: LensCorrection,
    interpretation: &InputInterpretation,
    max_long_side: u32,
) -> Result<LoadedImage> {
    load_image_colour_limited_inner(path, formats, wb, lens, interpretation, max_long_side, false)
}

/// A RAW's quick first view, whole ([`raw::decode_first_view`]), as
/// [`load_image_colour_bounded_deferred_wb`] would load its develop.
pub fn load_first_view(path: &Path, wb: RawWhiteBalance, lens: LensCorrection, defer_wb_adjustment: bool) -> Result<LoadedImage> {
    if !is_raw(path) {
        bail!("Only a RAW has a quicker first view");
    }
    let options = raw::RawDecodeOptions {
        white_balance: wb,
        lens_correction: lens,
        defer_wb_adjustment,
        ..Default::default()
    };
    Ok(loaded_raw(raw::decode_first_view(path, options)?))
}

fn loaded_raw(decoded: raw::DecodedRaw) -> LoadedImage {
    let full_size = decoded.reduced_from.unwrap_or((decoded.image.width, decoded.image.height));
    LoadedImage {
        image: decoded.image,
        colour: InputColour::raw(decoded.decoder),
        lens_support: decoded.lens_support,
        full_size,
        wb_base: decoded.wb_base,
    }
}

fn load_image_colour_limited_inner(
    path: &Path,
    formats: Formats,
    wb: RawWhiteBalance,
    lens: LensCorrection,
    interpretation: &InputInterpretation,
    max_long_side: u32,
    defer_wb_adjustment: bool,
) -> Result<LoadedImage> {
    let ext = extension(path);
    if is_raw_extension(&ext) {
        let decoded = raw::decode_raw(
            path,
            raw::RawDecodeOptions {
                white_balance: wb,
                apply_orientation: true,
                lens_correction: lens,
                max_long_side,
                defer_wb_adjustment,
            },
            raw::RawDecoderPreference::Auto,
        )?;
        return Ok(loaded_raw(decoded));
    }
    if formats == Formats::TiffPngRaw && !matches!(ext.as_str(), "tif" | "tiff" | "png") {
        bail!("unsupported image format: .{ext} (supported: tiff, png, raw)");
    }
    let (img, info, format) = decode_no_limits(path)?;
    let (image, colour) = colour::convert(img, &info, interpretation, format == image::ImageFormat::Png)?;
    let full_size = (image.width, image.height);
    Ok(LoadedImage { image, colour, lens_support: lens::Support::None, full_size, wb_base: RawWbBase::Fixed })
}

/// As [`load_image_colour_limited`], optionally bounding the kept working copy
/// to at most `max_pixels` pixels (0 disables the pixel cap and matches
/// [`load_image_colour_limited`] identically). Large Bayer/X-Trans RAWs use
/// banded development ([`bounded`]) so a full-resolution `f32` RGB frame is
/// never allocated; [`LoadedImage::full_size`] still reports the true upright
/// photograph dimensions.
pub fn load_image_colour_bounded(
    path: &Path,
    formats: Formats,
    wb: RawWhiteBalance,
    lens: LensCorrection,
    interpretation: &InputInterpretation,
    max_long_side: u32,
    max_pixels: usize,
) -> Result<LoadedImage> {
    load_image_colour_bounded_deferred_wb(path, formats, wb, lens, interpretation, max_long_side, max_pixels, false)
}

/// Like [`load_image_colour_bounded`], optionally allowing the RAW decoder to
/// skip the final 3×3 white-balance adjustment matrix (`defer_wb_adjustment`)
/// whenever applying it later is proven bit-identical to a full decode.
/// Check [`LoadedImage::wb_base`] to know whether the returned pixels still
/// need [`wb_adjustment_matrix`] applied.
#[allow(clippy::too_many_arguments)]
pub fn load_image_colour_bounded_deferred_wb(
    path: &Path,
    formats: Formats,
    wb: RawWhiteBalance,
    lens: LensCorrection,
    interpretation: &InputInterpretation,
    max_long_side: u32,
    max_pixels: usize,
    defer_wb_adjustment: bool,
) -> Result<LoadedImage> {
    if max_pixels == 0 {
        return load_image_colour_limited_inner(
            path,
            formats,
            wb,
            lens,
            interpretation,
            max_long_side,
            defer_wb_adjustment,
        );
    }
    let ext = extension(path);
    if is_raw_extension(&ext) {
        let kept = bounded::load_raw_path_kept(
            path,
            wb,
            lens,
            max_long_side,
            max_pixels as f64,
            bounded::Mode::AutoBayer,
        )?;
        return Ok(LoadedImage {
            image: kept.image,
            colour: InputColour::raw(kept.decoder),
            lens_support: kept.lens_support,
            full_size: kept.full_size,
            wb_base: RawWbBase::Fixed,
        });
    }
    if formats == Formats::TiffPngRaw && !matches!(ext.as_str(), "tif" | "tiff" | "png") {
        bail!("unsupported image format: .{ext} (supported: tiff, png, raw)");
    }
    let (img, info, format) = decode_no_limits(path)?;
    let (image, colour) = colour::convert(img, &info, interpretation, format == image::ImageFormat::Png)?;
    let full_size = (image.width, image.height);
    let target = bounded::kept_size(full_size.0, full_size.1, max_long_side, max_pixels as f64);
    let image = if target == full_size {
        image
    } else {
        bounded::downsample_reference(&image, target)
    };
    Ok(LoadedImage { image, colour, lens_support: lens::Support::None, full_size, wb_base: RawWbBase::Fixed })
}

/// Decode with the `image` crate's memory limits disabled and apply the
/// EXIF/TIFF orientation tag, keeping what the file says about its colour.
/// The default 512 MiB cap rejects large float TIFFs (a 60 MP 32-bit RGB
/// frame alone is ~720 MiB). Local files are trusted.
fn decode_no_limits(path: &Path) -> Result<(image::DynamicImage, colour::FileColour, image::ImageFormat)> {
    let mut reader = image::ImageReader::open(path)
        .with_context(|| format!("opening image: {}", path.display()))?
        .with_guessed_format()
        .with_context(|| format!("detecting image format: {}", path.display()))?;
    reader.no_limits();
    let format = reader.format().with_context(|| format!("unknown image format: {}", path.display()))?;
    let mut decoder = reader
        .into_decoder()
        .with_context(|| format!("decoding image: {}", path.display()))?;
    use image::ImageDecoder;
    let orientation = decoder.orientation().unwrap_or(image::metadata::Orientation::NoTransforms);
    let open = || std::fs::File::open(path).map(std::io::BufReader::new);
    let mut info = colour::FileColour {
        icc: decoder.icc_profile().ok().flatten(),
        exif: decoder.exif_metadata().ok().flatten(),
        cmyk: matches!(decoder.original_color_type(), image::ExtendedColorType::Cmyk8 | image::ExtendedColorType::Cmyk16),
        ..Default::default()
    };
    match format {
        image::ImageFormat::Png => info.png = open().ok().and_then(colour::tags::png_chunks),
        image::ImageFormat::Jpeg => info.cmyk |= open().ok().and_then(colour::tags::jpeg_components) == Some(4),
        image::ImageFormat::Tiff if info.icc.is_none() => info.icc = open().ok().and_then(colour::tags::tiff_icc),
        _ => {}
    }
    let mut img = image::DynamicImage::from_decoder(decoder)
        .with_context(|| format!("decoding image: {}", path.display()))?;
    img.apply_orientation(orientation);
    info.float = matches!(img, image::DynamicImage::ImageRgb32F(_) | image::DynamicImage::ImageRgba32F(_));
    info.gray = !img.color().has_color();
    Ok((img, info, format))
}

/// Decode a camera RAW file to **linear** sRGB primaries, with its EXIF
/// orientation applied.
///
/// Auto selects Apple's full-resolution RAW developer on macOS and rawler
/// elsewhere. Unsupported Apple formats fall back to rawler. Both produce
/// unclamped linear sRGB: values above 1 and negative (outside-sRGB)
/// coordinates are kept.
pub fn load_raw(path: &Path) -> Result<ImageBuf> {
    load_raw_with_wb(path, RawWhiteBalance::default())
}

/// Like [`load_raw`], using the selected input white balance. As shot uses
/// the camera white balance through the selected platform backend.
pub fn load_raw_with_wb(path: &Path, wb: RawWhiteBalance) -> Result<ImageBuf> {
    load_raw_impl(path, true, wb)
}

/// Same as [`load_raw`], but without applying the EXIF orientation.
/// The output keeps the sensor's native layout.
pub fn load_raw_unoriented(path: &Path) -> Result<ImageBuf> {
    load_raw_impl(path, false, RawWhiteBalance::default())
}

fn load_raw_impl(path: &Path, orient: bool, wb: RawWhiteBalance) -> Result<ImageBuf> {
    Ok(raw::decode_raw(
        path,
        raw::RawDecodeOptions {
            white_balance: wb,
            apply_orientation: orient,
            ..Default::default()
        },
        raw::RawDecoderPreference::Auto,
    )?
    .image)
}

/// A RAW developed by rawler, and the lens corrections it carries.
pub(crate) struct RawlerImage {
    pub image: ImageBuf,
    pub lens: lens::Support,
    /// LibRaw's version when it unpacked the sensor because rawler couldn't.
    pub libraw: Option<String>,
    /// The EXIF orientation (1 to 8), applied or not.
    pub orientation: u16,
    /// Whether `image` is a reusable WB base (`D65Unadjusted` / `Monochrome`)
    /// or `Fixed`.
    pub wb_base: RawWbBase,
}

/// Who unpacks the sensor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unpacker {
    /// rawler, and LibRaw where rawler can't.
    Rawler,
    /// LibRaw even where rawler could, for comparing the two: with rawler's
    /// metadata where it reads it, or only LibRaw's.
    #[allow(dead_code)]
    LibRaw,
    #[allow(dead_code)]
    LibRawOnly,
}

/// [`load_raw_rawler_with_deferred`] with the sensor unpacked as `unpacker` says.
pub(crate) fn load_raw_rawler_with_deferred(
    path: &Path,
    orient: bool,
    wb: RawWhiteBalance,
    lens: LensCorrection,
    unpacker: Unpacker,
    defer_wb: bool,
) -> Result<RawlerImage> {
    use rawler::rawsource::RawSource;
    wb.validate()?;
    let src =
        RawSource::new(path).with_context(|| format!("opening RAW file: {}", path.display()))?;
    develop_rawler_with(&src, orient, wb, lens, |_| XTransDemosaic::default(), unpacker, defer_wb)
}

/// [`load_raw_with_wb`] from the file's bytes, with rawler: for browsers,
/// which have no files.
pub fn load_raw_bytes(bytes: &[u8], wb: RawWhiteBalance) -> Result<ImageBuf> {
    wb.validate()?;
    Ok(develop_rawler(&rawler::rawsource::RawSource::new_from_slice(bytes), true, wb, LensCorrection::default(), |_| XTransDemosaic::default())?.image)
}

/// [`load_raw_bytes`] without turning the image upright, and the EXIF
/// orientation (1 to 8) that would: for a caller that shrinks it first,
/// which then turns a smaller copy.
pub fn load_raw_bytes_unoriented(bytes: &[u8], wb: RawWhiteBalance) -> Result<(ImageBuf, u16)> {
    let (image, orientation, _) = load_raw_bytes_unoriented_with(bytes, wb, LensCorrection::default(), |_| XTransDemosaic::default())?;
    Ok((image, orientation))
}

/// [`load_raw_bytes_unoriented`], demosaicing a Fuji X-Trans sensor as
/// `xtrans` says for its pixel count (the whole sensor's, before any crop).
/// Every other sensor ignores it. `lens` corrects its lens; what can comes
/// last.
pub fn load_raw_bytes_unoriented_with(
    bytes: &[u8],
    wb: RawWhiteBalance,
    lens: LensCorrection,
    xtrans: impl FnOnce(usize) -> XTransDemosaic,
) -> Result<(ImageBuf, u16, lens::Support)> {
    wb.validate()?;
    let src = rawler::rawsource::RawSource::new_from_slice(bytes);
    let developed = develop_rawler(&src, false, wb, lens, xtrans)?;
    Ok((developed.image, developed.orientation, developed.lens))
}

fn develop_rawler(
    src: &rawler::rawsource::RawSource,
    orient: bool,
    wb: RawWhiteBalance,
    lens_correction: LensCorrection,
    xtrans: impl FnOnce(usize) -> XTransDemosaic,
) -> Result<RawlerImage> {
    develop_rawler_with(src, orient, wb, lens_correction, xtrans, Unpacker::Rawler, false)
}

fn develop_rawler_with(
    src: &rawler::rawsource::RawSource,
    orient: bool,
    wb: RawWhiteBalance,
    lens_correction: LensCorrection,
    xtrans: impl FnOnce(usize) -> XTransDemosaic,
    unpacker: Unpacker,
    defer_wb: bool,
) -> Result<RawlerImage> {
    let unpacked = unpack_raw(src, unpacker)?;
    // Chosen from the first unpack's sensor, and kept for a LibRaw retry.
    let mut xtrans = Some(xtrans);
    let mut chosen = None;
    develop_or_retry_with_libraw(src, unpacked, || Ok(src), |src, raw, libraw| {
        let pixels = raw.width * raw.height;
        let xtrans = *chosen.get_or_insert_with(|| xtrans.take().expect("chosen once")(pixels));
        develop_unpacked(src, raw, libraw, orient, wb, lens_correction, xtrans, defer_wb)
    })
}

/// What LibRaw read when it unpacked the sensor: its version, and the EXIF
/// orientation when it used its own metadata rather than rawler's. `None`
/// when rawler decoded the file.
pub(crate) type LibRawUnpack = Option<(String, Option<u16>)>;

/// The sensor of `src`, unpacked as `unpacker` says: rawler, and LibRaw
/// where rawler can't (native only).
pub(crate) fn unpack_raw(
    src: &rawler::rawsource::RawSource,
    unpacker: Unpacker,
) -> Result<(rawler::RawImage, LibRawUnpack)> {
    let decoded = if unpacker == Unpacker::Rawler {
        rawler::decode(src, &rawler::decoders::RawDecodeParams::default())
    } else {
        Err(rawler::RawlerError::DecoderFailed("LibRaw requested".into()))
    };
    match decoded {
        Ok(raw) => Ok((after_rawler_decode(raw), None)),
        #[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
        Err(e) => {
            let metadata = if unpacker == Unpacker::LibRawOnly { libraw::Metadata::LibRaw } else { libraw::Metadata::Best };
            match libraw::unpack(src, metadata) {
                Ok(unpacked) => Ok((unpacked.raw, Some((unpacked.version, unpacked.orientation)))),
                Err(other) => bail!("RAW decode failed: {e:?}; {other}"),
            }
        }
        #[cfg(not(all(feature = "libraw", not(target_arch = "wasm32"))))]
        Err(e) => bail!("RAW decode failed: {e:?}"),
    }
}

/// Runs `develop` on what [`unpack_raw`] returned, a panic becoming an
/// error. When the metadata was rawler's (rawler decoded the file, or LibRaw
/// unpacked only the pixels) and the develop fails, the metadata is suspect,
/// as when rawler reads a crop past the sensor's edge (issue #50): LibRaw
/// unpacks the file again, from `reopen`, with its own metadata, and
/// `develop` runs once more. The web app has no LibRaw: there the first
/// failure is the error.
pub(crate) fn develop_or_retry_with_libraw<S: std::borrow::Borrow<rawler::rawsource::RawSource>, T>(
    src: S,
    (raw, libraw): (rawler::RawImage, LibRawUnpack),
    reopen: impl FnOnce() -> Result<S>,
    mut develop: impl FnMut(S, rawler::RawImage, LibRawUnpack) -> Result<T>,
) -> Result<T> {
    let rawler_metadata = matches!(libraw, None | Some((_, None)));
    match catch_panic(|| develop(src, raw, libraw)) {
        #[cfg(all(feature = "libraw", not(target_arch = "wasm32")))]
        Err(rawler_error) if rawler_metadata => {
            eprintln!("rawler could not develop this RAW ({rawler_error:#}); developing it with LibRaw");
            let src = reopen().map_err(|e| anyhow::anyhow!("{rawler_error:#}; {e:#}"))?;
            let unpacked = libraw::unpack(src.borrow(), libraw::Metadata::LibRaw).map_err(|e| anyhow::anyhow!("{rawler_error:#}; {e}"))?;
            catch_panic(|| develop(src, unpacked.raw, Some((unpacked.version, unpacked.orientation))))
                .map_err(|e| anyhow::anyhow!("{rawler_error:#}; LibRaw: {e:#}"))
        }
        developed => {
            let _ = (rawler_metadata, reopen);
            developed
        }
    }
}

/// `f`, with a panic (rawler still has `panic!`/`assert!` paths for unusual
/// files) turned into an error, so it can't take the app down.
pub(crate) fn catch_panic<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .map_err(|p| anyhow::anyhow!("RAW develop failed: panicked: {}", panic_message(&p)))?
}

#[cfg(test)]
thread_local! {
    /// Lets a test break what rawler decoded, as a misread crop would.
    static RAWLER_DECODED_HOOK: std::cell::Cell<Option<fn(&mut rawler::RawImage)>> = const { std::cell::Cell::new(None) };
}

#[cfg(test)]
fn after_rawler_decode(mut raw: rawler::RawImage) -> rawler::RawImage {
    if let Some(hook) = RAWLER_DECODED_HOOK.get() {
        hook(&mut raw);
    }
    raw
}

#[cfg(not(test))]
fn after_rawler_decode(raw: rawler::RawImage) -> rawler::RawImage {
    raw
}

/// The develop after [`develop_rawler_with`]'s unpack: `libraw` holds LibRaw's
/// version and orientation when LibRaw unpacked the sensor.
#[allow(clippy::too_many_arguments)]
fn develop_unpacked(
    src: &rawler::rawsource::RawSource,
    raw: rawler::RawImage,
    libraw: LibRawUnpack,
    orient: bool,
    wb: RawWhiteBalance,
    lens_correction: LensCorrection,
    xtrans: XTransDemosaic,
    defer_wb: bool,
) -> Result<RawlerImage> {
    let decode_params = rawler::decoders::RawDecodeParams::default();
    let gain_maps = if libraw.is_none() { gain_map::read_from(src) } else { Vec::new() };
    let area = lens_area(&raw);
    // Lens corrections are defined in sensor coordinates: before orientation.
    // Read profile beforehand so we know whether `lens::apply` runs before or
    // after WB.
    let profile = lens::read_profile_from(src, libraw.is_some(), lens_correction);
    let lens = lens::Support::of(profile.as_ref());
    let profile = profile.filter(|p| lens_correction.applies(p));
    let early = profile.as_ref().is_some_and(|p| p.precedes_white_balance());
    let late = profile.is_some() && !early;
    let (mut img, mut wb_base) = develop_decoded_with_deferred(raw, wb, xtrans, &gain_maps, early || (defer_wb && !late))?;
    if let Some(profile) = profile {
        let profile = if wb_base == RawWbBase::Monochrome { profile.monochrome() } else { profile };
        let area = area.filter(|a| a.developed == (img.width as usize, img.height as usize)).map(|a| a.area);
        lens::apply(&mut img, &profile, area);
    }
    if wb_base == RawWbBase::D65Unadjusted && !defer_wb {
        if let Some(matrix) = wb_adjustment_matrix(wb) {
            white_balance::apply_image(&mut img, &matrix);
        }
        wb_base = RawWbBase::Fixed;
    }
    // rawler still sets RawImage::orientation to Normal: read EXIF ourselves.
    let (libraw, orientation) = match libraw {
        Some((version, Some(orientation))) => (Some(version), orientation),
        Some((version, None)) => (Some(version), raw_exif_orientation(src, &decode_params)),
        None => (None, raw_exif_orientation(src, &decode_params)),
    };
    let image = if orient { img.oriented(orientation) } else { img };
    Ok(RawlerImage { image, lens, libraw, orientation, wb_base })
}

/// The active area (where DNG lens opcodes are defined) relative to the image
/// rawler develops: the default crop within it.
struct LensArea {
    area: lens::Area,
    developed: (usize, usize),
}

fn lens_area(raw: &rawler::RawImage) -> Option<LensArea> {
    let active = raw.active_area?;
    let crop = raw.crop_area.unwrap_or(active);
    if crop.p.x < active.p.x || crop.p.y < active.p.y {
        return None;
    }
    Some(LensArea {
        area: [
            active.p.x as f64 - crop.p.x as f64,
            active.p.y as f64 - crop.p.y as f64,
            active.d.w as f64,
            active.d.h as f64,
        ],
        developed: (crop.d.w, crop.d.h),
    })
}

/// Develop an already decoded sensor; shared with the opt-in bounded loader tests.
#[cfg(test)]
fn develop_decoded(raw: rawler::RawImage, wb: RawWhiteBalance) -> Result<ImageBuf> {
    develop_decoded_with(raw, wb, XTransDemosaic::default(), &[])
}

fn develop_decoded_with(
    raw: rawler::RawImage,
    wb: RawWhiteBalance,
    xtrans: XTransDemosaic,
    gain_maps: &[gain_map::GainMap],
) -> Result<ImageBuf> {
    Ok(develop_decoded_with_deferred(raw, wb, xtrans, gain_maps, false)?.0)
}

fn develop_decoded_with_deferred(
    mut raw: rawler::RawImage,
    wb: RawWhiteBalance,
    xtrans: XTransDemosaic,
    gain_maps: &[gain_map::GainMap],
    defer_wb: bool,
) -> Result<(ImageBuf, RawWbBase)> {
    use rawler::imgop::develop::{Intermediate, ProcessingStep, RawDevelop};
    let mut dev = RawDevelop { xtrans, ..RawDevelop::default() };
    // Our `calibrate` replaces rawler's, which clips (see there).
    dev.steps.retain(|s| !matches!(s, ProcessingStep::SRgb | ProcessingStep::Calibrate));
    let pre_gain = gain_map::has_pre_demosaic(gain_maps, &raw);
    // Scaled here, then gain maps, white balance and highlight
    // reconstruction before rawler demosaics (see `highlights`).
    dev.steps.retain(|s| !matches!(s, ProcessingStep::Rescale));
    // rawler guards `decode` against panics but not `develop_intermediate`,
    // which still has `panic!`/`unimplemented!`/`assert!` paths for unusual
    // files (e.g. Fuji SuperCCD with an active area, non-3x3 colour matrices
    // without a D65 entry). The GUI loads on its UI thread, so turn a panic
    // into an error instead of taking the app down.
    let (intermediate, wb_base) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<_> {
        white_balance::prepare(&mut raw, wb)?;
        let highlights = highlights::Highlights::new(&raw, wb, gain_maps);
        let has_hl_recon = highlights.has_reconstruction();
        raw.apply_scaling().map_err(|e| anyhow::anyhow!("{e:?}"))?;
        highlights.develop_full(&mut raw, gain_maps, pre_gain);
        // The develop consumes the sensor data, so it never holds a second
        // copy; the rest (the matrices, the white balance) calibrates.
        let meta = without_data(&mut raw);
        let mut intermediate = dev
            .develop_intermediate_owned(raw)
            .map_err(|e| anyhow::anyhow!("{e:?}"))?;
        if gain_map::has_post_demosaic_cfa(gain_maps, &meta)
            && meta.fuji_rotation_width.is_none()
            && let Intermediate::ThreeColor(ref mut pixels) = intermediate
        {
            let active = gain_map::active_rect(&meta);
            let crop = meta.crop_area.or(meta.active_area).unwrap_or(active);
            if pixels.width == crop.d.w && pixels.height == crop.d.h {
                gain_map::apply_cfa_post_demosaic(gain_maps, pixels, crop.p.x, crop.p.y, active);
            }
        }
        let mut intermediate = calibrate(&meta, intermediate);
        let mono = white_balance::is_monochrome(&meta);
        // Defer `white_balance::finish` only when no step before it read
        // temperature/tint: monochrome sensors ignore WB altogether; D65 color
        // sensors only read temperature/tint when highlight reconstruction ran.
        let wb_base = if mono {
            RawWbBase::Monochrome
        } else if defer_wb && wb.mode != RawWhiteBalanceMode::AsShot && !has_hl_recon {
            RawWbBase::D65Unadjusted
        } else {
            RawWbBase::Fixed
        };
        if wb_base != RawWbBase::D65Unadjusted {
            white_balance::finish(&mut intermediate, wb, mono)?;
        }
        Ok((intermediate, wb_base))
    }))
    .map_err(|p| anyhow::anyhow!("RAW develop failed: panicked: {}", panic_message(&p)))?
    .context("RAW develop failed")?;
    Ok((intermediate_to_image_buf(intermediate), wb_base))
}

/// A copy of `raw` without its sensor data.
fn without_data(raw: &mut rawler::RawImage) -> rawler::RawImage {
    let data = std::mem::replace(&mut raw.data, rawler::rawimage::RawImageData::Integer(Vec::new()));
    let meta = raw.clone();
    raw.data = data;
    meta
}

/// Where `profile` lies on another decoder's unoriented development of `path`
/// (Apple's), `size` pixels: `Some(None)` about the image itself (vendor
/// profiles), `Some(Some(area))` for a DNG frame. `None` when rawler would
/// develop a different frame, so the profile cannot be placed with confidence.
/// The database's corrections need only the same picture, at any size. Reads
/// metadata only.
#[cfg(all(target_os = "macos", feature = "apple-raw"))]
pub(crate) fn lens_placement(path: &Path, profile: &lens::Profile, size: (usize, usize)) -> Option<Option<lens::Area>> {
    let from_database = profile.source == lens::Source::Lensfun;
    let Some(raw) = raw_geometry(path) else { return from_database.then_some(None) };
    if profile.source == lens::Source::Dng {
        let area = lens_area(&raw)?;
        return (area.developed == size).then_some(Some(area.area));
    }
    let developed = raw.crop_area.or(raw.active_area).map(|r| r.d).unwrap_or_else(|| raw.dim());
    if from_database {
        let shape = |w: usize, h: usize| w as f64 / h as f64;
        return ((shape(developed.w, developed.h) / shape(size.0, size.1) - 1.0).abs() < 0.02).then_some(None);
    }
    ((developed.w, developed.h) == size).then_some(None)
}

/// The size of the picture rawler develops from `path`, unoriented, and where
/// `profile`'s area lies in it.
#[cfg(all(target_os = "macos", feature = "apple-raw"))]
pub(crate) fn lens_frame(path: &Path, profile: &lens::Profile) -> Option<((usize, usize), Option<lens::Area>)> {
    let raw = raw_geometry(path)?;
    if profile.source == lens::Source::Dng {
        let area = lens_area(&raw)?;
        return Some((area.developed, Some(area.area)));
    }
    let developed = raw.crop_area.or(raw.active_area).map(|r| r.d).unwrap_or_else(|| raw.dim());
    Some(((developed.w, developed.h), None))
}

/// A dummy decode: the geometry without the sensor data. rawler panics on
/// some malformed files.
#[cfg(all(target_os = "macos", feature = "apple-raw"))]
fn raw_geometry(path: &Path) -> Option<rawler::RawImage> {
    let src = rawler::rawsource::RawSource::new(path).ok()?;
    let params = rawler::decoders::RawDecodeParams::default();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rawler::get_decoder(&src).and_then(|d| d.raw_image(&src, &params, true)).ok()
    }))
    .ok()
    .flatten()
}

/// Text of a caught panic payload (`panic!` with a literal or a format).
fn panic_message(payload: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(s) = payload.downcast_ref::<&str>() {
        (*s).to_string()
    } else if let Some(s) = payload.downcast_ref::<String>() {
        s.clone()
    } else {
        "unknown panic".to_string()
    }
}

/// EXIF orientation tag (1..=8) of a RAW file, or 1 if it is missing or
/// unreadable. rawler only guards `decode` against panics, not the
/// metadata parsers. Orientation is best-effort (and the GUI calls this
/// on its UI thread), so a panic falls back to 1.
fn raw_exif_orientation(
    src: &rawler::rawsource::RawSource,
    params: &rawler::decoders::RawDecodeParams,
) -> u16 {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        rawler::get_decoder(src)
            .and_then(|d| d.raw_metadata(src, params))
            .ok()
            .and_then(|m| m.exif.orientation)
    }))
    .ok()
    .flatten()
    .unwrap_or(1)
}

/// rawler 0.8's Calibrate step (camera RGB → linear sRGB through the
/// camera's D65 matrix, Bradford-adapted when it has none), without its
/// final `clip_euclidean_norm_avg`. That clip floored negative channels
/// (colours outside sRGB) and rescaled every pixel with a channel above 1,
/// whether or not the sensor had clipped there, so bright but unclipped
/// highlights lost their linearity and saturation. Here the result stays
/// linear and unclamped.
///
/// Three-colour data arrives white balanced, its highlights reconstructed
/// (`highlights`). Four-colour sensors are balanced here and, as darktable
/// does for them, clipped to the white the least-gained channel reaches,
/// so a blown highlight turns white instead of the gains' colour.
fn calibrate(raw: &rawler::RawImage, intermediate: rawler::imgop::develop::Intermediate) -> rawler::imgop::develop::Intermediate {
    use rawler::imgop::develop::Intermediate;
    let (_, cam2rgb) = camera_matrices(raw);
    let develop = |cam: &[f32]| -> [f32; 3] {
        let mut rgb = [0.0f32; 3];
        for (c, &v) in cam.iter().enumerate() {
            for (i, out) in rgb.iter_mut().enumerate() {
                *out += cam2rgb[i][c] * v;
            }
        }
        rgb
    };
    match intermediate {
        Intermediate::ThreeColor(mut pixels) => {
            pixels.data.par_iter_mut().for_each(|p| *p = develop(p));
            Intermediate::ThreeColor(pixels)
        }
        Intermediate::FourColor(pixels) => {
            let wb = raw.wb_coeffs.map(|v| if v.is_finite() && v > 0.0 { v } else { 1.0 });
            let white = wb.iter().copied().fold(f32::INFINITY, f32::min);
            let data = pixels
                .data
                .par_iter()
                .map(|p| develop(&std::array::from_fn::<f32, 4, _>(|c| (p[c] * wb[c]).min(white))))
                .collect();
            Intermediate::ThreeColor(rawler::pixarray::Color2D::new_with(data, pixels.width, pixels.height))
        }
        mono @ Intermediate::Monochrome(_) => mono,
    }
}

/// The camera's matrices: linear sRGB → camera RGB, rows normalised so
/// white maps to white, and its pseudo-inverse.
pub(crate) fn camera_matrices(raw: &rawler::RawImage) -> ([[f32; 3]; 4], [[f32; 4]; 3]) {
    use rawler::imgop::matrix::{multiply, normalize, pseudo_inverse};
    use rawler::imgop::xyz::{Illuminant, SRGB_TO_XYZ_D65};
    use rawler::imgop::{chromatic_adaption::adapt_bradford, xyz::Illuminant as I};
    let (illuminant, matrix) = raw
        .color_matrix_find_first([I::D65, I::A, I::B, I::C, I::D50, I::D55, I::D75, I::Daylight, I::Flash])
        .unwrap_or((Illuminant::D65, vec![1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]));
    let matrix = if illuminant == Illuminant::D65 || matrix.len() != 9 {
        matrix
    } else {
        let m: [[f32; 3]; 3] = std::array::from_fn(|i| std::array::from_fn(|j| matrix[i * 3 + j]));
        adapt_bradford(&illuminant, &Illuminant::D65, &m).as_flattened().to_vec()
    };
    let mut xyz2cam = [[0.0f32; 3]; 4];
    for (i, row) in matrix.chunks_exact(3).take(4).enumerate() {
        xyz2cam[i].copy_from_slice(row);
    }
    let rgb2cam = normalize(multiply(&xyz2cam, &SRGB_TO_XYZ_D65));
    (rgb2cam, pseudo_inverse(rgb2cam))
}

/// Convert rawler's developed output to RGB, unclamped. Monochrome is copied
/// into all three channels; FourColor (only without calibration) drops the
/// fourth channel.
fn intermediate_to_image_buf(intermediate: rawler::imgop::develop::Intermediate) -> ImageBuf {
    use rawler::imgop::develop::Intermediate;

    let (w, h, scalars): (usize, usize, Vec<Scalar>) = match intermediate {
        Intermediate::Monochrome(pixels) => {
            let mut out = vec![from_f32(0.0); pixels.width * pixels.height * 3];
            out.par_chunks_exact_mut(3)
                .zip(pixels.data.par_iter())
                .for_each(|(dst, &v)| dst.fill(from_f32(v)));
            (pixels.width, pixels.height, out)
        }
        // The same f32s, in their buffer.
        #[cfg(not(feature = "precision-f64"))]
        Intermediate::ThreeColor(pixels) => (pixels.width, pixels.height, flatten_rgb(pixels.data)),
        #[cfg(feature = "precision-f64")]
        Intermediate::ThreeColor(pixels) => {
            let mut out = vec![from_f32(0.0); pixels.width * pixels.height * 3];
            out.par_chunks_exact_mut(3)
                .zip(pixels.data.par_iter())
                .for_each(|(dst, src)| {
                    dst.copy_from_slice(&[from_f32(src[0]), from_f32(src[1]), from_f32(src[2])]);
                });
            (pixels.width, pixels.height, out)
        }
        Intermediate::FourColor(pixels) => {
            let mut out = vec![from_f32(0.0); pixels.width * pixels.height * 3];
            out.par_chunks_exact_mut(3)
                .zip(pixels.data.par_iter())
                .for_each(|(dst, src)| {
                    dst.copy_from_slice(&[from_f32(src[0]), from_f32(src[1]), from_f32(src[2])]);
                });
            (pixels.width, pixels.height, out)
        }
    };
    ImageBuf::from_data(w as u32, h as u32, scalars)
}

/// RGB pixels as their channels, without a copy.
#[cfg(not(feature = "precision-f64"))]
fn flatten_rgb(pixels: Vec<[f32; 3]>) -> Vec<f32> {
    let mut pixels = std::mem::ManuallyDrop::new(pixels);
    let (ptr, len, capacity) = (pixels.as_mut_ptr(), pixels.len(), pixels.capacity());
    // SAFETY: [f32; 3] is three f32s with f32's alignment, so the allocation
    // is one of `capacity * 3` f32s, `len * 3` of them initialised.
    unsafe { Vec::from_raw_parts(ptr.cast::<f32>(), len * 3, capacity * 3) }
}

#[cfg(test)]
mod wb_tests;
#[cfg(test)]
mod dng_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_extension_list() {
        for ext in ["nef", "dng", "cr3", "arw", "raf", "orf", "rwl"] {
            assert!(is_raw_extension(ext), "{ext}");
        }
        for ext in ["png", "tif", "jpg", "NEF", ""] {
            assert!(!is_raw_extension(ext), "{ext}");
        }
    }

    // No real camera file reliably reaches every `Intermediate` variant:
    // with rawler 0.8's default steps, Calibrate always turns FourColor
    // into ThreeColor (falling back to an identity matrix), and Monochrome
    // needs a true monochrome sensor. So test the conversion on synthetic
    // data. 3 px wide x 2 px high so width/height mixups show.
    mod intermediate {
        use super::super::intermediate_to_image_buf;
        use rawler::imgop::develop::Intermediate;
        use rawler::pixarray::{Color2D, PixF32};
        use spektrafilm_math::precision::{Scalar, from_f32};

        fn s(v: &[f32]) -> Vec<Scalar> {
            v.iter().copied().map(from_f32).collect()
        }

        #[test]
        fn monochrome_is_copied_into_rgb_unclamped() {
            let px = vec![0.25, -0.5, 1.5, 0.0, -0.0, 0.125];
            let img =
                intermediate_to_image_buf(Intermediate::Monochrome(PixF32::new_with(px, 3, 2)));
            assert_eq!((img.width, img.height), (3, 2));
            #[rustfmt::skip]
            let want = s(&[
                0.25, 0.25, 0.25,  -0.5, -0.5, -0.5,  1.5, 1.5, 1.5,
                0.0, 0.0, 0.0,     -0.0, -0.0, -0.0,  0.125, 0.125, 0.125,
            ]);
            assert_eq!(img.data, want);
        }

        #[test]
        fn three_color_keeps_channel_order_unclamped() {
            let px = vec![
                [0.1, 0.2, 0.3],
                [-1.0, 0.5, 2.0],
                [0.0, -0.25, 0.75],
                [1.0, 1.0, -1.0],
                [0.4, 0.5, 0.6],
                [0.7, 0.8, 0.9],
            ];
            let img =
                intermediate_to_image_buf(Intermediate::ThreeColor(Color2D::new_with(px, 3, 2)));
            assert_eq!((img.width, img.height), (3, 2));
            #[rustfmt::skip]
            let want = s(&[
                0.1, 0.2, 0.3,  -1.0, 0.5, 2.0,  0.0, -0.25, 0.75,
                1.0, 1.0, -1.0,  0.4, 0.5, 0.6,  0.7, 0.8, 0.9,
            ]);
            assert_eq!(img.data, want);
        }

        #[test]
        fn four_color_drops_fourth_channel_and_clamps() {
            let px = vec![
                [0.1, 0.2, 0.3, 9.0],
                [-1.0, 0.5, 2.0, 9.0],
                [0.0, -0.25, 0.75, -9.0],
                [1.0, 1.0, -1.0, 9.0],
                [0.4, 0.5, 0.6, 9.0],
                [0.7, 0.8, 0.9, 9.0],
            ];
            let img =
                intermediate_to_image_buf(Intermediate::FourColor(Color2D::new_with(px, 3, 2)));
            assert_eq!((img.width, img.height), (3, 2));
            #[rustfmt::skip]
            let want = s(&[
                0.1, 0.2, 0.3,  -1.0, 0.5, 2.0,  0.0, -0.25, 0.75,
                1.0, 1.0, -1.0,  0.4, 0.5, 0.6,  0.7, 0.8, 0.9,
            ]);
            assert_eq!(img.data, want);
        }
    }

    #[test]
    fn panic_message_reads_str_and_string_payloads() {
        // libtest captures the panic output, so no need to touch the
        // (process-global) panic hook.
        let quiet = |f: fn()| panic_message(&std::panic::catch_unwind(f).unwrap_err());
        assert_eq!(quiet(|| panic!("literal")), "literal");
        assert_eq!(quiet(|| panic!("formatted {}", 42)), "formatted 42");
        assert_eq!(quiet(|| std::panic::panic_any(7u8)), "unknown panic");
    }

    #[test]
    fn cli_mode_rejects_other_formats() {
        let err = load_image(Path::new("does-not-matter.jpg"), Formats::TiffPngRaw).unwrap_err();
        assert_eq!(
            err.to_string(),
            "unsupported image format: .jpg (supported: tiff, png, raw)"
        );
    }

    mod hasselblad_3fr {
        use super::*;
        use rawler::formats::tiff::Value;
        use rawler::imgop::xyz::Illuminant;
        use rawler::rawsource::RawSource;

        struct TiffBuilder {
            buf: Vec<u8>,
        }

        impl TiffBuilder {
            fn new() -> Self {
                let mut buf = Vec::new();
                buf.extend_from_slice(b"II");
                buf.extend_from_slice(&42u16.to_le_bytes());
                buf.extend_from_slice(&8u32.to_le_bytes());
                Self { buf }
            }

            fn append(&mut self, data: &[u8]) -> u32 {
                if self.buf.len() % 2 == 1 {
                    self.buf.push(0);
                }
                let off = self.buf.len() as u32;
                self.buf.extend_from_slice(data);
                off
            }

            fn write_ifd(&mut self, mut entries: Vec<(u16, u16, u32, [u8; 4])>) -> u32 {
                entries.sort_by_key(|e| e.0);
                if self.buf.len() % 2 == 1 {
                    self.buf.push(0);
                }
                let off = self.buf.len() as u32;
                self.buf.extend_from_slice(&(entries.len() as u16).to_le_bytes());
                for (tag, typ, count, val) in entries {
                    self.buf.extend_from_slice(&tag.to_le_bytes());
                    self.buf.extend_from_slice(&typ.to_le_bytes());
                    self.buf.extend_from_slice(&count.to_le_bytes());
                    self.buf.extend_from_slice(&val);
                }
                self.buf.extend_from_slice(&0u32.to_le_bytes());
                off
            }

            fn patch_ifd0(&mut self, off: u32) {
                self.buf[4..8].copy_from_slice(&off.to_le_bytes());
            }
        }

        fn build_synthetic_3fr(include_wb: bool, four_channel_black: bool, orientation: u16) -> Vec<u8> {
            let mut tb = TiffBuilder::new();
            let make_off = tb.append(b"Hasselblad\0");
            let model_off = tb.append(b"Hasselblad X1D\0");
            // Embedded ColorMatrix1 distinct from x1d.toml's [0.5002, -0.0878, ...].
            let cm1: [(i32, i32); 9] = [
                (4932, 10000), (-835, 10000), (141, 10000),
                (-4878, 10000), (11868, 10000), (3437, 10000),
                (-1138, 10000), (1961, 10000), (7067, 10000),
            ];
            let mut cm1_bytes = Vec::new();
            for (n, d) in cm1 {
                cm1_bytes.extend_from_slice(&n.to_le_bytes());
                cm1_bytes.extend_from_slice(&d.to_le_bytes());
            }
            let cm1_off = tb.append(&cm1_bytes);
            let wb_bytes: Vec<u8> = [(4645u32, 10000u32), (10000, 10000), (6173, 10000)]
                .iter()
                .flat_map(|(n, d)| [n.to_le_bytes(), d.to_le_bytes()].concat())
                .collect();
            let wb_off = tb.append(&wb_bytes);

            // 8x6 RGB8 uncompressed preview in IFD0.
            let preview_bytes = vec![128u8; 8 * 6 * 3];
            let preview_off = tb.append(&preview_bytes);
            let bps_off = tb.append(&[8, 0, 8, 0, 8, 0]);

            // Sensor raw data: 120x120 u16 (exceeds x1d.toml active_area [46, 96, 58, 0] -> wait, use 200x200).
            let (raw_w, raw_h) = (200u32, 200u32);
            let mut raw_bytes = Vec::with_capacity((raw_w * raw_h * 2) as usize);
            for y in 0..raw_h {
                for x in 0..raw_w {
                    let val: u16 = 256 + (((x * 13 + y * 7) % 4096) as u16);
                    raw_bytes.extend_from_slice(&val.to_le_bytes());
                }
            }
            let raw_off = tb.append(&raw_bytes);

            let (bl_count, bl_bytes) = if four_channel_black {
                let mut b = Vec::new();
                for n in [256u32, 257, 258, 259] {
                    b.extend_from_slice(&n.to_le_bytes());
                    b.extend_from_slice(&1u32.to_le_bytes());
                }
                (4u32, b)
            } else {
                let mut b = Vec::new();
                b.extend_from_slice(&256u32.to_le_bytes());
                b.extend_from_slice(&1u32.to_le_bytes());
                (1u32, b)
            };
            let bl_off = tb.append(&bl_bytes);
            let crop_origin_off = tb.append(&[50u32.to_le_bytes(), 100u32.to_le_bytes()].concat());
            let crop_size_off = tb.append(&[64u32.to_le_bytes(), 48u32.to_le_bytes()].concat());

            let sub_ifd = tb.write_ifd(vec![
                (254, 4, 1, 0u32.to_le_bytes()),
                (256, 4, 1, raw_w.to_le_bytes()),
                (257, 4, 1, raw_h.to_le_bytes()),
                (258, 3, 1, [16, 0, 0, 0]),
                (259, 3, 1, [1, 0, 0, 0]),
                (262, 3, 1, [32803u16 as u8, (32803u16 >> 8) as u8, 0, 0]),
                (273, 4, 1, raw_off.to_le_bytes()),
                (277, 3, 1, [1, 0, 0, 0]),
                (279, 4, 1, ((raw_w * raw_h * 2) as u32).to_le_bytes()),
                (50714, 5, bl_count, bl_off.to_le_bytes()),
                (50717, 4, 1, 65535u32.to_le_bytes()),
                (50719, 4, 2, crop_origin_off.to_le_bytes()),
                (50720, 4, 2, crop_size_off.to_le_bytes()),
            ]);

            let mut ifd0_entries = vec![
                (254, 4, 1, 1u32.to_le_bytes()),
                (256, 3, 1, [8, 0, 0, 0]),
                (257, 3, 1, [6, 0, 0, 0]),
                (258, 3, 3, bps_off.to_le_bytes()),
                (259, 3, 1, [1, 0, 0, 0]),
                (262, 3, 1, [2, 0, 0, 0]),
                (271, 2, 11, make_off.to_le_bytes()),
                (272, 2, 15, model_off.to_le_bytes()),
                (273, 4, 1, preview_off.to_le_bytes()),
                (274, 3, 1, [orientation as u8, 0, 0, 0]),
                (277, 3, 1, [3, 0, 0, 0]),
                (279, 4, 1, (preview_bytes.len() as u32).to_le_bytes()),
                (330, 4, 1, sub_ifd.to_le_bytes()),
                (50721, 10, 9, cm1_off.to_le_bytes()),
            ];
            if include_wb {
                ifd0_entries.push((50728, 5, 3, wb_off.to_le_bytes()));
            }
            let ifd0 = tb.write_ifd(ifd0_entries);
            tb.patch_ifd0(ifd0);
            tb.buf
        }

        #[test]
        fn decodes_3fr_with_embedded_matrix_rational_black_crop_and_preview() {
            let bytes = build_synthetic_3fr(true, true, 8);
            let src = RawSource::new_from_slice(&bytes);
            let raw = rawler::decode(&src, &rawler::decoders::RawDecodeParams::default()).expect("3FR decode");
            assert_eq!((raw.width, raw.height), (200, 200));
            assert_eq!(raw.blacklevel.as_vec(), vec![256.0, 257.0, 258.0, 259.0]);
            let crop = raw.crop_area.expect("crop area");
            assert_eq!((crop.p.x, crop.p.y, crop.d.w, crop.d.h), (50, 100, 64, 48));
            let d65 = raw.color_matrix.get(&Illuminant::D65).expect("embedded D65 matrix");
            assert!((d65[0] - 0.4932).abs() < 1e-4, "expected embedded matrix, got {:?}", d65);
            assert!(raw.dng_tags.contains_key(&50721));
            assert!(matches!(raw.dng_tags.get(&50728), Some(Value::Rational(_))));
            assert_eq!(raw_exif_orientation(&src, &Default::default()), 8);

            let dec = rawler::get_decoder(&src).expect("decoder");
            let preview = dec.preview_image(&src, &Default::default()).expect("preview ok").expect("preview some");
            assert_eq!((preview.width(), preview.height()), (8, 6));
        }

        #[test]
        fn missing_as_shot_neutral_does_not_panic() {
            let bytes = build_synthetic_3fr(false, false, 1);
            let src = RawSource::new_from_slice(&bytes);
            let raw = rawler::decode(&src, &rawler::decoders::RawDecodeParams::default()).expect("3FR decode without WB");
            assert!(raw.wb_coeffs.iter().all(|v| v.is_nan()));
            assert_eq!(raw.blacklevel.as_vec(), vec![256.0]);
        }
    }
}
