//! Retouch (r33): the pane's controls, and the healing brush on the
//! photograph: its ring, the repairs' outlines, the strokes and drags, and
//! the keys that are the tool's while it's in the hand. What they do to the
//! edit is `negs_app::model::retouch`'s.

use gpui::{
    AnyElement, Bounds, Context, CursorStyle, FontWeight, HitboxBehavior, Hsla, IntoElement, KeyDownEvent, Modifiers, MouseDownEvent, MouseMoveEvent,
    PathBuilder, Pixels, Window, canvas, div, point, prelude::*, px,
};
use negs_app::crop::{self, CropSettings, Orientation, Point, Rect, Size};
use negs_app::inspector_view::{InspectorView, RowAction, RowId, RowView, SliderValue};
use negs_app::model::retouch::RetouchTab;
use negs_app::model::{Model, Pane};
use negs_app::repair::{self, Repair};

use crate::NegsApp;
use crate::crop_view::{hint, ink_rule, row_label, section};
use crate::focus::Stop;
use crate::inspector;
use crate::theme_gpui::GpuiTheme;
use crate::widgets::baseline::label_drop;
use crate::widgets::controls::{GUTTER, ROW_HEIGHT, render_tick_box, render_word_button, word_button_nudge};
use crate::widgets::slider::{SliderCallbacks, TrackDrag, render_ink_slider, value_to_fraction};
use crate::widgets::text_input::{InlineTextState, TextInputOutcome, parse_number};

/// The pane's stops, in Tab order (`Stop::Retouch`).
pub const SIZE: u8 = 0;
const ANOTHER: u8 = 1;
const REMOVE: u8 = 2;
const DUST: u8 = 3;
const REMOVE_ALL: u8 = 4;
/// The pane's two words.
pub const HEAL_TAB: u8 = 14;
pub const BURN_TAB: u8 = 15;

/// The Size slider's number among the rows.
const SIZE_ROW: RowId = 60_000;
/// The slider's steps; its value is the place along it, 0 to 100.
const STEPS: f64 = 100.0;

/// What a press on the photograph began.
enum Drag {
    /// A stroke: the brush's path so far.
    Stroke(Vec<[f64; 2]>),
    /// The selected repair, or its source, from where it was when pressed.
    Repair { from: Repair, source: bool, pressed: Point, at: (f64, f64), moved: bool },
}

#[derive(Default)]
pub struct RetouchState {
    /// The pointer over the canvas, in the window.
    pub(crate) pointer: Option<(f64, f64)>,
    drag: Option<Drag>,
    /// The Size slider's track while it's pressed or dragged.
    sizing: Option<TrackDrag>,
    track: (f32, f32),
    size_hovered: bool,
    typing: Option<InlineTextState>,
    /// A key moved or chose something: the marks show without the pointer.
    pub(crate) keyed: bool,
    /// Space held: the pointer moves the photograph.
    pub space: bool,
}

impl RetouchState {
    pub fn sizing(&self) -> bool {
        self.sizing.is_some()
    }
}

/// The brush is in the hand: the pane shows beside the photograph.
pub fn in_hand(app: &NegsApp) -> bool {
    app.model.retouching()
        && !app.sampler.active
        && !app.canvas.image_only
        && !app.grid.covers()
        && !app.canvas.hide_photo
        && !app.model.render_failed
}

// MARK: Where things are

/// How the photograph lies on the screen.
#[derive(Clone, Copy)]
pub(crate) struct Lie {
    pub(crate) rect: Rect,
    /// Where the photograph shows; zoomed in, `rect` runs past it.
    pub(crate) band: Rect,
    pub(crate) orientation: Orientation,
    pub(crate) crop: CropSettings,
    /// The whole photograph's size, and as turned.
    pub(crate) photo: Size,
    turned: Size,
    pub(crate) upside_down: bool,
    /// Screen points a pixel of the photograph takes.
    pub(crate) scale: f64,
}

impl Lie {
    pub(crate) fn of(app: &NegsApp) -> Option<Self> {
        let photo = app.model.repair_size();
        let rect = app.canvas.last_image_rect;
        let (orientation, crop) = (app.model.state.orientation(), app.model.state.crop);
        Self::new(rect, app.canvas.print_band(), orientation, crop, photo, app.canvas.upside_down)
    }

    pub(crate) fn new(rect: Rect, band: Rect, orientation: Orientation, crop: CropSettings, photo: Size, upside_down: bool) -> Option<Self> {
        let odd = orientation.turns.rem_euclid(2) == 1;
        let turned = if odd { Size::new(photo.height, photo.width) } else { photo };
        let across = if odd { crop.rect.height } else { crop.rect.width } * turned.width;
        (rect.width > 0.0 && rect.height > 0.0 && across > 0.0).then(|| Self { rect, band, orientation, crop, photo, turned, upside_down, scale: rect.width / across })
    }

    pub(crate) fn to_screen(&self, p: [f64; 2]) -> (f64, f64) {
        let [mut x, mut y] = crop::shown_point(self.orientation, &self.crop, self.turned, Point { x: p[0], y: p[1] });
        if self.upside_down {
            (x, y) = (1.0 - x, 1.0 - y);
        }
        (self.rect.x + x * self.rect.width, self.rect.y + y * self.rect.height)
    }

    pub(crate) fn to_photo(&self, (x, y): (f64, f64)) -> Point {
        let mut f = [(x - self.rect.x) / self.rect.width, (y - self.rect.y) / self.rect.height];
        if self.upside_down {
            f = [1.0 - f[0], 1.0 - f[1]];
        }
        crop::unshown_anywhere(self.orientation, &self.crop, self.turned, f)
    }

    pub(crate) fn on_photo(&self, at: (f64, f64)) -> bool {
        self.rect.contains(Point { x: at.0, y: at.1 }) && self.in_band(at)
    }

    pub(crate) fn in_band(&self, (x, y): (f64, f64)) -> bool {
        self.band.contains(Point { x, y })
    }

    /// A radius (a fraction of the long side) on screen.
    pub(crate) fn radius(&self, radius: f64) -> f64 {
        radius * self.photo.width.max(self.photo.height) * self.scale
    }

