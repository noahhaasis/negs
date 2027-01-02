//! Crop and straighten (`Crop.swift`; ported from `windows/src/ui/canvas.rs`
//! crop mode and the Windows crop panel in `inspector.rs`).
//!
//! While cropping the canvas shows the whole developed photograph, turned
//! by the angle being drawn, fitted between the caption's and label's bands
//! (no zoom); outside the crop it is dimmed (`CROP_SHADE` at 0.6, blended
//! encoded as Core Animation does), with a white outline, thick corner
//! brackets, a rule-of-thirds grid while a handle is dragged (View › Guides'
//! choice instead, all along, when there's one) and a fine 9×9 grid while
//! straightening. The straightening dial takes the label's
//! place. The crop panel replaces the inspector. Return applies, Esc
//! cancels (unless a ratio field has focus).
//!
//! The turned picture is made on the CPU once per angle and size: the
//! photograph exact-fit to the frame (Lanczos, colour-managed, as the canvas
//! draws it), then turned about its centre with bilinear sampling; a shaded
//! copy is drawn whole and the plain one clipped to the crop rectangle, so
//! dragging a handle costs nothing.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, Corners, CursorStyle, IntoElement, KeyDownEvent, MouseButton, Pixels, RenderImage, Window, div,
    prelude::*, px,
};
use negs_app::crop::{self, CropAspect, CropSession, CropSettings, Handle, Orientation, Point, Rect, SavedRatio, Size};
use negs_app::picture::Picture;

use crate::NegsApp;
use crate::focus::Stop;
use crate::color_display::{DisplayColorProfile, bgra_to_render_image, color_manage_srgb_to_bgra, resample_and_color_manage_bgra};
use crate::guides::{self, Guide};
use crate::print;
use crate::sheet::SheetInk;
use crate::theme_gpui::{GpuiTheme, hex, hex_alpha};
use crate::widgets::baseline::{caps_nudge, label_drop, row_nudge};
use crate::widgets::controls::{GUTTER, ROW_HEIGHT, render_caret, render_outlined_button, render_row_value, render_section_header, render_tick_box, render_word_button, word_button_nudge};
use crate::widgets::text_input::{InlineTextState, TextInputOutcome, TextInputStyle, render_text_input};

/// `LabeledSlider`'s label and value columns (`Theme.Size.sliderLabel`,
/// `valueWidth`); the inspector's own are wider (L18).
const SLIDER_LABEL: f32 = 132.0;
const SLIDER_VALUE: f32 = 46.0;

/// What a press while cropping takes hold of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CropTarget {
    Handle(Handle),
    Dial,
    /// The photograph, with the Straighten tool.
    Ruler,
}

/// A drag in progress: the dial from an angle and an x, a handle from the
/// shown rectangle and the press point, or the Straighten tool's line with
/// the shortest that counts, in photo pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CropDrag {
    Dial { angle: f64, x: f64 },
    Handle { handle: Handle, start: Rect, at: Point },
    Ruler { minimum: f64 },
}

/// The key that draws a line without the Straighten tool, as the help names it.
const COMMAND: &str = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };

/// Lines shorter than this (DIPs) are clicks.
const RULER_MINIMUM: f64 = 10.0;

/// The frame the photograph is drawn in and DIPs per photo pixel.
pub fn layout(canvas: Rect, session: &CropSession) -> (Rect, f64) {
    print::crop_place(canvas, session.photo)
}

/// The crop rectangle on screen.
pub fn crop_rect(frame: Rect, scale: f64, shown: Rect) -> Rect {
    Rect::new(frame.x + shown.x * scale, frame.y + shown.y * scale, shown.width * scale, shown.height * scale)
}

/// What's under `p` (window DIPs) while cropping. With the Straighten tool,
/// or Command held, the photograph takes a line rather than the crop.
pub fn target_at(canvas: Rect, session: &CropSession, p: Point, command: bool) -> Option<CropTarget> {
    let (frame, scale) = layout(canvas, session);
    if print::dial_rect(frame).contains(p) {
        return Some(CropTarget::Dial);
    }
    if (session.ruler || command) && crop_rect(frame, scale, crop::bounds(session.photo, session.angle)).contains(p) {
        return Some(CropTarget::Ruler);
    }
    crop::handle_at(p, crop_rect(frame, scale, session.shown()), 1.0).map(CropTarget::Handle)
}

/// `p` (window DIPs) in the shown photograph's pixels, as `CropSession::ruled`
/// keeps it, given the `layout`.
fn on_photo((frame, scale): (Rect, f64), p: Point) -> Point {
    Point { x: (p.x - frame.x) / scale, y: (p.y - frame.y) / scale }
}

pub fn cursor_for(target: Option<CropTarget>) -> CursorStyle {
    match target {
        Some(CropTarget::Dial) => CursorStyle::ResizeLeftRight,
        Some(CropTarget::Ruler) => CursorStyle::Crosshair,
        Some(CropTarget::Handle(h)) => match (h.x, h.y) {
            (0, 0) => CursorStyle::OpenHand,
            (-1, -1) | (1, 1) => CursorStyle::ResizeUpLeftDownRight,
            (1, -1) | (-1, 1) => CursorStyle::ResizeUpRightDownLeft,
            (_, 0) => CursorStyle::ResizeLeftRight,
            _ => CursorStyle::ResizeUpDown,
        },
        None => CursorStyle::Arrow,
    }
}

/// A press at `p`: starts a drag or a line, or (double click on the dial)
/// levels the photograph. None when it hit nothing.
pub fn press(canvas: Rect, session: &mut CropSession, p: Point, double: bool, command: bool) -> Option<Option<CropDrag>> {
    match target_at(canvas, session, p, command)? {
        CropTarget::Ruler => {
            let place = layout(canvas, session);
            let at = on_photo(place, p);
            session.ruled = Some([at, at]);
            Some(Some(CropDrag::Ruler { minimum: RULER_MINIMUM / place.1 }))
        }
        CropTarget::Dial if double => {
            session.begin_straightening();
            session.straighten(0.0);
            session.end_straightening();
            Some(None)
        }
        CropTarget::Dial => {
            session.begin_straightening();
            Some(Some(CropDrag::Dial { angle: session.angle, x: p.x }))
        }
        CropTarget::Handle(handle) => {
            session.adjusting = true;
            Some(Some(CropDrag::Handle { handle, start: session.shown(), at: p }))
        }
    }
}

/// The pointer at `p` during `drag`: 7 px a degree on the dial, catching at
/// zero; a handle follows the dragged edge (40 DIPs at least), and inside
/// moves one axis at a time so the crop slides along the turned photo's edges.
pub fn drag(canvas: Rect, session: &mut CropSession, drag: CropDrag, p: Point) {
    match drag {
        CropDrag::Ruler { .. } => {
            let end = on_photo(layout(canvas, session), p);
            if let Some(line) = session.ruled.as_mut() {
                line[1] = end;
            }
        }
        CropDrag::Dial { angle, x } => {
            let mut next = angle - (p.x - x) / print::DIAL_SPACING;
            if next.abs() < 0.4 {
                next = 0.0;
            }
            session.straighten(next);
        }
        CropDrag::Handle { handle, start, at } => {
            let (_, scale) = layout(canvas, session);
            let offset = ((p.x - at.x) / scale, (p.y - at.y) / scale);
            let (photo, angle, bounds) = (session.photo, session.angle, session.bounds());
            if handle == Handle::MOVE {
                let across = crop::constrain(start, crop::move_rect(start, offset.0, 0.0, bounds), angle, photo);
                let shown = crop::constrain(across, crop::move_rect(across, 0.0, offset.1, bounds), angle, photo);
                session.set_shown(shown);
            } else {
                let edge = Point { x: if handle.x < 0 { start.x } else { start.max_x() }, y: if handle.y < 0 { start.y } else { start.max_y() } };
                let resized = crop::resize(start, handle, Point { x: edge.x + offset.0, y: edge.y + offset.1 }, session.ratio(), bounds, 40.0 / scale);
                session.set_shown(crop::constrain(start, resized, angle, photo));
            }
        }
    }
}

pub fn release(session: &mut CropSession, drag: CropDrag) {
    match drag {
        CropDrag::Dial { .. } => session.end_straightening(),
        CropDrag::Handle { .. } => session.adjusting = false,
        CropDrag::Ruler { minimum } => {
            if let Some(line) = session.ruled {
                session.straighten_along(line, minimum);
            }
        }
    }
}

/// Return and Esc while cropping; None if the key isn't theirs.
pub fn key(key: &str, typing: bool) -> Option<bool> {
    if typing {
        return None;
    }
    match key {
        "enter" => Some(true),
        "escape" => Some(false),
        _ => None,
    }
}

// MARK: The turned picture

