//! Film Borders: Negs' presentation borders around JPEGs, without the film
//! engine (getnegs.com/film-borders, `film-borders/` in this repository).
//!
//! A JPEG is decoded and turned upright, scaled so that its long edge
//! *with the border* comes out at the size asked for, bordered by
//! `spektrafilm_io::border` (as the editor's exports are) and encoded again
//! with its camera EXIF and colour profile. The page previews with the same
//! code on small RGBA copies.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Cursor;

use anyhow::{Context, Result, anyhow, bail, ensure};
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{DynamicImage, ImageDecoder, ImageEncoder, ImageReader, RgbImage};
use serde::Deserialize;
use spektrafilm_io::crop::Crop;
use spektrafilm_io::border::{
    self, BorderOptions, BorderStyle, FilmFormat, Rgb, film_geometry, keyline_width, margin,
};
use spektrafilm_io::film35::{EdgePrint, Kind, STOCKS, Strip};
use spektrafilm_io::ImageMetadata;
use spektrafilm_io::metadata::read_exif_blob;
use wasm_bindgen::prelude::*;

/// The page's settings, the same for every photo of a batch except the
/// frame number.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    /// "solid", "keyline", "film" (120) or "35mm".
    pub style: String,
    /// The mat (solid, keyline) as a fraction of the photo's long edge.
    #[serde(default = "default_width")]
    pub width: f64,
    /// The mat around the 120 frame.
    #[serde(default)]
    pub film_width: f64,
    #[serde(default = "default_line")]
    pub line: f64,
    #[serde(default = "white")]
    pub color: String,
    #[serde(default = "black")]
    pub line_color: String,
    /// The 35mm strip's film profile, for its edge print and rebate.
    #[serde(default)]
    pub film: String,
    /// Custom edge text in place of the film's.
    #[serde(default)]
    pub custom: Option<Custom>,
    /// Pad to 3:4 for Instagram.
    #[serde(default)]
    pub instagram: bool,
    /// The finished JPEG's long edge, border included.
    #[serde(default)]
    pub long_edge: u32,
    #[serde(default = "default_quality")]
    pub quality: u8,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Custom {
    pub text: String,
    /// "neg", "slide" or "bw".
    pub kind: String,
}

fn default_width() -> f64 {
    0.03
}
fn default_line() -> f64 {
    0.004
}
fn default_quality() -> u8 {
    92
}
fn white() -> String {
    "#ffffff".into()
}
fn black() -> String {
    "#000000".into()
}

impl Settings {
    fn style(&self) -> Result<BorderStyle> {
        self.style.parse()
    }

    fn options(&self) -> Result<BorderOptions> {
        let style = self.style()?;
        Ok(BorderOptions {
            width: Some(if style == BorderStyle::Film { self.film_width } else { self.width }),
            line: self.line,
            color: self.color.parse::<Rgb>()?,
            line_color: self.line_color.parse::<Rgb>()?,
        })
    }

    /// The 35mm strip for a `w` × `h` photo and frame number `frame`.
    fn strip(&self, w: u32, h: u32, frame: u32, material: bool) -> Result<Strip> {
        let format = FilmFormat::of(w, h)
            .with_context(|| format!("A 35mm strip needs a 3:2 or 3:4 photo, not {w} × {h}"))?;
        let mut strip = if material {
            Strip::load_with(&load_data, &self.film, format)?
        } else {
            Strip::new(&self.film, format)
        };
        if let Some(custom) = &self.custom {
            let kind = match custom.kind.as_str() {
                "slide" => Kind::Slide,
                "bw" => Kind::BlackAndWhite,
                _ => Kind::Negative,
            };
            let text = custom.text.trim().to_uppercase();
            let words = if text.is_empty() { Vec::new() } else { vec![text] };
            strip = strip.with_words(kind, words);
        }
        strip.frame = frame;
        Ok(strip)
    }