    /// How far `at` is from `repair`'s path on screen.
    fn distance(&self, repair: &Repair, at: (f64, f64), source: bool) -> f64 {
        repair.distance(self.to_photo(at), self.photo, source) * self.scale
    }
}

/// The smallest radius a press takes for a hit.
pub(crate) const REACH: f64 = 6.0;

/// The repair under `at`, the last made first.
fn repair_at(model: &Model, lie: &Lie, at: (f64, f64)) -> Option<usize> {
    (0..model.repairs().len()).rev().filter(|_| lie.in_band(at)).find(|&i| {
        let r = &model.repairs()[i];
        lie.distance(r, at, false) <= lie.radius(r.radius).max(REACH)
    })
}

fn source_at(model: &Model, lie: &Lie, at: (f64, f64)) -> bool {
    model.selected_repair().filter(|_| lie.in_band(at)).is_some_and(|i| {
        let r = &model.repairs()[i];
        lie.distance(r, at, true) <= lie.radius(r.radius).max(REACH)
    })
}

// MARK: The pointer

/// The pointer is over the canvas (or left it): the marks follow.
pub fn hover(app: &mut NegsApp, at: Option<(f64, f64)>, cx: &mut Context<NegsApp>) {
    let state = &mut app.retouch;
    if state.pointer == at {
        return;
    }
    state.pointer = at;
    state.keyed = false;
    if in_hand(app) {
        cx.notify();
    }
}

/// A press on the canvas with the brush in hand. True when it's the brush's.
pub fn press(app: &mut NegsApp, event: &MouseDownEvent, cx: &mut Context<NegsApp>) -> bool {
    if !in_hand(app) {
        return false;
    }
    let Some(lie) = Lie::of(app) else { return false };
    let at = (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y)));
    if app.retouch.space {
        if !app.canvas.fit {
            app.canvas.dragging_pan = Some((event.position, app.canvas.pan));
        }
        cx.notify();
        return true;
    }
    app.retouch.pointer = Some(at);
    if app.model.dodging_and_burning() {
        return crate::dodge_burn_view::press(app, event, cx);
    }
    let pressed = lie.to_photo(at);
    if source_at(&app.model, &lie, at) {
        let from = app.model.selected_repair().map(|i| app.model.repairs()[i].clone());
        app.retouch.drag = from.map(|from| Drag::Repair { from, source: true, pressed, at, moved: false });
    } else if !lie.on_photo(at) {
        // Round the photograph: the selected repair is let go, and else the
        // press is the canvas's.
        if app.model.selected_repair().is_none() {
            return false;
        }
        app.model.select_repair(None);
    } else if let Some(i) = repair_at(&app.model, &lie, at) {
        app.model.select_repair(Some(i));
        let from = app.model.repairs()[i].clone();
        app.retouch.drag = Some(Drag::Repair { from, source: false, pressed, at, moved: false });
    } else {
        app.model.select_repair(None);
        app.retouch.drag = Some(Drag::Stroke(vec![repair::point(pressed)]));
    }
    app.after_model_update(cx);
    cx.notify();
    true
}

/// How far a press moves before it drags what it's on.
pub(crate) const DRAG: f64 = 4.0;

/// The pointer moved, anywhere in the window. True while the brush drags.
pub fn drag_move(app: &mut NegsApp, event: &MouseMoveEvent, cx: &mut Context<NegsApp>) -> bool {
    if crate::dodge_burn_view::drag_move(app, event, cx) {
        return true;
    }
    if let Some(drag) = app.retouch.sizing.as_mut() {
        if event.dragging() {
            if let Some((started, frac)) = drag.move_to(f32::from(event.position.x)) {
                if started {
                    app.model.begin_interaction();
                }
                app.model.set_brush_radius(repair::size_at((f64::from(frac) * STEPS).round() / STEPS));
                app.after_model_update(cx);
                cx.notify();
            }
        } else {
            end(app, cx);
        }
        return true;
    }
    if app.retouch.drag.is_none() {
        return false;
    }
    // The button came up where the window couldn't see it.
    if !event.dragging() {
        end(app, cx);
        return false;
    }
    let Some(lie) = Lie::of(app) else { return true };
    let to = (f64::from(f32::from(event.position.x)), f64::from(f32::from(event.position.y)));
    app.retouch.pointer = Some(to);
    let p = lie.to_photo(to);
    let brush = lie.radius(app.model.brush_radius());
    match app.retouch.drag.as_mut() {
        Some(Drag::Stroke(points)) => {
            let last = lie.to_screen(points[points.len() - 1]);
            if (to.0 - last.0).hypot(to.1 - last.1) > (brush * 0.35).max(2.0) {
                points.push(repair::point(p));
            }
        }
        Some(Drag::Repair { from, source, pressed, at, moved }) => {
            if !*moved && (to.0 - at.0).hypot(to.1 - at.1) > DRAG {
                *moved = true;
                app.model.begin_interaction();
            }
            if *moved && let Some(i) = app.model.selected_repair() {
                app.model.drag_repair(i, from, p.x - pressed.x, p.y - pressed.y, *source);
                app.after_model_update(cx);
            }
        }
        None => {}
    }
    cx.notify();
    true
}

/// The button came up: a stroke heals, a dragged repair stays.
pub fn end(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if crate::dodge_burn_view::end(app, cx) {
        return;
    }
    if let Some(drag) = app.retouch.sizing.take() {
        if drag.moved {
            app.model.end_interaction("Change Repair Size");
            app.model.prefs.save();
            app.after_model_update(cx);
        } else {
            app.inspector.focus.mark_keyboard();
        }
        cx.notify();
        return;
    } else {
        match app.retouch.drag.take() {
            Some(Drag::Stroke(points)) => app.model.heal(&points),
            Some(Drag::Repair { source, moved: true, .. }) => app.model.end_repair_drag(source),
            Some(_) => {}
            None => return,
        }
    }
    app.after_model_update(cx);
    cx.notify();
}