/// `base` (BGRA, `bw × bh`, the whole shown photograph exact-fit) turned
/// `angle` degrees clockwise about its centre into a `w × h` picture of its
/// bounding box (`crop::bounds`), `scale` picture pixels per photo pixel;
/// outside the photograph is transparent. Straight alpha.
pub fn turned(base: &[u8], bw: u32, bh: u32, photo: Size, angle: f64, w: u32, h: u32) -> Vec<u8> {
    let b = crop::bounds(photo, angle);
    let mut out = vec![0u8; w as usize * h as usize * 4];
    if bw == 0 || bh == 0 || photo.width <= 0.0 {
        return out;
    }
    let (s, k) = angle.to_radians().sin_cos();
    let (cx, cy) = (photo.width / 2.0, photo.height / 2.0);
    // Photo pixels per output pixel, and base pixels per photo pixel.
    let (ox, oy) = (b.width / w as f64, b.height / h as f64);
    let (fx, fy) = (bw as f64 / photo.width, bh as f64 / photo.height);
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 16);
    let rows_each = (h as usize).div_ceil(threads).max(1);
    std::thread::scope(|scope| {
        for (chunk, rows) in out.chunks_mut(rows_each * w as usize * 4).enumerate() {
            scope.spawn(move || {
                for (r, row) in rows.chunks_mut(w as usize * 4).enumerate() {
                    let y = (chunk * rows_each + r) as f64;
                    for x in 0..w as usize {
                        let (px_, py) = (b.x + (x as f64 + 0.5) * ox, b.y + (y + 0.5) * oy);
                        let (dx, dy) = (px_ - cx, py - cy);
                        let (gx, gy) = (cx + dx * k + dy * s, cy - dx * s + dy * k);
                        let sample = bilinear(base, bw, bh, gx * fx - 0.5, gy * fy - 0.5);
                        row[x * 4..x * 4 + 4].copy_from_slice(&sample);
                    }
                }
            });
        }
    });
    out
}

/// Bilinear BGRA at (x, y) in pixel centres; outside the picture is clear,
/// so the turned photograph's edge is anti-aliased.
fn bilinear(src: &[u8], w: u32, h: u32, x: f64, y: f64) -> [u8; 4] {
    let (x0, y0) = (x.floor(), y.floor());
    let (tx, ty) = (x - x0, y - y0);
    let (x0, y0) = (x0 as i64, y0 as i64);
    let mut acc = [0.0f64; 4];
    let mut weight_alpha = 0.0;
    for (dy, wy) in [(0, 1.0 - ty), (1, ty)] {
        for (dx, wx) in [(0, 1.0 - tx), (1, tx)] {
            let (sx, sy) = (x0 + dx, y0 + dy);
            let wgt = wx * wy;
            if wgt <= 0.0 || sx < 0 || sy < 0 || sx >= w as i64 || sy >= h as i64 {
                continue;
            }
            let i = (sy as usize * w as usize + sx as usize) * 4;
            for c in 0..3 {
                acc[c] += src[i + c] as f64 * wgt;
            }
            weight_alpha += wgt;
        }
    }
    if weight_alpha <= 0.0 {
        return [0, 0, 0, 0];
    }
    let c = |v: f64| (v / weight_alpha).round().clamp(0.0, 255.0) as u8;
    [c(acc[0]), c(acc[1]), c(acc[2]), (weight_alpha * 255.0).round().clamp(0.0, 255.0) as u8]
}

/// `pixels` blended toward `shade` (BGRA) at `opacity`, in encoded values.
pub fn shaded(pixels: &[u8], shade: [u8; 4], opacity: f32) -> Vec<u8> {
    let mut out = pixels.to_vec();
    for p in out.chunks_exact_mut(4) {
        for c in 0..3 {
            p[c] = (p[c] as f32 + (shade[c] as f32 - p[c] as f32) * opacity).round() as u8;
        }
    }
    out
}

#[derive(Clone, PartialEq)]
struct TurnedKey {
    picture: u64,
    turns: i32,
    flip: bool,
    angle_bits: u64,
    size: (u32, u32),
    display: (u64, String),
}

/// The base exact-fit picture and the turned plain + shaded ones.
#[derive(Default)]
pub struct CropImages {
    base: Option<((u64, i32, bool, u32, u32, u64, String), Arc<Vec<u8>>)>,
    turned: Option<(TurnedKey, Arc<RenderImage>, Arc<RenderImage>)>,
    pub drops: Vec<Arc<RenderImage>>,
}

impl CropImages {
    pub fn clear(&mut self) {
        self.base = None;
        if let Some((_, a, b)) = self.turned.take() {
            self.drops.push(a);
            self.drops.push(b);
        }
    }

    /// The plain and shaded turned pictures for this frame, made if needed.
    #[allow(clippy::too_many_arguments)]
    fn get(&mut self, picture: &Picture, session: &CropSession, frame: Rect, scale: f64, sf: f32, profile: &DisplayColorProfile) -> Option<(Arc<RenderImage>, Arc<RenderImage>)> {
        let orientation = Orientation::new(session.rotation, session.flip);
        let sf = sf.max(1.0) as f64;
        let (bw, bh) = (((frame.width * sf).round() as u32).max(1), ((frame.height * sf).round() as u32).max(1));
        let display = (profile.display_key, profile.label.clone());
        let base_key = (picture.id, orientation.turns, orientation.flip, bw, bh, display.0, display.1.clone());
        if self.base.as_ref().is_none_or(|(k, _)| *k != base_key) {
            let cm = profile.transform.as_deref();
            let bgra = picture.with_pixels(|rgba| {
                resample_and_color_manage_bgra(rgba, picture.width, picture.height, picture.wide, orientation, &CropSettings::default(), bw, bh, cm)
            })?;
            self.base = Some((base_key, Arc::new(bgra)));
        }
        let b = crop::bounds(session.photo, session.angle);
        let (w, h) = (((b.width * scale * sf).round() as u32).max(1), ((b.height * scale * sf).round() as u32).max(1));
        let key = TurnedKey { picture: picture.id, turns: orientation.turns, flip: orientation.flip, angle_bits: session.angle.to_bits(), size: (w, h), display };
        if let Some((k, plain, shade)) = &self.turned
            && *k == key
        {
            return Some((plain.clone(), shade.clone()));
        }
        let base = self.base.as_ref()?.1.clone();
        let plain = if session.angle == 0.0 && (w, h) == (bw, bh) { base.to_vec() } else { turned(&base, bw, bh, session.photo, session.angle, w, h) };
        let shade = color_manage_srgb_to_bgra(hex_rgb(negs_app::theme::CROP_SHADE), profile.transform.as_deref());
        let dimmed = shaded(&plain, shade, negs_app::theme::CROP_SHADE_OPACITY);
        let (plain, dimmed) = (bgra_to_render_image(plain, w, h), bgra_to_render_image(dimmed, w, h));
        if let Some((_, a, b)) = self.turned.replace((key, plain.clone(), dimmed.clone())) {
            self.drops.push(a);
            self.drops.push(b);
        }
        Some((plain, dimmed))
    }
}

fn hex_rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

/// Paints crop mode inside `canvas` (window DIPs): the turned photograph,
/// shaded outside the crop, the outline, grid and corners, the caption and
/// the dial. Returns the dial's turn-arrow targets.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    images: &mut CropImages,
    p: &mut print::Painter,
    canvas: Rect,
    picture: &Picture,
    session: &CropSession,
    words: &print::PrintWords,
    ink: &SheetInk,
    theme_paper: u32,
    profile: &DisplayColorProfile,
    hot: Option<print::Target>,
    guide: Guide,
) -> Vec<(print::Target, Rect)> {
    let sf = p.window.scale_factor();
    let (frame, scale) = layout(canvas, session);
    let shown = session.shown();
    let c = crop_rect(frame, scale, shown);
    if let Some((plain, dimmed)) = images.get(picture, session, frame, scale, sf, profile) {
        let b = crop::bounds(session.photo, session.angle);
        let at = Rect::new(frame.x + b.x * scale, frame.y + b.y * scale, b.width * scale, b.height * scale);
        let bounds = phys_bounds(at, sf);
        let _ = p.window.paint_image(bounds, bounds, Corners::default(), dimmed, 0, false);
        p.window.with_content_mask(Some(ContentMask { bounds: print::bounds(c) }), |window| {
            let _ = window.paint_image(bounds, bounds, Corners::default(), plain, 0, false);
        });
    }
    let paper = theme_paper;
    let lines = if session.straightening { 9 } else if session.adjusting && guide == Guide::None { 3 } else { 0 };
    if !session.straightening {
        guides::paint(p.window, c, guide);
    }
    for i in 1..lines {
        let x = c.x + c.width * i as f64 / lines as f64;
        let y = c.y + c.height * i as f64 / lines as f64;
        p.fill(Rect::new(x, c.y, 1.0, c.height), hex_alpha(paper, 0.3));
        p.fill(Rect::new(c.x, y, c.width, 1.0), hex_alpha(paper, 0.3));
    }
    // The outline, a DIP outside the crop.
    p.window.paint_quad(gpui::quad(
        print::bounds(Rect::new(c.x - 1.0, c.y - 1.0, c.width + 2.0, c.height + 2.0)),
        Corners::default(),
        gpui::transparent_black(),
        gpui::Edges::all(px(1.0)),
        hex_alpha(paper, 0.9),
        gpui::BorderStyle::Solid,
    ));
    // The corners, 20 DIPs along each edge, just outside the line.
    let length = 20.0f64.min(c.width / 2.0).min(c.height / 2.0);
    let width = 3.0;
    let outer = c.inset(-width / 2.0, -width / 2.0);
    let mut corners = vec![];
    for (x, y, dx, dy) in [(outer.x, outer.y, 1.0, 1.0), (outer.max_x(), outer.y, -1.0, 1.0), (outer.x, outer.max_y(), 1.0, -1.0), (outer.max_x(), outer.max_y(), -1.0, -1.0)] {
        corners.push(Rect::new(if dx > 0.0 { x - width / 2.0 } else { x - length }, y - width / 2.0, length + width / 2.0, width));
        corners.push(Rect::new(x - width / 2.0, if dy > 0.0 { y - width / 2.0 } else { y - length }, width, length + width / 2.0));
    }
    // Uncropped, the corners lie on the sheet: on a light one, edged in its ink.
    if !ink.light {
        for b in &corners {
            p.fill(Rect::new(b.x - 1.0, b.y - 1.0, b.width + 2.0, b.height + 2.0), hex(ink.paper));
        }
    }
    for b in &corners {
        p.fill(*b, hex(paper));
    }
    // The Straighten tool's line, in paper over a dark edge so it shows on any picture.
    if let Some([a, b]) = session.ruled {
        let at = |q: Point| gpui::point(px((frame.x + q.x * scale) as f32), px((frame.y + q.y * scale) as f32));
        for (width, color) in [(3.0, hex_alpha(0x000000, 0.5)), (1.0, hex(paper))] {
            let mut line = gpui::PathBuilder::stroke(px(width));
            line.move_to(at(a));
            line.line_to(at(b));
            if let Ok(path) = line.build() {
                p.window.paint_path(path, color);
            }
        }
    }
    let portrait = frame.height > frame.width;
    match session.prompt() {
        Some(prompt) => print::paint_crop_prompt(p, canvas, frame, portrait, prompt, ink),
        None => print::paint_caption(p, canvas, frame, portrait, words, ink),
    }
    print::paint_dial(p, frame, session.angle, ink, hot, negs_app::host::decimal_separator())
}

