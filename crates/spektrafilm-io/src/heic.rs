//! HEIC/HEIF/HIF decoding, header probing, metadata extraction, thumbnails,
//! and 8/10-bit HEIC encoding backed by vendored `libheif` + `libde265` + `x265`.
//!
//! Extension and container-magic helpers are always available (including
//! `wasm32`) so format routing stays shared across desktop, CLI, Android, and
//! browser builds.

use std::path::Path;

/// Lower-case HEIF/HEIC extensions supported for import.
pub fn is_heic_extension(ext: &str) -> bool {
    matches!(ext, "heic" | "heif" | "hif")
}

/// True if `path` has a HEIC/HEIF/HIF extension (case-insensitive).
pub fn is_heic_path(path: &Path) -> bool {
    is_heic_extension(&crate::extension(path))
}

/// Compatible ISOBMFF brands that identify a HEIF/HEIC still image file.
const HEIF_BRANDS: [&[u8; 4]; 10] = [
    b"heic", b"heix", b"hevc", b"hevx", b"mif1", b"msf1", b"heim", b"heis", b"hevm", b"hevs",
];

/// True if `bytes` begins with an ISO BMFF `ftyp` box declaring a HEIF/HEIC brand.
pub fn is_heif_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return false;
    }
    let box_size = u32::from_be_bytes(bytes[0..4].try_into().unwrap()) as usize;
    let end = box_size.min(bytes.len());
    if end < 12 {
        return false;
    }
    let major = &bytes[8..12];
    if HEIF_BRANDS.iter().any(|b| *b == major) {
        return true;
    }
    let mut at = 16;
    while at + 4 <= end {
        let brand = &bytes[at..at + 4];
        if HEIF_BRANDS.iter().any(|b| *b == brand) {
            return true;
        }
        at += 4;
    }
    false
}

/// Returns the ITU-T H.273 / CICP `nclx` tuple `[primaries, transfer, matrix, full_range]`
/// matching an exported `RgbColourspace` and `linear` flag.
pub fn nclx_for_output(space_name: &str, linear: bool) -> Option<[u8; 4]> {
    let primaries = match space_name {
        "sRGB" => 1,
        "DCI-P3" => 11,
        "Display P3" => 12,
        "ITU-R BT.2020" | "Rec. 2020" => 9,
        _ => return None,
    };
    let transfer = if linear {
        8
    } else if matches!(space_name, "sRGB" | "Display P3") {
        13
    } else {
        // BT.2020 / DCI-P3: rely on the embedded ICC profile for exact curve.
        return None;
    };
    // Matrix 1 (BT.709) / 9 (BT.2020) matches x265 4:2:0; full range = 1.
    let matrix = if primaries == 9 { 9 } else { 1 };
    Some([primaries, transfer, matrix, 1])
}

/// Convert interleaved `u16` samples in `0..=((1 << bit_depth) - 1)` to full
/// 16-bit `0..=65535` range suitable for `image::DynamicImage::ImageRgb16`.
pub fn scale_bits_to_u16(samples: &[u16], bit_depth: u8) -> Vec<u16> {
    let bd = bit_depth.clamp(1, 16) as u32;
    let max_val = (1u32 << bd) - 1;
    if max_val == 65535 {
        return samples.to_vec();
    }
    samples
        .iter()
        .map(|&v| ((u32::from(v.min(max_val as u16)) * 65535 + max_val / 2) / max_val) as u16)
        .collect()
}

/// Convert interleaved 16-bit samples (`0..=65535`) to 10-bit (`0..=1023`).
pub fn scale_u16_to_u10(samples: &[u16]) -> Vec<u16> {
    samples
        .iter()
        .map(|&v| ((u32::from(v) * 1023 + 32767) / 65535) as u16)
        .collect()
}

