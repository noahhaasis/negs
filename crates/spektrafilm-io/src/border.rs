//! Presentation borders added around a rendered photograph.
//!
//! Borders are composited after the film pipeline and rotation, so changing
//! one never re-renders. The macOS preview draws the same geometry with Core
//! Animation (`macos/Sources/Spektrafilm/Border.swift`); keep the two in sync.

use std::path::Path;
use std::str::FromStr;

use anyhow::{Context, Result, bail, ensure};
use image::{RgbaImage, imageops};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use spektrafilm_math::image::ImageBuf;
use spektrafilm_math::precision::{Scalar, from_f32, srgb_decode, to_f32};

use crate::encoding::Encoding;
use crate::film35::{Renderer, Strip};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BorderStyle {
    /// A plain mat, white by default as in the Python GUI. Saved as
    /// "white", its name before it took a colour.
    #[serde(rename = "white", alias = "solid")]
    Solid,
    /// Scanned 120-film frame: black with an irregular edge.
    Film,
    /// A mat with a thin line around the photograph.
    Keyline,
    /// A 35mm negative strip with the film stock's edge print, for 3:2
    /// (full frame) and 3:4 (half-frame) photographs.
    #[serde(rename = "35mm")]
    Film35,
}

impl FromStr for BorderStyle {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        Ok(match s {
            "solid" | "white" => Self::Solid,
            "film" => Self::Film,
            "keyline" => Self::Keyline,
            "35mm" => Self::Film35,
            _ => bail!("unknown border style: {s} (expected solid, film, keyline or 35mm)"),
        })
    }
}

/// An 8-bit sRGB colour, written "#rrggbb".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Rgb(pub [u8; 3]);

impl Rgb {
    pub const WHITE: Self = Self([255; 3]);
    pub const BLACK: Self = Self([0; 3]);

    /// The colour's values in an image with this encoding.
    fn values(self, encoding: Encoding) -> [Scalar; 3] {
        let srgb = self.0.map(|v| {
            let v = from_f32(v as f32 / 255.0);
            to_f32(if encoding.encoded { v } else { srgb_decode(v) })
        });
        encoding.from_srgb(srgb).map(from_f32)
    }
}

impl FromStr for Rgb {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let hex = s.strip_prefix('#').unwrap_or(s);
        ensure!(
            hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()),
            "invalid colour: {s} (expected #rrggbb)"
        );
        let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
        Ok(Self([channel(0), channel(2), channel(4)]))
    }
}

impl TryFrom<String> for Rgb {
    type Error = anyhow::Error;
    fn try_from(s: String) -> Result<Self> {
        s.parse()
    }
}

impl From<Rgb> for String {
    fn from(Rgb([r, g, b]): Rgb) -> Self {
        format!("#{r:02x}{g:02x}{b:02x}")
    }
}

/// How a border looks. Widths are fractions of the photograph's long edge.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BorderOptions {
    /// The mat of a solid or keyline border, or the black around the film
    /// frame. By default a 3% mat and no black.
    pub width: Option<f64>,
    /// The keyline's line.
    pub line: f64,
    /// The mat's colour. Extending for Instagram uses it too.
    pub color: Rgb,
    pub line_color: Rgb,
}

impl Default for BorderOptions {
    fn default() -> Self {
        Self {
            width: None,
            line: 0.004,
            color: Rgb::WHITE,
            line_color: Rgb::BLACK,
        }
    }
}

impl BorderOptions {
    fn width(&self, style: BorderStyle) -> f64 {
        self.width.unwrap_or(match style {
            BorderStyle::Film => 0.0,
            _ => 0.03,
        })
    }
}

/// A margin of `fraction` of the long edge, rounded down.
pub fn margin(width: u32, height: u32, fraction: f64) -> u32 {
    (width.max(height) as f64 * fraction).floor() as u32
}

/// White margin on every side: 3% of the long edge, as in the Python GUI.
pub fn white_margin(width: u32, height: u32) -> u32 {
    margin(width, height, 0.03)
}

/// Width of the keyline's line, `fraction` of the long edge.
pub fn keyline_width(width: u32, height: u32, fraction: f64) -> u32 {
    ((width.max(height) as f64 * fraction).round() as u32).max(1)
}

/// The film frame's (inset, nine-patch size). The inset grows the canvas
/// a little; the frame's irregular edge still overlaps the photograph.
pub fn film_geometry(width: u32, height: u32) -> (u32, u32) {
    let short = width.min(height) as f64;
    (
        ((short * 0.003).round() as u32).max(1),
        ((short * 0.025).round() as u32).max(2),
    )
}

/// The 3:4 portrait canvas Instagram shows whole, for a `width` × `height`
/// photograph with a `style` border: the film borders get a white margin
/// first, then white extends the short way as little as it can.
pub fn instagram_canvas(width: u32, height: u32, style: BorderStyle) -> (u32, u32) {
    let margin = match style {
        BorderStyle::Solid | BorderStyle::Keyline => 0,
        BorderStyle::Film | BorderStyle::Film35 => white_margin(width, height),
    };
    let (w, h) = (width + 2 * margin, height + 2 * margin);
    if w * 4 > h * 3 {
        (w, (w * 4).div_ceil(3))
    } else {
        ((h * 3).div_ceil(4), h)
    }
}