/// `r` (DIPs) on whole physical pixels.
fn phys_bounds(r: Rect, sf: f32) -> Bounds<Pixels> {
    let sf = sf.max(1.0) as f64;
    let (x, y) = ((r.x * sf).round(), (r.y * sf).round());
    let (w, h) = ((r.width * sf).round().max(1.0), (r.height * sf).round().max(1.0));
    let eps = 1e-4;
    print::bounds(Rect::new((x + eps) / sf, (y + eps) / sf, (w - eps) / sf, (h - eps) / sf))
}

// MARK: The crop panel

/// The crop panel's own state: the custom ratio's two fields.
pub struct CropPanel {
    /// Custom's fields.
    pub width: InlineTextState,
    pub height: InlineTextState,
    synced: (String, String),
    /// The saved ratio being written, and its fields: name, width, height.
    editing: Option<Editing>,
    edit: [InlineTextState; 3],
    /// The angle slider being pressed or dragged.
    pub slider: Option<crate::widgets::slider::TrackDrag>,
    /// The rows' scroll, to bring a control the keyboard focused into view.
    pub scroll: gpui::ScrollHandle,
}

impl CropPanel {
    pub fn new(cx: &mut Context<NegsApp>) -> Self {
        let field = || InlineTextState::new(cx.focus_handle(), "");
        Self { width: field(), height: field(), synced: Default::default(), editing: None, edit: [field(), field(), field()], slider: None, scroll: gpui::ScrollHandle::new() }
    }

    /// The saved ratio being written was changed: its problem may be gone.
    pub fn edit_changed(&mut self) {
        if let Some(e) = self.editing.as_mut() {
            e.problem = None;
        }
    }

    /// Every text field, for Edit › Cut, Copy and Paste.
    pub fn fields(&mut self) -> impl IntoIterator<Item = &mut InlineTextState> {
        [&mut self.width, &mut self.height].into_iter().chain(self.edit.iter_mut())
    }
}

/// A saved ratio being written.
#[derive(Clone, Debug, PartialEq)]
struct Editing {
    /// The one being edited; None for a new one, of Custom's numbers.
    index: Option<usize>,
    /// What's wrong with what was typed.
    problem: Option<String>,
}

/// A number typed into a ratio field, in either decimal mark.
pub fn parse_ratio(text: &str) -> Option<f64> {
    let t = text.trim().replace(',', ".");
    t.parse::<f64>().ok().filter(|v| v.is_finite() && *v > 0.0)
}

/// The value shown in a ratio field: up to two decimals, no trailing zeros.
pub fn ratio_text(v: f64, decimal: char) -> String {
    let s = format!("{:.2}", v);
    let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
    s.replace('.', &decimal.to_string())
}

/// Maps a `[0.0, 1.0]` track fraction to the straighten angle (−45…45° in tenths).
pub fn fraction_angle(fraction: f32) -> f64 {
    let f = f64::from(fraction.clamp(0.0, 1.0));
    ((-crop::MAX_ANGLE + f * 2.0 * crop::MAX_ANGLE) * 10.0).round() / 10.0
}

/// The angle slider: −45…45° in tenths.
pub fn slider_angle(x: f32, left: f32, width: f32) -> f64 {
    fraction_angle(((x - left) / width.max(1.0)).clamp(0.0, 1.0))
}

/// The size row's words: the draft's pixels, and a note (a warning when the
/// crop can't take the Longest side).
pub fn size_words(model: &negs_app::model::Model, session: &CropSession) -> (String, String, bool) {
    use negs_app::state::SizeMode;
    let (size, note, warn) = match model.crop_draft_size() {
        Some(Ok(size)) => {
            let source = model.source_size.0 as f64;
            let scale = size.working.0 as f64 / source.max(1.0);
            let note = if model.size_mode() != SizeMode::LongestSide {
                String::new()
            } else if scale >= 1.0 {
                format!("Image Size develops the whole frame {scale:.1}× the source.")
            } else {
                format!("Image Size develops the whole frame at {:.0}% of the source.", scale * 100.0)
            };
            ((size.photo.0 as f64, size.photo.1 as f64), note, false)
        }
        Some(Err(error)) => {
            let shown = session.shown();
            ((shown.width, shown.height), error.to_string(), true)
        }
        None => {
            let shown = session.shown();
            ((shown.width, shown.height), String::new(), false)
        }
    };
    (format!("{} × {} px", size.0.round() as i64, size.1.round() as i64), note, warn)
}

/// An `InkSection`'s head (serif 11 700, tracked), after the rule that
/// closes the section before it unless it's the first; untitled, 8 of air.
pub(crate) fn section(title: &str, first: bool, theme: &GpuiTheme, window: &Window) -> AnyElement {
    let row = negs_app::inspector_view::RowView { title: title.to_string().into(), ..Default::default() };
    div()
        .flex()
        .flex_col()
        .w_full()
        .when(!first, |d| d.child(ink_rule(theme)))
        .child(render_section_header(&row, true, theme, window))
        .into_any_element()
}

/// The rule under an `InkSection`, 9 below its last row.
pub(crate) fn ink_rule(theme: &GpuiTheme) -> impl IntoElement {
    // Stretched, not `w_full`: in the scroll view a percentage resolves
    // against the content's width and the rule comes out short.
    div().flex().flex_col().pt(px(9.0)).child(div().h(px(1.0)).bg(theme.line))
}

/// A row's label in the UI font 12 (`RowLabel`): `label`, or `paper` when
/// changed or pointed at.
pub(crate) fn row_label(title: &'static str, bright: bool, theme: &GpuiTheme) -> gpui::Div {
    div().flex_shrink_0().font(theme.ui_font(gpui::FontWeight::NORMAL)).text_size(px(12.0)).text_color(if bright { theme.paper } else { theme.label }).child(title)
}

/// A hint under a row (`HintText`): serif 13 italic, `dim` or `warn`.
pub(crate) fn hint(text: impl Into<gpui::SharedString>, warning: bool, theme: &GpuiTheme) -> AnyElement {
    let (font, size) = theme.serif_spec(13.0, 400.0, true);
    div()
        .w_full()
        .min_w_0()
        .px(px(GUTTER))
        .pb(px(7.0))
        .font(font)
        .text_size(px(size))
        // Measured on SwiftUI: 13.3 apart (`lineSpacing(13 * 0.25 - 3)`).
        .line_height(px(13.5))
        .text_color(if warning { theme.warn } else { theme.dim })
        .child(text.into())
        .into_any_element()
}

/// The pencil under a word (`pencilUnderline`): a band `height` tall whose
/// foot sits `offset` below the word's; Light Table's highlighter.
pub(crate) fn pencil_underline(theme: &GpuiTheme, height: f32, offset: f32) -> impl IntoElement {
    let (plain, highlighter, ink, accent) = (theme.tokens.plain, theme.tokens.highlighter, theme.highlighter_ink, theme.accent);
    gpui::canvas(
        |_b, _w, _cx| {},
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            crate::marks_gpui::paint_word_underline(window, bounds, plain, highlighter, accent, ink, 5.0);
        },
    )
    .absolute()
    .left_0()
    .right_0()
    .bottom(px(-offset))
    .h(px(height))
}

