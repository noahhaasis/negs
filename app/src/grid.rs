//! The grid (`LibraryGrid.swift`, `windows/src/ui/grid.rs`): the folder's
//! photographs as a contact sheet over the window under the title bar,
//! packed edge to edge in rows at their own proportions
//! (`sheet_rules::SheetLayout`), the sentence over it ("Showing all ⌄ 12
//! photographs", the filter's words to change it, × to clear it) and the
//! foot under it (the count, the Size slider). The folder panel
//! (`folders`) stands at its left, the sheet starting at its edge (`left`).
//! G shows and hides it; E,
//! Enter, Esc and a double click go back to the photograph; click,
//! ⌘/Ctrl, Shift, a band and the arrows select; ⌘/Ctrl plus and minus and
//! ⌘/Ctrl with the wheel change the size, keeping the photograph a third
//! of the way down where it was (`keep_anchor`). A wheel's notch glides and
//! eases off; the overlay scroll bar at the right shows while it scrolls.
//!
//! **SheetFlight** on both platforms (the Mac's `SheetFlight.swift`): the
//! sheet grows out of the strip's band to the window and each thumbnail on
//! screen in both flies from its frame in the strip to its cell, 480 ms on
//! `cubic-bezier(.22,.8,.24,1)`, those nearer the current photograph
//! first; the others fade up after. Folding plays it backwards and fades
//! the sheet off the strip at the end. Each flyer is one sprite in its own
//! element (GPUI's opacity is per element), the sheet and the flyers
//! clipped to the growing mask. Reduce motion shows and hides it at once.
//!
//! Virtualised as the strip: only the rows in view (plus `GRID_MARGIN`)
//! are painted, all in one `canvas`, the marks as cached sprites.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, Font, FontStyle, FontWeight, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    ScrollDelta, ScrollEvent, SharedString, Styled, TextRun, Window, canvas, div, fill, font, point, px, size,
};
use negs_app::model::dirty;
use negs_app::sheet_rules::{self as rules, Part, Rect, SheetLayout, ThumbSize};
use negs_library::{Filter, Flag, Item, Selection, Version};

use crate::NegsApp;
use crate::library_view::TOOLBAR_HEIGHT;
use crate::theme_gpui::scale;
use crate::widgets::controls::GUTTER;
use crate::marks_gpui::{BoxInk, paint_highlighter, paint_pencil};
use crate::marks_raster::{Icon, paint_icon};
use crate::strip::{self, Cell, FramePaint, Inks};
use crate::thumbs::{Thumb, Thumbs, Want};
use crate::tile_cache::cover_bounds;
use crate::titlebar::TITLEBAR_HEIGHT;

/// The title bar above the grid (DIPs).
const TOP: f64 = TITLEBAR_HEIGHT as f64;
/// The flight (`SheetFlight.swift`).
pub const DURATION: f64 = 480.0;
const STAGGER: f64 = 16.0;
const STAGGER_STEPS: usize = 12;
const BOXES_FROM: f64 = 0.35;
const FOLD_FADE: f64 = 180.0;
const MASK_REACH: f64 = 0.25;
/// The Size slider's track at the foot's right.
const SLIDER: f64 = 96.0;
pub const SIZE_SPACE: f32 = SLIDER as f32 + 3. * GUTTER;

fn ease(p: f64) -> f64 {
    rules::cubic_bezier(0.22, 0.8, 0.24, 1.0, p)
}

/// SwiftUI's `.easeOut`.
fn ease_out(p: f64) -> f64 {
    rules::cubic_bezier(0.0, 0.0, 0.58, 1.0, p)
}

/// `NEGS_FLIGHT_SLOW=<factor>` slows the flight down for frame captures.
fn slow() -> f64 {
    static SLOW: std::sync::OnceLock<f64> = std::sync::OnceLock::new();
    *SLOW.get_or_init(|| std::env::var("NEGS_FLIGHT_SLOW").ok().and_then(|s| s.parse().ok()).filter(|f: &f64| *f >= 1.0).unwrap_or(1.0))
}

fn lerp(a: f64, b: f64, k: f64) -> f64 {
    a + (b - a) * k
}

fn lerp_rect(a: &Rect, b: &Rect, k: f64) -> Rect {
    Rect::new(lerp(a.x, b.x, k), lerp(a.y, b.y, k), lerp(a.w, b.w, k), lerp(a.h, b.h, k))
}

fn bounds(r: &Rect) -> Bounds<Pixels> {
    Bounds { origin: point(px(r.x as f32), px(r.y as f32)), size: size(px(r.w as f32), px(r.h as f32)) }
}

/// A thumbnail travelling between the strip and the grid (window DIPs).
pub struct Flyer {
    pub index: usize,
    pub thumb: Arc<Thumb>,
    pub from: Rect,
    pub to: Rect,
    pub opacity: (f32, f32),
    pub delay: f64,
}

/// The grid opening out of the strip, or folding back into it.
pub struct Flight {
    pub opening: bool,
    started: Instant,
    /// The strip's band and the window past its top, in window DIPs.
    band: Rect,
    reach: Rect,
    pub flyers: Vec<Flyer>,
    /// The open photograph, between the canvas and its cell, over the
    /// mask (it starts or ends outside it).
    pub canvas_flyer: Option<Flyer>,
    /// The cells on screen as it started: carried by a flyer, and their delay.
    cells: HashMap<usize, (bool, f64)>,
    /// When it's over (ms).
    end: f64,
    /// Held still at this many ms (the bench's mid-flight captures).
    frozen: Option<f64>,
}

impl Flight {
    /// Milliseconds in.
    pub fn elapsed(&self) -> f64 {
        self.frozen.unwrap_or_else(|| self.started.elapsed().as_secs_f64() * 1000.0 / slow())
    }

    /// Holds it at `at` ms, or lets it go on from where it's held.
    pub fn freeze(&mut self, at: Option<f64>) {
        if at.is_none()
            && let Some(held) = self.frozen
        {
            self.started = Instant::now() - Duration::from_secs_f64(held * slow() / 1000.0);
        }
        self.frozen = at;
    }

    pub fn done(&self, e: f64) -> bool {
        e >= self.end
    }

    /// The sheet's mask: growing from the band to the window, or back.
    pub fn mask(&self, e: f64) -> Rect {
        let k = ease((e / DURATION).clamp(0.0, 1.0));
        if self.opening { lerp_rect(&self.band, &self.reach, k) } else { lerp_rect(&self.reach, &self.band, k) }
    }

    /// The whole sheet's opacity: a fold fades it off the strip at the end.
    pub fn sheet_alpha(&self, e: f64) -> f32 {
        if self.opening || e < DURATION - FOLD_FADE {
            return 1.0;
        }
        (1.0 - (e - (DURATION - FOLD_FADE)) / FOLD_FADE).clamp(0.0, 1.0) as f32
    }

    /// A cell's picture and boxes, as shares of how they show: a carried
    /// one waits under its flyer, its boxes fading in as it lands; the rest
    /// fade up once the sheet is mostly open (or out, folding).
    pub fn cell_alpha(&self, index: usize, e: f64) -> (f32, f32) {
        let Some(&(carried, delay)) = self.cells.get(&index) else { return (1.0, 1.0) };
        let clamp = |v: f64| v.clamp(0.0, 1.0);
        if self.opening {
            if carried {
                let picture = if e >= delay + DURATION { 1.0 } else { 0.0 };
                (picture, ease_out(clamp((e - delay - DURATION * BOXES_FROM) / (DURATION * (1.0 - BOXES_FROM)))) as f32)
            } else {
                let a = ease_out(clamp((e - DURATION * 0.35 - delay) / (DURATION * 0.55))) as f32;
                (a, a)
            }
        } else {
            let out = 1.0 - ease_out(clamp(e / (DURATION * 0.4))) as f32;
            if carried { (0.0, out) } else { (out, out) }
        }
    }

    /// A flyer's rect and opacity now; `None` once it's landed (opening).
    pub fn flyer_at(&self, f: &Flyer, e: f64) -> Option<(Rect, f32)> {
        if self.opening && e >= f.delay + DURATION {
            return None;
        }
        let k = ease(((e - f.delay) / DURATION).clamp(0.0, 1.0));
        let r = lerp_rect(&f.from, &f.to, k);
        let mut opacity = lerp(f.opacity.0 as f64, f.opacity.1 as f64, k) as f32;
        if !self.opening && e >= DURATION - FOLD_FADE {
            // Fading into its frame as the sheet fades off it: over the
            // frame (at `op`) under the sheet (at 1 - u) it shows as the
            // frame alone does, neither brighter nor dimmer.
            let op = f.opacity.1 as f64;
            let u = ((e - (DURATION - FOLD_FADE)) / FOLD_FADE).clamp(0.0, 1.0);
            opacity = if op >= 0.999 { 1.0 } else { (op * (1.0 - u) / (1.0 - op * u)) as f32 };
        }
        Some((r, opacity))
    }