/// `bordered`, a photograph with a `style` border, in the middle of its
/// Instagram canvas: the mat's colour around a mat, white around film.
pub fn extend_for_instagram(
    bordered: &ImageBuf,
    style: BorderStyle,
    options: &BorderOptions,
    encoding: impl Into<Encoding>,
) -> ImageBuf {
    let encoding: Encoding = encoding.into();
    let (w, h) = instagram_canvas(bordered.width, bordered.height, style);
    let fill = match style {
        BorderStyle::Solid | BorderStyle::Keyline => options.color,
        BorderStyle::Film | BorderStyle::Film35 => Rgb::WHITE,
    };
    centered(bordered, w, h, fill.values(encoding))
}

/// Compact sRGB RGB8 counterpart of [`extend_for_instagram`], avoiding the
/// 12 B/px f32 `ImageBuf` allocation on large mobile browser exports.
pub fn extend_for_instagram_rgb8(
    bordered: &[u8],
    width: u32,
    height: u32,
    style: BorderStyle,
    options: &BorderOptions,
) -> (Vec<u8>, u32, u32) {
    let (cw, ch) = instagram_canvas(width, height, style);
    let fill = match style {
        BorderStyle::Solid | BorderStyle::Keyline => options.color.0,
        BorderStyle::Film | BorderStyle::Film35 => Rgb::WHITE.0,
    };
    (centered_rgb8(bordered, width, height, cw, ch, fill), cw, ch)
}

/// Compact sRGB RGB8 counterpart of [`add_border_with`], keeping 3 B/px
/// throughout so 60 MP bordered exports fit within mobile browser memory.
pub fn add_border_rgb8_with(
    rgb: &[u8],
    w: u32,
    h: u32,
    style: BorderStyle,
    options: &BorderOptions,
    film: &str,
    load: &dyn Fn(&str) -> Result<image::DynamicImage>,
) -> Result<(Vec<u8>, u32, u32)> {
    ensure!(
        rgb.len() == (w as usize) * (h as usize) * 3,
        "the bytes aren't width × height RGB8"
    );
    let width = options.width(style);
    ensure!(
        (0.0..=1.0).contains(&width) && (0.0..=1.0).contains(&options.line),
        "Border widths are fractions of the long edge, from 0 to 1"
    );
    let color = options.color.0;
    let line_color = options.line_color.0;
    Ok(match style {
        BorderStyle::Solid => framed_rgb8(rgb, w, h, margin(w, h, width), 0, color, line_color),
        BorderStyle::Keyline => framed_rgb8(
            rgb,
            w,
            h,
            margin(w, h, width),
            keyline_width(w, h, options.line),
            color,
            line_color,
        ),
        BorderStyle::Film => {
            let mut texture = load(FILM_TEXTURE)?.to_rgba8();
            if h > w {
                texture = imageops::rotate270(&texture);
            }
            let (inset, pad) = film_geometry(w, h);
            let black = Rgb::BLACK.0;
            let (mut out, mut ow, mut oh) = framed_rgb8(rgb, w, h, inset, 0, black, black);
            overlay_nine_patch_rgb8(&mut out, ow, oh, texture, pad);
            let extra = margin(w, h, width);
            if extra > 0 {
                let (cw, ch) = (ow + 2 * extra, oh + 2 * extra);
                out = centered_rgb8(&out, ow, oh, cw, ch, black);
                ow = cw;
                oh = ch;
            }
            (out, ow, oh)
        }
        BorderStyle::Film35 => {
            let format = FilmFormat::of(w, h).with_context(|| {
                format!("The 35mm border needs a 3:2 or 3:4 photograph, not {w} × {h}")
            })?;
            add_strip_rgb8(rgb, w, h, &Strip::load_with(load, film, format)?)
        }
    })
}

/// The 35mm border of [`add_border_rgb8_with`] with a `strip` set up by
/// the caller (its frame number or edge text); the photograph has the
/// strip's format.
pub fn add_strip_rgb8(rgb: &[u8], w: u32, h: u32, strip: &Strip) -> (Vec<u8>, u32, u32) {
    let (cw, ch) = strip.canvas(w, h);
    let mut out = centered_rgb8(rgb, w, h, cw, ch, Rgb::BLACK.0);
    overlay_strip_rgb8(&mut out, cw, ch, &strip.renderer(cw, ch, strip.turned(w, h)));
    (out, cw, ch)
}

fn centered_rgb8(src: &[u8], w: u32, h: u32, cw: u32, ch: u32, fill: [u8; 3]) -> Vec<u8> {
    let (w, h, cw, ch) = (w as usize, h as usize, cw as usize, ch as usize);
    let (x0, y0) = ((cw - w) / 2, (ch - h) / 2);
    let mut data = vec![0u8; cw * ch * 3];
    data.par_chunks_exact_mut(cw * 3).enumerate().for_each(|(y, row)| {
        for p in row.chunks_exact_mut(3) {
            p.copy_from_slice(&fill);
        }
        if y >= y0 && y < y0 + h {
            let s = &src[(y - y0) * w * 3..][..w * 3];
            row[x0 * 3..(x0 + w) * 3].copy_from_slice(s);
        }
    });
    data
}

fn framed_rgb8(
    src: &[u8],
    w: u32,
    h: u32,
    margin: u32,
    line: u32,
    fill: [u8; 3],
    line_color: [u8; 3],
) -> (Vec<u8>, u32, u32) {
    let offset = (margin + line) as usize;
    let (w, h) = (w as usize, h as usize);
    let (cw, ch) = (w + 2 * offset, h + 2 * offset);
    let mut data = vec![0u8; cw * ch * 3];
    let ring = margin as usize..ch - margin as usize;
    data.par_chunks_exact_mut(cw * 3).enumerate().for_each(|(y, row)| {
        for p in row.chunks_exact_mut(3) {
            p.copy_from_slice(&fill);
        }
        if line > 0 && ring.contains(&y) {
            for p in row[margin as usize * 3..(cw - margin as usize) * 3].chunks_exact_mut(3) {
                p.copy_from_slice(&line_color);
            }
        }
        if (offset..offset + h).contains(&y) {
            let s = &src[(y - offset) * w * 3..][..w * 3];
            row[offset * 3..(offset + w) * 3].copy_from_slice(s);
        }
    });
    (data, cw as u32, ch as u32)
}