/// Replaces the adjustments while cropping (`CropInspector`).
pub fn render_panel(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    let Some(session) = app.model.crop_session.clone() else {
        app.crop_panel.editing = None;
        return None;
    };
    let theme = app.theme.clone();
    let decimal = negs_app::host::decimal_separator();
    let synced = (ratio_text(session.custom.width, decimal), ratio_text(session.custom.height, decimal));
    if app.crop_panel.synced != synced {
        if !app.crop_panel.width.is_focused(window) {
            app.crop_panel.width.sync_external(synced.0.clone());
        }
        if !app.crop_panel.height.is_focused(window) {
            app.crop_panel.height.sync_external(synced.1.clone());
        }
        app.crop_panel.synced = synced;
    }
    let typing = app.crop_panel.fields().into_iter().any(|f| f.is_focused(window));
    let ratios = app.model.prefs.crop_ratios.clone();
    let saved = session.saved(&ratios);
    if let Some(s) = app.model.crop_session.as_mut() {
        s.typing = typing;
    }
    let (size_text, note, warn) = size_words(&app.model, &session);
    let portrait = session.orientation_portrait();
    let turns = session.aspect.turns();
    let (format_font, format_size) = theme.serif_spec(13.5, 400.0, true);
    let (word_font, word_size) = theme.serif_spec(14.5, 400.0, false);
    // Beside the rows' labels, on their baseline.
    let format_nudge = row_nudge(window, &theme, ROW_HEIGHT - 3.0, &format_font, format_size);
    let word_nudge = row_nudge(window, &theme, ROW_HEIGHT, &word_font, word_size);
    let orientation_nudge = row_nudge(window, &theme, ROW_HEIGHT + 4.0, &word_font, word_size);

    // Keyboard stops, registered in reading order: Reset Crop in the
    // header first.
    let ring = &app.inspector.focus;
    let ink = theme.paper;
    let reset_look = session.modified().then(|| ring.look(Stop::CropReset, None, ink, window, cx));
    let mut rows = div().flex().flex_col().w_full();
    rows = rows.child(section("Aspect Ratio", true, &theme, window));
    for (i, aspect) in CropAspect::ALL.into_iter().enumerate() {
        let chosen = aspect == session.aspect && saved.is_none();
        let group: gpui::SharedString = format!("crop-aspect-{i}").into();
        let paper = theme.paper;
        let mut row = div()
            .id(("crop-aspect", i))
            .group(group.clone())
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT - 3.0))
            .px(px(GUTTER))
            .gap(px(10.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, w, cx| {
                give_keys_back(this, w, cx);
                if let Some(s) = this.model.crop_session.as_mut() {
                    s.choose(aspect);
                }
                this.model.crop_changed();
                this.after_model_update(cx);
                cx.notify();
            }))
            .child(radio(chosen, group.clone(), &theme))
            .child(row_label(aspect.title(), chosen, &theme).flex_1().group_hover(group, move |s| s.text_color(paper)));
        if let Some(format) = aspect.format() {
            row = row.child(div().relative().top(px(format_nudge)).font(format_font.clone()).text_size(px(format_size)).text_color(theme.dim).child(format.to_string()));
        }
        rows = rows.child(ring.look(Stop::CropAspect(i as u8), None, ink, window, cx).wrap(row));
    }
    if session.aspect == CropAspect::Custom && saved.is_none() {
        let style = TextInputStyle { width: 44.0, height: 20.0, font_size: 14.5, align_right: true, ruled: true, serif: true, ..Default::default() };
        rows = rows.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .px(px(GUTTER))
                .h(px(ROW_HEIGHT))
                .child(row_label("Ratio", false, &theme).flex_1())
                .child(ring.look(Stop::CropRatio(0), None, ink, window, cx).wrap(render_text_input("crop-ratio-w", &app.crop_panel.width, style.clone(), &theme, window, cx, |this, e: &KeyDownEvent, w, cx| ratio_key(this, e, true, w, cx), |this: &mut NegsApp| Some(&mut this.crop_panel.width))))
                .child(div().relative().top(px(word_nudge)).font(word_font.clone()).text_size(px(word_size)).text_color(theme.dim).child("×"))
                .child(ring.look(Stop::CropRatio(1), None, ink, window, cx).wrap(render_text_input("crop-ratio-h", &app.crop_panel.height, style, &theme, window, cx, |this, e: &KeyDownEvent, w, cx| ratio_key(this, e, false, w, cx), |this: &mut NegsApp| Some(&mut this.crop_panel.height)))),
        );
        if app.crop_panel.editing.as_ref().is_some_and(|e| e.index.is_none()) {
            rows = rows.child(render_editor(app, window, cx));
        } else {
            let button = render_word_button("crop-save-ratio", "Save Ratio…", 14.0, true, Some("Keep this ratio under a name, for any photograph.".into()), &theme, cx, |this: &mut NegsApp, w, cx| edit_ratio(this, None, w, cx));
            let look = app.inspector.focus.look(Stop::CropSaveRatio, None, ink, window, cx);
            rows = rows.child(div().flex().items_center().justify_end().h(px(ROW_HEIGHT)).px(px(GUTTER)).child(look.wrap(button)));
        }
    }
    // The saved ratios: one row, naming the one in use, that opens the list.
    if !ratios.is_empty() {
        let chosen = saved.is_some();
        let group: gpui::SharedString = "crop-saved".into();
        let paper = theme.paper;
        let value = saved.map_or_else(|| ratios.len().to_string(), |i| ratios[i].name.clone());
        let row = div()
            .id("crop-saved")
            .group(group.clone())
            .tooltip(crate::tooltip::tip("Your saved ratios. Right-click one in the list to edit, move or delete it.", &theme))
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT - 3.0))
            .px(px(GUTTER))
            .gap(px(10.0))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, w, cx| {
                give_keys_back(this, w, cx);
                open_ratios(this, None, cx);
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, e: &gpui::MouseDownEvent, _w, cx| {
                    cx.stop_propagation();
                    if let Some(i) = ratio_in_use(this) {
                        this.open_ratio_menu(i, e.position, cx);
                    }
                }),
            )
            .child(radio(chosen, group.clone(), &theme))
            .child(row_label("Saved", chosen, &theme).group_hover(group, move |s| s.text_color(paper)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(6.0))
                    .child(div().min_w_0().truncate().relative().top(px(format_nudge)).font(word_font.clone()).text_size(px(word_size)).text_color(if chosen { theme.paper } else { theme.dim }).child(value))
                    .child(render_caret(theme.dim)),
            );
        rows = rows.child(app.inspector.focus.look(Stop::CropSaved, None, ink, window, cx).wrap(row));
        if app.crop_panel.editing.as_ref().is_some_and(|e| e.index.is_some()) {
            rows = rows.child(render_editor(app, window, cx));
        }
    }
    let ring = &app.inspector.focus;
    // Orientation: two words, the chosen one in paper with the pencil under it.
    let orientation_word = |id: &'static str, title: &'static str, is_portrait: bool, cx: &mut Context<NegsApp>| {
        let chosen = portrait == is_portrait;
        div()
            .id(id)
            .relative()
            .when(turns, |d| d.cursor_pointer())
            .on_click(cx.listener(move |this, _, w, cx| {
                give_keys_back(this, w, cx);
                if let Some(s) = this.model.crop_session.as_mut()
                    && s.aspect.turns()
                {
                    s.orient(is_portrait);
                }
                this.model.crop_changed();
                cx.notify();
            }))
            .when(chosen, |d| d.child(pencil_underline(&theme, 5.0, 3.0)))
            .child(div().font(word_font.clone()).text_size(px(word_size)).line_height(px(word_size * 1.25)).text_color(if chosen { theme.paper } else { theme.dim }).child(title))
    };
    rows = rows.child(
        div()
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT + 4.0))
            .px(px(GUTTER))
            .gap(px(8.0))
            .when(!turns, |d| d.opacity(negs_app::theme::DISABLED_OPACITY))
            .child(row_label("Orientation", false, &theme).flex_1())
            .child({
                let words = [("crop-landscape", "Landscape", false), ("crop-portrait", "Portrait", true)].map(|(id, title, is_portrait)| {
                    let word = orientation_word(id, title, is_portrait, cx);
                    match turns.then(|| ring.look(Stop::CropOrient(u8::from(is_portrait)), None, ink, window, cx)) {
                        Some(look) => look.wrap(word),
                        None => word.into_any_element(),
                    }
                });
                div().relative().top(px(orientation_nudge)).flex().items_center().gap(px(14.0)).children(words)
            }),
    );
    // Straighten: a LabeledSlider (label, hairline, value, ↺ in the gutter).
    let modified = session.angle != 0.0;
    let dragging = app.crop_panel.slider.is_some();
    let fraction = ((session.angle + crop::MAX_ANGLE) / (2.0 * crop::MAX_ANGLE)).clamp(0.0, 1.0) as f32;
    let entity = cx.entity().clone();
    let track = gpui::canvas(
        move |bounds, _w, _cx| bounds,
        {
            let theme = theme.clone();
            move |bounds: Bounds<Pixels>, _: Bounds<Pixels>, window, cx| {
                // Inset so the knob never clips.
                let (l, w) = (f32::from(bounds.origin.x) + 5.0, f32::from(bounds.size.width) - 10.0);
                let mid = (f32::from(bounds.origin.y) + f32::from(bounds.size.height) / 2.0).round();
                window.paint_quad(gpui::fill(print::bounds(Rect::new(l as f64, mid as f64 - 0.5, w as f64, 1.0)), theme.track));
                let zero = l + w / 2.0;
                window.paint_quad(gpui::fill(print::bounds(Rect::new(zero as f64 - 0.5, mid as f64 - 4.5, 1.0, 9.0)), theme.dim));
                let x = l + w * fraction;
                if modified {
                    let (a, b) = (zero.min(x), zero.max(x));
                    window.paint_quad(gpui::fill(print::bounds(Rect::new(a as f64, mid as f64 - 1.0, (b - a) as f64, 2.0)), theme.accent));
                }
                let knob = print::bounds(Rect::new(x as f64 - 4.5, mid as f64 - 4.5, 9.0, 9.0));
                let (fill, stroke) = if dragging {
                    (theme.paper, theme.paper)
                } else if modified {
                    (theme.accent, theme.accent)
                } else {
                    (theme.panel, theme.label)
                };
                window.paint_quad(gpui::quad(knob, px(4.5), fill, px(1.5), stroke, Default::default()));
                entity.update(cx, |this, _| {
                    if let Some(s) = this.crop_panel.slider.as_mut() {
                        s.set_track(l, w);
                    }
                    this.crop_panel_track = (l, w);
                });
            }
        },
    )
    .size_full();
    let value_font = theme.serif_spec(14.5, if modified { 700.0 } else { 400.0 }, false);
    let angle_help = "Turns the photograph to level a crooked horizon. The crop shrinks to stay on the photograph.";
    let angle_look = ring.look(Stop::CropAngle, None, ink, window, cx);
    let angle_boxed = angle_look.boxed;
    rows = rows.child(section("Straighten", false, &theme, window)).child(angle_look.wrap_with(
        div()
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .pl(px(GUTTER))
            // The 18 px reset sits in the gutter, so the value ends at it.
            .pr(px(GUTTER - 18.0))
            .child(
                div()
                    .id("crop-angle-label")
                    .w(px(SLIDER_LABEL))
                    .h(px(ROW_HEIGHT))
                    .flex()
                    .items_center()
                    .cursor_pointer()
                    .tooltip(crate::tooltip::tip(angle_help, &theme))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, e: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if e.click_count >= 2 {
                                if let Some(s) = this.model.crop_session.as_mut() {
                                    s.begin_straightening();
                                    s.straighten(0.0);
                                    s.end_straightening();
                                }
                                this.model.crop_changed();
                            } else {
                                this.inspector.focus.keyboard_to(Stop::CropAngle, window, cx);
                            }
                            cx.notify();
                        }),
                    )
                    .child(row_label("Angle", modified, &theme)),
            )
            .child(
                div()
                    .id("crop-angle")
                    .cursor_pointer()
                    .tooltip(crate::tooltip::tip(angle_help, &theme))
                    .flex_1()
                    .h(px(ROW_HEIGHT))
                    .relative()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, e: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            if e.click_count >= 2 {
                                if let Some(s) = this.model.crop_session.as_mut() {
                                    s.begin_straightening();
                                    s.straighten(0.0);
                                    s.end_straightening();
                                }
                                this.model.crop_changed();
                                cx.notify();
                                return;
                            }
                            // As a slider: a click gives it the keys, without the box
                            // while dragging; a stationary tap on the knob shows the box on release.
                            this.inspector.focus.focus(Stop::CropAngle, window, cx);
                            let (l, w) = this.crop_panel_track;
                            let press_x = f32::from(e.position.x);
                            let drag = crate::widgets::slider::TrackDrag::press(l, w, fraction, press_x);
                            if drag.moved {
                                if let Some(s) = this.model.crop_session.as_mut() {
                                    s.begin_straightening();
                                    s.straighten(fraction_angle(drag.fraction_for_x(press_x)));
                                }
                                this.model.crop_changed();
                            }
                            this.crop_panel.slider = Some(drag);
                            cx.notify();
                        }),
                    )
                    .child(track)
                    .when(angle_boxed, |d| d.child(crate::focus::slider_box(ink, ROW_HEIGHT))),
            )
            .child(
                div().w(px(SLIDER_VALUE)).flex().justify_end().child(
                    render_row_value(format!("{}°", angle_text(session.angle, decimal)), value_font, if modified { theme.paper } else { theme.dim }, modified, &theme, window),
                ),
            )
            .child(
                div()
                    .id("crop-angle-reset")
                    .w(px(18.0))
                    .flex()
                    .justify_center()
                    .font(theme.ui_font(gpui::FontWeight::NORMAL))
                    .text_size(px(12.0))
                    .text_color(theme.dim)
                    .when(modified, |d| {
                        d.tooltip(crate::tooltip::tip("Reset to 0°", &theme)).cursor_pointer().child("↺").on_click(cx.listener(|this, _, _w, cx| {
                            if let Some(s) = this.model.crop_session.as_mut() {
                                s.begin_straightening();
                                s.straighten(0.0);
                                s.end_straightening();
                            }
                            this.model.crop_changed();
                            cx.notify();
                        }))
                    }),
            ),
        false,
    ));
    // Lightroom's Straighten tool: its button arms the canvas, as Prep's
    // pickers do, and the canvas says what to do while it waits.
    let ruler_look = ring.look(Stop::CropRuler, None, ink, window, cx);
    rows = rows.child(
        div().w_full().px(px(GUTTER)).py(px(4.0)).flex().items_center().justify_end().child(ruler_look.wrap(render_outlined_button(
            "crop-ruler",
            "Straighten by line",
            true,
            Some(format!("Drag along something that should be level or upright ({COMMAND}-drag).").into()),
            &theme,
            cx,
            |this: &mut NegsApp, w, cx| {
                give_keys_back(this, w, cx);
                if let Some(s) = this.model.crop_session.as_mut() {
                    s.ruler = true;
                }
                this.model.crop_changed();
                cx.notify();
            },
        ))),
    );
    // Flip left to right (a TickRow): the edit's, kept with the crop on Done.
    let paper = theme.paper;
    let flip_look = ring.look(Stop::CropFlip, None, ink, window, cx);
    rows = rows.child(section("Flip", false, &theme, window)).child(flip_look.wrap(
        div()
            .id("crop-flip")
            .group("crop-flip")
            .tooltip(crate::tooltip::tip("Mirrors the photograph, as a negative photographed from its base side needs. With a half turn it mirrors top to bottom.", &theme))
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(GUTTER))
            .gap(px(8.0))
            .cursor_pointer()
            .on_click(cx.listener(|this, _, w, cx| {
                give_keys_back(this, w, cx);
                this.model.flip();
                this.after_model_update(cx);
                cx.notify();
            }))
            .child(row_label("Flip left to right", session.flip, &theme).flex_1().group_hover("crop-flip", move |s| s.text_color(paper)))
            .child(render_tick_box("crop-flip-box".into(), session.flip, false, &theme, cx, |_: &mut NegsApp, _, _, _| {})),
    ));
    let readout_font = theme.serif_spec(14.5, 400.0, false);
    rows = rows
        .child(section("", false, &theme, window))
        .child(
            div()
                .flex()
                .items_center()
                .min_h(px(ROW_HEIGHT))
                .px(px(GUTTER))
                .gap(px(8.0))
                .child(row_label("Size", false, &theme).flex_1())
                .child(render_row_value(size_text, readout_font, theme.paper, false, &theme, window)),
        )
        .child(hint("The exported photograph’s size, before the border.", false, &theme))
        .when(!note.is_empty(), |d| d.child(hint(note, warn, &theme)))
        .child(hint("Drag the corners or edges to crop, or inside to move it. Drag the dial under the photograph to straighten it; the arrows at its ends turn it a quarter. The border is added after cropping.", false, &theme))
        .child(hint(format!("To level a horizon or a wall, click Straighten by line and drag along it on the photograph, or {COMMAND}-drag along it."), false, &theme))
        .child(ink_rule(&theme));

    // As the inspector's own header, so the words don't move on cropping.
    let word_font = theme.ui_font(gpui::FontWeight::MEDIUM);
    let reset_nudge = word_button_nudge(14.0, label_drop(window, &word_font, 12.0, crate::inspector::HEADER_LINE), &theme, cx);
    let header = div()
        .flex()
        .items_start()
        .justify_between()
        .px(px(GUTTER))
        .pt(px(13.0))
        .h(px(crate::inspector::PANE_HEADER_HEIGHT))
        .border_b_1()
        .border_color(theme.line)
        .child(div().flex().items_center().h(px(crate::inspector::HEADER_LINE)).font(word_font).text_size(px(12.0)).text_color(theme.paper).child("Crop"))
        .child({
            let button = render_word_button(
            "crop-reset",
            "Reset Crop",
            14.0,
            session.modified(),
            Some("Show the whole, unturned photograph again.".into()),
            &theme,
            cx,
            |this: &mut NegsApp, _w, cx| {
                if let Some(s) = this.model.crop_session.as_mut() {
                    s.reset();
                }
                this.model.crop_changed();
                cx.notify();
            },
        );
            let button = match &reset_look {
                Some(look) => look.wrap(button),
                None => button,
            };
            div().flex().items_center().h(px(crate::inspector::HEADER_LINE)).child(div().relative().top(px(reset_nudge)).child(button))
        });
    // Done is twice Cancel's width.
    let third = ((app.inspector_width - 2.0 * GUTTER - 10.0) / 3.0).max(1.0);
    let (hint_font, hint_size) = theme.serif_spec(14.0, 400.0, true);
    let (cancel_font, cancel_size) = theme.serif_spec(16.0, 500.0, false);
    let (done_font, done_size) = theme.serif_spec(18.0, 700.0, false);
    let (cancel_nudge, done_nudge) = (caps_nudge(cx.text_system(), &cancel_font, cancel_size), caps_nudge(cx.text_system(), &done_font, done_size));
    let (hover_bg, press_bg, hover_border) = (theme.paper.opacity(0.04), theme.paper.opacity(0.09), theme.dim);
    let foot = div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        .px(px(GUTTER))
        .pt(px(11.0))
        .pb(px(16.0))
        .border_t_1()
        .border_color(theme.line)
        .child(div().font(hint_font).text_size(px(hint_size)).text_color(theme.label).whitespace_nowrap().child("return applies · esc cancels"))
        .child(
            div()
                .flex()
                .gap(px(10.0))
                .h(px(36.0))
                .child(
                    div()
                        .id("crop-cancel")
                        .tooltip(crate::tooltip::tip("Discard the crop (Esc)", &theme))
                        .w(px(third))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.0))
                        .border_1()
                        .border_color(theme.track)
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg).border_color(hover_border))
                        .active(move |s| s.bg(press_bg).border_color(hover_border))
                        .font(cancel_font)
                        .text_size(px(cancel_size))
                        .text_color(theme.paper)
                        .on_click(cx.listener(|this, _, _w, cx| {
                            this.model.end_crop(false);
                            this.after_model_update(cx);
                            cx.notify();
                        }))
                        .child(div().relative().top(px(cancel_nudge)).child("Cancel")),
                )
                .child(
                    div()
                        .id("crop-done")
                        .tooltip(crate::tooltip::tip("Apply the crop (Return)", &theme))
                        .w(px(third * 2.0))
                        .h_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(3.0))
                        .bg(theme.fill)
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.94))
                        .active(|s| s.opacity(0.82))
                        .font(done_font)
                        .text_size(px(done_size))
                        .text_color(theme.on_fill)
                        .on_click(cx.listener(|this, _, _w, cx| {
                            this.model.end_crop(true);
                            this.after_model_update(cx);
                            cx.notify();
                        }))
                        .child(div().relative().top(px(done_nudge)).child("Done")),
                ),
        );
    Some(
        div()
            .id("crop-panel")
            .w(px(app.inspector_width))
            .h_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme.panel)
            .border_t_1()
            .border_l_1()
            .border_color(theme.line)
            .font_family(theme.ui_family.clone())
            .child(header)
            .child(div().id("crop-rows").flex_1().min_h_0().flex().flex_col().overflow_y_scroll().track_scroll(&app.crop_panel.scroll).child(rows))
            .child(foot)
            .into_any_element(),
    )
}