    /// The size of a `w` × `h` photo with its border, without drawing it.
    pub fn bordered_size(&self, w: u32, h: u32) -> Result<(u32, u32)> {
        let style = self.style()?;
        let (bw, bh) = match style {
            BorderStyle::Solid => {
                let m = margin(w, h, self.width);
                (w + 2 * m, h + 2 * m)
            }
            BorderStyle::Keyline => {
                let m = margin(w, h, self.width) + keyline_width(w, h, self.line);
                (w + 2 * m, h + 2 * m)
            }
            BorderStyle::Film => {
                let m = film_geometry(w, h).0 + margin(w, h, self.film_width);
                (w + 2 * m, h + 2 * m)
            }
            BorderStyle::Film35 => self.strip(w, h, 0, false)?.canvas(w, h),
        };
        Ok(if self.instagram { border::instagram_canvas(bw, bh, style) } else { (bw, bh) })
    }

    /// The size to scale a `w` × `h` photo to so that, with its border,
    /// its long edge is `long_edge` (or as close as whole pixels allow).
    pub fn photo_size(&self, w: u32, h: u32) -> Result<(u32, u32)> {
        ensure!(self.long_edge >= 16, "The long edge is too small");
        let long = w.max(h) as f64;
        let size = |p: u32| {
            let k = p as f64 / long;
            (((w as f64 * k).round() as u32).max(1), ((h as f64 * k).round() as u32).max(1))
        };
        let (bw, bh) = self.bordered_size(w, h)?;
        let guess = (long * self.long_edge as f64 / bw.max(bh) as f64).round() as i64;
        let mut best: Option<((u32, u32), i64)> = None;
        for p in (guess - 6).max(1)..=guess + 6 {
            let (pw, ph) = size(p as u32);
            let Ok((bw, bh)) = self.bordered_size(pw, ph) else { continue };
            let miss = (bw.max(bh) as i64 - self.long_edge as i64).abs();
            if best.is_none_or(|(_, m)| miss < m) {
                best = Some(((pw, ph), miss));
            }
        }
        best.map(|(s, _)| s).context("No size fits this border")
    }

    /// `rgb`, a `w` × `h` photo, with its border.
    pub fn border(&self, rgb: &[u8], w: u32, h: u32, frame: u32) -> Result<(Vec<u8>, u32, u32)> {
        let style = self.style()?;
        let options = self.options()?;
        let (out, ow, oh) = if style == BorderStyle::Film35 {
            border::add_strip_rgb8(rgb, w, h, &self.strip(w, h, frame, true)?)
        } else {
            border::add_border_rgb8_with(rgb, w, h, style, &options, &self.film, &load_data)?
        };
        Ok(if self.instagram {
            border::extend_for_instagram_rgb8(&out, ow, oh, style, &options)
        } else {
            (out, ow, oh)
        })
    }
}

thread_local! {
    static DATA: RefCell<HashMap<String, DynamicImage>> = RefCell::new(HashMap::new());
}

/// Border material (`borders/film.png`, `borders/35mm/material.png`) the
/// page registered.
fn load_data(path: &str) -> Result<DynamicImage> {
    DATA.with(|d| d.borrow().get(path).cloned())
        .ok_or_else(|| anyhow!("missing border material: {path}"))
}

fn js_error(e: anyhow::Error) -> JsError {
    JsError::new(&format!("{e:#}"))
}

#[wasm_bindgen(start)]
pub fn start() {
    console_error_panic_hook::set_once();
}

/// Register a border texture by its path in the data directory.
#[wasm_bindgen(js_name = registerData)]
pub fn register_data(path: &str, bytes: &[u8]) -> Result<(), JsError> {
    let image = image::load_from_memory(bytes).map_err(|e| JsError::new(&format!("{path}: {e}")))?;
    DATA.with(|d| d.borrow_mut().insert(path.to_owned(), image));
    Ok(())
}

/// The films with a 35mm edge print, as JSON: `[{ id, kind, print, words }]`
/// with `kind` "neg", "slide" or "bw" and `print` "still", "cine" or
/// "print".
#[wasm_bindgen]
pub fn stocks() -> String {
    let list: Vec<_> = STOCKS
        .iter()
        .map(|(id, kind, print)| {
            let kind = match kind {
                Kind::Negative => "neg",
                Kind::Slide => "slide",
                Kind::BlackAndWhite => "bw",
            };
            let (print, words): (&str, Vec<&str>) = match print {
                EdgePrint::Still(words) => ("still", words.to_vec()),
                EdgePrint::Cine { product, .. } => ("cine", vec![product]),
                EdgePrint::Print(text) => ("print", vec![text]),
            };
            serde_json::json!({ "id": id, "kind": kind, "print": print, "words": words })
        })
        .collect();
    serde_json::to_string(&list).unwrap()
}