    pub fn carries(&self, index: usize) -> bool {
        self.cells.get(&index).is_some_and(|c| c.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    Filter,
    Order,
    Clear,
    Size,
    /// The folder's name: the folder panel.
    Folders,
}

pub struct GridState {
    /// On screen: open, or opening or folding.
    pub shown: bool,
    pub cells: Vec<Cell>,
    pub layout: SheetLayout,
    pub scroll: f64,
    /// How wide the folder panel stands: the sheet is laid out beside it.
    panel: f64,
    /// The sheet's left edge sliding there: from where, since when.
    slide: Option<(f64, Instant)>,
    /// The folder whose photographs these are.
    folder: Option<PathBuf>,
    /// The window's size (DIPs) and scale, as last rendered.
    window: (f64, f64),
    scale: f64,
    /// A band selection: where it started and is now (sheet DIPs), and the
    /// selection under it.
    dragging: Option<((f64, f64), (f64, f64), HashSet<Item>)>,
    sliding: bool,
    /// The sentence's words that act, as painted (in the grid's own DIPs).
    places: Rc<RefCell<Vec<(Rect, Act)>>>,
    /// Where a wheel's glide is going, and when it last moved.
    glide: Option<f64>,
    ticked: Option<Instant>,
    /// When the grid last scrolled: the scroll bar fades a second after.
    scrolled_at: Option<Instant>,
    bar_hover: bool,
    /// The pointer is on a pair's badge.
    on_badge: bool,
    /// Dragging the knob: where in it the pointer took it.
    bar_drag: Option<f64>,
    /// The photograph open when the grid opened.
    opened_from: Option<Item>,
    /// A wake-up asked for (the bar's fade).
    wake: Option<Instant>,
    pub flight: Option<Flight>,
    /// True when the library's shown list, marks, open photo, or keys changed.
    pub list_dirty: bool,
    /// Goes up when `cells` is rebuilt (Loupe's strip lays out from it).
    pub list_revision: u64,
    /// `Thumbs::ratio_revision` when `layout` was last built.
    pub ratio_synced: u64,
    /// Where the grid was scrolled at the last request, which way it had
    /// moved (1 down, -1 up), and when it last did.
    requested_at: f64,
    way: i32,
    moved_at: Option<Instant>,
    /// Developing waits for the scroll to end.
    pump_waits: bool,
    /// `Thumbs::request_revision` when `request` last ran.
    pub request_synced: u64,
    /// `Thumbs::folder_generation` for which `read_headers` has already checked `cells`.
    headers_asked_gen: Option<u64>,
    /// True when opening the grid before the window's size was measured, so
    /// the open photograph is centred once the first layout succeeds.
    needs_centre: bool,
    /// Another order was chosen: the sheet shows from its top.
    from_top: bool,
    /// A touchpad pinch under way: the size it began at, how far it has
    /// scaled that, where the fingers are (window DIPs), and when it last
    /// moved.
    pinch: Option<Pinching>,
    /// The pinch under way began over the folder panel: none of it sizes rows.
    pinch_elsewhere: bool,
}

impl Default for GridState {
    fn default() -> Self {
        Self {
            shown: false,
            cells: Vec::new(),
            layout: SheetLayout::default(),
            scroll: 0.0,
            panel: 0.0,
            slide: None,
            folder: None,
            window: (0.0, 0.0),
            scale: 0.0,
            dragging: None,
            sliding: false,
            places: Rc::new(RefCell::new(Vec::new())),
            glide: None,
            ticked: None,
            scrolled_at: None,
            bar_hover: false,
            on_badge: false,
            bar_drag: None,
            opened_from: None,
            wake: None,
            flight: None,
            list_dirty: true,
            list_revision: 0,
            ratio_synced: u64::MAX,
            requested_at: 0.0,
            way: 0,
            moved_at: None,
            pump_waits: false,
            request_synced: u64::MAX,
            headers_asked_gen: None,
            needs_centre: false,
            from_top: false,
            pinch: None,
            pinch_elsewhere: false,
        }
    }
}

#[derive(Clone, Copy)]
struct Pinching {
    start: f64,
    scale: f64,
    at: (f64, f64),
    moved: Instant,
}

impl GridState {
    /// The sheet's width: the window's beside the folder panel.
    pub fn width(&self) -> f64 {
        (self.window.0 - self.panel).max(0.0)
    }

    /// The sheet's left edge in the window now.
    pub fn left(&self) -> f64 {
        match self.slide {
            Some((from, since)) => rules::panel_edge(from, self.panel, since.elapsed().as_secs_f64() * 1000.0 / slow()),
            None => self.panel,
        }
    }

    pub fn viewport(&self) -> f64 {
        (self.window.1 - TOP - rules::SENTENCE - TOOLBAR_HEIGHT as f64).max(0.0)
    }

    /// A cell's rect in the window (DIPs).
    pub fn cell_in_window(&self, index: usize) -> Rect {
        let f = self.layout.frames[index];
        Rect::new(self.left() + f.x, TOP + rules::SENTENCE + f.y - self.scroll, f.w, f.h)
    }

    fn viewport_rect(&self) -> Rect {
        Rect::new(self.left(), TOP + rules::SENTENCE, self.width(), self.viewport())
    }

    fn clamp(&mut self) {
        self.scroll = self.scroll.max(0.0).min((self.layout.height - self.viewport()).max(0.0));
    }

    pub fn on_screen(&self) -> std::ops::Range<usize> {
        self.layout.indices(self.scroll, self.scroll + self.viewport())
    }

    /// Open and still: the photograph view under it needn't be drawn.
    pub fn covers(&self) -> bool {
        self.shown && self.flight.is_none()
    }

    pub fn flying(&self) -> bool {
        self.flight.is_some()
    }

    /// Which way the grid is scrolling at this request: 1 down, -1 up, 0
    /// once it has been still for `SCROLLING`.
    fn scrolling_way(&mut self, now: Instant) -> i32 {
        let moved = self.scroll - self.requested_at;
        self.requested_at = self.scroll;
        if moved.abs() > 0.5 {
            self.way = if moved > 0.0 { 1 } else { -1 };
            self.moved_at = Some(now);
        }
        if self.moved_at.is_some_and(|at| now.saturating_duration_since(at) < SCROLLING) { self.way } else { 0 }
    }

    /// Scrolls to `y` at once (the bench's sweeps).
    pub fn set_scroll(&mut self, y: f64) {
        self.glide = None;
        self.scroll = y;
        self.clamp();
    }

    fn cell_at(&self, x: f64, y: f64) -> Option<usize> {
        let (x, y) = (x - self.left(), y - TOP);
        (y >= rules::SENTENCE && y < rules::SENTENCE + self.viewport()).then(|| self.layout.hit(x, y - rules::SENTENCE + self.scroll)).flatten()
    }

    /// The pair whose badge is under a window point, and which half.
    fn badge_at(&self, x: f64, y: f64) -> Option<(usize, Version)> {
        let index = self.cell_at(x, y)?;
        let r = self.layout.frames[index];
        let (left, top) = (self.left() + r.x, TOP + rules::SENTENCE + r.y - self.scroll);
        let picture = Bounds { origin: point(px(left as f32), px(top as f32)), size: size(px(r.w as f32), px(r.h as f32)) };
        Some((index, strip::badge_at(&self.cells[index], picture, point(px(x as f32), px(y as f32)), false)?))
    }

    fn act_at(&self, x: f64, y: f64) -> Option<Act> {
        let (x, y) = (x - self.left(), y - TOP);
        self.places.borrow().iter().find(|(r, _)| r.contains(x, y)).map(|(_, a)| *a)
    }

    /// The middle of the sentence's order word in the window (the bench's click).
    pub fn order_word(&self) -> Option<(f64, f64)> {
        let places = self.places.borrow();
        let (r, _) = places.iter().find(|(_, act)| *act == Act::Order)?;
        Some((self.left() + r.x + r.w / 2.0, TOP + r.y + r.h / 2.0))
    }

    fn knob(&self) -> Option<(f64, f64)> {
        rules::bar_knob(self.scroll, self.layout.height, self.viewport()).map(|(top, length)| (TOP + rules::SENTENCE + top, length))
    }

    fn on_bar(&self, x: f64, y: f64) -> bool {
        let top = TOP + rules::SENTENCE;
        self.knob().is_some() && self.flight.is_none() && x >= self.left() + self.width() - rules::BAR_REACH && x < self.left() + self.width() && y >= top && y < top + self.viewport()
    }

    fn bar_look(&self) -> (f32, bool) {
        if self.flight.is_some() {
            return (0.0, false);
        }
        if self.bar_hover || self.bar_drag.is_some() {
            return (1.0, true);
        }
        let since = self.scrolled_at.map_or(f64::INFINITY, |t| t.elapsed().as_secs_f64() * 1000.0);
        (rules::bar_opacity(since) as f32, false)
    }

    /// Another order was chosen: the photographs that come first now show.
    pub fn reordered(&mut self) {
        self.from_top = true;
    }

    fn clear_glide(&mut self) {
        self.glide = None;
        self.ticked = None;
    }

    fn centre_open(&mut self) -> bool {
        let Some(row) = self.cells.iter().position(|c| c.open).and_then(|i| self.layout.row_of(i)) else {
            return false;
        };
        self.clear_glide();
        self.scroll = self.layout.centre_row(row, self.viewport());
        self.clamp();
        self.needs_centre = false;
        true
    }

    /// Applies `layout`, keeping the visible anchor photograph at the same
    /// viewport Y (by item when `old_cells` is provided after a list change,
    /// or by index when only ratios/size changed) and shifting any active
    /// wheel glide target by the same offset so gliding never pulls backward.
    fn apply_layout(&mut self, layout: SheetLayout, old_cells: Option<&[Cell]>, ratio_revision: u64) -> bool {
        let (width, viewport) = (self.width(), self.viewport());
        self.ratio_synced = ratio_revision;
        if layout == self.layout {
            return false;
        }
        let old_scroll = self.scroll;
        // A pinch keeps the photograph under the fingers; otherwise the one a
        // third of the way down stays.
        let (ax, ay) = match self.pinch.filter(|p| p.moved.elapsed() < Duration::from_millis(500)) {
            Some(p) => ((p.at.0 - self.left()).clamp(0.0, width), self.scroll + (p.at.1 - TOP - rules::SENTENCE).clamp(0.0, viewport)),
            None => (width / 2.0, self.scroll + viewport / 3.0),
        };
        let anchor_old = self.layout.hit(ax, ay).or_else(|| self.layout.nearest(ax, ay));
        let mapped = anchor_old.and_then(|old_idx| match old_cells {
            None if self.layout.frames.len() == layout.frames.len() => Some((old_idx, old_idx)),
            Some(old) if !old.is_empty() && !self.cells.is_empty() && old.len() == self.layout.frames.len() && self.cells.len() == layout.frames.len() => {
                let item = &old[old_idx].want.item;
                if let Some(new_idx) = self.cells.iter().position(|c| &c.want.item == item) {
                    Some((old_idx, new_idx))
                } else {
                    let index_by_item: HashMap<&Item, usize> = self.cells.iter().enumerate().map(|(i, c)| (&c.want.item, i)).collect();
                    (old_idx + 1..old.len())
                        .chain((0..old_idx).rev())
                        .find_map(|idx| index_by_item.get(&old[idx].want.item).map(|&new_idx| (idx, new_idx)))
                }
            }
            _ => None,
        });
        if let Some((old_idx, new_idx)) = mapped {
            let f = self.layout.frames[old_idx];
            let down = ((ay - f.y) / f.h.max(1.0)).clamp(0.0, 1.0);
            self.scroll = rules::keep_anchor(&layout, new_idx, down, f.y + f.h * down - old_scroll, viewport);
        }
        self.layout = layout;
        self.clamp();
        if let Some(to) = self.glide.as_mut() {
            let max_scroll = (self.layout.height - viewport).max(0.0);
            let delta = self.scroll - old_scroll;
            *to = (*to + delta).clamp(0.0, max_scroll);
        }
        true
    }

    /// Advances an active notched-wheel glide. Returns `(gliding, moved)`.
    fn step_glide(&mut self, now: Instant) -> (bool, bool) {
        let Some(to) = self.glide else {
            return (false, false);
        };
        let dt = self.ticked.map_or(16.0, |t| (now - t).as_secs_f64() * 1000.0);
        self.ticked = Some(now);
        let before = self.scroll;
        self.scroll = rules::wheel_glide(self.scroll, to, dt);
        self.clamp();
        let moved = self.scroll != before;
        if self.scroll == to || !moved {
            self.glide = None;
        }
        self.scrolled_at = Some(now);
        (true, moved)
    }
}

/// Rebuilds `cells` and packs the rows anew without issuing thumbnail requests
/// yet (so `open` can centre the open photograph's row first).
fn sync_cells_and_layout(app: &mut NegsApp) {
    let cells = strip::cells(&app.model, &[]);
    // Another folder: from its top, not the last one's place.
    let folder = app.model.shelf.library.as_ref().and_then(|l| l.folder()).map(Path::to_path_buf);
    if app.grid.folder != folder {
        if app.grid.folder.is_some() && !app.grid.cells.is_empty() {
            app.grid.cells.clear();
            app.grid.layout = SheetLayout::default();
            app.grid.scroll = 0.0;
            app.grid.dragging = None;
            app.grid.clear_glide();
        }
        app.grid.folder = folder;
    }
    let same_items = app.grid.cells.len() == cells.len() && app.grid.cells.iter().zip(&cells).all(|(a, b)| a.want.item == b.want.item);
    let same_keys = same_items && app.grid.cells.iter().zip(&cells).all(|(a, b)| a.want.key == b.want.key);
    if !same_keys {
        app.grid.headers_asked_gen = None;
    }
    let old_cells = if same_items {
        app.grid.cells = cells;
        None
    } else {
        Some(std::mem::replace(&mut app.grid.cells, cells))
    };
    app.grid.list_dirty = false;
    app.grid.list_revision += 1;
    app.thumbs.reset_pump();
    app.thumbs.follow_jpegs(&app.model, app.grid.cells.iter().map(|c| &c.want.item.photo));
    // A folder's photographs are developed instead (`pump`).
    if app.model.browsing_imports() {
        app.thumbs.keep_previews(app.grid.cells.iter().map(|c| &c.want.item.photo));
    }
    // The same photographs in another order, as when their dates were read:
    // a sheet at its top stays there, and the open photograph in view.
    let turned = old_cells.as_ref().is_some_and(|old| old.len() == app.grid.cells.len()) && app.model.library_order().by_date();
    let top = std::mem::take(&mut app.grid.from_top) || (turned && app.grid.scroll < 1.0);
    let open = turned && old_cells.iter().flatten().position(|c| c.open).is_some_and(|i| app.grid.on_screen().contains(&i));
    relayout_with(app, old_cells.as_deref());
    if top {
        app.grid.clear_glide();
        app.grid.scroll = 0.0;
    } else if open {
        app.grid.centre_open();
    }
}

/// Follows the model: the photographs, their marks and shapes; packs the rows
/// anew keeping the photograph in view.
pub fn sync(app: &mut NegsApp) {
    if !app.grid.shown {
        return;
    }
    if app.model.shelf.library.is_none() {
        return finish(app, false);
    }
    sync_cells_and_layout(app);
    request(app);
}

/// Re-lays out the grid after aspect ratios changed, without rebuilding cells.
pub fn relayout_and_request(app: &mut NegsApp) {
    if !app.grid.shown {
        return;
    }
    relayout(app);
    request(app);
}

/// The folder panel showed or hid: the sheet lays out at its new width,
/// keeping its place, and its edge slides there from `from`.
pub fn slide_panel(app: &mut NegsApp, from: f64) {
    app.grid.slide = None;
    relayout_and_request(app);
    if !crate::motion::reduced() {
        app.grid.slide = Some((from, Instant::now()));
    }
}

/// Kicks the background thumbnail pump for the grid without rebuilding cells or layout.
pub fn pump_now(app: &mut NegsApp) {
    if !app.grid.shown || app.grid.layout.frames.len() != app.grid.cells.len() || app.grid.pump_waits {
        return;
    }
    let range = app.grid.on_screen();
    let open = app.grid.cells.iter().position(|c| c.open);
    if app.model.source.is_some() && !app.library_view.loupe.shown {
        app.thumbs.pump(&mut app.model, &app.grid.cells, range, open);
    }
}

/// Packs the rows anew; true if they moved. The photograph a third of the
/// way down the view keeps its place (`keep_anchor`).
fn relayout(app: &mut NegsApp) -> bool {
    relayout_with(app, None)
}

fn relayout_with(app: &mut NegsApp, old_cells: Option<&[Cell]>) -> bool {
    let size = app.model.prefs.grid_size;
    app.grid.panel = crate::library_view::width(app, app.grid.window.0);
    let ratios: Vec<f64> = app.grid.cells.iter().map(|c| app.thumbs.ratio(&c.want).unwrap_or(rules::FALLBACK_RATIO)).collect();
    let width = app.grid.width();
    if width <= 0.0 {
        return false;
    }
    let layout = SheetLayout::new(&ratios, width, size);
    app.grid.apply_layout(layout, old_cells, app.thumbs.ratio_revision)
}

/// Asks for the thumbnails in view now (the bench's scrolling).
pub fn request_now(app: &mut NegsApp) {
    request(app);
}

/// A scroll still counts as one this long after it last moved.
const SCROLLING: Duration = Duration::from_millis(250);

/// The rows in view, then on the way the grid scrolls; the pump develops
/// what's missing once it's still: each develop reads its whole RAW, and
/// from a card that kept the previews waiting.
fn request(app: &mut NegsApp) {
    let way = app.grid.scrolling_way(Instant::now());
    let grid = &app.grid;
    if grid.layout.frames.len() != grid.cells.len() {
        return;
    }
    let range = grid.on_screen();
    let shown: Vec<usize> = range.clone().collect();
    let open = grid.cells.iter().position(|c| c.open);
    // Under Loupe its own strip asks for what it shows.
    let loupe = app.library_view.loupe.shown;
    let middle = rules::thumbnail_centre(&shown, open);
    let size = ThumbSize::for_rows(app.model.prefs.grid_size, grid.scale.max(1.0));
    // A screen on, where the scroll will be once they're read.
    let coming = middle.saturating_add_signed(way as isize * shown.len() as isize);
    if !loupe {
        let order = if shown.is_empty() { rules::prefetch_order(grid.cells.len(), &shown, open) } else { rules::read_order(grid.cells.len(), range.clone(), way, size.screens().0) };
        let wants: Vec<&Want> = order.iter().map(|&i| &grid.cells[i].want).collect();
        app.thumbs.make_room(size, shown.len());
        app.thumbs.headers_from(coming);
        let wants = if way != 0 && app.thumbs.headers_first() { &wants[..0] } else { &wants[..] };
        app.thumbs.read(wants, size);
    }
    if !grid.cells.is_empty() && grid.headers_asked_gen != Some(app.thumbs.folder_generation) {
        let centre = rules::thumbnail_centre(&shown, open);
        app.thumbs.read_headers(&grid.cells, centre);
        app.grid.headers_asked_gen = Some(app.thumbs.folder_generation);
    }
    if !loupe {
        app.thumbs.read_small(&app.grid.cells, coming);
    }
    app.grid.pump_waits = way != 0;
    if way == 0 && !loupe && app.model.source.is_some() {
        app.thumbs.pump(&mut app.model, &app.grid.cells, range, open);
    }
    app.grid.request_synced = app.thumbs.request_revision;
}

// MARK: Showing and hiding

/// Landing on the Library has no strip to fly from.
pub fn show_library(app: &mut NegsApp) {
    app.grid.flight = None;
    app.thumbs.held = false;
    app.library_view.loupe = Default::default();
    app.grid.shown = app.model.shelf.library.as_ref().is_some_and(|l| !l.files().is_empty());
    app.model.shelf.in_grid = app.grid.shown;
    app.grid.set_scroll(0.0);
    app.grid.list_dirty = true;
    app.model.dirty |= dirty::STRIP | dirty::CHROME;
}

/// G: the grid, opening out of the strip.
pub fn open(app: &mut NegsApp) {
    let returning = app.grid.flight.as_ref().is_some_and(|f| !f.opening);
    if (app.grid.shown && !returning) || app.model.shelf.library.is_none() || app.model.cropping() || app.model.source.is_none() {
        return;
    }
    app.close_menu();
    // Compare ends here, however the grid is opened: under it, it would be
    // back over the next photograph opened.
    app.model.leave_compare();
    // The grid shows the open photograph as edited.
    if let Some(key) = app.model.file_open_thumbnail() {
        app.thumbs.note_filing(key);
    }
    // The grid keeps its current photograph in view, filtered out or not.
    if app.model.shelf.selection.current().is_none()
        && let Some(open) = app.model.library_item()
    {
        app.model.shelf.selection.select(&open);
    }
    app.model.shelf.in_grid = true;
    app.model.dirty |= dirty::CHROME;
    // The editor closed: its film side won't be used soon (ticket 41).
    app.model.release_film_cache(negs_app::film_cache_release::Reason::EditorClosed);
    app.thumbs.held = true;
    let opened_from = app.model.library_item();
    let grid = &mut app.grid;
    grid.flight = None;
    grid.clear_glide();
    grid.slide = None;
    grid.shown = true;
    grid.opened_from = opened_from;
    if !returning {
        grid.cells.clear();
        grid.layout = SheetLayout::default();
        grid.needs_centre = true;
    }
    sync_cells_and_layout(app);
    if !returning && app.grid.width() > 0.0 {
        app.grid.centre_open();
    }
    request(app);
    start_flight(app, true);
}

/// Enter or Photo: back to the photograph, folding into the
/// strip. `open_anchor`: the selection's current photograph opens first.
pub fn close(app: &mut NegsApp, open_anchor: bool) {
    if !app.grid.shown || app.model.shelf.moving_files || app.grid.flight.as_ref().is_some_and(|f| !f.opening) {
        return;
    }
    app.close_menu();
    // From an empty folder back to the photograph: nothing to fold, and its
    // own folder is the grid's again.
    let empty = app.model.browsing();
    let outside = !empty && app.model.shelf.library.as_ref().is_some_and(|l| !l.open_in_scope());
    app.model.stop_browsing();
    if open_anchor || outside {
        let current = app.model.shelf.selection.current().cloned();
        if outside && current.is_none() {
            return;
        }
        if let Some(item) = current.filter(|i| app.model.library_item().as_ref() != Some(i)) {
            app.model.open_item(item);
        }
    }
    app.library_view.loupe = Default::default();
    app.model.shelf.in_grid = false;
    app.model.dirty |= dirty::STRIP | dirty::CHROME;
    // The strip on the photograph opened, laid out under the folding sheet.
    strip::settle(app);
    app.grid.clear_glide();
    app.grid.slide = None;
    app.folders.resizing = None;
    app.grid.flight = None;
    if empty {
        return finish(app, false);
    }
    start_flight(app, false);
}

pub fn toggle(app: &mut NegsApp, window: &Window) {
    // The window's size before the grid has ever drawn: the first open
    // flies too (its cells are laid out from it).
    if app.grid.window.0 <= 0.0 {
        let vp = window.viewport_size();
        app.grid.window = (f32::from(vp.width) as f64, f32::from(vp.height) as f64);
        app.grid.scale = window.scale_factor() as f64;
        relayout(app);
    }
    let folding = app.grid.flight.as_ref().is_some_and(|f| !f.opening);
    if app.grid.shown && !folding { close(app, true) } else { open(app) }
}

/// The strip's band in the window (DIPs): the strip and the status line
/// under the canvas, or the status line alone with the strip off.
fn band(app: &NegsApp) -> Rect {
    let (w, h) = app.grid.window;
    let status = rules::STATUS;
    let strip_on = strip::shown(app);
    let b = app.strip.bounds.get();
    if strip_on && f32::from(b.size.width) > 0.0 {
        Rect::new(f32::from(b.origin.x) as f64, f32::from(b.origin.y) as f64, f32::from(b.size.width) as f64, rules::STRIP + status)
    } else {
        let canvas_w = f32::from(app.canvas.last_canvas_bounds.size.width) as f64;
        Rect::new(0.0, h - status, if canvas_w > 0.0 { canvas_w } else { w }, status)
    }
}

fn start_flight(app: &mut NegsApp, opening: bool) {
    // The thumbnails' developing waits for the flight: it shares the GPU.
    app.thumbs.held = true;
    if crate::motion::reduced() || app.grid.window.0 <= 0.0 {
        return finish(app, opening);
    }
    let band = band(app);
    let (w, h) = app.grid.window;
    let reach = Rect::new(0.0, TOP - (h - TOP) * MASK_REACH, w, (h - TOP) * (1.0 + MASK_REACH));
    let grid = &app.grid;
    let viewport = grid.viewport_rect();
    let current = app
        .model
        .shelf
        .selection
        .current()
        .and_then(|c| grid.cells.iter().position(|cell| &cell.want.item == c))
        .or_else(|| grid.cells.iter().position(|c| c.open))
        .unwrap_or(0);
    // The strip's frames in its band, by photograph.
    let strip_index: HashMap<&Item, usize> = if strip::shown(app) {
        app.strip.cells.iter().enumerate().map(|(i, c)| (&c.want.item, i)).collect()
    } else {
        HashMap::new()
    };
    let grid_size = ThumbSize::for_rows(app.model.prefs.grid_size, grid.scale.max(1.0));
    // The open photograph flies between its place on the canvas and its cell.
    let photo = app.model.library_item();
    let photo_index = photo.as_ref().and_then(|p| grid.cells.iter().position(|c| &c.want.item == p));
    let canvas_rect = |b: Bounds<Pixels>| Rect::new(f32::from(b.origin.x) as f64, f32::from(b.origin.y) as f64, f32::from(b.size.width) as f64, f32::from(b.size.height) as f64);
    let on_canvas: Option<(Rect, Arc<Thumb>)> = photo_index.and_then(|i| {
        let want = &grid.cells[i].want;
        let thumb = app.thumbs.shown(want, grid_size).or_else(|| app.thumbs.shown(want, ThumbSize::Strip));
        let drawn = canvas_rect(app.canvas.last_photo_bounds);
        if opening {
            // The canvas's own picture, so nothing changes as it lifts off.
            let image = app.canvas.whole_image().filter(|_| app.canvas.fit && drawn.w > 1.0)?;
            let size = image.size(0);
            let t = Arc::new(Thumb::wrap(image, size.width.0 as u32, size.height.0 as u32));
            Some((drawn, t))
        } else {
            let thumb = thumb?;
            // Where the canvas will draw it: where it was, if it's the same
            // photograph, else fitted to the canvas as the canvas fits it.
            let same = grid.opened_from.as_ref() == photo.as_ref() && drawn.w > 1.0 && app.canvas.fit;
            let rect = if same { drawn } else { fit_rect(canvas_rect(app.canvas.last_canvas_bounds), Some(thumb.ratio()))? };
            Some((rect, thumb))
        }
    });
    let mut flyers = vec![];
    let mut canvas_flyer = None;
    let mut cells = HashMap::new();
    let mut end = DURATION;
    if grid.layout.frames.len() == grid.cells.len() {
        for i in grid.on_screen() {
            let to = grid.cell_in_window(i);
            if !to.intersects(&viewport) {
                continue;
            }
            let cell = &grid.cells[i];
            let delay = if opening { STAGGER * (i.abs_diff(current).min(STAGGER_STEPS)) as f64 } else { 0.0 };
            let from = strip_index.get(&cell.want.item).and_then(|&s| app.strip.frame_in_window(s)).map(|b| {
                Rect::new(f32::from(b.origin.x) as f64, f32::from(b.origin.y) as f64, f32::from(b.size.width) as f64, f32::from(b.size.height) as f64)
            });
            let from = from.filter(|r| r.intersects(&band) && r.x >= band.x - 1.0 && r.max_x() <= band.max_x() + r.w);
            let thumb = app.thumbs.shown(&cell.want, grid_size).or_else(|| app.thumbs.shown(&cell.want, ThumbSize::Strip));
            let rejected = cell.summary.flag == Some(Flag::Reject);
            let selected = app.model.shelf.selection.contains(&cell.want.item);
            let strip_op = rules::strip_opacity(cell.open, selected, rejected, false, false, app.theme.tokens.plain) as f32;
            let grid_op = if rejected { rules::reject_opacity(false, cell.open) as f32 } else { 1.0 };
            if Some(i) == photo_index
                && let Some((rect, image)) = on_canvas.clone()
            {
                end = end.max(delay + DURATION);
                canvas_flyer = Some(if opening {
                    Flyer { index: i, thumb: image, from: rect, to, opacity: (1.0, grid_op), delay }
                } else {
                    Flyer { index: i, thumb: image, from: to, to: rect, opacity: (grid_op, 1.0), delay: 0.0 }
                });
                cells.insert(i, (true, delay));
                continue;
            }
            let carried = from.is_some() && thumb.is_some();
            if let (true, Some(from), Some(thumb)) = (carried, from, thumb) {
                end = end.max(delay + DURATION);
                flyers.push(if opening {
                    Flyer { index: i, thumb, from, to, opacity: (strip_op, grid_op), delay }
                } else {
                    Flyer { index: i, thumb, from: to, to: from, opacity: (grid_op, strip_op), delay: 0.0 }
                });
            }
            cells.insert(i, (carried, delay));
        }
    }
    if opening {
        end += 20.0;
    }
    app.grid.flight = Some(Flight { opening, started: Instant::now(), band, reach, flyers, canvas_flyer, cells, end, frozen: None });
}

/// A picture of shape `ratio` fitted inside `canvas` as the canvas fits a
/// photograph (inside its padding, never past 100 % is ignored: thumbnails
/// don't know the photograph's size).
/// Where the canvas draws a photograph of `ratio`: fitted between the
/// print's caption and label bands (`print::fit_rect`).
fn fit_rect(canvas: Rect, ratio: Option<f64>) -> Option<Rect> {
    let r = crate::print::fit_rect(negs_app::crop::Rect::new(canvas.x, canvas.y, canvas.w, canvas.h), ratio)?;
    Some(Rect::new(r.x, r.y, r.width, r.height))
}

/// Closes the grid for Compare: at once, without the flight.
pub fn close_for_compare(app: &mut NegsApp) {
    if !app.grid.shown {
        return;
    }
    app.close_menu();
    app.model.shelf.in_grid = false;
    strip::settle(app);
    finish(app, false);
}

fn finish(app: &mut NegsApp, opening: bool) {
    app.grid.flight = None;
    if !opening {
        app.grid.shown = false;
        app.grid.dragging = None;
        app.grid.sliding = false;
        app.grid.bar_drag = None;
        app.grid.clear_glide();
        app.grid.needs_centre = false;
    }
    app.thumbs.held = false;
    if opening {
        request(app);
    } else {
        app.strip.list_dirty = true;
    }
    app.model.dirty |= dirty::CHROME;
}

// MARK: Scrolling and size

pub fn set_size(app: &mut NegsApp, size: f64) {
    if set_size_live(app, size) {
        app.model.prefs.save();
    }
}

fn set_size_live(app: &mut NegsApp, size: f64) -> bool {
    let size = rules::clamp_size(size);
    if (size - app.model.prefs.grid_size).abs() < 0.5 {
        return false;
    }
    app.model.prefs.grid_size = size;
    app.grid.clear_glide();
    relayout(app);
    request(app);
    true
}

/// A touchpad pinch over the open grid sizes its rows, as the foot's Size
/// does, keeping the photograph under the fingers where it was. True if
/// it changed anything.
pub fn pinch(app: &mut NegsApp, event: crate::pinch::Pinch) -> bool {
    let over_panel = event.at.0 < app.grid.left();
    let elsewhere = pinch_elsewhere(&mut app.grid.pinch_elsewhere, &event, over_panel);
    if !app.grid.covers() || event.ended || elsewhere {
        if app.grid.pinch.take().is_some() {
            app.model.prefs.save();
        }
        return false;
    }
    let now = Instant::now();
    let size = app.model.prefs.grid_size;
    // A new pinch, or one whose end went astray and has been still a moment.
    let fresh = |p: &Pinching| event.began || now.duration_since(p.moved) > Duration::from_millis(500);
    let mut p = app.grid.pinch.filter(|p| !fresh(p)).unwrap_or(Pinching { start: size, scale: 1.0, at: event.at, moved: now });
    // Held at the ends, so turning back resizes at once.
    let (low, high) = rules::GRID_SIZES;
    p.scale = (p.scale * event.magnification.clamp(-0.6, 0.6).exp()).clamp(low / p.start, high / p.start);
    p.at = event.at;
    p.moved = now;
    app.grid.pinch = Some(p);
    set_size_live(app, p.start * p.scale)
}

/// Whether this event belongs to a pinch that began over the panel: the
/// whole gesture does, wherever the pointer then goes.
fn pinch_elsewhere(state: &mut bool, event: &crate::pinch::Pinch, over_panel: bool) -> bool {
    if event.began {
        *state = over_panel;
    }
    let ignored = *state;
    if event.ended {
        *state = false;
    }
    ignored
}

fn slide(app: &mut NegsApp, x: f64) {
    // The track, 5 inside the slider at each end.
    let left = app.grid.left() + app.grid.width() - GUTTER as f64 - SLIDER + 5.0;
    set_size(app, rules::size_at((x - left) / (SLIDER - 10.0)));
}

pub fn scroll_by(app: &mut NegsApp, delta: f64) {
    let grid = &mut app.grid;
    grid.glide = None;
    grid.scroll += delta;
    grid.clamp();
    grid.scrolled_at = Some(Instant::now());
    request(app);
}

/// A wheel's notch glides there, adding to a glide under way; a touchpad's
/// fine steps (already coasting) go at once, as everything does with
/// motion reduced.
fn wheel(app: &mut NegsApp, step: f64, notch: bool) {
    if !notch || crate::motion::reduced() {
        return scroll_by(app, step);
    }
    let grid = &mut app.grid;
    let end = (grid.layout.height - grid.viewport()).max(0.0);
    let to = (grid.glide.unwrap_or(grid.scroll) + step).clamp(0.0, end);
    if grid.glide.is_none() {
        grid.ticked = Some(Instant::now());
    }
    grid.glide = Some(to);
    grid.scrolled_at = Some(Instant::now());
}

/// Scrolls `index` into view, with room for its box.
pub(super) fn reveal(app: &mut NegsApp, index: usize) {
    let grid = &mut app.grid;
    grid.glide = None;
    grid.scroll = grid.layout.reveal(index, grid.scroll, grid.viewport());
    grid.clamp();
    request(app);
}

/// Advances an active opening or folding flight.
fn step_flight(app: &mut NegsApp, window: &mut Window) {
    if let Some(f) = &app.grid.flight {
        let (e, opening) = (f.elapsed(), f.opening);
        if f.done(e) {
            finish(app, opening);
            // The photograph view under it shows again.
            window.refresh();
        } else {
            window.request_animation_frame();
        }
    }
}

/// The glide's next step and the bar's fade: runs once `cells` and `layout`
/// are up to date, and only glides when no flight is under way.
fn step_scroll(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    if !app.grid.shown {
        return;
    }
    let now = Instant::now();
    if app.grid.flight.is_none() {
        let (gliding, moved) = app.grid.step_glide(now);
        if gliding {
            if moved {
                request(app);
            }
            window.request_animation_frame();
        }
    }
    if app.grid.pump_waits {
        if app.grid.moved_at.is_some_and(|at| now - at < SCROLLING) {
            window.request_animation_frame();
        } else {
            // Still: what's around it now, and developing again.
            request(app);
        }
    }
    let grid = &mut app.grid;
    let held = grid.bar_hover || grid.bar_drag.is_some();
    if let Some(at) = grid.scrolled_at.filter(|_| !held) {
        let since = (now - at).as_secs_f64() * 1000.0;
        if since < rules::BAR_SHOWN_MS {
            let wake = at + Duration::from_millis(rules::BAR_SHOWN_MS as u64);
            if grid.wake.is_none_or(|scheduled| scheduled <= now) {
                grid.wake = Some(wake);
                let wait = wake.saturating_duration_since(now);
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
            }
        } else if since < rules::BAR_SHOWN_MS + rules::BAR_FADE_MS + 50.0 {
            window.request_animation_frame();
        }
    }
}

// MARK: Keys

/// The grid's keys while it's open (and still): Esc, Enter, E back to the
/// photograph; the arrows, Home, End and Shift select; Page Up and Down;
/// ⌘/Ctrl+A everything. True if the key was the grid's.
pub fn key_down(app: &mut NegsApp, event: &KeyDownEvent) -> bool {
    if !app.grid.covers() {
        return false;
    }
    let keystroke = &event.keystroke;
    let m = &keystroke.modifiers;
    let command = if cfg!(target_os = "macos") { m.platform } else { m.control };
    let count = app.grid.cells.len();
    let current = app
        .model
        .shelf
        .selection
        .current()
        .and_then(|c| app.grid.cells.iter().position(|cell| &cell.want.item == c))
        .or_else(|| app.grid.cells.iter().position(|c| c.open));
    let target = match keystroke.key.as_str() {
        "escape" | "enter" => {
            close(app, keystroke.key == "enter");
            return true;
        }
        "a" if command => {
            let order: Vec<Item> = app.grid.cells.iter().map(|c| c.want.item.clone()).collect();
            app.model.shelf.selection.select_all(&order);
            app.model.dirty |= dirty::CHROME;
            return true;
        }
        "pageup" | "pagedown" => {
            let page = app.grid.viewport();
            scroll_by(app, if keystroke.key == "pageup" { -page } else { page });
            return true;
        }
        key => match moved(key, current, count, &app.grid.layout) {
            Some(target) => target,
            None => return false,
        },
    };
    if let Some(index) = target {
        let before_current = app.model.shelf.selection.current().cloned();
        let target_item = app.grid.cells[index].want.item.clone();
        if m.shift {
            let order: Vec<Item> = app.grid.cells.iter().map(|c| c.want.item.clone()).collect();
            move_selection(&mut app.model.shelf.selection, &target_item, &order, true);
        } else {
            app.model.shelf.selection.select(&target_item);
        }
        app.model.dirty |= dirty::CHROME;
        if app.model.shelf.library.as_ref().is_some_and(|l| l.filter().active())
            && app.model.shelf.selection.current() != before_current.as_ref()
        {
            app.model.dirty |= dirty::STRIP;
        }
        if index < app.grid.layout.frames.len() {
            reveal(app, index);
        }
    }
    true
}

/// Where an arrow, Home or End takes the current photograph among `count`
/// shown (`None`: not such a key; `Some(None)`: nowhere to go).
fn moved(key: &str, current: Option<usize>, count: usize, layout: &SheetLayout) -> Option<Option<usize>> {
    let target = match key {
        "left" => current.map(|c| c.saturating_sub(1)),
        "right" => current.map(|c| (c + 1).min(count.saturating_sub(1))),
        "up" => current.and_then(|c| layout.vertical(c, -1)),
        "down" => current.and_then(|c| layout.vertical(c, 1)),
        "home" => (count > 0).then_some(0),
        "end" => count.checked_sub(1),
        _ => return None,
    };
    Some(target.filter(|&i| i < count))
}

/// An arrow's move: the photograph alone, or with Shift the range to it.
fn move_selection(selection: &mut Selection, item: &Item, order: &[Item], shift: bool) {
    if shift {
        selection.extend_to(item, order);
    } else {
        selection.select(item);
    }
}

/// The rubber band from `start` to `now` (sheet space): what was selected
/// when it began, and every photograph it touches.
fn band_select(selection: &mut Selection, layout: &SheetLayout, cells: &[Cell], start: (f64, f64), now: (f64, f64), base: &HashSet<Item>) {
    let band = Rect::spanning(start, now);
    let items: Vec<Item> = layout.indices_in(&band).into_iter().filter_map(|i| cells.get(i)).map(|c| c.want.item.clone()).collect();
    selection.band(&items, base);
}

// MARK: Painting

#[derive(Clone)]
struct CellPaint {
    rect: Rect,
    frame: FramePaint,
    opacity: f32,
    /// A flight's shares of the picture and the boxes.
    alpha: (f32, f32),
}

struct SheetPaint {
    /// The sheet's width: less than its bounds while the panel slides.
    width: f64,
    cells: Vec<CellPaint>,
    /// Pictures just out of view, handed over before they're scrolled to.
    ahead: Vec<Arc<Thumb>>,
    parts: Vec<Part>,
    /// What the stars, flags and versions beside the sentence take.
    marks: f32,
    /// What a folder without photographs says, in their place.
    empty: Option<(String, Option<String>)>,
    panel: Hsla,
    line: Hsla,
    size: f64,
    bar: (f32, bool),
    scroll: f64,
    content: f64,
    viewport: f64,
    band: Option<Rect>,
    inks: Inks,
    ground: Hsla,
    dim: Hsla,
    label: Hsla,
    track: Hsla,
    paper: Hsla,
    accent: Hsla,
    ui: SharedString,
    /// The sentence's serif 17, italic and upright (`serif_spec`).
    italic: (Font, f32),
    upright: (Font, f32),
    highlighter: Option<Hsla>,
    places: Rc<RefCell<Vec<(Rect, Act)>>>,
}

fn shape(window: &mut Window, text: &str, family: &SharedString, italic: bool, size_: f32, color: Hsla) -> gpui::ShapedLine {
    let font = Font { style: if italic { FontStyle::Italic } else { FontStyle::Normal }, weight: FontWeight::NORMAL, ..font(family.clone()) };
    let run = TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
    window.text_system().shape_line(SharedString::from(text.to_string()), px(size_), &[run], None)
}

fn shape_font(window: &mut Window, text: &str, (font, size_): &(Font, f32), color: Hsla) -> gpui::ShapedLine {
    let run = TextRun { len: text.len(), font: font.clone(), color, background_color: None, underline: None, strikethrough: None };
    window.text_system().shape_line(SharedString::from(text.to_string()), px(*size_), &[run], None)
}

/// Paints `line` with its baseline at `baseline`.
fn paint_text(window: &mut Window, cx: &mut App, line: &gpui::ShapedLine, x: f32, baseline: f32) {
    let (ascent, descent) = (f32::from(line.ascent), f32::from(line.descent));
    let _ = line.paint(point(px(x), px(baseline - ascent)), px(ascent + descent), gpui::TextAlign::Left, None, window, cx);
}

impl SheetPaint {
    fn paint(self, b: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let (ox, oy) = (f32::from(b.origin.x), f32::from(b.origin.y));
        let (w, h) = (self.width as f32, f32::from(b.size.height));
        window.paint_quad(fill(b, self.ground));
        let at = |r: &Rect| bounds(&Rect::new(r.x + ox as f64, r.y + oy as f64, r.w, r.h));
        let sheet = Bounds { origin: point(px(ox), px(oy + rules::SENTENCE as f32)), size: size(px(w), px(self.viewport as f32)) };
        window.with_content_mask(Some(ContentMask { bounds: sheet }), |window| {
            for c in &self.cells {
                if c.alpha.0 <= 0.0 {
                    continue;
                }
                let r = at(&c.rect);
                strip::paint_picture(window, c.frame.thumb.as_ref(), r, c.opacity, self.ground, self.inks.blank);
                strip::paint_marks(window, cx, &c.frame, r, &self.inks, &self.ui, false);
                if c.alpha.0 < 0.999 {
                    // Fading up (or out) over the sheet's ground.
                    let halo = Bounds { origin: point(r.origin.x - px(4.0), r.origin.y - px(4.0)), size: size(r.size.width + px(8.0), r.size.height + px(8.0)) };
                    window.paint_quad(fill(halo, self.ground.opacity(1.0 - c.alpha.0)));
                }
            }
            for thumb in &self.ahead {
                // Drawn where nothing shows: GPUI hands a picture over then.
                let away = Bounds { origin: point(px(-9.0), px(-9.0)), size: size(px(1.0), px(1.0)) };
                let _ = window.paint_image(away, away, Default::default(), thumb.image().clone(), 0, false);
            }
            // The boxes reach past their pictures, over the gaps and the
            // thumbnails beside them: all the pick boxes, then the selection's.
            for c in &self.cells {
                if c.frame.flag == Some(Flag::Pick) {
                    strip::paint_frame_box(window, &c.frame, at(&c.rect), BoxInk::Grid, self.inks.paper, c.alpha.1, self.inks.plain);
                }
            }
            for c in &self.cells {
                if c.frame.selected {
                    strip::paint_frame_box(window, &c.frame, at(&c.rect), BoxInk::Selection, self.inks.selection, c.alpha.1, self.inks.plain);
                }
            }
            if let Some(band) = &self.band {
                let r = at(&Rect::new(band.x, band.y + rules::SENTENCE - self.scroll, band.w, band.h));
                window.paint_quad(fill(r, self.paper.opacity(0.08)).border_widths(px(1.0)).border_color(self.paper.opacity(0.45)));
            }
        });
        // The overlay scroll bar.
        let (opacity, wide) = self.bar;
        if opacity > 0.0
            && let Some((y, length)) = rules::bar_knob(self.scroll, self.content, self.viewport)
        {
            let width = if wide { rules::BAR_WIDE } else { rules::BAR_WIDTH } as f32;
            let r = Bounds {
                origin: point(px(ox + w - rules::BAR_INSET as f32 - width), px(oy + rules::SENTENCE as f32 + y as f32)),
                size: size(px(width), px(length as f32)),
            };
            window.paint_quad(fill(r, self.paper.opacity(0.5 * opacity)).corner_radii(px(width / 2.0)));
        }
        let mut places = vec![];
        // The sentence (`SheetSentence`): serif 17 italic in dim, the filter's
        // words upright in paper over a track rule, or the pencil while
        // filtered, each with its ⌄; the × to clear.
        let baseline = oy + 29.0;
        let mut x = ox + 22.0;
        let room = (w - GUTTER - self.marks) as f64;
        let parts = rules::fit_sentence(self.parts, room, |part| {
            f32::from(match part {
                Part::Words(words) => shape_font(window, words, &self.italic, self.dim).width,
                Part::Folder(name) => shape_font(window, name, &self.upright, self.paper).width,
                Part::Filter { word, .. } | Part::Order(word) => shape_font(window, word, &self.upright, self.paper).width + px(11.0),
                Part::Clear => px(GUTTER),
            }) as f64
        });
        for part in &parts {
            match part {
                Part::Words(words) => {
                    let line = shape_font(window, words, &self.italic, self.dim);
                    paint_text(window, cx, &line, x, baseline);
                    x += f32::from(line.width);
                }
                Part::Filter { word, .. } | Part::Order(word) => {
                    let on = matches!(part, Part::Filter { on: true, .. });
                    let act = if matches!(part, Part::Order(_)) { Act::Order } else { Act::Filter };
                    let line = shape_font(window, word, &self.upright, self.paper);
                    let tw = f32::from(line.width);
                    let descent = f32::from(line.descent);
                    if on {
                        // 5 tall, its foot 5 under the word's box.
                        let r = Bounds { origin: point(px(x), px(baseline + descent)), size: size(px(tw), px(5.0)) };
                        match self.highlighter {
                            Some(ink) => paint_highlighter(window, r, self.inks.plain, 5.0, ink),
                            None => paint_pencil(window, r, self.inks.plain, negs_marks::PENCIL_WIDTH as f32, self.accent),
                        }
                    } else {
                        window.paint_quad(fill(Bounds { origin: point(px(x), px(baseline + descent + 2.0)), size: size(px(tw), px(1.0)) }, self.track));
                    }
                    paint_text(window, cx, &line, x, baseline);
                    // The ⌄ (UI 12, dim, 4 after the word, raised 2), drawn:
                    // 7 × 3.5.
                    let (cx_, cy) = (x + tw + 4.0 + 3.5, baseline - 3.5);
                    paint_icon(window, Icon::Chevron, point(px(cx_), px(cy)), self.dim);
                    places.push((Rect::new((x - ox) as f64 - 4.0, 0.0, tw as f64 + 20.0, rules::SENTENCE), act));
                    x += tw + 11.0;
                }
                Part::Folder(name) => {
                    let line = shape_font(window, name, &self.upright, self.paper);
                    let (tw, descent) = (f32::from(line.width), f32::from(line.descent));
                    window.paint_quad(fill(Bounds { origin: point(px(x), px(baseline + descent + 2.0)), size: size(px(tw), px(1.0)) }, self.track));
                    paint_text(window, cx, &line, x, baseline);
                    places.push((Rect::new((x - ox) as f64 - 2.0, 0.0, tw as f64 + 4.0, rules::SENTENCE), Act::Folders));
                    x += tw;
                }
                Part::Clear => {
                    let side = scale::ROW_LABEL;
                    let centre = point(px(x + side), px(oy + rules::SENTENCE as f32 / 2.));
                    let frame = Bounds::centered_at(centre, size(px(side), px(side)));
                    crate::marks_gpui::paint_cross(window, frame, "Clear", self.dim, false);
                    places.push((Rect::new((x - ox) as f64, 0.0, GUTTER as f64, rules::SENTENCE), Act::Clear));
                    x += GUTTER;
                }
            }
        }
        if let Some((first, second)) = &self.empty {
            let middle = oy + rules::SENTENCE as f32 + self.viewport as f32 * 0.4;
            let mut line = |text: &str, y: f32, color: Hsla| {
                let text = &rules::fit_words(text, self.width - 36.0, |t| f32::from(shape(window, t, &self.ui, false, 13.0, color).width) as f64);
                let shaped = shape(window, text, &self.ui, false, 13.0, color);
                paint_text(window, cx, &shaped, ox + ((w - f32::from(shaped.width)) / 2.0).max(18.0).round(), y);
            };
            line(first, middle, self.label);
            if let Some(second) = second {
                line(second, middle + 20.0, self.dim);
            }
        }
        // The GPUI controls occupy the rest of this same row (`filter_bar`).
        let foot_y = oy + h - TOOLBAR_HEIGHT;
        let foot_base = foot_y + (TOOLBAR_HEIGHT / 2. + scale::STATUS * 0.36).round();
        let origin = point(px(ox), px(foot_y));
        window.paint_quad(fill(Bounds { origin, size: size(b.size.width, px(TOOLBAR_HEIGHT)) }, self.panel));
        window.paint_quad(fill(Bounds { origin, size: size(b.size.width, px(1.)) }, self.line));
        let slider_x = (w - GUTTER) as f64 - SLIDER;
        // The track inside the slider's 5 each side, so the knob never clips.
        let track = Rect::new(slider_x + 5.0, (foot_y - oy + TOOLBAR_HEIGHT / 2.0).round() as f64 - 0.5, SLIDER - 10.0, 1.0);
        window.paint_quad(fill(at(&track), self.track));
        let knob = (ox as f64 + track.x + track.w * rules::size_fraction(self.size)) as f32;
        let ky = oy + track.y as f32 + 0.5;
        let kb = Bounds { origin: point(px(knob - 4.5), px(ky - 4.5)), size: size(px(9.0), px(9.0)) };
        window.paint_quad(gpui::quad(kb, px(4.5), self.ground, px(1.5), self.label, Default::default()));
        let label = shape(window, "Size", &self.ui, false, scale::STATUS, self.dim);
        paint_text(window, cx, &label, ox + slider_x as f32 - 14.0 - f32::from(label.width), foot_base);
        places.push((Rect::new(track.x - 6.0, (foot_y - oy) as f64, track.w + 12.0, TOOLBAR_HEIGHT as f64), Act::Size));
        *self.places.borrow_mut() = places;
    }
}

/// Hands the graphics card `UPLOAD_BYTES` of new pictures a frame, so that
/// scrolling onto several rows of them never holds a frame up: those in view
/// first, then the margin's, then (returned) those up to a view away. The rest
/// of `cells` show what's there already until their turn, in the next frames.
fn ration(grid: &GridState, thumbs: &Thumbs, size: ThumbSize, range: std::ops::Range<usize>, cells: &mut [CellPaint], window: &mut Window) -> Vec<Arc<Thumb>> {
    let mut left = rules::UPLOAD_BYTES as isize;
    let mut goes = |thumb: &Thumb| {
        if !thumb.sent() && left > 0 {
            left -= thumb.bytes() as isize;
            thumb.mark_sent();
        }
        thumb.sent()
    };
    let mut waiting = false;
    let shown = grid.on_screen();
    for in_view in [true, false] {
        for (i, cell) in range.clone().zip(cells.iter_mut()).filter(|(i, _)| shown.contains(i) == in_view) {
            let Some(thumb) = &cell.frame.thumb else { continue };
            // A stand-in is too small to count.
            if thumb.width.max(thumb.height) <= rules::STAND_IN_LONG_SIDE || goes(thumb) {
                continue;
            }
            waiting = true;
            let meanwhile = thumbs.meanwhile(&grid.cells[i].want);
            // Late rather than grey.
            if meanwhile.is_some() || !in_view {
                cell.frame.thumb = meanwhile;
            }
        }
    }
    let mut ahead = vec![];
    if !waiting && !range.is_empty() {
        let reach = grid.viewport();
        let far = grid.layout.indices(grid.scroll - reach, grid.scroll + 2.0 * reach);
        let (before, after) = ((far.start..range.start).rev(), range.end..far.end.max(range.end));
        for i in after.chain(before) {
            let Some(thumb) = thumbs.picture(&grid.cells[i].want, size).filter(|t| !t.sent()) else { continue };
            if !goes(&thumb) {
                waiting = true;
                break;
            }
            ahead.push(thumb);
        }
    }
    if waiting {
        window.request_animation_frame();
    }
    ahead
}

pub fn render_grid(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !app.grid.shown {
        return None;
    }
    let vp = window.viewport_size();
    let win = (f32::from(vp.width) as f64, f32::from(vp.height) as f64);
    let scale = window.scale_factor() as f64;
    if app.grid.window != win || app.grid.scale != scale {
        app.grid.window = win;
        app.grid.scale = scale;
        relayout(app);
        if app.grid.needs_centre && app.grid.width() > 0.0 {
            app.grid.centre_open();
        }
        request(app);
    }
    step_flight(app, window);
    if !app.grid.shown {
        return None;
    }
    if app.grid.list_dirty || (app.model.dirty & dirty::STRIP) != 0 || app.grid.layout.frames.len() != app.grid.cells.len() {
        sync(app);
        if !app.grid.shown {
            return None;
        }
    } else if app.grid.ratio_synced != app.thumbs.ratio_revision {
        relayout_and_request(app);
    } else if app.grid.request_synced != app.thumbs.request_revision {
        request(app);
    }
    step_scroll(app, window, cx);
    if let Some((_, since)) = app.grid.slide {
        if since.elapsed().as_secs_f64() * 1000.0 / slow() < rules::PANEL_MS {
            window.request_animation_frame();
        } else {
            app.grid.slide = None;
        }
    }
    let left = app.grid.left();
    let beside = app.grid.width();
    // The column, at the sheet's left edge, its right edge against it.
    let panel_width = if left > 0.0 { rules::panel_width(true, app.model.prefs.folders_width, win.0) } else { 0.0 };
    let panel = (panel_width > 0.0).then(|| crate::library_view::column(app, panel_width, (win.1 - TOP).max(0.0), window, cx));
    let inks = Inks::of(&app.theme);
    let theme = app.theme.clone();
    let model = &app.model;
    let filter = model.library_filter();
    // An empty folder over the library shows none of it.
    let total = if model.browsing() { 0 } else { model.shelf.library.as_ref().map_or(0, |l| l.item_count()) };
    // The Library's photographs come from several.
    let folder = model.browsed().map(|b| b.folder.clone()).or_else(|| model.shelf.library.as_ref().and_then(|l| l.folder()).map(Path::to_path_buf));
    let folder_name = folder.as_deref().map(negs_app::folder_tree::folder_name);
    let NegsApp { grid, thumbs, sprites, folders, .. } = app;
    let e = grid.flight.as_ref().map(|f| f.elapsed());
    let viewport = grid.viewport();
    let thumb_size = ThumbSize::for_rows(model.prefs.grid_size, scale.max(1.0));
    let range = if grid.layout.frames.len() == grid.cells.len() {
        grid.layout.indices(grid.scroll - rules::GRID_MARGIN, grid.scroll + viewport + rules::GRID_MARGIN)
    } else {
        0..0
    };
    thumbs.age_stand_ins();
    let painted = range.clone();
    let mut cells: Vec<CellPaint> = range
        .clone()
        .map(|i| {
            let f = grid.layout.frames[i];
            let cell = &grid.cells[i];
            let is_selected = model.shelf.selection.contains(&cell.want.item);
            let frame = FramePaint::of(cell, thumbs, thumb_size, is_selected).with_sprites(sprites, f.w as f32, f.h as f32, scale as f32, &inks, true);
            let rejected = cell.summary.flag == Some(Flag::Reject);
            let alpha = match (&grid.flight, e) {
                (Some(flight), Some(e)) => flight.cell_alpha(i, e),
                _ => (1.0, 1.0),
            };
            CellPaint {
                rect: Rect::new(f.x, rules::SENTENCE + f.y - grid.scroll, f.w, f.h),
                frame,
                opacity: if rejected { rules::reject_opacity(false, false) as f32 } else { 1.0 },
                alpha,
            }
        })
        .collect();
    let ahead = if grid.flight.is_none() { ration(grid, thumbs, thumb_size, range, &mut cells, window) } else { vec![] };
    if crate::bench::counting() {
        let on_screen = grid.on_screen();
        crate::bench::note_pictures(painted.zip(&cells).filter(|(i, _)| on_screen.contains(i)).map(|(i, c)| (i, c.frame.thumb.as_ref().map(|t| t.width.max(t.height)))));
    }
    let paint = SheetPaint {
        cells,
        ahead,
        width: beside,
        // Not while it flies: the photographs may still be on their way.
        empty: match (&grid.flight, model.browsed(), &folder) {
            (None, Some(b), _) => Some(rules::empty_folder(&negs_app::folder_tree::folder_name(&b.folder), b.folders)),
            (None, None, Some(folder)) if total == 0 => Some(rules::empty_folder(&negs_app::folder_tree::folder_name(folder), folders.held(folder))),
            _ => None,
        },
        marks: crate::library_view::rating_bar_width(model),
        parts: rules::sentence(&filter, model.library_order(), grid.cells.len(), total, folder_name.as_deref()),
        panel: theme.panel,
        line: theme.line,
        size: model.prefs.grid_size,
        bar: grid.bar_look(),
        scroll: grid.scroll,
        content: grid.layout.height,
        viewport,
        band: grid.dragging.as_ref().map(|(a, b, _)| Rect::spanning(*a, *b)),
        inks,
        ground: theme.grid,
        dim: theme.dim,
        label: theme.label,
        track: theme.track,
        paper: theme.paper,
        accent: theme.accent,
        ui: theme.ui_family.clone(),
        italic: theme.serif_spec(17.0, 400.0, true),
        upright: theme.serif_spec(17.0, 400.0, false),
        highlighter: theme.tokens.highlighter.then_some(theme.highlighter_ink),
        places: grid.places.clone(),
    };

    let (w, h) = win;
    let oh = (h - TOP).max(0.0);
    let (mask, sheet_alpha) = match (&grid.flight, e) {
        (Some(f), Some(e)) => (f.mask(e), f.sheet_alpha(e)),
        _ => (Rect::new(0.0, TOP, w, oh), 1.0),
    };
    let (mx, my) = (mask.x, mask.y - TOP);
    let sheet = div()
        .absolute()
        .left(px((left - mx) as f32))
        .top(px(-my as f32))
        // Its ground reaches the window's right edge while the panel slides.
        .w(px(beside.max(w - left) as f32))
        .h(px(oh as f32))
        .opacity(sheet_alpha)
        .child(canvas(|_, _, _| {}, move |b, _, window, cx| paint.paint(b, window, cx)).size_full());
    let mut masked = div().absolute().left(px(mx as f32)).top(px(my as f32)).w(px(mask.w as f32)).h(px(mask.h.max(0.0) as f32)).overflow_hidden().child(sheet);
    // Part of the sheet: it opens and folds under the same mask, the flying
    // thumbnails over it.
    if let Some(panel) = panel {
        masked = masked.child(div().absolute().left(px((left - panel_width - mx) as f32)).top(px(-my as f32)).opacity(sheet_alpha).child(panel));
        // Its edge drags.
        masked = masked.child(
            div()
                .id("folders-grip")
                .absolute()
                .left(px((left - 4.0 - mx) as f32))
                .top(px(-my as f32))
                .w(px(8.0))
                .h(px(oh as f32))
                .cursor_col_resize()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |app, event: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if app.grid.covers() {
                            app.close_menu();
                            app.folders.resizing = Some((xy(event.position).0, panel_width));
                        }
                    }),
                ),
        );
    }
    if let (Some(flight), Some(e)) = (&grid.flight, e) {
        for flyer in &flight.flyers {
            let Some((r, opacity)) = flight.flyer_at(flyer, e) else { continue };
            let thumb = flyer.thumb.clone();
            masked = masked.child(
                div()
                    .absolute()
                    .left(px((r.x - mask.x) as f32))
                    .top(px((r.y - mask.y) as f32))
                    .w(px(r.w as f32))
                    .h(px(r.h as f32))
                    .opacity(opacity)
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |b, _, window, _| {
                                window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                                    let _ = window.paint_image(cover_bounds(b, thumb.width, thumb.height), cover_bounds(b, thumb.width, thumb.height), Default::default(), thumb.image().clone(), 0, false);
                                });
                            },
                        )
                        .size_full(),
                    ),
            );
        }
    }

    let lifted = match (&grid.flight, e) {
        (Some(flight), Some(e)) => flight.canvas_flyer.as_ref().and_then(|f| flight.flyer_at(f, e).map(|(r, o)| (r, o, f.thumb.clone()))),
        _ => None,
    };
    let lifted = lifted.map(|(r, opacity, thumb)| {
        div()
            .absolute()
            .left(px(r.x as f32))
            .top(px((r.y - TOP) as f32))
            .w(px(r.w as f32))
            .h(px(r.h as f32))
            .opacity(opacity)
            .child(
                canvas(
                    |_, _, _| {},
                    move |b, _, window, _| {
                        window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                            let _ = window.paint_image(cover_bounds(b, thumb.width, thumb.height), cover_bounds(b, thumb.width, thumb.height), Default::default(), thumb.image().clone(), 0, false);
                        });
                    },
                )
                .size_full(),
            )
    });

    Some(
        div()
            .id("contact-sheet")
            .absolute()
            .left(px(0.0))
            .top(px(TOP as f32))
            .w(px(w as f32))
            .h(px(oh as f32))
            .overflow_hidden()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(mouse_down))
            .when(app.grid.on_badge, |d| d.cursor_pointer())
            .on_mouse_down(MouseButton::Right, cx.listener(right_down))
            .on_mouse_move(cx.listener(mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(mouse_up))
            .on_scroll(cx.listener(scroll_wheel))
            .on_drop(cx.listener(|app, paths: &gpui::ExternalPaths, _, cx| {
                if app.model.prefs.use_library {
                    crate::library_view::import(app, paths.paths().to_vec(), cx);
                } else {
                    app.open_dropped_paths(paths.paths(), cx);
                }
            }))
            .child(masked)
            .children(lifted)
            .into_any_element(),
    )
}