/// A ratio's dot, filled when chosen.
fn radio(chosen: bool, group: gpui::SharedString, theme: &GpuiTheme) -> gpui::Div {
    let (paper, dim) = (theme.paper, theme.dim);
    div()
        .size(px(9.0))
        .flex_shrink_0()
        .rounded_full()
        .border(px(1.2))
        .border_color(if chosen { theme.paper } else { theme.track })
        .when(chosen, |d| d.bg(theme.paper))
        .group_hover(group, move |s| s.border_color(if chosen { paper } else { dim }))
}

/// The saved ratio being written: its name, its numbers when it's an
/// existing one (a new one takes Custom's, just above), Cancel and Save.
fn render_editor(app: &NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let theme = app.theme.clone();
    let ink = theme.paper;
    let editing = app.crop_panel.editing.clone();
    let problem = editing.as_ref().and_then(|e| e.problem.clone());
    let ring = &app.inspector.focus;
    let field = |n: usize, width: f32, cx: &mut Context<NegsApp>| {
        let style = TextInputStyle { width, height: 20.0, font_size: 14.5, align_right: n > 0, ruled: true, serif: true, ..Default::default() };
        let look = ring.look(Stop::CropEdit(n as u8), None, ink, window, cx);
        let input = render_text_input(
            format!("crop-edit-{n}"),
            &app.crop_panel.edit[n],
            style,
            &theme,
            window,
            cx,
            move |this: &mut NegsApp, e: &KeyDownEvent, w, cx| editor_key(this, e, n, w, cx),
            move |this: &mut NegsApp| Some(&mut this.crop_panel.edit[n]),
        );
        look.wrap(input)
    };
    let row = || div().flex().items_center().gap(px(8.0)).px(px(GUTTER)).h(px(ROW_HEIGHT));
    let mut rows = div().flex().flex_col().w_full();
    rows = rows.child(row().child(row_label("Name", false, &theme).flex_1()).child(field(0, (app.inspector_width - 2.0 * GUTTER - 60.0).max(80.0), cx)));
    if editing.is_some_and(|e| e.index.is_some()) {
        let (font, size) = theme.serif_spec(14.5, 400.0, false);
        let nudge = row_nudge(window, &theme, ROW_HEIGHT, &font, size);
        rows = rows.child(
            row()
                .child(row_label("Ratio", false, &theme).flex_1())
                .child(field(1, 54.0, cx))
                .child(div().relative().top(px(nudge)).font(font).text_size(px(size)).text_color(theme.dim).child("×"))
                .child(field(2, 54.0, cx)),
        );
    }
    let cancel = render_word_button("crop-edit-cancel", "Cancel", 14.0, true, None, &theme, cx, |this: &mut NegsApp, w, cx| close_editor(this, w, cx));
    let save = render_word_button("crop-edit-save", "Save", 14.0, true, None, &theme, cx, |this: &mut NegsApp, w, cx| save_ratio(this, w, cx));
    rows.child(
        row()
            .justify_end()
            .gap(px(14.0))
            .child(ring.look(Stop::CropEdit(3), None, ink, window, cx).wrap(cancel))
            .child(ring.look(Stop::CropEdit(4), None, ink, window, cx).wrap(save)),
    )
    .when_some(problem, |d, p| d.child(hint(p, true, &theme)))
    .into_any_element()
}

