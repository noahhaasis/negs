//! The reference for Prep › Match camera brightness (`CameraBrightnessReference.swift`):
//! a RAW's embedded camera preview, never a new development, or a JPEG, PNG
//! or TIFF's own pixels, as a small sRGB PNG the helper's `place_exposure`
//! fits the developed photograph's brightness to. The platform-neutral part
//! is `spektrafilm_io::brightness`, which the browser shares.

use std::path::Path;

use anyhow::Result;

pub use spektrafilm_io::brightness::{CameraPreview, failure, same_shape};
#[cfg(test)]
pub use spektrafilm_io::brightness::Unusable;
use spektrafilm_io::brightness::{LONG_SIDE, unusable};

/// A RAW's embedded preview, oriented, as the reference for a photograph of
/// `expected` size (the helper's decoded source). The camera must say it is
/// sRGB: the preview is only a brightness reference, and its colorimetry
/// has to be known.
pub fn camera_reference(path: &Path, expected: (u32, u32)) -> Result<Vec<u8>> {
    camera_png(&read_camera_preview(path)?, expected)
}

/// The slow part of [`camera_reference`] (reading the file, decoding its
/// preview, its colour), which runs while the helper decodes the
/// photograph, before its size is known.
pub fn read_camera_preview(path: &Path) -> Result<CameraPreview> {
    CameraPreview::read(&std::fs::read(path)?)
}

/// [`camera_reference`] from a preview [`read_camera_preview`] read.
pub fn camera_png(preview: &CameraPreview, expected: (u32, u32)) -> Result<Vec<u8>> {
    encoded(preview.reference(expected)?, "The camera preview couldn’t be read.")
}

/// The reference for `source` at `expected` size: the camera preview `read`
/// (if given, else read now) for a RAW, else the file's own pixels.
pub fn reference(source: &Path, raw: bool, read: Option<Result<CameraPreview>>, expected: (u32, u32)) -> Result<Vec<u8>> {
    if !raw {
        crate::thumbnail::com_thread();
        return file_reference(source, expected);
    }
    match read {
        Some(preview) => camera_png(&preview?, expected),
        None => camera_reference(source, expected),
    }
}

/// A JPEG, PNG or TIFF as its own brightness reference: the file is what the
/// camera (or the editor before Negs) made, so the developed photo should be
/// about as bright. Transparent and floating-point files are refused: the
/// engine drops alpha and reads untagged floats as linear.
pub fn file_reference(path: &Path, expected: (u32, u32)) -> Result<Vec<u8>> {
    const UNREADABLE: &str = "The photograph couldn’t be read for matching.";
    if spektrafilm_io::heic::is_heic_path(path) {
        let rgb = spektrafilm_io::brightness::file_reference(path, expected)?;
        return encoded(rgb, UNREADABLE);
    }
    match pixel_kind(path) {
        Some(Kind { alpha: true, .. }) => return unusable("Transparent images can’t be matched."),
        Some(Kind { float: true, .. }) => return unusable("Floating-point images can’t be matched."),
        Some(_) => {}
        None => return unusable(UNREADABLE),
    }
    let Ok(decoded) = crate::thumbnail::decode_file(path, LONG_SIDE, true) else { return unusable(UNREADABLE) };
    if decoded.width < 2 || decoded.height < 2 || expected.0 == 0 || expected.1 == 0 {
        return unusable(UNREADABLE);
    }
    if !same_shape(decoded.width as f64 / decoded.height as f64, expected.0 as f64 / expected.1 as f64) {
        return unusable("The photograph’s orientation couldn’t be matched.");
    }
    let Some(rgba) = image::RgbaImage::from_raw(decoded.width, decoded.height, decoded.rgba) else { return unusable(UNREADABLE) };
    encoded(spektrafilm_io::brightness::reduced(rgba), UNREADABLE)
}

/// An opaque 8-bit sRGB PNG, as the helper's reference.
fn encoded(rgb: image::RgbImage, unreadable: &str) -> Result<Vec<u8>> {
    let mut png = Vec::new();
    if image::DynamicImage::ImageRgb8(rgb).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).is_err() {
        return unusable(unreadable);
    }
    Ok(png)
}

struct Kind {
    alpha: bool,
    float: bool,
}

/// Whether the file's first frame has transparency or floating-point values.
#[cfg(windows)]
fn pixel_kind(path: &Path) -> Option<Kind> {
    use windows::Win32::Foundation::GENERIC_READ;
    use windows::Win32::Graphics::Imaging::*;
    use windows::core::{Interface, PCWSTR};
    use crate::platform::wide;

    crate::thumbnail::com_thread();
    unsafe {
        let factory = crate::thumbnail::factory().ok()?;
        let name = wide(path);
        let decoder = factory.CreateDecoderFromFilename(PCWSTR(name.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let format = decoder.GetFrame(0).ok()?.GetPixelFormat().ok()?;
        let info: IWICPixelFormatInfo2 = factory.CreateComponentInfo(&format).ok()?.cast().ok()?;
        let alpha = info.SupportsTransparency().ok()?.as_bool();
        let representation = info.GetNumericRepresentation().ok()?;
        let float = representation == WICPixelFormatNumericRepresentationFloat || representation == WICPixelFormatNumericRepresentationFixed;
        Some(Kind { alpha, float })
    }
}

#[cfg(not(windows))]
fn pixel_kind(path: &Path) -> Option<Kind> {
    use image::{ColorType, ImageDecoder, ImageReader};
    let decoder = ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_decoder().ok()?;
    let color = decoder.color_type();
    let alpha = color.has_alpha();
    let float = matches!(color, ColorType::Rgb32F | ColorType::Rgba32F);
    Some(Kind { alpha, float })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG has no camera preview; a plain one is its own reference, and a
    /// transparent one is refused.
    #[test]
    fn files_are_their_own_reference() {
        let dir = std::env::temp_dir().join(format!("negs-brightness-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let opaque = dir.join("opaque.png");
        image::RgbImage::from_fn(900, 600, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 128])).save(&opaque).unwrap();
        assert!(camera_reference(&opaque, (900, 600)).is_err());
        let png = file_reference(&opaque, (900, 600)).unwrap();
        let reference = image::load_from_memory(&png).unwrap();
        assert_eq!((reference.width(), reference.height()), (512, 341));
        let turned = file_reference(&opaque, (600, 900)).unwrap_err();
        assert_eq!(failure(&turned).0, "The photograph’s orientation couldn’t be matched.");
        let clear = dir.join("clear.png");
        image::RgbaImage::from_pixel(64, 64, image::Rgba([10, 20, 30, 0])).save(&clear).unwrap();
        assert_eq!(failure(&file_reference(&clear, (64, 64)).unwrap_err()), ("Transparent images can’t be matched.".into(), true));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