#[wasm_bindgen]
pub struct Image {
    pub width: u32,
    pub height: u32,
    bytes: Vec<u8>,
}

#[wasm_bindgen]
impl Image {
    /// The pixels (RGBA for previews) or the JPEG file, handed over once.
    #[wasm_bindgen(js_name = takeBytes)]
    pub fn take_bytes(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.bytes)
    }
}

/// The finished size of a `w` × `h` photo (upright) with `settings`, and
/// the size the photo is scaled to inside its border: `[w, h, photo w, photo h]`.
#[wasm_bindgen(js_name = outputSize)]
pub fn output_size(w: u32, h: u32, settings: &str) -> Result<Vec<u32>, JsError> {
    let settings: Settings = serde_json::from_str(settings)?;
    let (pw, ph) = settings.photo_size(w, h).map_err(js_error)?;
    let (bw, bh) = settings.bordered_size(pw, ph).map_err(js_error)?;
    Ok(vec![bw, bh, pw, ph])
}

/// A preview: `rgba`, a small upright copy of the photo, with its border.
#[wasm_bindgen]
pub fn preview(rgba: &[u8], w: u32, h: u32, settings: &str, frame: u32) -> Result<Image, JsError> {
    let settings: Settings = serde_json::from_str(settings)?;
    if rgba.len() != (w as usize) * (h as usize) * 4 {
        return Err(JsError::new("the bytes aren't width × height RGBA"));
    }
    let rgb: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    let (out, ow, oh) = settings.border(&rgb, w, h, frame).map_err(js_error)?;
    let mut bytes = Vec::with_capacity(out.len() / 3 * 4);
    for p in out.chunks_exact(3) {
        bytes.extend_from_slice(&[p[0], p[1], p[2], 255]);
    }
    Ok(Image { width: ow, height: oh, bytes })
}

/// The finished JPEG for the JPEG file `bytes`, with `edit` (an [`Edit`]
/// as JSON, or empty for none).
#[wasm_bindgen(js_name = exportJpeg)]
pub fn export_jpeg(bytes: &[u8], settings: &str, frame: u32, edit: &str) -> Result<Image, JsError> {
    let settings: Settings = serde_json::from_str(settings)?;
    let edit: Edit = if edit.trim().is_empty() { Edit::default() } else { serde_json::from_str(edit)? };
    let (jpeg, width, height) = export(bytes, &settings, frame, &edit).map_err(js_error)?;
    Ok(Image { width, height, bytes: jpeg })
}

/// One photo's own crop, straightening and quarter turns, as the page's
/// crop.js keeps them: the rectangle and angle in the upright photo
/// (EXIF orientation applied), then `turns` quarter turns clockwise.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct Edit {
    #[serde(default)]
    pub crop: Option<Crop>,
    #[serde(default)]
    pub turns: i32,
}

impl Edit {
    /// `photo` cropped, straightened and turned.
    pub fn apply(&self, photo: RgbImage) -> Result<RgbImage> {
        let photo = match self.crop {
            Some(crop) => {
                crop.validate()?;
                if crop.angle != 0.0 {
                    straighten(&photo, &crop)
                } else {
                    let (x, y, w, h) = crop.pixels(photo.width(), photo.height());
                    if (x, y, w, h) == (0, 0, photo.width(), photo.height()) {
                        photo
                    } else {
                        imageops::crop_imm(&photo, x, y, w, h).to_image()
                    }
                }
            }
            None => photo,
        };
        Ok(match self.turns.rem_euclid(4) {
            1 => imageops::rotate90(&photo),
            2 => imageops::rotate180(&photo),
            3 => imageops::rotate270(&photo),
            _ => photo,
        })
    }
}

