//! Words written up their left side (turned −90°), as the tray's group names
//! are (`Tray.swift` `rotationEffect(-90)`, Win32 `text_up`).
//!
//! GPUI 0.2.2 can't turn text, so each name is rasterised once with
//! `ab_glyph` at the window's scale into a straight-alpha BGRA8
//! `RenderImage`, already turned, and painted as a sprite. Newsreader
//! italic from the embedded face; in Plain the system UI sans upright
//! (falling back to Newsreader upright where its file isn't found).

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use ab_glyph::{Font, FontRef, FontVec, PxScale, ScaleFont, point as gpoint};
use gpui::{Bounds, Hsla, Pixels, Point, RenderImage, Rgba, Window, point, px, size};

use crate::color_display::bgra_to_render_image;

/// One turned word: its image and size in DIPs (width = the line's height,
/// height = the words' advance).
pub struct Turned {
    image: Option<Arc<RenderImage>>,
    pub width: f32,
    pub height: f32,
}

impl Drop for Turned {
    fn drop(&mut self) {
        if let Some(image) = self.image.take() {
            crate::thumbs::release(image);
        }
    }
}

impl Turned {
    /// Paints with its top left at `origin`.
    pub fn paint(&self, window: &mut Window, origin: Point<Pixels>) {
        let Some(image) = &self.image else { return };
        let bounds = Bounds { origin, size: size(px(self.width), px(self.height)) };
        let _ = window.paint_image(bounds, Default::default(), image.clone(), 0, false);
    }
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    text: String,
    size: u32,
    plain: bool,
    scale: u32,
    color: u32,
}

/// The turned words drawn lately, made again when the theme or scale changes.
#[derive(Default)]
pub struct TurnedText {
    cache: HashMap<Key, Arc<Turned>>,
}

fn color_key(c: Hsla) -> u32 {
    let r: Rgba = c.into();
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (b(r.r) << 24) | (b(r.g) << 16) | (b(r.b) << 8) | b(r.a)
}

enum Face {
    Ref(FontRef<'static>),
    Owned(FontVec),
}

fn newsreader_italic() -> &'static Face {
    static FACE: OnceLock<Face> = OnceLock::new();
    FACE.get_or_init(|| Face::Ref(FontRef::try_from_slice(crate::theme_gpui::NEWSREADER_ITALIC_400).expect("embedded Newsreader italic")))
}

fn newsreader_upright() -> &'static Face {
    static FACE: OnceLock<Face> = OnceLock::new();
    FACE.get_or_init(|| Face::Ref(FontRef::try_from_slice(crate::theme_gpui::NEWSREADER_400).expect("embedded Newsreader")))
}

/// The system UI sans for Plain, read from its file.
fn ui_sans() -> &'static Face {
    static FACE: OnceLock<Option<Face>> = OnceLock::new();
    FACE.get_or_init(|| {
        let candidates: &[&str] = if cfg!(target_os = "macos") {
            &["/System/Library/Fonts/SFNS.ttf", "/System/Library/Fonts/Helvetica.ttc"]
        } else if cfg!(target_os = "windows") {
            &["C:\\Windows\\Fonts\\SegUIVar.ttf", "C:\\Windows\\Fonts\\segoeui.ttf"]
        } else {
            &["/usr/share/fonts/TTF/DejaVuSans.ttf", "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/usr/share/fonts/noto/NotoSans-Regular.ttf"]
        };
        candidates.iter().find_map(|p| std::fs::read(p).ok().and_then(|bytes| FontVec::try_from_vec(bytes).ok()).map(Face::Owned))
    })
    .as_ref()
    .unwrap_or_else(newsreader_upright)
}

impl TurnedText {
    /// Everything goes (the theme or the window's scale changed).
    pub fn clear(&mut self) {
        self.cache.clear();
    }

    /// `text` at `size_pt` (the serif's size; Plain's sans at 0.95×), turned
    /// to read upwards, in `color`.
    pub fn get(&mut self, text: &str, size_pt: f32, plain: bool, scale: f32, color: Hsla) -> Arc<Turned> {
        let key = Key { text: text.to_string(), size: (size_pt * 8.0) as u32, plain, scale: (scale * 8.0) as u32, color: color_key(color) };
        if let Some(t) = self.cache.get(&key) {
            return t.clone();
        }
        if self.cache.len() > 64 {
            self.cache.clear();
        }
        let made = Arc::new(make(text, size_pt, plain, scale, color));
        self.cache.insert(key, made.clone());
        made
    }
}