/// A click on a control takes the keys: back to the window, so Return
/// applies the crop instead of choosing the control again.
fn give_keys_back(app: &NegsApp, window: &mut Window, cx: &mut App) {
    let root = app.focus_handle.clone();
    window.focus(&root, cx);
}

/// The saved ratio the crop uses.
pub fn ratio_in_use(app: &NegsApp) -> Option<usize> {
    app.model.crop_session.as_ref()?.saved(&app.model.prefs.crop_ratios)
}

/// Opens the saved ratios' list under its row, `lit` (or the one in use) lit.
pub fn open_ratios(app: &mut NegsApp, lit: Option<usize>, cx: &mut Context<NegsApp>) {
    let Some(row) = app.inspector.focus.bounds_of(Stop::CropSaved) else { return };
    let decimal = negs_app::host::decimal_separator();
    let used = ratio_in_use(app);
    let ratios = app.model.prefs.crop_ratios.iter().enumerate();
    let list = ratios.map(|(i, r)| (r.name.clone(), format!("{} × {}", ratio_text(r.width, decimal), ratio_text(r.height, decimal)), used == Some(i))).collect();
    app.open_ratio_list(list, lit.or(used), row, cx);
}

/// Crops to the `index`th saved ratio.
pub fn choose_ratio(app: &mut NegsApp, index: usize, cx: &mut Context<NegsApp>) {
    if let (Some(ratio), Some(s)) = (app.model.prefs.crop_ratios.get(index), app.model.crop_session.as_mut()) {
        s.choose_saved(ratio);
    }
    app.model.crop_changed();
    app.after_model_update(cx);
    cx.notify();
}

/// Starts writing a saved ratio: the `index`th, or a new one of Custom's
/// numbers.
pub fn edit_ratio(app: &mut NegsApp, index: Option<usize>, window: &mut Window, cx: &mut Context<NegsApp>) {
    let decimal = negs_app::host::decimal_separator();
    let ratio = index.and_then(|i| app.model.prefs.crop_ratios.get(i)).cloned();
    if index.is_some() != ratio.is_some() {
        return;
    }
    if index.is_none() {
        // Numbers typed but not entered count.
        commit_custom(app);
    }
    let (name, width, height) = ratio.map_or(Default::default(), |r| (r.name, ratio_text(r.width, decimal), ratio_text(r.height, decimal)));
    for (field, text) in app.crop_panel.edit.iter_mut().zip([name, width, height]) {
        field.begin(text, true);
    }
    app.crop_panel.editing = Some(Editing { index, problem: None });
    app.crop_panel.edit[0].focus_handle.focus(window, cx);
    cx.notify();
}

fn close_editor(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    app.crop_panel.editing = None;
    let root = app.focus_handle.clone();
    window.focus(&root, cx);
    cx.notify();
}