fn overlay_nine_patch_rgb8(out: &mut [u8], dw: u32, dh: u32, mut texture: RgbaImage, pad: u32) {
    let scale = dw.min(dh) as f64 / texture.width().min(texture.height()) as f64;
    if scale < 1.0 {
        let size = |v: u32| ((v as f64 * scale).round() as u32).max(2 * pad + 1);
        texture = imageops::resize(
            &texture,
            size(texture.width()),
            size(texture.height()),
            imageops::FilterType::Triangle,
        );
    }
    let scale = dw.min(dh) as f64 / texture.width().min(texture.height()) as f64;
    let xs = axis(dw, texture.width(), scale, pad);
    let ys = axis(dh, texture.height(), scale, pad);
    let (tw, texels) = (texture.width() as usize, texture.as_raw());
    out.par_chunks_exact_mut(dw as usize * 3)
        .zip(ys.par_iter())
        .for_each(|(row, &(y0, y1, fy))| {
            for (pixel, &(x0, x1, fx)) in row.chunks_exact_mut(3).zip(&xs) {
                let taps = [
                    ((y0 * tw + x0) * 4, (1.0 - fx) * (1.0 - fy)),
                    ((y0 * tw + x1) * 4, fx * (1.0 - fy)),
                    ((y1 * tw + x0) * 4, (1.0 - fx) * fy),
                    ((y1 * tw + x1) * 4, fx * fy),
                ];
                let alpha: f32 = taps.iter().map(|&(i, k)| texels[i + 3] as f32 * k).sum::<f32>() / 255.0;
                if alpha <= 0.0 {
                    continue;
                }
                for c in 0..3 {
                    let tex: f32 = taps.iter().map(|&(i, k)| texels[i + c] as f32 * k).sum::<f32>() / 255.0;
                    let dst = pixel[c] as f32 / 255.0;
                    pixel[c] = ((tex * alpha + dst * (1.0 - alpha)).clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
                }
            }
        });
}

fn overlay_strip_rgb8(out: &mut [u8], width: u32, _height: u32, renderer: &Renderer) {
    let encoding = Encoding::new("sRGB", true);
    let w = width as usize;
    out.par_chunks_exact_mut(w * 3).enumerate().for_each(|(y, row)| {
        let mut strip = vec![[0.0; 4]; w];
        renderer.row(y as u32, &mut strip);
        for (pixel, &[r, g, b, alpha]) in row.chunks_exact_mut(3).zip(&strip) {
            if alpha <= 0.0 {
                continue;
            }
            let colour = encoding.from_linear_srgb([r, g, b]);
            for (value, c) in pixel.iter_mut().zip(colour) {
                let dst = *value as f32 / 255.0;
                *value = ((c * alpha + dst * (1.0 - alpha)).clamp(0.0, 1.0) * 255.0).round_ties_even() as u8;
            }
        }
    });
}

/// The 120 film frame's texture, in the data directory.
pub const FILM_TEXTURE: &str = "borders/film.png";

/// The 35mm frame a photograph fills, chosen by its aspect ratio.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FilmFormat {
    /// 36 × 24 mm, 3:2.
    Full,
    /// 18 × 24 mm, 3:4.
    Half,
}

impl FilmFormat {
    /// The format whose frame matches a `width` × `height` photograph in
    /// either orientation, to within 1%. The border hides the difference.
    pub fn of(width: u32, height: u32) -> Option<Self> {
        let ratio = width.max(height) as f64 / width.min(height).max(1) as f64;
        [(Self::Full, 1.5), (Self::Half, 4.0 / 3.0)]
            .into_iter()
            .find(|&(_, frame)| (ratio / frame - 1.0).abs() <= 0.01)
            .map(|(format, _)| format)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Half => "half",
        }
    }
}

/// `image` with a `style` border. `encoding` is the image's colour space and
/// whether its values are encoded (otherwise linear); the border's colours
/// and textures are sRGB and are converted to it. `film` picks the 35mm
/// border's edge print. The textures come from `data_dir`.
pub fn add_border(
    image: &ImageBuf,
    style: BorderStyle,
    options: &BorderOptions,
    film: &str,
    encoding: impl Into<Encoding>,
    data_dir: &Path,
) -> Result<ImageBuf> {
    add_border_with(image, style, options, film, encoding, &|name| {
        let path = data_dir.join(name);
        image::open(&path).with_context(|| format!("loading border texture {}", path.display()))
    })
}

