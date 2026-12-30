//! Exporting the camera's JPEG of a RAW+JPEG pair: as it is, byte for byte,
//! or turned as the photograph is in Negs, which only changes its EXIF
//! orientation. Its pixels are written again only for another size or format.

use std::io::Cursor;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use image::metadata::Orientation as Exif;
use image::{DynamicImage, ImageDecoder, RgbImage};
use spektrafilm_io::colour::tags::{ExifColour, exif_colour};
use spektrafilm_io::encoding::Encoding;
use spektrafilm_io::resize::{self, Fit};
use spektrafilm_io::save::{SaveOptions, save_rgb8_with_options, save_rgb8_with_profile};
use spektrafilm_math::image::ImageBuf;

use crate::batch::Options;
use crate::crop::Orientation;
use crate::model::{Edge, ExportSize, OutputFormat};

/// Writes `source` as a batch's file `destination`, turned by `turned`. No
/// film and no edit but that, and `rating` as an export has it.
pub fn export(source: &Path, destination: &Path, options: &Options, turned: Orientation, rating: Option<i32>) -> Result<()> {
    let mut bytes = std::fs::read(source).with_context(|| format!("reading {}", source.display()))?;
    ensure!(bytes.starts_with(&[0xFF, 0xD8]), "The camera’s JPEG couldn’t be read.");
    let as_it_is = options.output_format() == OutputFormat::Jpeg && options.size().edge == Edge::Full && turn_exif(&mut bytes, turned);
    let mut staging = destination.file_name().unwrap_or_default().to_os_string();
    // The writer goes by the extension, so it stays last.
    staging.push(format!(".negs-partial.{}", options.output_format().extension()));
    let staging = destination.with_file_name(staging);
    let written = (|| {
        if as_it_is {
            std::fs::write(&staging, &bytes)?;
        } else {
            write_again(&bytes, &staging, options, turned)?;
        }
        // A phone's packet describes more than the photograph (its HDR gain
        // map): replacing it would lose that.
        if let Some(rating) = rating.filter(|_| !as_it_is || !holds_gain_map(&bytes)) {
            negs_library::xmp::embed_in_file(&staging, rating)?;
        }
        crate::platform::replace_file(&staging, destination)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&staging);
    }
    written
}

fn holds_gain_map(jpeg: &[u8]) -> bool {
    // In the packet, which comes before the picture.
    let head = &jpeg[..jpeg.len().min(1 << 18)];
    [&b"hdr-gain-map"[..], b"hdrgm", b"HDRGainMap"].iter().any(|mark| head.windows(mark.len()).any(|w| w == *mark))
}

/// A picture's EXIF orientation and then `turned`, as one EXIF orientation.
/// Each of the eight is a mirroring or none, then quarter turns clockwise.
fn turned_exif(exif: u8, turned: Orientation) -> u8 {
    const ALL: [(bool, i32); 8] = [(false, 0), (true, 0), (false, 2), (true, 2), (true, 3), (false, 1), (true, 1), (false, 3)];
    let (flip, turns) = ALL[usize::from(exif.clamp(1, 8)) - 1];
    // Mirrored after them, the first turns go the other way.
    let together = (flip != turned.flip, (turned.turns + if turned.flip { -turns } else { turns }).rem_euclid(4));
    ALL.iter().position(|o| *o == together).unwrap_or(0) as u8 + 1
}

/// Turns a JPEG by its EXIF orientation alone. False, and unchanged, if it
/// has none to change.
fn turn_exif(jpeg: &mut [u8], turned: Orientation) -> bool {
    if turned == Orientation::new(0, false) {
        return true;
    }
    let Some((at, little)) = orientation_at(jpeg) else { return false };
    let field = [jpeg[at], jpeg[at + 1]];
    let now = if little { u16::from_le_bytes(field) } else { u16::from_be_bytes(field) };
    let new = u16::from(turned_exif(u8::try_from(now).unwrap_or(1), turned));
    jpeg[at..at + 2].copy_from_slice(&if little { new.to_le_bytes() } else { new.to_be_bytes() });
    true
}