/// Save: the ratio under its name, unless something's wrong with it. The
/// photograph being cropped follows when it uses the ratio; others don't.
fn save_ratio(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    let decimal = negs_app::host::decimal_separator();
    let Some(Editing { index, .. }) = app.crop_panel.editing.clone() else { return };
    let Some(session) = app.model.crop_session.as_mut() else { return };
    let ratios = &mut app.model.prefs.crop_ratios;
    let using = session.saved(ratios);
    let name = app.crop_panel.edit[0].text().trim().to_string();
    let old = match index {
        Some(i) => ratios.get(i).map(|r| (r.width, r.height)),
        None => Some((session.custom.width, session.custom.height)),
    };
    let Some((width, height)) = old else { return };
    let sides = match index {
        Some(_) => typed_side(app.crop_panel.edit[1].text(), width, decimal).zip(typed_side(app.crop_panel.edit[2].text(), height, decimal)),
        None => Some((width, height)),
    };
    let problem = SavedRatio::problem(&name, ratios, index).or_else(|| sides.is_none().then(|| "Enter two numbers above 0.".to_string()));
    let (Some((width, height)), None) = (sides, &problem) else {
        app.crop_panel.editing = Some(Editing { index, problem });
        cx.notify();
        return;
    };
    let ratio = SavedRatio { name, width, height };
    match index {
        Some(i) => ratios[i] = ratio.clone(),
        None => ratios.push(ratio.clone()),
    }
    if index.is_none() || using == index {
        if ratio.fits(session.custom) {
            // Its name only: the crop stays where it was put.
            session.ratio_name = Some(ratio.name);
            session.own_ratio = false;
        } else {
            session.choose_saved(&ratio);
        }
    }
    app.model.prefs.save();
    app.model.crop_changed();
    app.after_model_update(cx);
    close_editor(app, window, cx);
}

/// A side as typed; `old` where its text is as it was shown, which rounds.
fn typed_side(text: &str, old: f64, decimal: char) -> Option<f64> {
    if text.trim() == ratio_text(old, decimal) { Some(old) } else { parse_ratio(text).map(|v| v.clamp(0.1, 1000.0)) }
}

pub fn move_ratio(app: &mut NegsApp, index: usize, down: bool, cx: &mut Context<NegsApp>) {
    let ratios = &mut app.model.prefs.crop_ratios;
    let Some(to) = (if down { index.checked_add(1) } else { index.checked_sub(1) }).filter(|t| (*t).max(index) < ratios.len()) else { return };
    ratios.swap(index, to);
    app.crop_panel.editing = None;
    app.model.prefs.save();
    // Open again, to move it further.
    open_ratios(app, Some(to), cx);
    cx.notify();
}

pub fn delete_ratio(app: &mut NegsApp, ratio: &SavedRatio, cx: &mut Context<NegsApp>) {
    app.model.prefs.crop_ratios.retain(|r| r != ratio);
    app.crop_panel.editing = None;
    app.model.prefs.save();
    app.after_model_update(cx);
    cx.notify();
}

/// Takes what Custom's fields say, entered or not.
fn commit_custom(app: &mut NegsApp) {
    let decimal = negs_app::host::decimal_separator();
    let Some(s) = app.model.crop_session.as_mut() else { return };
    let width = typed_side(app.crop_panel.width.text(), s.custom.width, decimal).filter(|w| *w != s.custom.width);
    let height = typed_side(app.crop_panel.height.text(), s.custom.height, decimal).filter(|h| *h != s.custom.height);
    if width.is_some() || height.is_some() {
        s.set_custom(width, height);
        app.model.crop_changed();
    }
    app.crop_panel.synced = Default::default();
}

/// A key in the saved ratio's `n`th field: Return saves, Esc gives up, Tab
/// goes to the next.
fn editor_key(app: &mut NegsApp, event: &KeyDownEvent, n: usize, window: &mut Window, cx: &mut Context<NegsApp>) {
    cx.stop_propagation();
    if event.keystroke.key == "tab" {
        let fields = if app.crop_panel.editing.as_ref().is_some_and(|e| e.index.is_some()) { 3 } else { 1 };
        let to = if event.keystroke.modifiers.shift { n.checked_sub(1) } else { Some(n + 1) };
        match to {
            Some(to) if to < fields => {
                app.crop_panel.edit[to].buffer.select_all();
                app.crop_panel.edit[to].focus_handle.focus(window, cx);
            }
            // Past the last, Cancel; before the first, Save.
            _ => app.inspector.focus.keyboard_to(Stop::CropEdit(if to.is_some() { 3 } else { 4 }), window, cx),
        }
        cx.notify();
        return;
    }
    match app.crop_panel.edit[n].handle_key_event(event, cx) {
        TextInputOutcome::Commit(_) => save_ratio(app, window, cx),
        TextInputOutcome::Cancel => close_editor(app, window, cx),
        TextInputOutcome::Changed => app.crop_panel.edit_changed(),
        _ => {}
    }
    cx.notify();
}

/// ← → on the focused Angle: a tenth of a degree (⇧ a degree), as the
/// Mac's slider nudges it.
pub fn nudge_angle(app: &mut NegsApp, delta: f64) {
    if let Some(s) = app.model.crop_session.as_mut() {
        let to = s.angle + delta;
        s.begin_straightening();
        s.straighten(to);
        s.end_straightening();
    }
    app.model.crop_changed();
}

/// Space or Return on one of the panel's controls: what a click does.
pub fn activate(app: &mut NegsApp, stop: Stop, window: &mut Window, cx: &mut Context<NegsApp>) {
    match stop {
        Stop::CropReset => {
            if let Some(s) = app.model.crop_session.as_mut() {
                s.reset();
            }
            app.model.crop_changed();
        }
        Stop::CropAspect(i) => {
            if let Some(&aspect) = CropAspect::ALL.get(usize::from(i)) {
                if let Some(s) = app.model.crop_session.as_mut() {
                    s.choose(aspect);
                }
                app.model.crop_changed();
                app.after_model_update(cx);
            }
        }
        // Type it, as a click on it does.
        Stop::CropRatio(0) => app.crop_panel.width.focus_handle.focus(window, cx),
        Stop::CropRatio(_) => app.crop_panel.height.focus_handle.focus(window, cx),
        Stop::CropSaved => open_ratios(app, None, cx),
        Stop::CropSaveRatio => edit_ratio(app, None, window, cx),
        Stop::CropEdit(3) => close_editor(app, window, cx),
        Stop::CropEdit(4) => save_ratio(app, window, cx),
        Stop::CropEdit(n) => {
            if let Some(field) = app.crop_panel.edit.get(usize::from(n)) {
                field.focus_handle.focus(window, cx);
            }
        }
        Stop::CropOrient(i) => {
            if let Some(s) = app.model.crop_session.as_mut()
                && s.aspect.turns()
            {
                s.orient(i == 1);
            }
            app.model.crop_changed();
        }
        Stop::CropRuler => {
            if let Some(s) = app.model.crop_session.as_mut() {
                s.ruler = true;
            }
            app.model.crop_changed();
        }
        Stop::CropFlip => {
            app.model.flip();
            app.after_model_update(cx);
        }
        _ => {}
    }
}

/// The angle as `LabeledSlider` writes it: up to one decimal ("0°", "2,5°").
fn angle_text(v: f64, decimal: char) -> String {
    let v = if v == 0.0 { 0.0 } else { (v * 10.0).round() / 10.0 };
    if v == v.trunc() { format!("{}", v as i64) } else { format!("{v:.1}").replace('.', &decimal.to_string()) }
}