/// [`add_border`] with its textures from `load`, which decodes one by its
/// path in the data directory (`borders/film.png`), as the browser reads
/// what the page registered.
pub fn add_border_with(
    image: &ImageBuf,
    style: BorderStyle,
    options: &BorderOptions,
    film: &str,
    encoding: impl Into<Encoding>,
    load: &dyn Fn(&str) -> Result<image::DynamicImage>,
) -> Result<ImageBuf> {
    let encoding: Encoding = encoding.into();
    let (w, h) = (image.width, image.height);
    let width = options.width(style);
    ensure!(
        (0.0..=1.0).contains(&width) && (0.0..=1.0).contains(&options.line),
        "Border widths are fractions of the long edge, from 0 to 1"
    );
    let (color, line_color) = (
        options.color.values(encoding),
        options.line_color.values(encoding),
    );
    Ok(match style {
        BorderStyle::Solid => framed(image, margin(w, h, width), 0, color, line_color),
        BorderStyle::Keyline => framed(
            image,
            margin(w, h, width),
            keyline_width(w, h, options.line),
            color,
            line_color,
        ),
        BorderStyle::Film => {
            let mut texture = load(FILM_TEXTURE)?.to_rgba8();
            if h > w {
                texture = imageops::rotate270(&texture);
            }
            let (inset, pad) = film_geometry(w, h);
            let black = Rgb::BLACK.values(encoding);
            let mut out = framed(image, inset, 0, black, black);
            overlay_nine_patch(&mut out, texture, pad, encoding);
            match margin(w, h, width) {
                0 => out,
                extra => centered(&out, out.width + 2 * extra, out.height + 2 * extra, black),
            }
        }
        BorderStyle::Film35 => {
            let format = FilmFormat::of(w, h).with_context(|| {
                format!("The 35mm border needs a 3:2 or 3:4 photograph, not {w} × {h}")
            })?;
            let strip = Strip::load_with(load, film, format)?;
            let (cw, ch) = strip.canvas(w, h);
            let mut out = centered(image, cw, ch, Rgb::BLACK.values(encoding));
            overlay_strip(
                &mut out,
                &strip.renderer(cw, ch, strip.turned(w, h)),
                encoding,
            );
            out
        }
    })
}

/// Draws the 35mm strip over `out`, which is the strip's canvas, at the
/// canvas's own resolution.
fn overlay_strip(out: &mut ImageBuf, renderer: &Renderer, encoding: Encoding) {
    let width = out.width as usize;
    out.data
        .par_chunks_exact_mut(width * 3)
        .enumerate()
        .for_each(|(y, row)| {
            let mut strip = vec![[0.0; 4]; width];
            renderer.row(y as u32, &mut strip);
            for (pixel, &[r, g, b, alpha]) in row.chunks_exact_mut(3).zip(&strip) {
                if alpha <= 0.0 {
                    continue;
                }
                let colour = encoding.from_linear_srgb([r, g, b]);
                for (value, c) in pixel.iter_mut().zip(colour) {
                    *value = from_f32(c * alpha + to_f32(*value) * (1.0 - alpha));
                }
            }
        });
}

/// `image` in the middle of a `width` × `height` canvas of `fill`.
fn centered(image: &ImageBuf, width: u32, height: u32, fill: [Scalar; 3]) -> ImageBuf {
    let (w, h) = (image.width as usize, image.height as usize);
    let (cw, ch) = (width as usize, height as usize);
    let (x0, y0) = ((cw - w) / 2, (ch - h) / 2);
    let mut data = fill.repeat(cw * ch);
    data.par_chunks_exact_mut(cw * 3)
        .skip(y0)
        .take(h)
        .zip(image.data.par_chunks_exact(w * 3))
        .for_each(|(row, src)| row[x0 * 3..(x0 + w) * 3].copy_from_slice(src));
    ImageBuf::from_data(width, height, data)
}

/// `image` inside a `line`-wide ring of `line_color`, then a `margin` of `fill`.
fn framed(
    image: &ImageBuf,
    margin: u32,
    line: u32,
    fill: [Scalar; 3],
    line_color: [Scalar; 3],
) -> ImageBuf {
    let offset = (margin + line) as usize;
    let (w, h) = (image.width as usize, image.height as usize);
    let (cw, ch) = (w + 2 * offset, h + 2 * offset);
    let mut data = fill.repeat(cw * ch);
    let ring = margin as usize..ch - margin as usize;
    data.par_chunks_exact_mut(cw * 3)
        .enumerate()
        .for_each(|(y, row)| {
            if line > 0 && ring.contains(&y) {
                for pixel in
                    row[margin as usize * 3..(cw - margin as usize) * 3].chunks_exact_mut(3)
                {
                    pixel.copy_from_slice(&line_color);
                }
            }
            if (offset..offset + h).contains(&y) {
                let src = &image.data[(y - offset) * w * 3..][..w * 3];
                row[offset * 3..(offset + w) * 3].copy_from_slice(src);
            }
        });
    ImageBuf::from_data(cw as u32, ch as u32, data)
}