fn make(text: &str, size_pt: f32, plain: bool, scale: f32, color: Hsla) -> Turned {
    match if plain { ui_sans() } else { newsreader_italic() } {
        Face::Ref(f) => make_with(f, text, if plain { size_pt * crate::theme_gpui::PLAIN_SCALE } else { size_pt }, scale, color),
        Face::Owned(f) => make_with(f, text, size_pt * crate::theme_gpui::PLAIN_SCALE, scale, color),
    }
}

/// Lays `text` out on one line in device pixels, then writes it turned −90°
/// (the line's start at the bottom).
fn make_with<F: Font>(font: &F, text: &str, size_pt: f32, scale: f32, color: Hsla) -> Turned {
    let em = size_pt * scale;
    let upem = font.units_per_em().unwrap_or(1000.0);
    let px_scale = PxScale::from(em * font.height_unscaled() / upem);
    let scaled = font.as_scaled(px_scale);
    let ascent = scaled.ascent();
    let line = (scaled.ascent() - scaled.descent()).ceil().max(1.0);
    let mut x = 0.0f32;
    let mut glyphs = vec![];
    let mut last = None;
    for c in text.chars() {
        let id = scaled.glyph_id(c);
        if let Some(prev) = last {
            x += scaled.kern(prev, id);
        }
        glyphs.push(id.with_scale_and_position(px_scale, gpoint(x, ascent)));
        x += scaled.h_advance(id);
        last = Some(id);
    }
    let (lw, lh) = (x.ceil().max(1.0) as usize + 2, line as usize + 2);
    let mut cover = vec![0f32; lw * lh];
    for g in glyphs {
        if let Some(outline) = font.outline_glyph(g) {
            let b = outline.px_bounds();
            outline.draw(|gx, gy, c| {
                let (px_, py_) = (b.min.x as i32 + gx as i32 + 1, b.min.y as i32 + gy as i32 + 1);
                if px_ >= 0 && py_ >= 0 && (px_ as usize) < lw && (py_ as usize) < lh {
                    let i = py_ as usize * lw + px_ as usize;
                    cover[i] = (cover[i] + c).min(1.0);
                }
            });
        }
    }
    // Turned −90°: the line's x runs up the image, its y runs across.
    let (tw, th) = (lh, lw);
    let rgba: Rgba = color.into();
    let (r, g, b) = ((rgba.r * 255.0).round() as u8, (rgba.g * 255.0).round() as u8, (rgba.b * 255.0).round() as u8);
    let mut bgra = vec![0u8; tw * th * 4];
    for ty in 0..th {
        for tx in 0..tw {
            let (lx, ly) = (lw - 1 - ty, tx);
            // A touch of weight, as the system's text gamma gives upright words.
            let c = cover[ly * lw + lx].powf(0.8);
            let o = (ty * tw + tx) * 4;
            bgra[o] = b;
            bgra[o + 1] = g;
            bgra[o + 2] = r;
            bgra[o + 3] = (c * rgba.a * 255.0).round() as u8;
        }
    }
    let image = if tw > 0 && th > 0 { Some(bgra_to_render_image(bgra, tw as u32, th as u32)) } else { None };
    Turned { image, width: tw as f32 / scale, height: th as f32 / scale }
}

/// Where a turned word of `turned` sits, centred in a band `band_w` wide
/// starting at `x` and on the span `top..top+span` (`Tray.swift`: the name
/// framed `title × picture`).
pub fn centred_origin(turned: &Turned, x: f32, band_w: f32, top: f32, span: f32) -> Point<Pixels> {
    point(px((x + (band_w - turned.width) / 2.0).round()), px((top + (span - turned.height) / 2.0).round()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_turns_up_its_side_and_centres_on_the_pictures() {
        let red: Hsla = gpui::rgb(0xff0000).into();
        let scan = make("Scan", 13.5, false, 2.0, red);
        let favourites = make("Favourites", 13.5, false, 2.0, red);
        // Turned: as wide as a line, as tall as the words run.
        assert!(scan.width > 13.0 && scan.width < 22.0, "{}", scan.width);
        assert!(favourites.height > scan.height * 2.0);
        // Centred in the 18-wide band beside a 118-tall picture 9 down.
        let at = centred_origin(&scan, 100.0, 18.0, 9.0, 118.0);
        let (x, y) = (f32::from(at.x), f32::from(at.y));
        assert!((x + scan.width / 2.0 - 109.0).abs() <= 1.0);
        assert!((y + scan.height / 2.0 - 68.0).abs() <= 1.0);
    }
}