// MARK: Pointer

fn xy(p: gpui::Point<Pixels>) -> (f64, f64) {
    (f32::from(p.x) as f64, f32::from(p.y) as f64)
}

fn mouse_down(app: &mut NegsApp, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) {
    app.close_menu();
    window.focus(&app.focus_handle.clone(), cx);
    if app.grid.flight.is_some() {
        return;
    }
    let (x, y) = xy(event.position);
    let grid = &mut app.grid;
    if grid.on_bar(x, y) {
        // The knob drags; above or below it pages.
        let Some((top, length)) = grid.knob() else { return };
        if y >= top && y < top + length {
            grid.bar_drag = Some(y - top);
            grid.glide = None;
        } else {
            let page = grid.viewport();
            scroll_by(app, if y < top { -page } else { page });
        }
        return cx.notify();
    }
    // The folder panel takes its own; this is what it lets through.
    if x < grid.left() {
        return;
    }
    match grid.act_at(x, y) {
        Some(Act::Filter) => return app.open_filter_menu(event.position, cx),
        Some(Act::Order) => return app.open_order_menu(event.position, cx),
        Some(Act::Clear) => {
            app.model.set_library_filter(Filter::default());
            app.after_model_update(cx);
            return cx.notify();
        }
        Some(Act::Size) => {
            grid.sliding = true;
            slide(app, x);
            return cx.notify();
        }
        Some(Act::Folders) => return crate::folders::toggle(app, window, cx),
        None => {}
    }
    if let Some((index, half)) = grid.badge_at(x, y).filter(|_| !event.modifiers.modified()) {
        let item = grid.cells[index].want.item.clone();
        app.model.pick_version(&item, half);
        app.after_model_update(cx);
        return cx.notify();
    }
    match grid.cell_at(x, y) {
        Some(index) => {
            let item = grid.cells[index].want.item.clone();
            if event.click_count >= 2 {
                app.model.shelf.selection.select(&item);
                crate::loupe::show(app);
            } else {
                let want = &grid.cells[index].want;
                let thumb = app.thumbs.shown(want, ThumbSize::Strip).or_else(|| app.thumbs.shown(want, ThumbSize::for_rows(app.model.prefs.grid_size, 1.0)));
                // A press on the selection clicks on release: it may drag.
                if crate::drag::press(app, &item, (x, y), event.modifiers, thumb) {
                    strip::click(&mut app.model, &item, &event.modifiers, false);
                }
            }
        }
        None if y - TOP >= rules::SENTENCE && y - TOP < rules::SENTENCE + grid.viewport() => {
            // A band from the gaps: ⌘/Ctrl adds to what's selected.
            let sheet = (x - grid.left(), y - TOP - rules::SENTENCE + grid.scroll);
            let adding = if cfg!(target_os = "macos") { event.modifiers.platform } else { event.modifiers.control };
            let base = if adding { app.model.shelf.selection.selected().clone() } else { HashSet::new() };
            grid.dragging = Some((sheet, sheet, base));
            if !adding {
                app.model.shelf.selection.deselect_all();
                app.model.dirty |= dirty::CHROME;
            }
        }
        None => {}
    }
    app.after_model_update(cx);
    cx.notify();
}