/// Stretches `texture` over `out` as a nine-patch whose corners are `pad`
/// pixels, like upstream's `Border::custom`, and composites it on top.
/// With no `pad` it scales the whole texture.
fn overlay_nine_patch(out: &mut ImageBuf, mut texture: RgbaImage, pad: u32, encoding: Encoding) {
    let (dw, dh) = (out.width, out.height);
    // Scale with the short side. Shrink once up front, so minification
    // doesn't alias; bilinear sampling is enough for magnification.
    let scale = dw.min(dh) as f64 / texture.width().min(texture.height()) as f64;
    if scale < 1.0 {
        let size = |v: u32| ((v as f64 * scale).round() as u32).max(2 * pad + 1);
        texture = imageops::resize(
            &texture,
            size(texture.width()),
            size(texture.height()),
            imageops::FilterType::Triangle,
        );
    }
    let scale = dw.min(dh) as f64 / texture.width().min(texture.height()) as f64;
    let xs = axis(dw, texture.width(), scale, pad);
    let ys = axis(dh, texture.height(), scale, pad);
    let color: Vec<f32> = (0..=255u8)
        .map(|v| {
            let v = from_f32(v as f32 / 255.0);
            to_f32(if encoding.encoded { v } else { srgb_decode(v) })
        })
        .collect();
    let (tw, texels) = (texture.width() as usize, texture.as_raw());
    out.data
        .par_chunks_exact_mut(dw as usize * 3)
        .zip(ys.par_iter())
        .for_each(|(row, &(y0, y1, fy))| {
            for (pixel, &(x0, x1, fx)) in row.chunks_exact_mut(3).zip(&xs) {
                let taps = [
                    ((y0 * tw + x0) * 4, (1.0 - fx) * (1.0 - fy)),
                    ((y0 * tw + x1) * 4, fx * (1.0 - fy)),
                    ((y1 * tw + x0) * 4, (1.0 - fx) * fy),
                    ((y1 * tw + x1) * 4, fx * fy),
                ];
                let alpha: f32 = taps
                    .iter()
                    .map(|&(i, k)| texels[i + 3] as f32 * k)
                    .sum::<f32>()
                    / 255.0;
                if alpha <= 0.0 {
                    continue;
                }
                // Interpolated as sRGB values, as for an sRGB image, then
                // converted to the image's space.
                let tex = encoding.from_srgb([0, 1, 2].map(|c| {
                    taps.iter().map(|&(i, k)| color[texels[i + c] as usize] * k).sum::<f32>()
                }));
                for (value, tex) in pixel.iter_mut().zip(tex) {
                    *value = from_f32(tex * alpha + to_f32(*value) * (1.0 - alpha));
                }
            }
        });
}