/// A key in a ratio field: Enter commits the number, Esc puts it back, Tab
/// commits it and goes on: width, height, Save Ratio….
fn ratio_key(app: &mut NegsApp, event: &KeyDownEvent, width: bool, window: &mut Window, cx: &mut Context<NegsApp>) {
    if event.keystroke.key == "tab" {
        commit_custom(app);
        let back = event.keystroke.modifiers.shift;
        if width != back {
            let other = if width { &mut app.crop_panel.height } else { &mut app.crop_panel.width };
            other.buffer.select_all();
            other.focus_handle.focus(window, cx);
        } else {
            let writing = app.crop_panel.editing.as_ref().is_some_and(|e| e.index.is_none());
            let to = match (back, writing) {
                (true, _) => Stop::CropAspect(CropAspect::ALL.len() as u8 - 1),
                (false, true) => Stop::CropEdit(0),
                (false, false) => Stop::CropSaveRatio,
            };
            app.inspector.focus.keyboard_to(to, window, cx);
        }
        cx.stop_propagation();
        cx.notify();
        return;
    }
    let field = if width { &mut app.crop_panel.width } else { &mut app.crop_panel.height };
    match field.handle_key_event(event, cx) {
        TextInputOutcome::Commit(text) => {
            if let (Some(v), Some(s)) = (parse_ratio(&text), app.model.crop_session.as_mut()) {
                if width {
                    s.set_custom(Some(v), None);
                } else {
                    s.set_custom(None, Some(v));
                }
            }
            app.crop_panel.synced = Default::default();
            app.model.crop_changed();
            give_keys_back(app, window, cx);
        }
        TextInputOutcome::Cancel => {
            app.crop_panel.synced = Default::default();
            give_keys_back(app, window, cx);
        }
        _ => {}
    }
    cx.stop_propagation();
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::*;
    use negs_app::state::EditState;

    fn session() -> CropSession {
        CropSession::new(EditState::default(), Size::new(3000.0, 2000.0), 0, false)
    }

    const CANVAS: Rect = Rect::new(0.0, 0.0, 1000.0, 722.0);

    #[test]
    fn handles_and_the_dial_are_found_under_the_pointer() {
        let s = session();
        let (frame, scale) = layout(CANVAS, &s);
        let c = crop_rect(frame, scale, s.shown());
        assert_eq!(c, frame);
        assert_eq!(target_at(CANVAS, &s, Point { x: c.x, y: c.y }, false), Some(CropTarget::Handle(Handle { x: -1, y: -1 })));
        assert_eq!(target_at(CANVAS, &s, Point { x: c.max_x(), y: c.mid_y() }, false), Some(CropTarget::Handle(Handle { x: 1, y: 0 })));
        assert_eq!(target_at(CANVAS, &s, Point { x: c.mid_x(), y: c.mid_y() }, false), Some(CropTarget::Handle(Handle::MOVE)));
        let dial = print::dial_rect(frame);
        assert_eq!(target_at(CANVAS, &s, Point { x: dial.mid_x(), y: dial.mid_y() }, false), Some(CropTarget::Dial));
        assert_eq!(cursor_for(Some(CropTarget::Handle(Handle { x: 1, y: -1 }))), CursorStyle::ResizeUpRightDownLeft);
    }

    #[test]
    fn a_corner_drag_follows_the_edge_and_keeps_a_locked_ratio() {
        let mut s = session();
        s.choose(CropAspect::Square);
        let (frame, scale) = layout(CANVAS, &s);
        let c = crop_rect(frame, scale, s.shown());
        let at = Point { x: c.max_x(), y: c.max_y() };
        let Some(Some(d)) = press(CANVAS, &mut s, at, false, false) else { panic!("no handle") };
        assert!(s.adjusting);
        drag(CANVAS, &mut s, d, Point { x: at.x - 100.0, y: at.y - 40.0 });
        let r = s.shown();
        assert!((r.width - r.height).abs() < 1e-6, "{r:?}");
        assert!(r.width < 2000.0);
        release(&mut s, d);
        assert!(!s.adjusting);
    }

    #[test]
    fn moving_inside_stays_on_the_photograph() {
        let mut s = session();
        s.choose(CropAspect::Square);
        let (frame, scale) = layout(CANVAS, &s);
        let c = crop_rect(frame, scale, s.shown());
        let mid = Point { x: c.mid_x(), y: c.mid_y() };
        let Some(Some(d)) = press(CANVAS, &mut s, mid, false, false) else { panic!() };
        drag(CANVAS, &mut s, d, Point { x: mid.x + 5000.0, y: mid.y + 5000.0 });
        let r = s.shown();
        assert!((r.max_x() - 3000.0).abs() < 1e-6 && (r.max_y() - 2000.0).abs() < 1e-6, "{r:?}");
    }

    #[test]
    fn the_dial_turns_seven_pixels_a_degree_catches_at_zero_and_levels_on_double_click() {
        let mut s = session();
        let (frame, _) = layout(CANVAS, &s);
        let dial = print::dial_rect(frame);
        let at = Point { x: dial.mid_x(), y: dial.mid_y() };
        let Some(Some(d)) = press(CANVAS, &mut s, at, false, false) else { panic!() };
        assert!(s.straightening);
        drag(CANVAS, &mut s, d, Point { x: at.x - 3.0 * print::DIAL_SPACING, y: at.y });
        assert!((s.angle - 3.0).abs() < 1e-9);
        // The crop shrank to stay on the turned photograph.
        assert!(crop::fits(s.shown(), s.angle, s.photo));
        drag(CANVAS, &mut s, d, Point { x: at.x - 0.2 * print::DIAL_SPACING, y: at.y });
        assert_eq!(s.angle, 0.0);
        drag(CANVAS, &mut s, d, Point { x: at.x + 2.0 * print::DIAL_SPACING, y: at.y });
        release(&mut s, d);
        assert!(!s.straightening);
        assert!(press(CANVAS, &mut s, at, true, false).is_some());
        assert_eq!(s.angle, 0.0);
    }

    #[test]
    fn the_straighten_tool_levels_the_line_drawn_on_the_photograph() {
        let mut s = session();
        let (frame, _) = layout(CANVAS, &s);
        let mid = Point { x: frame.mid_x(), y: frame.mid_y() };
        // Without the tool or Command, the middle moves the crop.
        assert_eq!(target_at(CANVAS, &s, mid, false), Some(CropTarget::Handle(Handle::MOVE)));
        assert_eq!(target_at(CANVAS, &s, mid, true), Some(CropTarget::Ruler));
        // Only the tool, waiting, shows a prompt: a Command-drag needs none.
        assert_eq!(s.prompt(), None);
        s.ruler = true;
        assert!(s.prompt().is_some_and(|p| p.ends_with("Esc puts the tool away.")));
        assert_eq!(target_at(CANVAS, &s, mid, false), Some(CropTarget::Ruler));
        let Some(Some(d)) = press(CANVAS, &mut s, mid, false, false) else { panic!() };
        // A line dropping 1 in 10 to the right: turned back about 5.7°.
        drag(CANVAS, &mut s, d, Point { x: mid.x + 100.0, y: mid.y + 10.0 });
        assert!(s.ruled.is_some(), "the line shows while it's drawn");
        release(&mut s, d);
        assert!((s.angle + 5.7).abs() < 0.051, "{}", s.angle);
        assert!(!s.ruler && s.ruled.is_none() && s.prompt().is_none(), "the tool is put away");
        assert!(crop::fits(s.shown(), s.angle, s.photo));
        // A click with it changes nothing.
        s.ruler = true;
        let Some(Some(d)) = press(CANVAS, &mut s, mid, false, false) else { panic!() };
        drag(CANVAS, &mut s, d, Point { x: mid.x + 3.0, y: mid.y + 2.0 });
        release(&mut s, d);
        assert!((s.angle + 5.7).abs() < 0.051, "{}", s.angle);
        // Turning the photograph another way puts the tool away.
        s.ruler = true;
        let dial = print::dial_rect(frame);
        let Some(Some(d)) = press(CANVAS, &mut s, Point { x: dial.mid_x(), y: dial.mid_y() }, false, false) else { panic!() };
        assert!(!s.ruler);
        release(&mut s, d);
        // Escape puts it away, and only then cancels the crop.
        s.ruler = true;
        assert!(s.put_away_ruler() && !s.ruler);
        assert!(!s.put_away_ruler());
    }

    #[test]
    fn return_and_escape_belong_to_a_ratio_field_while_typing() {
        assert_eq!(key("enter", false), Some(true));
        assert_eq!(key("escape", false), Some(false));
        assert_eq!(key("enter", true), None);
        assert_eq!(key("a", false), None);
        assert_eq!(parse_ratio(" 4,5 "), Some(4.5));
        assert_eq!(parse_ratio("-1"), None);
        // Text left as it was shown keeps the digits it rounds away.
        assert_eq!(typed_side("1,33", 4.0 / 3.0, ','), Some(4.0 / 3.0));
        assert_eq!(typed_side("55.75", 4.0 / 3.0, ','), Some(55.75));
        assert_eq!(typed_side("", 5.0, '.'), None);
        assert_eq!(ratio_text(1.5, ','), "1,5");
        assert_eq!(ratio_text(3.0, '.'), "3");
        assert_eq!(slider_angle(0.0, 0.0, 100.0), -45.0);
        assert_eq!(slider_angle(50.0, 0.0, 100.0), 0.0);
        assert_eq!(slider_angle(75.0, 0.0, 100.0), 22.5);
        assert_eq!(angle_text(0.0, ','), "0");
        assert_eq!(angle_text(-0.0, ','), "0");
        assert_eq!(angle_text(2.5, ','), "2,5");
        assert_eq!(angle_text(-3.04, '.'), "-3");
    }

    #[test]
    fn the_turned_picture_keeps_the_middle_and_clears_the_corners() {
        // A 4 × 2 picture of one grey, turned 30°.
        let base = vec![100u8, 110, 120, 255].repeat(8);
        let photo = Size::new(4.0, 2.0);
        let b = crop::bounds(photo, 30.0);
        let (w, h) = ((b.width * 10.0).round() as u32, (b.height * 10.0).round() as u32);
        let out = turned(&base, 4, 2, photo, 30.0, w, h);
        let at = |x: u32, y: u32| &out[((y * w + x) * 4) as usize..][..4];
        assert_eq!(at(w / 2, h / 2), &[100, 110, 120, 255]);
        assert_eq!(at(0, 0)[3], 0);
        assert_eq!(at(w - 1, h - 1)[3], 0);
        // Unturned at its own size, it's the base.
        assert_eq!(turned(&base, 4, 2, photo, 0.0, 4, 2), base);
        let dim = shaded(&base, [0, 0, 0, 255], 0.5);
        assert_eq!(&dim[..4], &[50, 55, 60, 255]);
    }
}