fn right_down(app: &mut NegsApp, event: &MouseDownEvent, _window: &mut Window, cx: &mut Context<NegsApp>) {
    if app.grid.flight.is_some() {
        return;
    }
    let (x, y) = xy(event.position);
    let Some(index) = app.grid.cell_at(x, y) else { return };
    let item = app.grid.cells[index].want.item.clone();
    app.open_library_menu(item, event.position, cx);
}

/// A quarter turn of the selection. Those in view turn at once, the rest
/// once they're developed.
pub fn rotate(app: &mut NegsApp, clockwise: bool, cx: &mut Context<NegsApp>) {
    if !app.model.can_change_library() {
        return;
    }
    let targets: HashSet<Item> = app.model.rating_targets().into_iter().collect();
    let current = app.model.shelf.selection.current();
    let shown: Vec<_> = app.grid.on_screen().filter_map(|i| app.grid.cells.get(i)).filter(|c| targets.contains(&c.want.item))
        .chain(app.grid.cells.iter().filter(|c| Some(&c.want.item) == current && targets.contains(&c.want.item)))
        .filter_map(|c| Some((c.want.item.clone(), app.thumbs.shown(&c.want, ThumbSize::Large)?)))
        .collect();
    app.model.rotate_photos(clockwise);
    for (item, was) in shown {
        let want = crate::thumbs::want(&app.model, &item, crate::thumbs::unedited_look(&app.model, &item.photo));
        app.thumbs.rotated(&want, &was, clockwise);
    }
    app.after_model_update(cx);
    cx.notify();
}