/// For each destination pixel along one axis: the two texels to blend and
/// the weight of the second. The first and last `pad` pixels map 1:1 (at
/// `scale`) to the texture's ends; the middle stretches.
fn axis(dest: u32, tex: u32, scale: f64, pad: u32) -> Vec<(usize, usize, f32)> {
    let (dest, tex, pad) = (dest as f64, tex as f64, pad as f64);
    let tex_pad = pad / scale;
    (0..dest as usize)
        .map(|d| {
            let c = d as f64 + 0.5;
            let src = if c < pad {
                c / scale
            } else if c > dest - pad {
                tex - (dest - c) / scale
            } else {
                tex_pad + (c - pad) * (tex - 2.0 * tex_pad) / (dest - 2.0 * pad).max(1.0)
            };
            let f = (src - 0.5).clamp(0.0, tex - 1.0);
            let i0 = f.floor() as usize;
            (i0, (i0 + 1).min(tex as usize - 1), (f - f.floor()) as f32)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn photo(w: u32, h: u32) -> ImageBuf {
        ImageBuf::from_data(w, h, vec![from_f32(0.5); (w * h * 3) as usize])
    }
    fn data_dir() -> std::path::PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data")
    }

    #[test]
    fn white_border_matches_python_padding() {
        let out = add_border(
            &photo(200, 100),
            BorderStyle::Solid,
            &BorderOptions::default(),
            "",
            true,
            &data_dir(),
        )
        .unwrap();
        assert_eq!((out.width, out.height), (212, 112));
        assert_eq!(out.get(0, 0), [from_f32(1.0); 3]);
        assert_eq!(out.get(6, 6), [from_f32(0.5); 3]);
        assert_eq!(out.get(5, 6), [from_f32(1.0); 3]);
    }

    #[test]
    fn rgb8_borders_match_f32_borders() {
        let (w, h) = (150u32, 100u32);
        let mut rgb = Vec::with_capacity((w * h * 3) as usize);
        let mut f32_data = Vec::with_capacity((w * h * 3) as usize);
        for i in 0..(w * h) as usize {
            let p = [(i % 251) as u8, ((i * 7) % 251) as u8, ((i * 13) % 251) as u8];
            rgb.extend_from_slice(&p);
            for v in p {
                f32_data.push(from_f32(v as f32 / 255.0));
            }
        }
        let img = ImageBuf::from_data(w, h, f32_data);
        let dir = data_dir();
        let load = |name: &str| image::open(dir.join(name)).map_err(anyhow::Error::from);
        let enc = Encoding::new("sRGB", true);
        let opts = BorderOptions::default();
        for style in [BorderStyle::Solid, BorderStyle::Keyline, BorderStyle::Film, BorderStyle::Film35] {
            let f32_out = add_border_with(&img, style, &opts, "kodak_portra_400", enc, &load).unwrap();
            let (u8_out, uw, uh) = add_border_rgb8_with(&rgb, w, h, style, &opts, "kodak_portra_400", &load).unwrap();
            assert_eq!((uw, uh), (f32_out.width, f32_out.height), "{style:?}");
            let max_diff = f32_out
                .data
                .iter()
                .zip(&u8_out)
                .map(|(&f, &u)| {
                    let q = (to_f32(f).clamp(0.0, 1.0) * 255.0).round() as i32;
                    (q - u as i32).abs()
                })
                .max()
                .unwrap_or(0);
            assert!(max_diff <= 1, "{style:?}: max_diff={max_diff}");
            let f32_ig = extend_for_instagram(&f32_out, style, &opts, enc);
            let (_u8_ig, igw, igh) = extend_for_instagram_rgb8(&u8_out, uw, uh, style, &opts);
            assert_eq!((igw, igh), (f32_ig.width, f32_ig.height), "{style:?} ig");
        }
    }

    #[test]
    fn keyline_surrounds_the_photo() {
        let out = add_border(
            &photo(1000, 500),
            BorderStyle::Keyline,
            &BorderOptions::default(),
            "",
            true,
            &data_dir(),
        )
        .unwrap();
        // 30 px of white, a 4 px black line, then the photograph.
        assert_eq!((out.width, out.height), (1068, 568));
        assert_eq!(out.get(29, 100), [from_f32(1.0); 3]);
        assert_eq!(out.get(30, 100), [from_f32(0.0); 3]);
        assert_eq!(out.get(33, 33), [from_f32(0.0); 3]);
        assert_eq!(out.get(34, 100), [from_f32(0.5); 3]);
    }

    #[test]
    fn instagram_extends_the_short_way_to_3_by_4() {
        use BorderStyle::*;
        // Landscape grows down, a tall portrait grows sideways, and a
        // canvas that's already 3:4 stays as it is.
        assert_eq!(instagram_canvas(1068, 568, Keyline), (1068, 1424));
        assert_eq!(instagram_canvas(1000, 2000, Solid), (1500, 2000));
        assert_eq!(instagram_canvas(300, 400, Solid), (300, 400));
        assert_eq!(instagram_canvas(301, 400, Solid), (301, 402));
        // The film borders get a 3% white margin first.
        assert_eq!(instagram_canvas(1000, 400, Film), (1060, 1414));
        assert_eq!(instagram_canvas(300, 400, Film35), (324, 432));

        let bordered = add_border(
            &photo(200, 100),
            Solid,
            &BorderOptions::default(),
            "",
            true,
            &data_dir(),
        )
        .unwrap();
        let out = extend_for_instagram(&bordered, Solid, &BorderOptions::default(), true);
        assert_eq!((out.width, out.height), (212, 283));
        assert_eq!(out.get(106, 141), [from_f32(0.5); 3]);
        assert_eq!(out.get(106, 10), [from_f32(1.0); 3]);

        let bordered = add_border(
            &photo(600, 400),
            Film,
            &BorderOptions::default(),
            "",
            true,
            &data_dir(),
        )
        .unwrap();
        let out = extend_for_instagram(&bordered, Film, &BorderOptions::default(), true);
        assert_eq!((out.width, out.height), instagram_canvas(602, 402, Film));
        assert_eq!(out.get(0, out.height / 2), [from_f32(1.0); 3]);
        assert!(out.get(18, out.height / 2)[0] < from_f32(0.01));
    }

    /// In another output space a border keeps its sRGB colour (the same
    /// XYZ), and white stays white: in Display P3, encoded and linear, and in
    /// ProPhoto RGB with its D50 white.
    #[test]
    fn border_colours_are_converted_to_the_output_space() {
        use spektrafilm_math::colorspace::{RgbColourspace, SRGB, mat3_vec_f64};
        let options = BorderOptions { width: Some(0.1), color: "#204060".parse().unwrap(), ..Default::default() };
        let srgb_lin = [0x20, 0x40, 0x60].map(|v| to_f32(srgb_decode(from_f32(v as f32 / 255.0))) as f64);
        let srgb_xyz = mat3_vec_f64(&SRGB.rgb_to_xyz, srgb_lin);
        for encoded in [true, false] {
            let encoding = Encoding::new("Display P3", encoded);
            let out = add_border(&photo(200, 100), BorderStyle::Solid, &options, "", encoding, &data_dir()).unwrap();
            let lin = out.get(0, 0).map(|v| encoding.decode(v));
            let xyz = mat3_vec_f64(&RgbColourspace::output("Display P3").rgb_to_xyz, lin);
            for c in 0..3 {
                assert!((xyz[c] - srgb_xyz[c]).abs() < 1e-5, "{xyz:?} vs {srgb_xyz:?}");
            }
            assert_eq!(out.get(20, 70), [from_f32(0.5); 3], "the photograph is untouched");
        }
        let white = BorderOptions { width: Some(0.1), ..Default::default() };
        let out = add_border(&photo(200, 100), BorderStyle::Solid, &white, "", Encoding::new("ProPhoto RGB", true), &data_dir()).unwrap();
        assert!(out.get(0, 0).iter().all(|&v| (to_f32(v) - 1.0).abs() < 2e-4), "{:?}", out.get(0, 0));
    }

    #[test]
    fn solid_border_takes_a_width_and_colour() {
        let options = BorderOptions {
            width: Some(0.1),
            color: "#204060".parse().unwrap(),
            ..Default::default()
        };
        let out = add_border(
            &photo(200, 100),
            BorderStyle::Solid,
            &options,
            "",
            true,
            &data_dir(),
        )
        .unwrap();
        assert_eq!((out.width, out.height), (240, 140));
        let navy = [0x20, 0x40, 0x60].map(|v| from_f32(v as f32 / 255.0));
        assert_eq!(out.get(0, 0), navy);
        assert_eq!(out.get(19, 70), navy);
        assert_eq!(out.get(20, 70), [from_f32(0.5); 3]);
        // A linear image gets the colour decoded.
        let out = add_border(
            &photo(200, 100),
            BorderStyle::Solid,
            &options,
            "",
            false,
            &data_dir(),
        )
        .unwrap();
        assert_eq!(out.get(0, 0), navy.map(srgb_decode));
    }

    #[test]
    fn white_and_black_are_exact_in_linear_images() {
        assert_eq!(Rgb::WHITE.values(false.into()), [from_f32(1.0); 3]);
        assert_eq!(Rgb::BLACK.values(false.into()), [from_f32(0.0); 3]);
    }

    #[test]
    fn keyline_takes_a_line_width_and_colours() {
        let options = BorderOptions {
            width: Some(0.01),
            line: 0.02,
            color: Rgb::BLACK,
            line_color: Rgb::WHITE,
        };
        let out = add_border(
            &photo(1000, 500),
            BorderStyle::Keyline,
            &options,
            "",
            true,
            &data_dir(),
        )
        .unwrap();
        // 10 px of black, a 20 px white line, then the photograph.
        assert_eq!((out.width, out.height), (1060, 560));
        assert_eq!(out.get(9, 100), [from_f32(0.0); 3]);
        assert_eq!(out.get(10, 100), [from_f32(1.0); 3]);
        assert_eq!(out.get(29, 29), [from_f32(1.0); 3]);
        assert_eq!(out.get(30, 100), [from_f32(0.5); 3]);
    }

    #[test]
    fn film_border_extends_with_black() {
        let options = BorderOptions {
            width: Some(0.05),
            ..Default::default()
        };
        let plain = add_border(
            &photo(600, 400),
            BorderStyle::Film,
            &BorderOptions::default(),
            "",
            true,
            &data_dir(),
        )
        .unwrap();
        let out = add_border(
            &photo(600, 400),
            BorderStyle::Film,
            &options,
            "",
            true,
            &data_dir(),
        )
        .unwrap();
        assert_eq!(
            (out.width, out.height),
            (plain.width + 60, plain.height + 60)
        );
        assert_eq!(out.get(0, 0), [from_f32(0.0); 3]);
        assert_eq!(out.get(29, out.height / 2), [from_f32(0.0); 3]);
        // The frame itself is the same, just moved in by the black.
        for (x, y) in [
            (0, 0),
            (3, plain.height / 2),
            (plain.width / 2, 2),
            (plain.width / 2, plain.height / 2),
        ] {
            assert_eq!(out.get(x + 30, y + 30), plain.get(x, y));
        }
    }

    #[test]
    fn instagram_extends_a_mat_with_its_colour() {
        let options = BorderOptions {
            color: Rgb::BLACK,
            ..Default::default()
        };
        let bordered = add_border(
            &photo(200, 100),
            BorderStyle::Solid,
            &options,
            "",
            true,
            &data_dir(),
        )
        .unwrap();
        let out = extend_for_instagram(&bordered, BorderStyle::Solid, &options, true);
        assert_eq!(out.get(106, 10), [from_f32(0.0); 3]);
        // Film borders still sit on white.
        let bordered = add_border(
            &photo(600, 400),
            BorderStyle::Film,
            &options,
            "",
            true,
            &data_dir(),
        )
        .unwrap();
        let out = extend_for_instagram(&bordered, BorderStyle::Film, &options, true);
        assert_eq!(out.get(0, out.height / 2), [from_f32(1.0); 3]);
    }

    #[test]
    fn border_widths_are_checked() {
        let options = BorderOptions {
            width: Some(2.0),
            ..Default::default()
        };
        assert!(
            add_border(
                &photo(20, 10),
                BorderStyle::Solid,
                &options,
                "",
                true,
                &data_dir()
            )
            .is_err()
        );
    }

    #[test]
    fn colours_and_styles_parse() {
        assert_eq!("#ff8000".parse::<Rgb>().unwrap(), Rgb([255, 128, 0]));
        assert_eq!("FF8000".parse::<Rgb>().unwrap(), Rgb([255, 128, 0]));
        assert!("#ff80".parse::<Rgb>().is_err());
        assert!("#gg8000".parse::<Rgb>().is_err());
        assert_eq!(String::from(Rgb([255, 128, 0])), "#ff8000");
        assert_eq!("solid".parse::<BorderStyle>().unwrap(), BorderStyle::Solid);
        assert_eq!("white".parse::<BorderStyle>().unwrap(), BorderStyle::Solid);
        // The app saves the solid border as "white".
        let options: BorderOptions =
            serde_json::from_str(r##"{"width": 0.05, "color": "#000000"}"##).unwrap();
        assert_eq!(
            options,
            BorderOptions {
                width: Some(0.05),
                color: Rgb::BLACK,
                ..Default::default()
            }
        );
        assert_eq!(
            serde_json::from_str::<BorderStyle>(r#""white""#).unwrap(),
            BorderStyle::Solid
        );
        assert_eq!(
            serde_json::from_str::<BorderStyle>(r#""solid""#).unwrap(),
            BorderStyle::Solid
        );
        assert_eq!(
            serde_json::to_string(&BorderStyle::Solid).unwrap(),
            r#""white""#
        );
    }

    #[test]
    fn film_format_follows_the_aspect_ratio() {
        assert_eq!(FilmFormat::of(6000, 4000), Some(FilmFormat::Full));
        assert_eq!(FilmFormat::of(4000, 6000), Some(FilmFormat::Full));
        assert_eq!(FilmFormat::of(7952, 5304), Some(FilmFormat::Full));
        assert_eq!(FilmFormat::of(3000, 4000), Some(FilmFormat::Half));
        assert_eq!(FilmFormat::of(4032, 3024), Some(FilmFormat::Half));
        // 1.52 is more than 1% off 3:2.
        assert_eq!(FilmFormat::of(1520, 1000), None);
        assert_eq!(FilmFormat::of(1920, 1080), None);
        assert_eq!(FilmFormat::of(100, 100), None);
    }

    #[test]
    fn every_film_profile_has_a_35mm_edge_print() {
        use crate::film35::{Kind, STOCKS};
        let data = data_dir();
        let mut films = Vec::new();
        for entry in std::fs::read_dir(data.join("profiles")).unwrap() {
            let path = entry.unwrap().path();
            let profile: serde_json::Value =
                serde_json::from_reader(std::fs::File::open(&path).unwrap()).unwrap();
            let info = &profile["info"];
            if info["support"] != "film" {
                continue;
            }
            let stock = path.file_stem().unwrap().to_str().unwrap().to_owned();
            // Tri-X Reversal 7266 isn't made in 35mm: use the generic strip.
            if stock == "kodak_trix" {
                assert!(STOCKS.iter().all(|(id, ..)| *id != stock));
                continue;
            }
            let (_, kind, _) = STOCKS
                .iter()
                .find(|(id, ..)| *id == stock)
                .unwrap_or_else(|| panic!("no edge print for {stock}"));
            let expected = if info["type"] == "positive" {
                Kind::Slide
            } else if info["channel_model"] == "bw" {
                Kind::BlackAndWhite
            } else {
                Kind::Negative
            };
            assert_eq!(*kind, expected, "{stock}");
            films.push(stock);
        }
        assert_eq!(films.len(), STOCKS.len());
        // The macOS preview shows prerendered strips.
        for stock in STOCKS.iter().map(|(id, ..)| *id).chain(["generic"]) {
            for format in ["full", "half"] {
                let texture = data.join(format!("borders/35mm/{format}/{stock}.png"));
                assert!(texture.exists(), "missing {}", texture.display());
            }
        }
    }

    #[test]
    fn film35_preview_window_matches_the_renderer() {
        let frames: serde_json::Value = serde_json::from_slice(
            &std::fs::read(data_dir().join("borders/35mm/frames.json")).unwrap(),
        )
        .unwrap();
        for format in [FilmFormat::Full, FilmFormat::Half] {
            let window = &frames[format.name()]["window"];
            for (i, v) in Strip::window(format).iter().enumerate() {
                assert!(
                    (window[i].as_f64().unwrap() - v).abs() < 1e-5,
                    "{}",
                    format.name()
                );
            }
        }
    }

    #[test]
    fn film35_strip_surrounds_the_photo() {
        // Full frame in both orientations, then half-frame in both.
        for (w, h) in [(600, 400), (400, 600), (300, 400), (400, 300)] {
            let out = add_border(
                &photo(w, h),
                BorderStyle::Film35,
                &BorderOptions::default(),
                "kodak_portra_400",
                false,
                &data_dir(),
            )
            .unwrap();
            let strip = Strip::new("kodak_portra_400", FilmFormat::of(w, h).unwrap());
            assert_eq!((out.width, out.height), strip.canvas(w, h));
            // A full frame lies along the strip and a half-frame across it:
            // the 35 mm film is 24 mm of picture and 11 mm of rebate.
            let full = w.max(h) * 2 == w.min(h) * 3;
            let (along, across) = if full == (w > h) {
                (out.width as f64 / w as f64, out.height as f64 / h as f64)
            } else {
                (out.height as f64 / h as f64, out.width as f64 / w as f64)
            };
            // 38 mm of strip per 36 mm frame, 19 mm per 18 mm half-frame.
            assert!((along - 19.0 / 18.0).abs() < 0.01, "{w}x{h}: {along}");
            assert!((across - 35.0 / 24.0).abs() < 0.01, "{w}x{h}: {across}");
            assert_eq!(out.get(out.width / 2, out.height / 2), [from_f32(0.5); 3]);
            assert!(out.get(0, 0)[0] < from_f32(0.03));
        }
    }

    #[test]
    fn film35_hides_a_slightly_wider_photo_under_the_rebate() {
        let out = add_border(
            &photo(604, 400),
            BorderStyle::Film35,
            &BorderOptions::default(),
            "kodak_gold_200",
            false,
            &data_dir(),
        )
        .unwrap();
        let strip = Strip::new("kodak_gold_200", FilmFormat::Full);
        assert_eq!((out.width, out.height), strip.canvas(604, 400));
        // Just outside the window, at mid-height, is rebate, not photograph.
        let edge = (Strip::window(FilmFormat::Full)[0] * out.width as f64) as u32;
        assert!(out.get(edge.saturating_sub(2), out.height / 2)[0] < from_f32(0.05));
    }

    #[test]
    fn film35_needs_a_film_frame_ratio() {
        let err = add_border(
            &photo(160, 90),
            BorderStyle::Film35,
            &BorderOptions::default(),
            "kodak_gold_200",
            true,
            &data_dir(),
        )
        .unwrap_err();
        assert!(err.to_string().contains("3:2"), "{err}");
    }

    #[test]
    fn film35_falls_back_to_the_generic_strip() {
        let out = add_border(
            &photo(600, 400),
            BorderStyle::Film35,
            &BorderOptions::default(),
            "not_a_film",
            true,
            &data_dir(),
        )
        .unwrap();
        assert!(out.width > 600);
    }

    #[test]
    fn film_frame_is_black_at_the_edges_and_clear_in_the_middle() {
        for (w, h) in [(600, 400), (400, 600), (6000, 4000)] {
            let out = add_border(
                &photo(w, h),
                BorderStyle::Film,
                &BorderOptions::default(),
                "",
                false,
                &data_dir(),
            )
            .unwrap();
            let (inset, _) = film_geometry(w, h);
            assert_eq!((out.width, out.height), (w + 2 * inset, h + 2 * inset));
            assert!(out.get(0, out.height / 2)[0] < from_f32(0.01));
            assert!(out.get(out.width / 2, out.height - 1)[0] < from_f32(0.01));
            assert_eq!(out.get(out.width / 2, out.height / 2), [from_f32(0.5); 3]);
        }
    }
}