/// ⌥-scroll (Alt elsewhere) with the brush in hand: its size. True when taken.
pub fn scroll(app: &mut NegsApp, modifiers: &Modifiers, dy: f64, cx: &mut Context<NegsApp>) -> bool {
    if !modifiers.alt || !in_hand(app) {
        return false;
    }
    // Alt let go after this doesn't open the menu bar.
    app.alt.armed = false;
    if dy.abs() > 0.01 {
        let factor = (dy * 0.004).clamp(-0.35, 0.35).exp();
        if app.model.dodging_and_burning() {
            app.model.scale_burn_brush(factor);
        } else {
            app.model.scale_brush(factor);
        }
        app.after_model_update(cx);
        cx.notify();
    }
    true
}

// MARK: The keys

/// A key with the brush in the hand, once no control has the keys. True
/// when it's the brush's.
pub fn key(app: &mut NegsApp, event: &KeyDownEvent, cx: &mut Context<NegsApp>) -> bool {
    if !in_hand(app) {
        return false;
    }
    if app.model.dodging_and_burning() {
        return crate::dodge_burn_view::key(app, event, cx);
    }
    let (k, m) = (event.keystroke.key.as_str(), &event.keystroke.modifiers);
    if m.platform || m.control || m.alt {
        return false;
    }
    // By the character typed, wherever a keyboard puts it.
    let typed = event.keystroke.key_char.as_deref().unwrap_or(k);
    let selected = app.model.selected_repair().is_some();
    match k {
        "left" | "right" | "up" | "down" if selected => {
            let Some(lie) = Lie::of(app) else { return true };
            // A point on the screen, ten with Shift: finer the closer one looks.
            let d = if m.shift { 10.0 } else { 1.0 };
            let (dx, dy) = match k {
                "left" => (-d, 0.0),
                "right" => (d, 0.0),
                "up" => (0.0, -d),
                _ => (0.0, d),
            };
            let (a, b) = (lie.to_photo((0.0, 0.0)), lie.to_photo((dx, dy)));
            app.model.nudge_repair(b.x - a.x, b.y - a.y);
        }
        "escape" if !m.shift => {
            if app.retouch.drag.is_some() {
                // A stroke being drawn is dropped; a drag stays where it is.
                if matches!(app.retouch.drag, Some(Drag::Stroke(_))) {
                    app.retouch.drag = None;
                }
            } else if selected {
                app.model.select_repair(None);
            } else {
                app.model.show_pane(Pane::Adjustments);
            }
        }
        "enter" if !m.shift => app.model.show_pane(Pane::Adjustments),
        // Never the photograph's, with the brush in the hand.
        "backspace" | "delete" if !m.shift => app.model.remove_selected_repair(),
        "space" => {
            if !app.retouch.space {
                app.retouch.space = true;
                cx.notify();
            }
            return true;
        }
        _ => match typed {
            "," => app.model.step_brush(false),
            "." => app.model.step_brush(true),
            "d" if !event.is_held => app.model.toggle_dust(),
            "n" if !event.is_held => app.model.select_repair(None),
            "r" if !event.is_held => app.model.another_source(),
            _ => return false,
        },
    }
    app.retouch.keyed = true;
    app.after_model_update(cx);
    cx.notify();
    true
}

/// `\` holds the photograph without the retouching, repairs and dodging
/// and burning, if there is any to leave out. True when it does.
pub fn hold_before(app: &mut NegsApp) -> bool {
    in_hand(app) && app.model.state.retouched() && {
        app.model.hold_without_retouching(true);
        app.model.without_retouching()
    }
}

// MARK: The marks

/// The farthest apart two ends of the outline may be and still meet.
const MEET: f64 = 6.0;

/// The outline of a brush of radius `r` run along `points`: the edges of
/// the strokes between them, less what lies inside another, joined end to
/// end. Each piece is a line; a ring ends where it began.
pub(crate) fn outline(points: &[(f64, f64)], r: f64) -> Vec<Vec<(f64, f64)>> {
    let segments: Vec<[(f64, f64); 2]> = if points.len() < 2 { points.iter().map(|p| [*p, *p]).collect() } else { points.windows(2).map(|w| [w[0], w[1]]).collect() };
    let within = |p: (f64, f64), [a, b]: &[(f64, f64); 2]| {
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let l = dx * dx + dy * dy;
        let t = if l > 0.0 { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / l).clamp(0.0, 1.0) } else { 0.0 };
        (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
    };
    // Two strokes share the edge round the point they meet at: it's the
    // earlier one's.
    let hidden = |i: usize, p: (f64, f64)| segments.iter().enumerate().any(|(j, s)| j != i && within(p, s) < if j < i { r + 0.05 } else { r - 0.05 });
    // Points on the edge itself, about 3 apart, so another stroke crossing
    // it cuts it there.
    let arc = (std::f64::consts::PI * r / 3.0).ceil().clamp(18.0, 400.0) as usize;
    let mut pieces: Vec<Vec<(f64, f64)>> = vec![];
    for (i, [a, b]) in segments.iter().enumerate() {
        let along = (b.1 - a.1).atan2(b.0 - a.0);
        let side = ((b.0 - a.0).hypot(b.1 - a.1) / 3.0).ceil().clamp(1.0, 400.0) as usize;
        // Round b from one side to the other, along to a, round it, and back.
        let quarter = std::f64::consts::FRAC_PI_2;
        let mut ring: Vec<(f64, f64)> = vec![];
        for (centre, next, from) in [(b, a, along - quarter), (a, b, along + quarter)] {
            let at = |k: usize| {
                let t = from + std::f64::consts::PI * k as f64 / arc as f64;
                (r * t.cos(), r * t.sin())
            };
            ring.extend((0..=arc).map(|k| (centre.0 + at(k).0, centre.1 + at(k).1)));
            let (x, y) = at(arc);
            ring.extend((1..side).map(|k| {
                let t = k as f64 / side as f64;
                (centre.0 + (next.0 - centre.0) * t + x, centre.1 + (next.1 - centre.1) * t + y)
            }));
        }
        ring.push(ring[0]);
        let mut piece: Vec<(f64, f64)> = vec![];
        for p in ring {
            if !hidden(i, p) {
                piece.push(p);
            } else if !piece.is_empty() {
                pieces.push(std::mem::take(&mut piece));
            }
        }
        if !piece.is_empty() {
            pieces.push(piece);
        }
    }
    // Every piece runs the same way round, so where one ends the next begins.
    let mut lines = vec![];
    while !pieces.is_empty() {
        let mut line = pieces.remove(0);
        loop {
            let end = line[line.len() - 1];
            let far = |p: (f64, f64)| (p.0 - end.0).hypot(p.1 - end.1);
            let own = if line.len() > 2 { far(line[0]) } else { f64::INFINITY };
            let next = (0..pieces.len()).map(|i| (far(pieces[i][0]), i)).min_by(|a, b| a.0.total_cmp(&b.0));
            match next {
                Some((d, i)) if d <= MEET && d <= own => line.extend(pieces.remove(i)),
                _ => {
                    if own <= MEET && own > 0.0 {
                        line.push(line[0]);
                    }
                    break;
                }
            }
        }
        if line.len() > 1 {
            lines.push(line);
        }
    }
    lines
}