#[cfg(all(feature = "heif", not(target_arch = "wasm32")))]
mod native {
    use super::*;
    use crate::colour::FileColour;
    use crate::metadata::ImageMetadata;
    use anyhow::{Context, Result, anyhow, ensure};
    use image::{DynamicImage, ImageBuffer, Rgb};
    use spektrafilm_math::precision::{srgb_encode, to_f64};

    fn to_dynamic(decoded: negs_libheif::DecodedHeif) -> Result<(DynamicImage, FileColour)> {
        let info = FileColour {
            icc: decoded.icc,
            exif: decoded.exif,
            heif_nclx: decoded.nclx,
            ..Default::default()
        };
        let img = match decoded.pixels {
            negs_libheif::HeifPixels::Rgb8(px) => {
                let buf = ImageBuffer::<Rgb<u8>, _>::from_raw(decoded.width, decoded.height, px)
                    .ok_or_else(|| anyhow!("invalid HEIF RGB8 dimensions"))?;
                DynamicImage::ImageRgb8(buf)
            }
            negs_libheif::HeifPixels::RgbU16(px) => {
                let scaled = scale_bits_to_u16(&px, decoded.bit_depth);
                let buf = ImageBuffer::<Rgb<u16>, _>::from_raw(decoded.width, decoded.height, scaled)
                    .ok_or_else(|| anyhow!("invalid HEIF RGB16 dimensions"))?;
                DynamicImage::ImageRgb16(buf)
            }
        };
        Ok((img, info))
    }

    pub fn decode_bytes(bytes: &[u8]) -> Result<(DynamicImage, FileColour)> {
        let decoded = negs_libheif::decode(bytes).map_err(|e| anyhow!("HEIC decode failed: {e}"))?;
        to_dynamic(decoded)
    }