/// Where the main picture's EXIF orientation is, and its byte order.
fn orientation_at(jpeg: &[u8]) -> Option<(usize, bool)> {
    let mut at = 2;
    while *jpeg.get(at)? == 0xFF {
        let marker = *jpeg.get(at + 1)?;
        if marker == 0xDA || marker == 0xD9 {
            return None;
        }
        let length = u16::from_be_bytes(jpeg.get(at + 2..at + 4)?.try_into().ok()?) as usize;
        let body = jpeg.get(at + 4..at + 2 + length)?;
        if let Some(tiff) = body.strip_prefix(b"Exif\0\0").filter(|_| marker == 0xE1) {
            return orientation_in(tiff).map(|(field, little)| (at + 10 + field, little));
        }
        at += 2 + length;
    }
    None
}

fn orientation_in(tiff: &[u8]) -> Option<(usize, bool)> {
    let little = tiff.starts_with(b"II");
    let short = |at: usize| {
        let b: [u8; 2] = tiff.get(at..at + 2)?.try_into().ok()?;
        Some(if little { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    };
    let b: [u8; 4] = tiff.get(4..8)?.try_into().ok()?;
    let ifd = if little { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) } as usize;
    (0..short(ifd)? as usize)
        .map(|i| ifd + 2 + 12 * i)
        .find(|&entry| short(entry) == Some(0x0112) && short(entry + 2) == Some(3) && tiff.len() >= entry + 12)
        .map(|entry| (entry + 8, little))
}

/// Decodes the JPEG and saves it upright in the batch's size and format,
/// in its own colours.
fn write_again(jpeg: &[u8], destination: &Path, options: &Options, turned: Orientation) -> Result<()> {
    let mut decoder = image::codecs::jpeg::JpegDecoder::new(Cursor::new(jpeg)).context("The camera’s JPEG couldn’t be read.")?;
    let exif = decoder.exif_metadata().ok().flatten();
    let icc = decoder.icc_profile().ok().flatten();
    let own = decoder.orientation().unwrap_or(Exif::NoTransforms).to_exif();
    let mut picture = DynamicImage::from_decoder(decoder).context("The camera’s JPEG couldn’t be read.")?;
    picture.apply_orientation(Exif::from_exif(turned_exif(own, turned)).unwrap_or(Exif::NoTransforms));
    let adobe = icc.is_none() && exif.as_deref().and_then(exif_colour) == Some(ExifColour::AdobeRgb);
    let space = if adobe { "Adobe RGB (1998)" } else { "sRGB" };
    let picture = fitted(picture.into_rgb8(), options.size(), space);
    let (width, height) = picture.dimensions();
    let metadata = exif.as_deref().and_then(spektrafilm_io::metadata::read_exif_blob);
    let save = SaveOptions { jpeg_quality: options.jpeg_quality.clamp(1, 100) as u8, bit_depth: Some(8), color_space: space.into(), ..SaveOptions::default() };
    match icc {
        Some(icc) => save_rgb8_with_profile(&picture, width, height, destination, metadata.as_ref(), &save, icc),
        None => save_rgb8_with_options(&picture, width, height, destination, metadata.as_ref(), &save),
    }
}

/// Fitted as an export's picture is: in linear light, never enlarged.
fn fitted(picture: RgbImage, size: ExportSize, space: &str) -> RgbImage {
    let fit = match size.edge {
        Edge::Full => return picture,
        Edge::Long => Fit::LongEdge(size.pixels),
        Edge::Short => Fit::ShortEdge(size.pixels),
    };
    let (width, height) = picture.dimensions();
    if fit.dimensions(width, height) == (width, height) {
        return picture;
    }
    let values = picture.as_raw().iter().map(|&v| f32::from(v) / 255.0).collect();
    match resize::fit(&ImageBuf::from_data(width, height, values), fit, Encoding::new(space, true)) {
        Some(small) => {
            let bytes = small.data.iter().map(|&v| (v.clamp(0.0, 1.0) * 255.0).round() as u8).collect();
            RgbImage::from_raw(small.width, small.height, bytes).unwrap_or(picture)
        }
        None => picture,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 6 × 4, red on the left and blue on the right, with an EXIF orientation.
    fn camera(orientation: u8) -> Vec<u8> {
        let picture = RgbImage::from_fn(48, 32, |x, _| if x < 24 { image::Rgb([220, 20, 20]) } else { image::Rgb([20, 20, 220]) });
        let mut tiff = b"II*\0\x08\0\0\0\x01\0".to_vec();
        tiff.extend([0x12, 0x01, 3, 0, 1, 0, 0, 0, orientation, 0, 0, 0, 0, 0, 0, 0]);
        let mut out = Vec::new();
        let mut encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95);
        image::ImageEncoder::set_exif_metadata(&mut encoder, tiff).unwrap();
        encoder.encode_image(&picture).unwrap();
        out
    }

    /// The picture as a viewer shows it.
    fn seen(jpeg: &[u8]) -> RgbImage {
        let mut decoder = image::ImageReader::new(Cursor::new(jpeg)).with_guessed_format().unwrap().into_decoder().unwrap();
        let orientation = decoder.orientation().unwrap();
        let mut picture = DynamicImage::from_decoder(decoder).unwrap();
        picture.apply_orientation(orientation);
        picture.into_rgb8()
    }

    struct Files(std::path::PathBuf);
    impl Drop for Files {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn exported(name: &str, jpeg: &[u8], options: &Options, turned: Orientation, rating: Option<i32>) -> Vec<u8> {
        let files = Files(std::env::temp_dir().join(format!("negs-camera-jpeg-{}-{name}", std::process::id())));
        std::fs::create_dir_all(&files.0).unwrap();
        let (from, to) = (files.0.join("a.jpg"), files.0.join(format!("b.{}", options.output_format().extension())));
        std::fs::write(&from, jpeg).unwrap();
        export(&from, &to, options, turned, rating).unwrap();
        assert_eq!(std::fs::read(&from).unwrap(), jpeg, "the camera's file is never written");
        assert_eq!(std::fs::read_dir(&files.0).unwrap().count(), 2, "nothing left beside it");
        std::fs::read(&to).unwrap()
    }

    #[test]
    fn a_jpeg_is_copied_byte_for_byte() {
        let jpeg = camera(6);
        let none = Orientation::new(0, false);
        assert_eq!(exported("same", &jpeg, &Options::default(), none, None), jpeg);
        let rated = exported("rated", &jpeg, &Options::default(), none, Some(4));
        assert_eq!(negs_library::xmp::read_rating(&rated), Some(4));
        assert_eq!(seen(&rated), seen(&jpeg));
    }

    #[test]
    fn turning_it_keeps_its_pixels_and_matches_turning_the_picture() {
        for own in 1..=8 {
            for (turns, flip) in [(1, false), (2, false), (3, false), (0, true), (1, true), (3, true)] {
                let jpeg = camera(own);
                let turned = exported(&format!("turn-{own}-{turns}-{flip}"), &jpeg, &Options::default(), Orientation::new(turns, flip), None);
                assert_eq!(turned.len(), jpeg.len());
                assert!(turned.iter().zip(&jpeg).filter(|(a, b)| a != b).count() <= 1, "only the orientation changes");
                let mut wanted = DynamicImage::from(seen(&jpeg));
                if flip {
                    wanted = wanted.fliph();
                }
                for _ in 0..turns {
                    wanted = wanted.rotate90();
                }
                assert_eq!(seen(&turned), wanted.into_rgb8(), "orientation {own}, {turns} turns, flip {flip}");
            }
        }
    }

    #[test]
    fn another_size_or_format_is_written_upright() {
        let small = Options { edge: Edge::Long.key().into(), pixels: 24, ..Options::default() };
        let picture = seen(&exported("small", &camera(6), &small, Orientation::new(0, false), None));
        assert_eq!(picture.dimensions(), (16, 24), "turned by its EXIF, then fitted");
        assert!(picture.get_pixel(8, 3)[0] > 180 && picture.get_pixel(8, 20)[2] > 180);
        let tiff = Options { format: OutputFormat::Tiff.key().into(), bit_depth: 16, ..Options::default() };
        let picture = seen(&exported("tiff", &camera(1), &tiff, Orientation::new(1, false), Some(3)));
        assert_eq!(picture.dimensions(), (32, 48));
        assert!(picture.get_pixel(16, 6)[0] > 180);
    }
}