/// `pieces` as a line `width` wide over a darker, wider one, so it reads on
/// light and dark.
pub(crate) fn stroke(window: &mut Window, pieces: &[Vec<(f64, f64)>], width: f32, color: Hsla, dashed: bool) {
    for (width, color) in [(width + 2.0, gpui::black().opacity(0.45)), (width, color)] {
        let mut path = PathBuilder::stroke(px(width));
        if dashed {
            path = path.dash_array(&[px(4.0), px(3.0)]);
        }
        for piece in pieces {
            let at = |p: &(f64, f64)| point(px(p.0 as f32), px(p.1 as f32));
            path.move_to(at(&piece[0]));
            let closed = piece.len() > 2 && piece[0] == piece[piece.len() - 1];
            for p in &piece[1..piece.len() - usize::from(closed)] {
                path.line_to(at(p));
            }
            if closed {
                path.close();
            }
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    }
}

/// A repair or stroke too small to see still gets a ring this size.
pub(crate) const LEAST_RING: f64 = 3.0;

/// Sets the overlay's cursor style, keeping the system pointer invisible across
/// mouse moves on macOS while a brush ring stands in for it.
///
/// GPUI's macOS backend implements `CursorStyle::None` via
/// `[NSCursor setHiddenUntilMouseMoves:YES]`, which leaves `currentCursor`
/// untouched (often a hand cursor) and unhides it on every mouse move until the
/// next frame re-hides it. Installing a 1×1 transparent `NSCursor` prevents
/// flashing while letting GPUI restore any real `CursorStyle` automatically.
pub(crate) fn set_cursor(cursor: CursorStyle, hovered: bool, window: &mut Window, hitbox: &gpui::Hitbox) {
    window.set_cursor_style(cursor, hitbox);
    #[cfg(target_os = "macos")]
    if hovered {
        if cursor == CursorStyle::None {
            mac_cursor::set_blank();
        } else {
            mac_cursor::restore_visibility();
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = hovered;
}

#[cfg(target_os = "macos")]
mod mac_cursor {
    use std::ffi::c_void;
    use std::sync::OnceLock;

    use objc::runtime::{NO, Object};
    use objc::{class, msg_send, sel, sel_impl};

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NSPoint {
        x: f64,
        y: f64,
    }

    /// Valid 1×1 transparent RGBA PNG (IHDR + IDAT + IEND).
    pub(super) const TRANSPARENT_1X1_PNG: &[u8] = &[
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00,
        0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1f, 0x15, 0xc4, 0x89, 0x00, 0x00, 0x00, 0x0b, 0x49, 0x44, 0x41, 0x54, 0x78, 0x9c, 0x63, 0x60, 0x00,
        0x02, 0x00, 0x00, 0x05, 0x00, 0x01, 0x7a, 0x5e, 0xab, 0x3f, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
    ];

    pub(super) fn blank() -> *mut Object {
        static CURSOR: OnceLock<usize> = OnceLock::new();
        *CURSOR.get_or_init(|| unsafe {
            let data: *mut Object = msg_send![class!(NSData), alloc];
            let data: *mut Object = msg_send![data, initWithBytes: TRANSPARENT_1X1_PNG.as_ptr() as *const c_void length: TRANSPARENT_1X1_PNG.len()];
            if data.is_null() {
                return 0;
            }
            let image: *mut Object = msg_send![class!(NSImage), alloc];
            let image: *mut Object = msg_send![image, initWithData: data];
            let _: () = msg_send![data, release];
            if image.is_null() {
                return 0;
            }
            let cursor: *mut Object = msg_send![class!(NSCursor), alloc];
            let cursor: *mut Object = msg_send![cursor, initWithImage: image hotSpot: NSPoint { x: 0.0, y: 0.0 }];
            let _: () = msg_send![image, release];
            cursor as usize
        }) as *mut Object
    }

    pub(super) fn set_blank() {
        let blank = blank();
        if blank.is_null() {
            return;
        }
        unsafe {
            let current: *mut Object = msg_send![class!(NSCursor), currentCursor];
            if current != blank {
                let _: () = msg_send![blank, set];
            }
        }
    }

    pub(super) fn restore_visibility() {
        let blank = blank();
        if blank.is_null() {
            return;
        }
        unsafe {
            let current: *mut Object = msg_send![class!(NSCursor), currentCursor];
            if current == blank {
                let _: () = msg_send![class!(NSCursor), setHiddenUntilMouseMoves: NO];
            }
        }
    }
}

/// The marks over the photograph, and the brush's ring in place of the
/// pointer. They go when the pointer leaves the photograph's canvas.
pub fn overlay(app: &NegsApp, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !in_hand(app) {
        return None;
    }
    let entity = cx.entity().clone();
    let accent = app.theme.accent;
    Some(
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_: Bounds<Pixels>, hitbox, window, cx| {
                let app = entity.read(cx);
                if app.model.dodging_and_burning() {
                    let band = Lie::of(app).map(|lie| crate::print::bounds(lie.band));
                    let words = crate::dodge_burn_view::paint(app, hitbox.is_hovered(window), window, &hitbox);
                    if let Some(band) = band {
                        window.with_content_mask(Some(gpui::ContentMask { bounds: band }), |window| {
                            for (line, at) in words {
                                let _ = line.paint(at, px(13.0), window, cx);
                            }
                        });
                    }
                    return;
                }
                let (Some(lie), state, model) = (Lie::of(app), &app.retouch, &app.model) else { return };
                // Only what the pointer can be put on is the brush's: around
                // the print are the canvas's own marks.
                let hovered = hitbox.is_hovered(window);
                let pointer = state.pointer.filter(|_| hovered || state.drag.is_some());
                let on_photo = pointer.is_some_and(|p| lie.on_photo(p));
                let moving = app.canvas.dragging_pan.is_some();
                let over_source = state.drag.is_none() && pointer.is_some_and(|p| source_at(model, &lie, p));
                let over = pointer.filter(|_| state.drag.is_none()).and_then(|p| repair_at(model, &lie, p));
                let drawing = matches!(state.drag, Some(Drag::Stroke(_)));
                let dragging = matches!(state.drag, Some(Drag::Repair { .. }));
                let ring = on_photo && !dragging && !state.space && !over_source && over.is_none() && !moving;
                let cursor = if moving || dragging {
                    Some(CursorStyle::ClosedHand)
                } else if drawing {
                    Some(CursorStyle::None)
                } else if state.space {
                    Some(CursorStyle::OpenHand)
                } else if over_source || over.is_some_and(|i| model.selected_repair() == Some(i)) {
                    Some(CursorStyle::OpenHand)
                } else if over.is_some() {
                    Some(CursorStyle::PointingHand)
                } else if ring {
                    Some(CursorStyle::None)
                } else {
                    Some(CursorStyle::Arrow).filter(|_| app.canvas.hot.is_none())
                };
                if let Some(cursor) = cursor {
                    set_cursor(cursor, hovered, window, &hitbox);
                }
                if pointer.is_none() && !state.keyed && state.sizing.is_none() || app.canvas.before_after {
                    return;
                }
                let cream: Hsla = gpui::rgb(0xf2ebdd).into();
                let screen = |points: &[[f64; 2]], by: [f64; 2]| -> Vec<(f64, f64)> { points.iter().map(|p| lie.to_screen([p[0] + by[0], p[1] + by[1]])).collect() };
                let size = |r: f64| lie.radius(r).max(LEAST_RING);
                window.with_content_mask(Some(gpui::ContentMask { bounds: crate::print::bounds(lie.band) }), |window| {
                    for (i, r) in model.repairs().iter().enumerate() {
                        let chosen = model.selected_repair() == Some(i);
                        let lit = chosen || over == Some(i);
                        let pieces = outline(&screen(&r.points, [0.0, 0.0]), size(r.radius));
                        if chosen {
                            let source = outline(&screen(&r.points, r.source), size(r.radius));
                            let middle = r.middle();
                            let (a, b) = (lie.to_screen([middle.x, middle.y]), lie.to_screen([middle.x + r.source[0], middle.y + r.source[1]]));
                            let long = (b.0 - a.0).hypot(b.1 - a.1);
                            let edge = size(r.radius);
                            // From ring to ring, for a spot; a hair's own
                            // outlines say which is which.
                            if r.points.len() == 1 && long > 2.0 * edge + 4.0 {
                                let at = |d: f64| (a.0 + (b.0 - a.0) * d / long, a.1 + (b.1 - a.1) * d / long);
                                stroke(window, &[vec![at(edge), at(long - edge)]], 1.0, cream.opacity(0.7), false);
                            }
                            stroke(window, &source, 1.3, cream, true);
                            stroke(window, &pieces, 2.0, accent, false);
                        } else {
                            stroke(window, &pieces, if lit { 1.8 } else { 1.3 }, cream.opacity(if lit { 1.0 } else { 0.85 }), false);
                        }
                    }
                    for waiting in model.pending_strokes() {
                        stroke(window, &outline(&screen(&waiting.points, [0.0, 0.0]), size(waiting.radius)), 2.0, accent, false);
                    }
                    let brush = size(model.brush_radius());
                    if let Some(Drag::Stroke(points)) = &state.drag {
                        // As it will be kept, so a long stroke stays quick to draw.
                        let tolerance = (model.brush_radius() * lie.photo.width.max(lie.photo.height) * 0.1).max(0.5);
                        let points = repair::simplified(points, lie.photo, tolerance);
                        stroke(window, &outline(&screen(&points, [0.0, 0.0]), brush), 2.0, accent, false);
                    }
                    if ring && let Some(p) = pointer {
                        stroke(window, &outline(&[p], brush), 1.3, cream, false);
                    } else if state.sizing.is_some() && model.selected_repair().is_none() {
                        // The slider's, in the middle of what shows.
                        let shown = lie.rect.intersection(&lie.band);
                        stroke(window, &outline(&[(shown.mid_x(), shown.mid_y())], brush), 1.3, cream, false);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element(),
    )
}

// MARK: The pane

fn size_value(radius: f64) -> f64 {
    (repair::size_fraction(radius) * STEPS).round()
}

/// ← → on the focused Size.
pub fn nudge_size(app: &mut NegsApp, steps: i32, cx: &mut Context<NegsApp>) {
    let value = (size_value(app.model.brush_radius()) + f64::from(steps)).clamp(0.0, STEPS);
    app.model.set_brush_radius(repair::size_at(value / STEPS));
    app.retouch.keyed = true;
    app.after_model_update(cx);
}

/// Return on the focused Size, or a click on its value: type it.
pub fn type_size(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    let text = format!("{}", size_value(app.model.brush_radius()));
    let mut state = InlineTextState::new(cx.focus_handle(), text.clone());
    state.begin(text, true);
    window.focus(&state.focus_handle);
    app.retouch.typing = Some(state);
    cx.notify();
}

fn size_key(app: &mut NegsApp, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) {
    let Some(state) = app.retouch.typing.as_mut() else { return };
    match state.handle_key_event(event, cx) {
        TextInputOutcome::Commit(text) => {
            app.retouch.typing = None;
            window.focus(&app.focus_handle);
            if let Some(value) = parse_number(&text) {
                app.model.set_brush_radius(repair::size_at(value / STEPS));
                app.after_model_update(cx);
            }
        }
        TextInputOutcome::Cancel => {
            app.retouch.typing = None;
            window.focus(&app.focus_handle);
        }
        TextInputOutcome::Changed | TextInputOutcome::Handled => {}
        TextInputOutcome::Ignored => return,
    }
    cx.notify();
}

/// Space or Return on one of the pane's controls: what a click does.
pub fn activate(app: &mut NegsApp, part: u8, window: &mut Window, cx: &mut Context<NegsApp>) {
    if part >= crate::dodge_burn_view::DODGE {
        return crate::dodge_burn_view::activate(app, part, window, cx);
    }
    match part {
        HEAL_TAB => app.model.show_retouch_tab(RetouchTab::Heal),
        BURN_TAB => app.model.show_retouch_tab(RetouchTab::DodgeBurn),
        SIZE => return type_size(app, window, cx),
        ANOTHER => app.model.another_source(),
        REMOVE => app.model.remove_selected_repair(),
        DUST => app.model.toggle_dust(),
        _ => app.model.remove_all_repairs(),
    }
    app.after_model_update(cx);
    cx.notify();
}

/// The header's right side: Reset.
pub fn header(app: &NegsApp, theme: &GpuiTheme, nudge: f32, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let any = app.model.state.retouched() && !app.model.cropping();
    let look = any.then(|| app.inspector.focus.look(Stop::Header(0), None, theme.paper, window, cx));
    let button = render_word_button(
        "pane-retouch-reset",
        "Reset",
        crate::theme_gpui::scale::WORD_BUTTON,
        any,
        Some("Remove every repair, dodge and burn from this photograph. The rest of its edits stay.".into()),
        theme,
        cx,
        |this, _, cx| {
            this.model.remove_all_retouching();
            this.after_model_update(cx);
            cx.notify();
        },
    );
    let button = match look {
        Some(look) => look.wrap(button),
        None => button,
    };
    div().flex().items_center().h(px(inspector::HEADER_LINE)).child(div().relative().top(px(nudge)).child(button)).into_any_element()
}

/// Retouch's two words, Heal and Dodge & Burn, each with its count.
fn tab_words(app: &NegsApp, theme: &GpuiTheme, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let model = &app.model;
    let usable = model.retouching();
    let tab = model.retouch_tab();
    let tabs = [
        (RetouchTab::Heal, "Heal", model.repairs().len(), HEAL_TAB, "Remove dust, hairs and small distractions (H)"),
        (RetouchTab::DodgeBurn, "Dodge & Burn", model.adjustments().len(), BURN_TAB, "Lighten or darken a part of the print (B)"),
    ];
    let words = tabs.map(|(which, title, count, part, tip)| {
        let chosen = tab == which;
        let word = div()
            .id(title)
            .when(usable, |d| d.cursor_pointer().active(|s| s.opacity(0.62)).on_click(cx.listener(move |this, _, window, cx| activate(this, part, window, cx))))
            .tooltip(crate::tooltip::tip(tip, theme))
            .child(inspector::render_tab_word(title, chosen, theme, window))
            .into_any_element();
        let word = match usable.then(|| app.inspector.focus.look(Stop::Retouch(part), None, theme.paper, window, cx)) {
            Some(look) => look.wrap(word),
            None => word,
        };
        div().flex().items_start().child(word).when(count > 0, |d| {
            d.child(
                div()
                    .pt(px(1.0))
                    .pl(px(5.0))
                    .font(theme.ui_font(FontWeight::SEMIBOLD))
                    .text_size(px(crate::theme_gpui::scale::TAB_COUNT))
                    .text_color(theme.label)
                    .child(count.to_string()),
            )
        })
    });
    div()
        .flex()
        .items_start()
        .w_full()
        .flex_shrink_0()
        .h(px(inspector::TAB_ROW_HEIGHT))
        .px(px(GUTTER))
        .pt(px(12.0))
        .gap(px(20.0))
        .border_t_1()
        .border_b_1()
        .border_color(theme.line)
        .children(words)
        .into_any_element()
}

/// Retouch's controls, under the histogram: the two words, and Heal's or
/// Dodge & Burn's.
pub fn render(app: &mut NegsApp, view: &InspectorView, theme: &GpuiTheme, window: &mut Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let head = tab_words(app, theme, window, cx);
    let rows: Vec<AnyElement> = if app.model.retouch_tab() == RetouchTab::DodgeBurn {
        let enabled = app.model.dodging_and_burning() && app.model.burn_prints();
        let print = inspector::print_exposure_row(app, view, enabled, theme, window, cx);
        crate::dodge_burn_view::rows(app, print, theme, window, cx)
    } else {
        heal_rows(app, theme, window, cx)
    };
    div()
        .flex_1()
        .w_full()
        .min_h_0()
        .flex()
        .flex_col()
        .child(head)
        .child(
            div()
                .id("retouch-rows")
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .overflow_y_scroll()
                .track_scroll(&app.inspector.scroll_handle)
                .children(rows)
                .child(ink_rule(theme)),
        )
        .into_any_element()
}

/// Heal's controls.
fn heal_rows(app: &mut NegsApp, theme: &GpuiTheme, window: &mut Window, cx: &mut Context<NegsApp>) -> Vec<AnyElement> {
    let model = &app.model;
    let usable = model.healing();
    let (count, selected) = (model.repairs().len(), model.selected_repair().is_some() && usable);
    let dust = model.shows_dust();
    let unfitting = if model.unfitting_repairs() > 0 { repair::unfitting_words(&model.state) } else { String::new() };
    let comparing = model.comparison().is_some();
    let ring = &app.inspector.focus;
    let ink = theme.paper;
    let looks = [SIZE, ANOTHER, REMOVE, DUST, REMOVE_ALL].map(|part| {
        let works = usable && match part {
            ANOTHER | REMOVE => selected,
            REMOVE_ALL => count > 0,
            _ => true,
        };
        works.then(|| ring.look(Stop::Retouch(part), None, ink, window, cx))
    });
    let wrap = |part: u8, el: AnyElement| match &looks[usize::from(part)] {
        Some(look) => look.wrap(el),
        None => el,
    };

    let radius = model.brush_radius();
    let value = size_value(radius);
    let slider = SliderValue {
        value,
        default: size_value(repair::DEFAULT_RADIUS),
        low: 0.0,
        high: STEPS,
        step: 1.0,
        position: value as isize,
        default_position: size_value(repair::DEFAULT_RADIUS) as isize,
    };
    // A brush's size is no edit: never marked as one.
    let row = RowView { id: SIZE_ROW, visible: true, enabled: usable, title: "Size".into(), value: format!("{value}"), slider: Some(slider), ..Default::default() };
    let size_boxed = looks[0].as_ref().is_some_and(|l| l.boxed);
    let size = render_ink_slider(
        &row,
        slider,
        app.retouch.sizing.is_some(),
        app.retouch.size_hovered,
        app.retouch.typing.as_ref(),
        theme,
        window,
        cx,
        SliderCallbacks {
            on_bounds: Box::new(|this: &mut NegsApp, _, b: Bounds<Pixels>| {
                let (left, width) = (f32::from(b.origin.x), f32::from(b.size.width));
                this.retouch.track = (left, width);
                if let Some(drag) = this.retouch.sizing.as_mut() {
                    drag.set_track(left, width);
                }
            }),
            on_select: Box::new(|this, _, window, cx| {
                this.retouch.typing = None;
                this.inspector.focus.keyboard_to(Stop::Retouch(SIZE), window, cx);
                cx.notify();
            }),
            on_track_down: Box::new(|this, _, sv, event, window, cx| {
                this.retouch.typing = None;
                if event.click_count >= 2 {
                    this.model.set_brush_radius(repair::DEFAULT_RADIUS);
                    this.after_model_update(cx);
                } else {
                    this.inspector.focus.focus(Stop::Retouch(SIZE), window);
                    let (left, width) = this.retouch.track;
                    let press_x = f32::from(event.position.x);
                    let frac = value_to_fraction(sv.value, sv.low, sv.high);
                    let drag = TrackDrag::press(left, width, frac, press_x);
                    if drag.moved {
                        this.model.begin_interaction();
                        let fraction = f64::from(drag.fraction_for_x(press_x));
                        this.model.set_brush_radius(repair::size_at((fraction * STEPS).round() / STEPS));
                        this.after_model_update(cx);
                    }
                    this.retouch.sizing = Some(drag);
                }
                cx.notify();
            }),
            on_action: Box::new(|this, _, action, _, cx| {
                if matches!(action, RowAction::Reset { .. }) {
                    this.model.set_brush_radius(repair::DEFAULT_RADIUS);
                    this.after_model_update(cx);
                    cx.notify();
                }
            }),
            on_begin_edit: Box::new(|this, _, _, window, cx| type_size(this, window, cx)),
            on_edit_key: Box::new(|this, _, event, window, cx| size_key(this, event, window, cx)),
            on_edit_focus: Box::new(|this, window, _| {
                if let Some(state) = &this.retouch.typing {
                    window.focus(&state.focus_handle);
                }
            }),
            on_hover: Box::new(|this, _, inside, cx| {
                this.retouch.size_hovered = inside;
                cx.notify();
            }),
        },
        size_boxed.then_some(ink),
    );
    let size = div().id("retouch-size-tip").tooltip(crate::tooltip::tip(size_help(), theme)).child(size);
    let size = match &looks[0] {
        Some(look) => look.wrap_with(size, false),
        None => size.into_any_element(),
    };

    let words = if comparing {
        "Heal works on one photograph: leave Compare to use it."
    } else if selected {
        "Drag the dashed outline if the copied patch is wrong."
    } else {
        "Click a speck, or drag along a hair or a wire. Negs copies a clean patch from nearby and matches its light. Hold Space to pan."
    };
    let label_font = theme.ui_font(FontWeight::NORMAL);
    let nudge = word_button_nudge(14.0, label_drop(window, &label_font, 12.0, ROW_HEIGHT), theme, cx);
    let act = |part: u8| move |this: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>| activate(this, part, window, cx);
    let buttons = div()
        .flex()
        .items_center()
        .h(px(ROW_HEIGHT))
        .px(px(GUTTER))
        .gap(px(18.0))
        .child(wrap(ANOTHER, render_word_button("retouch-another", "Another source", 14.0, selected, Some("Copy from another place nearby (R)".into()), theme, cx, act(ANOTHER))))
        .child(wrap(REMOVE, render_word_button("retouch-remove", "Remove", 14.0, selected, Some("Remove this repair (Delete)".into()), theme, cx, act(REMOVE))));
    let paper = theme.paper;
    let dust_row = wrap(
        DUST,
        div()
            .id("retouch-dust")
            .group("retouch-dust")
            .tooltip(crate::tooltip::tip("A grey, very contrasty view in which dust is easy to see (D). Only a way of looking: nothing changes.", theme))
            .flex()
            .items_center()
            .h(px(ROW_HEIGHT))
            .px(px(GUTTER))
            .when(!usable, |d| d.opacity(negs_app::theme::DISABLED_OPACITY))
            .when(usable, |d| d.cursor_pointer().on_click(cx.listener(|this, _, window, cx| activate(this, DUST, window, cx))))
            .child(row_label("Show dust", dust, theme).flex_1().group_hover("retouch-dust", move |s| s.text_color(paper)))
            .child(render_tick_box("retouch-dust-box".into(), dust, usable, theme, cx, |this: &mut NegsApp, _, window, cx| activate(this, DUST, window, cx)))
            .into_any_element(),
    );
    let counted = match count {
        0 => "None yet".to_string(),
        1 => "1 repair on this photograph".into(),
        n => format!("{n} repairs on this photograph"),
    };
    let repairs = div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(ROW_HEIGHT))
        .px(px(GUTTER))
        .child(div().font(label_font).text_size(px(12.0)).text_color(theme.label).child(counted))
        .child(div().relative().top(px(nudge)).child(wrap(
            REMOVE_ALL,
            render_word_button("retouch-remove-all", "Remove all", 14.0, usable && count > 0, Some("Remove every repair from this photograph".into()), theme, cx, act(REMOVE_ALL)),
        )));
    let mut rows = vec![
        section("Brush", true, theme, window),
        size,
        hint(words, false, theme),
        buttons.into_any_element(),
        dust_row,
        section("Repairs", false, theme, window),
        repairs.into_any_element(),
    ];
    if !unfitting.is_empty() {
        rows.push(hint(unfitting, true, theme));
    }
    // Clear of Remove all's underline.
    rows.push(div().pt(px(4.0)).child(hint("Repairs are made before the film, so its grain falls over them.", false, theme)).into_any_element());
    rows
}

fn size_help() -> &'static str {
    if cfg!(target_os = "macos") {
        "The repair’s size: a little larger than the dust. , and . change it too, or ⌥ and scroll."
    } else {
        "The repair’s size: a little larger than the dust. , and . change it too, or Alt and scroll."
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHOTO: Size = Size { width: 6000.0, height: 4000.0 };

    fn lie(turns: i32, flip: bool, upside_down: bool) -> Lie {
        let crop = CropSettings { rect: Rect::new(0.25, 0.0, 0.5, 1.0), angle: 0.0, ..Default::default() };
        // The cropped 3000 × 4000, at a tenth.
        let rect = if turns % 2 == 1 { Rect::new(50.0, 20.0, 400.0, 300.0) } else { Rect::new(50.0, 20.0, 300.0, 400.0) };
        Lie::new(rect, rect, Orientation::new(turns, flip), crop, PHOTO, upside_down).unwrap()
    }

    #[test]
    fn the_pointer_and_the_marks_agree_however_the_photograph_lies() {
        for turns in 0..4 {
            for (flip, over) in [(false, false), (true, false), (false, true), (true, true)] {
                let lie = lie(turns, flip, over);
                assert!((lie.scale - 0.1).abs() < 1e-9);
                for at in [(60.0, 30.0), (200.0, 150.0), (40.0, 10.0)] {
                    let p = lie.to_photo(at);
                    let back = lie.to_screen([p.x, p.y]);
                    assert!((back.0 - at.0).hypot(back.1 - at.1) < 1e-6, "{turns} {flip} {over}: {at:?} → {back:?}");
                }
                // The crop's middle is the photograph's.
                let middle = lie.to_photo((lie.rect.mid_x(), lie.rect.mid_y()));
                assert!((middle.x - 0.5).abs() < 1e-9 && (middle.y - 0.5).abs() < 1e-9);
            }
        }
        assert!((lie(0, false, false).radius(0.01) - 6.0).abs() < 1e-9);
    }

    #[test]
    fn a_spot_is_a_ring_and_a_hair_one_outline() {
        let ring = outline(&[(100.0, 100.0)], 10.0);
        assert_eq!(ring.len(), 1);
        assert_eq!(ring[0].first(), ring[0].last());
        assert!(ring[0].iter().all(|p| ((p.0 - 100.0).hypot(p.1 - 100.0) - 10.0).abs() < 0.1));
        // A bent hair: every bit of the outline is the brush's edge, none
        // of it inside a stroke.
        let hair = [(0.0, 0.0), (100.0, 0.0), (100.0, 80.0)];
        let length = |pieces: &[Vec<(f64, f64)>]| pieces.iter().flat_map(|p| p.windows(2)).map(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1)).sum::<f64>();
        let pieces = outline(&hair, 10.0);
        assert_eq!(pieces.len(), 1);
        // Two long sides each, a half circle at either end and the bend.
        let expected = 2.0 * 180.0 + 2.0 * std::f64::consts::PI * 10.0;
        assert!((length(&pieces) - expected).abs() < 25.0, "{} against {expected}", length(&pieces));
    }

    /// Drawn at 100%, where the bends are gentle and the brush large: the
    /// outline ran into pieces there.
    #[test]
    fn a_long_gentle_hair_is_one_closed_line_at_any_size() {
        let hair: Vec<(f64, f64)> = (0..24).map(|i| (f64::from(i) * 25.0, 160.0 * (f64::from(i) * 0.3).sin())).collect();
        for r in [3.0, 10.0, 67.0, 300.0] {
            let pieces = outline(&hair, r);
            // A wide brush may leave a hole in a bend, itself a closed line.
            assert!(pieces.len() <= 2, "{} pieces at {r}", pieces.len());
            for piece in &pieces {
                assert_eq!(piece.first(), piece.last(), "open at {r}");
                assert!(piece.windows(2).all(|w| (w[1].0 - w[0].0).hypot(w[1].1 - w[0].1) <= MEET), "a gap at {r}");
            }
        }
    }

    #[test]
    fn zoomed_in_only_what_shows_takes_the_brush() {
        let (rect, band) = (Rect::new(-500.0, -400.0, 2000.0, 1500.0), Rect::new(0.0, 60.0, 800.0, 500.0));
        let lie = Lie::new(rect, band, Orientation::default(), CropSettings::default(), PHOTO, false).unwrap();
        assert!(lie.on_photo((400.0, 300.0)));
        assert!(!lie.on_photo((400.0, 30.0)), "the caption above");
        assert!(!lie.on_photo((400.0, 590.0)), "the label below");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_blank_cursor_is_a_valid_transparent_pixel() {
        let img = image::load_from_memory(mac_cursor::TRANSPARENT_1X1_PNG).expect("valid 1x1 png").to_rgba8();
        assert_eq!(img.dimensions(), (1, 1));
        assert_eq!(img.get_pixel(0, 0).0, [0, 0, 0, 0]);
        assert!(!mac_cursor::blank().is_null(), "NSCursor built from 1x1 transparent PNG");
    }
}