    pub fn decode_path(path: &Path) -> Result<(DynamicImage, FileColour)> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("reading HEIC image: {}", path.display()))?;
        decode_bytes(&bytes)
    }

    pub fn probe_dimensions(path: &Path) -> Result<(u32, u32)> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("reading HEIC header: {}", path.display()))?;
        let info = negs_libheif::probe(&bytes).map_err(|e| anyhow!("HEIC probe failed: {e}"))?;
        Ok((info.width, info.height))
    }

    pub fn read_exif_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
        negs_libheif::read_exif(bytes).ok().flatten()
    }

    pub fn read_exif_path(path: &Path) -> Option<Vec<u8>> {
        let bytes = std::fs::read(path).ok()?;
        read_exif_bytes(&bytes)
    }

    /// Decode a colour-managed (including HDR PQ/HLG → SDR sRGB) RGBA8
    /// thumbnail for UI strips, grids, placeholders, and Show Original.
    /// Returns `(rgba8, width, height, full_width, full_height)`.
    pub fn decode_thumbnail_rgba(path: &Path, max_pixels: u32) -> Result<(Vec<u8>, u32, u32, u32, u32)> {
        let bytes = std::fs::read(path)
            .with_context(|| format!("reading HEIC thumbnail: {}", path.display()))?;
        let target = max_pixels.max(1);
        let decoded = negs_libheif::decode_thumbnail(&bytes, target)
            .map_err(|e| anyhow!("HEIC thumbnail decode failed: {e}"))?;
        let (full_w, full_h) = (decoded.full_width.max(1), decoded.full_height.max(1));
        let (mut img, info) = to_dynamic(decoded)?;
        let (w, h) = (img.width(), img.height());
        if w.max(h) > target {
            img = img.resize(target, target, image::imageops::FilterType::Triangle);
        }
        let (lin, _) = crate::colour::convert(img, &info, &Default::default(), false)?;
        let (ow, oh) = (lin.width, lin.height);
        let mut rgba = Vec::with_capacity(ow as usize * oh as usize * 4);
        for p in lin.data.chunks_exact(3) {
            let r = (to_f64(srgb_encode(p[0])).clamp(0.0, 1.0) * 255.0).round() as u8;
            let g = (to_f64(srgb_encode(p[1])).clamp(0.0, 1.0) * 255.0).round() as u8;
            let b = (to_f64(srgb_encode(p[2])).clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
        Ok((rgba, ow, oh, full_w, full_h))
    }

    pub fn encode_rgb8(
        rgb: &[u8],
        width: u32,
        height: u32,
        quality: u8,
        lossless: bool,
        color_space: &str,
        linear: bool,
        icc: &[u8],
        metadata: Option<&ImageMetadata>,
        xmp: Option<&str>,
    ) -> Result<Vec<u8>> {
        ensure!(
            rgb.len() == (width as usize) * (height as usize) * 3,
            "HEIC RGB8 buffer size mismatch for {width}x{height}"
        );
        let exif = metadata
            .cloned()
            .unwrap_or_default()
            .to_exif_blob(width, height)?;
        let nclx = if lossless {
            // RGB identity matrix (0) with full range (1) for lossless.
            nclx_for_output(color_space, linear).map(|[p, t, _, _]| [p, t, 0, 1])
        } else {
            nclx_for_output(color_space, linear)
        };
        negs_libheif::encode(negs_libheif::EncodeInput {
            pixels: negs_libheif::EncodePixels::Rgb8(rgb),
            width,
            height,
            quality,
            lossless,
            nclx,
            icc: (!icc.is_empty()).then_some(icc),
            exif: Some(&exif),
            xmp: xmp.map(|s| s.as_bytes()),
        })
        .map_err(|e| anyhow!("HEIC encode failed: {e}"))
    }

    pub fn encode_rgb10(
        rgb10: &[u16],
        width: u32,
        height: u32,
        quality: u8,
        lossless: bool,
        color_space: &str,
        linear: bool,
        icc: &[u8],
        metadata: Option<&ImageMetadata>,
        xmp: Option<&str>,
    ) -> Result<Vec<u8>> {
        ensure!(
            rgb10.len() == (width as usize) * (height as usize) * 3,
            "HEIC RGB10 buffer size mismatch for {width}x{height}"
        );
        let exif = metadata
            .cloned()
            .unwrap_or_default()
            .to_exif_blob(width, height)?;
        let nclx = if lossless {
            nclx_for_output(color_space, linear).map(|[p, t, _, _]| [p, t, 0, 1])
        } else {
            nclx_for_output(color_space, linear)
        };
        negs_libheif::encode(negs_libheif::EncodeInput {
            pixels: negs_libheif::EncodePixels::Rgb10(rgb10),
            width,
            height,
            quality,
            lossless,
            nclx,
            icc: (!icc.is_empty()).then_some(icc),
            exif: Some(&exif),
            xmp: xmp.map(|s| s.as_bytes()),
        })
        .map_err(|e| anyhow!("HEIC encode failed: {e}"))
    }

    pub fn save_heic_rgb8(
        rgb: &[u8],
        width: u32,
        height: u32,
        path: &Path,
        quality: u8,
        lossless: bool,
        color_space: &str,
        linear: bool,
        icc: &[u8],
        metadata: Option<&ImageMetadata>,
        xmp: Option<&str>,
    ) -> Result<()> {
        let bytes = encode_rgb8(rgb, width, height, quality, lossless, color_space, linear, icc, metadata, xmp)?;
        std::fs::write(path, bytes).with_context(|| format!("saving HEIC: {}", path.display()))
    }

    pub fn save_heic_rgb10(
        rgb10: &[u16],
        width: u32,
        height: u32,
        path: &Path,
        quality: u8,
        lossless: bool,
        color_space: &str,
        linear: bool,
        icc: &[u8],
        metadata: Option<&ImageMetadata>,
        xmp: Option<&str>,
    ) -> Result<()> {
        let bytes = encode_rgb10(rgb10, width, height, quality, lossless, color_space, linear, icc, metadata, xmp)?;
        std::fs::write(path, bytes).with_context(|| format!("saving HEIC: {}", path.display()))
    }
}

#[cfg(all(feature = "heif", not(target_arch = "wasm32")))]
pub use native::*;