fn mouse_move(app: &mut NegsApp, event: &MouseMoveEvent, _window: &mut Window, cx: &mut Context<NegsApp>) {
    let (x, y) = xy(event.position);
    let grid = &mut app.grid;
    if grid.flight.is_some() {
        return;
    }
    if app.folders.resizing.is_some() {
        if event.pressed_button == Some(MouseButton::Left) {
            crate::folders::resize(app, x);
        } else {
            crate::folders::end_resize(app);
        }
        return cx.notify();
    }
    if grid.sliding {
        slide(app, x);
        return cx.notify();
    }
    if let Some(grab) = grid.bar_drag {
        let viewport = grid.viewport();
        grid.scroll = rules::bar_scroll(y - TOP - rules::SENTENCE - grab, grid.layout.height, viewport);
        grid.clamp();
        grid.scrolled_at = Some(Instant::now());
        request(app);
        return cx.notify();
    }
    let hover = grid.dragging.is_none() && grid.on_bar(x, y);
    if hover != grid.bar_hover {
        grid.bar_hover = hover;
        // It fades a second after the pointer leaves.
        grid.scrolled_at = Some(Instant::now());
        cx.notify();
    }
    let on_badge = grid.dragging.is_none() && !hover && grid.badge_at(x, y).is_some();
    if on_badge != grid.on_badge {
        grid.on_badge = on_badge;
        cx.notify();
    }
    let Some((start, _, base)) = grid.dragging.take() else { return crate::drag::moved(app, event, cx) };
    let now = (x - grid.left(), y - TOP - rules::SENTENCE + grid.scroll);
    band_select(&mut app.model.shelf.selection, &grid.layout, &grid.cells, start, now, &base);
    app.model.dirty |= dirty::CHROME;
    app.grid.dragging = Some((start, now, base));
    cx.notify();
}