/// The straightened crop of `image`, sampled bilinearly as
/// `spektrafilm_io::crop::Crop::apply` samples it (edge pixels repeat).
fn straighten(image: &RgbImage, crop: &Crop) -> RgbImage {
    let (width, height) = image.dimensions();
    let (cw, ch) = crop.straightened_size(width, height);
    let (iw, ih) = (width as f64, height as f64);
    let (cx, cy) = (iw / 2.0, ih / 2.0);
    let (origin_x, origin_y) = (crop.x * iw, crop.y * ih);
    let (sin, cos) = crop.angle.to_radians().sin_cos();
    let (max_x, max_y) = (width - 1, height - 1);
    let src = image.as_raw();
    RgbImage::from_fn(cw, ch, |u, v| {
        let (dx, dy) = (origin_x + u as f64 + 0.5 - cx, origin_y + v as f64 + 0.5 - cy);
        let sx = (cx + dx * cos + dy * sin - 0.5).clamp(0.0, max_x as f64);
        let sy = (cy - dx * sin + dy * cos - 0.5).clamp(0.0, max_y as f64);
        let (x0, y0) = (sx.floor() as u32, sy.floor() as u32);
        let (x1, y1) = ((x0 + 1).min(max_x), (y0 + 1).min(max_y));
        let (fx, fy) = (sx - x0 as f64, sy - y0 as f64);
        let at = |x: u32, y: u32, c: usize| src[(y as usize * width as usize + x as usize) * 3 + c] as f64;
        image::Rgb(std::array::from_fn(|c| {
            let top = at(x0, y0, c) * (1.0 - fx) + at(x1, y0, c) * fx;
            let bottom = at(x0, y1, c) * (1.0 - fx) + at(x1, y1, c) * fx;
            (top * (1.0 - fy) + bottom * fy).round_ties_even().clamp(0.0, 255.0) as u8
        }))
    })
}

/// Decode, edit, scale, border and encode one photo.
pub fn export(bytes: &[u8], settings: &Settings, frame: u32, edit: &Edit) -> Result<(Vec<u8>, u32, u32)> {
    let (photo, icc, metadata) = decode(bytes)?;
    let photo = edit.apply(photo)?;
    let (pw, ph) = settings.photo_size(photo.width(), photo.height())?;
    let photo = if (pw, ph) == photo.dimensions() {
        photo
    } else {
        imageops::resize(&photo, pw, ph, FilterType::Lanczos3)
    };
    let (rgb, w, h) = settings.border(photo.as_raw(), pw, ph, frame)?;
    drop(photo);
    let mut jpeg = Vec::with_capacity(w as usize * h as usize / 4);
    let mut encoder = JpegEncoder::new_with_quality(&mut jpeg, settings.quality.clamp(1, 100));
    // Orientation becomes 1: the rotation is in the pixels now.
    let exif = metadata.unwrap_or_default().to_exif_blob(w, h)?;
    encoder.set_exif_metadata(exif).map_err(|e| anyhow!("EXIF: {e}"))?;
    if let Some(icc) = icc {
        encoder.set_icc_profile(icc).map_err(|e| anyhow!("ICC profile: {e}"))?;
    }
    encoder.write_image(&rgb, w, h, image::ExtendedColorType::Rgb8).context("encoding the JPEG")?;
    Ok((jpeg, w, h))
}

/// A JPEG, upright, with its colour profile and camera metadata.
fn decode(bytes: &[u8]) -> Result<(RgbImage, Option<Vec<u8>>, Option<ImageMetadata>)> {
    let reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    if reader.format() != Some(image::ImageFormat::Jpeg) {
        bail!("This isn't a JPEG");
    }
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder.orientation()?;
    let icc = decoder.icc_profile()?;
    let metadata = decoder.exif_metadata().ok().flatten().and_then(|blob| read_exif_blob(&blob));
    let mut image = DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    Ok((image.into_rgb8(), icc, metadata))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(style: &str, instagram: bool) -> Settings {
        serde_json::from_value(serde_json::json!({
            "style": style, "film": "kodak_portra_400", "instagram": instagram, "longEdge": 3000,
            "width": 0.05, "filmWidth": 0.02,
        }))
        .unwrap()
    }

    #[test]
    fn the_long_edge_includes_the_border() {
        for style in ["solid", "keyline", "film", "35mm"] {
            for instagram in [false, true] {
                let s = settings(style, instagram);
                for (w, h) in [(6000, 4000), (4000, 6000), (4500, 6000), (1500, 1000)] {
                    let (pw, ph) = s.photo_size(w, h).unwrap();
                    let (bw, bh) = s.bordered_size(pw, ph).unwrap();
                    let long = bw.max(bh) as i64;
                    assert!((long - 3000).abs() <= 1, "{style} {instagram} {w}×{h}: {bw}×{bh}");
                }
            }
        }
    }

    #[test]
    fn the_size_matches_the_border_drawn() {
        let film = image::RgbaImage::new(2518, 1550);
        let material = image::GrayAlphaImage::new(4750, 4375);
        DATA.with(|d| {
            d.borrow_mut().insert(border::FILM_TEXTURE.into(), DynamicImage::ImageRgba8(film));
            d.borrow_mut().insert(spektrafilm_io::film35::MATERIAL.into(), DynamicImage::ImageLumaA8(material));
        });
        for style in ["solid", "keyline", "film", "35mm"] {
            let mut s = settings(style, true);
            s.custom = Some(Custom { text: "negs 400".into(), kind: "bw".into() });
            let (w, h) = (300, 200);
            let (_, bw, bh) = s.border(&vec![128; w * h * 3], w as u32, h as u32, 7).unwrap();
            assert_eq!((bw, bh), s.bordered_size(w as u32, h as u32).unwrap(), "{style}");
        }
    }

    #[test]
    fn edits_crop_straighten_and_turn() {
        let photo = RgbImage::from_fn(600, 400, |x, y| image::Rgb([(x / 3) as u8, (y / 2) as u8, 0]));
        let crop = |x, y, width, height, angle| Some(Crop { x, y, width, height, angle });
        let size = |e: Edit| e.apply(photo.clone()).unwrap().dimensions();
        assert_eq!(size(Edit::default()), (600, 400));
        assert_eq!(size(Edit { crop: None, turns: 1 }), (400, 600));
        assert_eq!(size(Edit { crop: None, turns: -1 }), (400, 600));
        assert_eq!(size(Edit { crop: crop(0.25, 0.0, 0.5, 1.0, 0.0), turns: 0 }), (300, 400));
        assert_eq!(size(Edit { crop: crop(0.1, 0.1, 0.8, 0.8, 3.0), turns: 3 }), (320, 480));
        // A quarter turn clockwise puts the bottom-left corner top left.
        let turned = Edit { crop: None, turns: 1 }.apply(photo.clone()).unwrap();
        assert_eq!(turned.get_pixel(0, 0), photo.get_pixel(0, 399));
        // Straightening by nothing samples the pixels themselves.
        let same = Edit { crop: crop(0.0, 0.0, 1.0, 1.0, 1e-12), turns: 0 }.apply(photo.clone()).unwrap();
        assert_eq!(same.get_pixel(123, 45), photo.get_pixel(123, 45));
        assert!(Edit { crop: crop(0.5, 0.0, 0.9, 1.0, 0.0), turns: 0 }.apply(photo.clone()).is_err());
    }

    #[test]
    fn exif_survives_and_rotation_is_baked_in() {
        // A 3 × 2 JPEG tagged Orientation 6 (turn a quarter clockwise).
        let mut src = Vec::new();
        let mut enc = JpegEncoder::new_with_quality(&mut src, 95);
        let mut meta = spektrafilm_io::ImageMetadata { make: Some("Negs".into()), ..Default::default() };
        meta.exif.orientation = Some(6);
        enc.set_exif_metadata(meta.to_exif_blob(30, 20).unwrap()).unwrap();
        enc.write_image(&vec![200; 30 * 20 * 3], 30, 20, image::ExtendedColorType::Rgb8).unwrap();
        // to_exif_blob always writes Orientation 1, so patch the tag in.
        // An IFD entry: tag, type SHORT, count 1, value 1.
        let le = [0x12, 0x01, 0x03, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, 0x00];
        let be = [0x01, 0x12, 0x00, 0x03, 0x00, 0x00, 0x00, 0x01, 0x00, 0x01];
        if let Some(at) = src.windows(10).position(|w| w == le) {
            src[at + 8] = 6;
        } else {
            let at = src.windows(10).position(|w| w == be).expect("Orientation tag");
            src[at + 9] = 6;
        }

        let s: Settings = serde_json::from_value(serde_json::json!({ "style": "solid", "width": 0.0, "longEdge": 300 })).unwrap();
        let (jpeg, w, h) = export(&src, &s, 1, &Edit::default()).unwrap();
        assert_eq!((w, h), (200, 300));
        let out = spektrafilm_io::metadata::read_metadata_bytes(&jpeg).expect("metadata");
        assert_eq!(out.make.as_deref(), Some("Negs"));
    }
}