fn mouse_up(app: &mut NegsApp, event: &MouseUpEvent, _window: &mut Window, cx: &mut Context<NegsApp>) {
    if crate::folders::end_resize(app) {
        return cx.notify();
    }
    crate::drag::release(app, cx);
    let grid = &mut app.grid;
    let was = grid.dragging.take().is_some() | std::mem::take(&mut grid.sliding);
    if grid.bar_drag.take().is_some() {
        let (x, y) = xy(event.position);
        grid.bar_hover = grid.on_bar(x, y);
        grid.scrolled_at = Some(Instant::now());
        return cx.notify();
    }
    if was {
        app.after_model_update(cx);
        cx.notify();
    }
}

fn scroll_wheel(app: &mut NegsApp, event: &ScrollEvent, _window: &mut Window, cx: &mut Context<NegsApp>) {
    if app.grid.flight.is_some() {
        return;
    }
    let sizing = if cfg!(target_os = "macos") { event.modifiers.platform } else { event.modifiers.control };
    let (dy, notch) = match event.delta {
        ScrollDelta::Pixels(p) => (f32::from(p.y) as f64, false),
        ScrollDelta::Lines(l) => (l.y as f64, true),
    };
    if sizing {
        let notches = if notch { dy } else { dy / 50.0 };
        set_size(app, app.model.prefs.grid_size + rules::GRID_SIZE_STEP * notches);
    } else if notch {
        wheel(app, -dy * rules::WHEEL_STEP, true);
    } else {
        wheel(app, -dy, false);
    }
    cx.notify();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flight(opening: bool) -> Flight {
        let thumb = Arc::new(Thumb::blank_for_tests(30, 20));
        let mut cells = HashMap::new();
        cells.insert(0, (true, 0.0));
        cells.insert(1, (true, 32.0));
        cells.insert(2, (false, 16.0));
        let band = Rect::new(0.0, 700.0, 900.0, 186.0);
        let reach = Rect::new(0.0, -150.0, 1200.0, 1050.0);
        let flyers = vec![
            Flyer { index: 0, thumb: thumb.clone(), from: Rect::new(10.0, 706.0, 210.0, 140.0), to: Rect::new(16.0, 112.0, 264.0, 176.0), opacity: (1.0, 1.0), delay: 0.0 },
            Flyer { index: 1, thumb, from: Rect::new(226.0, 706.0, 210.0, 140.0), to: Rect::new(286.0, 112.0, 264.0, 176.0), opacity: (rules::STRIP_DIM as f32, 1.0), delay: 32.0 },
        ];
        Flight { opening, started: Instant::now(), band, reach, flyers, canvas_flyer: None, cells, end: if opening { 32.0 + DURATION + 20.0 } else { DURATION }, frozen: None }
    }

    fn roll(n: usize) -> (Vec<Item>, Vec<Cell>) {
        let items: Vec<Item> = (0..n).map(|i| Item::photo(format!("/roll/DSC_{i:04}.NEF"))).collect();
        let cells = items
            .iter()
            .map(|item| Cell { want: Want { item: item.clone(), key: None, loose: None }, name: String::new(), summary: Default::default(), open: false, pair: false, version: None, lone: None })
            .collect();
        (items, cells)
    }

    #[test]
    fn a_click_in_the_scrolled_grid_accounts_for_the_library_sidebar() {
        // Include the minimum window and both sides of the filter bar's wrap point.
        for width in [640., 870., 871., 960., 1400.] {
            let mut grid = GridState { window: (width, 720.), panel: rules::PANEL_DEFAULT, ..Default::default() };
            grid.layout = SheetLayout::new(&[1.5; 40], grid.width(), 130.);
            grid.set_scroll(180.);
            let filter_y = TOP + rules::SENTENCE + grid.viewport();
            assert!(grid.cell_at(grid.left() + rules::GRID_SIDE + 10., filter_y + 1.).is_none());
            for i in grid.on_screen() {
                let frame = grid.cell_in_window(i);
                assert!(frame.x >= grid.left());
                let centre = gpui::point(px((frame.x + frame.w / 2.) as f32), px((frame.y + frame.h / 2.) as f32));
                let (x, y) = xy(centre);
                if grid.viewport_rect().contains(frame.x + frame.w / 2., y) {
                    assert_eq!(grid.cell_at(x, y), Some(i));
                }
            }
        }
    }

    #[test]
    fn arrows_home_and_end_walk_the_sheet() {
        // Ten 3:2 frames, four to a row at this width.
        let layout = SheetLayout::new(&[1.5; 10], 4.0 * 264.0 + 3.0 * 24.0 + 2.0 * rules::GRID_SIDE, 176.0);
        let per_row = layout.vertical(0, 1).expect("a second row");
        assert!(per_row > 1);
        assert_eq!(moved("right", Some(0), 10, &layout), Some(Some(1)));
        assert_eq!(moved("right", Some(9), 10, &layout), Some(Some(9)), "stops at the last");
        assert_eq!(moved("left", Some(0), 10, &layout), Some(Some(0)), "stops at the first");
        assert_eq!(moved("down", Some(1), 10, &layout), Some(Some(1 + per_row)));
        assert_eq!(moved("up", Some(1 + per_row), 10, &layout), Some(Some(1)));
        assert_eq!(moved("up", Some(1), 10, &layout), Some(None), "nothing above the first row");
        assert_eq!(moved("home", Some(5), 10, &layout), Some(Some(0)));
        assert_eq!(moved("end", None, 10, &layout), Some(Some(9)));
        assert_eq!(moved("end", None, 0, &layout), Some(None), "an empty sheet");
        assert_eq!(moved("right", None, 10, &layout), Some(None), "nothing current");
        assert_eq!(moved("x", Some(0), 10, &layout), None, "not a move: the app's binding");
    }

    #[test]
    fn shift_arrows_grow_a_range_from_the_anchor() {
        let (items, _) = roll(6);
        let mut selection = Selection::default();
        move_selection(&mut selection, &items[2], &items, false);
        move_selection(&mut selection, &items[3], &items, true);
        move_selection(&mut selection, &items[4], &items, true);
        assert_eq!(selection.selected().len(), 3);
        assert_eq!(selection.current(), Some(&items[2]), "Shift moves the range, not the current one");
        move_selection(&mut selection, &items[1], &items, true);
        assert_eq!(selection.selected(), &HashSet::from([items[1].clone(), items[2].clone()]), "back past the anchor: the range turns");
        move_selection(&mut selection, &items[5], &items, false);
        assert_eq!(selection.selected(), &HashSet::from([items[5].clone()]));
    }

    #[test]
    fn the_rubber_band_adds_what_it_touches_to_what_was_selected() {
        let (items, cells) = roll(8);
        let layout = SheetLayout::new(&[1.5; 8], 4.0 * 264.0 + 3.0 * 24.0 + 2.0 * rules::GRID_SIDE, 176.0);
        let mut selection = Selection::default();
        selection.select(&items[7]);
        let base = selection.selected().clone();
        // Across the first row's first two frames, from left of the sheet.
        let a = &layout.frames[0];
        let b = &layout.frames[1];
        let start = (a.x - 4.0, a.y - 4.0);
        band_select(&mut selection, &layout, &cells, start, (b.x + 2.0, b.y + 2.0), &base);
        assert_eq!(selection.selected(), &HashSet::from([items[0].clone(), items[1].clone(), items[7].clone()]));
        // Dragged back: only what it touches now.
        band_select(&mut selection, &layout, &cells, start, (a.x + 2.0, a.y + 2.0), &base);
        assert_eq!(selection.selected(), &HashSet::from([items[0].clone(), items[7].clone()]));
        assert_eq!(selection.current(), Some(&items[7]), "the current one stays");
        // Between the rows' frames: nothing but the base.
        band_select(&mut selection, &layout, &cells, start, (a.x - 1.0, a.y - 1.0), &base);
        assert_eq!(selection.selected(), &base);
    }

    #[test]
    fn the_mask_grows_from_the_band_to_past_the_window_top() {
        let f = flight(true);
        assert_eq!(f.mask(0.0), f.band);
        assert_eq!(f.mask(DURATION), f.reach);
        let mid = f.mask(DURATION / 2.0);
        assert!(mid.y < f.band.y && mid.y > f.reach.y);
        // The curve is mostly there by a third of the way.
        let third = f.mask(DURATION / 3.0);
        assert!((third.y - f.reach.y) / (f.band.y - f.reach.y) < 0.3, "{third:?}");
        let fold = flight(false);
        assert_eq!(fold.mask(0.0), fold.reach);
        assert_eq!(fold.mask(DURATION), fold.band);
    }

    #[test]
    fn flyers_stagger_hold_their_start_and_land_on_their_cells() {
        let f = flight(true);
        let (r, o) = f.flyer_at(&f.flyers[1], 10.0).expect("waiting to start");
        assert_eq!(r, f.flyers[1].from, "a staggered flyer holds its start");
        assert!((o - rules::STRIP_DIM as f32).abs() < 1e-6, "it leaves the strip dimmed as the strip shows it");
        let (r, o) = f.flyer_at(&f.flyers[1], 32.0 + DURATION - 1.0).unwrap();
        assert!((r.x - f.flyers[1].to.x).abs() < 1.0 && (o - 1.0).abs() < 0.01);
        assert!(f.flyer_at(&f.flyers[1], 32.0 + DURATION).is_none(), "landed: the cell shows");
        // The carried cell waits hidden under it, its boxes fading in as it lands.
        assert_eq!(f.cell_alpha(1, 32.0 + DURATION - 1.0).0, 0.0);
        assert_eq!(f.cell_alpha(1, 32.0 + DURATION).0, 1.0);
        assert_eq!(f.cell_alpha(1, 32.0 + DURATION * 0.3).1, 0.0);
        assert!(f.cell_alpha(1, 32.0 + DURATION * 0.8).1 > 0.5);
        // The others fade up once the sheet is mostly open; the rest show.
        assert_eq!(f.cell_alpha(2, 100.0), (0.0, 0.0));
        assert!(f.cell_alpha(2, 16.0 + DURATION * 0.9).0 > 0.99);
        assert_eq!(f.cell_alpha(7, 0.0), (1.0, 1.0));
        assert!(!f.done(DURATION) && f.done(32.0 + DURATION + 20.0));
    }

    #[test]
    fn a_fold_fades_off_the_strip_without_brightening_the_frames() {
        let mut f = flight(false);
        for fl in &mut f.flyers {
            std::mem::swap(&mut fl.from, &mut fl.to);
            fl.opacity = (1.0, fl.opacity.0);
            fl.delay = 0.0;
        }
        assert_eq!(f.sheet_alpha(DURATION - FOLD_FADE - 1.0), 1.0);
        assert!((f.sheet_alpha(DURATION - FOLD_FADE / 2.0) - 0.5).abs() < 1e-3);
        assert_eq!(f.sheet_alpha(DURATION), 0.0);
        // The dimmed one's flyer (at a) over its frame, which shows `op`
        // through the fading sheet (at 1 - u): together `op` all the way.
        let op = rules::STRIP_DIM as f32;
        for step in 0..=10 {
            let u = step as f32 / 10.0;
            let e = DURATION - FOLD_FADE + u as f64 * FOLD_FADE;
            let (_, a) = f.flyer_at(&f.flyers[1], e).unwrap();
            let total = a + (1.0 - a) * op * u;
            assert!((total - op).abs() < 1e-4, "u {u}: {total}");
        }
        // Non-carried cells and the carried ones' boxes fade out early.
        assert!(f.cell_alpha(2, DURATION * 0.4).0 < 0.01);
        assert_eq!(f.cell_alpha(0, 0.0).0, 0.0);
        assert!(f.cell_alpha(0, 0.0).1 > 0.99);
        assert!(f.done(DURATION));
    }

    #[test]
    fn a_scroll_has_a_direction_until_it_has_been_still_a_while() {
        let mut grid = GridState::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert_eq!(grid.scrolling_way(at(0)), 0, "opened, not scrolled");
        grid.scroll = 400.0;
        assert_eq!(grid.scrolling_way(at(10)), 1);
        grid.scroll = 300.0;
        assert_eq!(grid.scrolling_way(at(20)), -1);
        assert_eq!(grid.scrolling_way(at(100)), -1, "thumbnails arriving mid-scroll keep it");
        assert_eq!(grid.scrolling_way(at(400)), 0);
    }

    #[test]
    fn relayout_shifts_active_wheel_glide_instead_of_pulling_backward() {
        let (_, cells) = roll(80);
        let width = 1200.0;
        let height = 900.0;
        let mut grid = GridState {
            shown: true,
            window: (width, height),
            scale: 2.0,
            cells,
            ..Default::default()
        };
        let initial_ratios = vec![1.5; 80];
        let initial_layout = SheetLayout::new(&initial_ratios, width, rules::GRID_DEFAULT);
        assert!(grid.apply_layout(initial_layout, None, 1));
        grid.scroll = 1200.0;
        grid.clamp();
        let start_scroll = grid.scroll;
        // User scrolls down by one wheel notch (+100 DIP).
        let now = Instant::now();
        grid.glide = Some(start_scroll + rules::WHEEL_STEP);
        grid.ticked = Some(now - Duration::from_millis(16));

        // Photos above the viewport turn out to be wide panoramas (3:1), adding rows
        // above the anchor so `keep_anchor` shifts `scroll` down by > 100 DIP.
        let mut updated_ratios = initial_ratios;
        for r in updated_ratios.iter_mut().take(20) {
            *r = 3.0;
        }
        let updated_layout = SheetLayout::new(&updated_ratios, width, rules::GRID_DEFAULT);
        assert!(grid.apply_layout(updated_layout, None, 2));
        assert!(grid.scroll > start_scroll + rules::WHEEL_STEP, "relayout shifted scroll past the old glide target");

        // The glide target shifted with `scroll`, so the next frame continues downward
        // instead of pulling the viewport backward.
        let scroll_after_relayout = grid.scroll;
        let (gliding, moved) = grid.step_glide(now);
        assert!(gliding && moved);
        assert!(
            grid.scroll > scroll_after_relayout,
            "glide must continue downward ({} -> {}), not jump backward",
            scroll_after_relayout,
            grid.scroll
        );
    }

    #[test]
    fn relayout_after_deleting_photos_keeps_visible_anchor_and_adjusts_glide() {
        let (_, cells) = roll(80);
        let width = 1200.0;
        let height = 900.0;
        let mut grid = GridState {
            shown: true,
            window: (width, height),
            scale: 2.0,
            cells: cells.clone(),
            ..Default::default()
        };
        let initial_layout = SheetLayout::new(&vec![1.5; 80], width, rules::GRID_DEFAULT);
        assert!(grid.apply_layout(initial_layout, None, 1));
        grid.scroll = 1200.0;
        grid.clamp();
        let viewport = grid.viewport();
        let ay = grid.scroll + viewport / 3.0;
        let anchor_old = grid.layout.hit(width / 2.0, ay).or_else(|| grid.layout.nearest(width / 2.0, ay)).unwrap();
        let anchor_item = grid.cells[anchor_old].want.item.clone();
        let anchor_screen_y_before = grid.layout.frames[anchor_old].y - grid.scroll;

        // Active downward wheel glide.
        let now = Instant::now();
        grid.glide = Some(grid.scroll + rules::WHEEL_STEP);
        grid.ticked = Some(now - Duration::from_millis(16));

        // Delete 8 photos above the viewport (0..8).
        let surviving: Vec<Cell> = cells.into_iter().skip(8).collect();
        let old_cells = std::mem::replace(&mut grid.cells, surviving);
        let shorter_layout = SheetLayout::new(&vec![1.5; grid.cells.len()], width, rules::GRID_DEFAULT);
        assert!(grid.apply_layout(shorter_layout, Some(&old_cells), 2));

        let anchor_new = grid.cells.iter().position(|c| c.want.item == anchor_item).unwrap();
        let anchor_screen_y_after = grid.layout.frames[anchor_new].y - grid.scroll;
        assert!(
            (anchor_screen_y_after - anchor_screen_y_before).abs() < 1.0,
            "visible anchor photo stays in place across delete ({anchor_screen_y_before} -> {anchor_screen_y_after})"
        );

        let scroll_after_delete = grid.scroll;
        let (gliding, moved) = grid.step_glide(now);
        assert!(gliding && moved);
        assert!(grid.scroll > scroll_after_delete, "glide still moves downward smoothly");
    }

    #[test]
    fn centre_open_clears_stale_glide_and_centres_open_row() {
        let (_, mut cells) = roll(60);
        cells[5].open = true;
        let width = 1200.0;
        let height = 900.0;
        let mut grid = GridState {
            shown: true,
            window: (width, height),
            scale: 2.0,
            cells,
            scroll: 2000.0,
            glide: Some(2300.0),
            ticked: Some(Instant::now()),
            needs_centre: true,
            ..Default::default()
        };
        let layout = SheetLayout::new(&vec![1.5; 60], width, rules::GRID_DEFAULT);
        grid.layout = layout;
        assert!(grid.centre_open());
        assert!(grid.glide.is_none(), "stale glide cleared on open");
        assert!(!grid.needs_centre);
        assert!(grid.on_screen().contains(&5), "open photo is on screen before thumbnail request");
    }
}
