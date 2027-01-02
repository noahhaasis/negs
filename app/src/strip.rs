//! The film strip under the canvas (`windows/src/ui/strip.rs`,
//! `PhotoBrowser.swift`): the folder's photographs as the library shows them
//! (the filter's, a RAW+JPEG pair as one, duplicates), each frame at its
//! photograph's own proportions on black film, the open one whole with the
//! pencil under it, the rest dimmed; the hand-drawn stars, the pick's box
//! and the reject's cross from `negs-marks`. 158 DIP with the status line's
//! 28 under it: the tray's 186, so the photograph keeps its size when the
//! tray opens (which hides the strip). F6 shows and hides it.
//!
//! Virtualised: `StripLayout::indices` picks the frames in view (plus
//! `STRIP_MARGIN`), all painted by one GPUI `canvas` (no element per
//! frame), so a scroll costs a few dozen sprites and paths. Thumbnails come
//! from `thumbs.rs`. Before the library opens (the catalog is still coming)
//! the folder is listed once.

use std::cell::Cell as StdCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder;
use gpui::{
    AnyElement, App, Bounds, ContentMask, Context, Font, FontWeight, Hsla, InteractiveElement, IntoElement, Modifiers,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, PathBuilder, Pixels, Point, ScrollDelta,
    ScrollEvent, SharedString, StatefulInteractiveElement, Styled, TextRun, Window, canvas, div, fill, font, point,
    px, size,
};
use negs_app::model::{Model, dirty, is_photo};
use negs_app::sheet_rules::{self as rules, StripLayout, ThumbSize};
use negs_library::{Flag, Item, Selection, Summary, Version};

use crate::NegsApp;
use crate::marks_gpui::{BoxInk, paint_box, paint_cross, paint_dot, paint_highlighter, paint_pencil, paint_star};
use crate::marks_raster::{MarkSprites, Sprite};
use crate::theme_gpui::{GpuiTheme, hex};
use crate::thumbs::{self, Thumb, Thumbs, Want};
use crate::tile_cache::cover_bounds;

/// Dimensions of the slanted film-leader fold tab (`PhotoBrowser.swift:688-692`, `L25`).
pub const LEADER_WIDTH: f32 = 92.0;
pub const LEADER_HEIGHT: f32 = 24.0;
pub const LEADER_RAISED: f32 = 30.0;
pub const LEADER_SLANT: f32 = 28.0;

const STAR: f32 = negs_marks::STAR_SIZE as f32;
const STAR_GAP: f32 = negs_marks::STAR_GAP as f32;

/// One frame of the strip (and cell of the grid).
#[derive(Clone, Debug, PartialEq)]
pub struct Cell {
    pub want: Want,
    pub name: String,
    pub summary: Summary,
    /// The open photograph.
    pub open: bool,
    /// A RAW with its camera's file: the "+J" badge.
    pub pair: bool,
    /// Which is kept of a RAW and its camera JPEG: lit in the badge.
    pub version: Option<Version>,
    /// The one file there is, among photographs that have both or the other.
    pub lone: Option<&'static str>,
}

enum Glide {
    /// Centring a newly opened frame (`GLIDE_MS`, smoothstep).
    Centre { from: f64, to: f64, started: Instant },
    /// Gliding a notched mouse-wheel turn (`WHEEL_TAU_MS`, exponential ease).
    Wheel { to: f64, ticked: Instant },
}

impl Glide {
    fn target(&self) -> f64 {
        match *self {
            Self::Centre { to, .. } | Self::Wheel { to, .. } => to,
        }
    }
}

pub struct StripState {
    /// Before the library: the folder listed once, and its photographs.
    listed: Option<PathBuf>,
    files: Vec<PathBuf>,
    scan: Option<std::sync::mpsc::Receiver<Vec<PathBuf>>>,
    pub cells: Vec<Cell>,
    pub layout: StripLayout,
    /// DIPs from the row's left edge.
    pub scroll: f64,
    glide: Option<Glide>,
    /// When the strip last scrolled: the overlay scroll bar fades a second after.
    scrolled_at: Option<Instant>,
    bar_hover: bool,
    /// The pointer is on a pair's badge.
    on_badge: bool,
    /// Dragging the overlay scroll bar's knob: grab offset from the knob's left edge (DIPs).
    bar_drag: Option<f64>,
    /// A wake-up timer already scheduled for the bar's fade.
    wake: Option<Instant>,
    hover: Option<usize>,
    pressed: Option<usize>,
    open: Option<Item>,
    /// The strip's bounds in the window as last painted (the canvas sets it).
    pub bounds: Rc<StdCell<Bounds<Pixels>>>,
    /// True when the open frame still needs initial centring once real bounds arrive (`L25`).
    pub needs_centre: bool,
    /// Last viewport width seen by `sync_width`, to re-centre cleanly on window/inspector resize (`L25`).
    pub last_width: f64,
    /// Pointer is hovering over the bottom-right `StripLeader` fold tab (`L25`).
    pub leader_hovered: bool,
    /// `Thumbs::revision` when last painted.
    pub painted: u64,
    /// True when the library's shown list, marks, open photo, or keys changed.
    pub list_dirty: bool,
    /// `Thumbs::ratio_revision` when `layout` was last built.
    pub ratio_synced: u64,
    /// `Thumbs::request_revision` when `request` last ran.
    pub request_synced: u64,
    /// `Thumbs::folder_generation` for which `read_headers` has already checked `cells`.
    headers_asked_gen: Option<u64>,
}

impl Default for StripState {
    fn default() -> Self {
        Self {
            listed: None,
            files: vec![],
            scan: None,
            cells: vec![],
            layout: StripLayout::default(),
            scroll: 0.0,
            glide: None,
            scrolled_at: None,
            bar_hover: false,
            on_badge: false,
            bar_drag: None,
            wake: None,
            hover: None,
            pressed: None,
            open: None,
            bounds: Rc::new(StdCell::new(Bounds::default())),
            needs_centre: false,
            last_width: 0.0,
            leader_hovered: false,
            painted: 0,
            list_dirty: true,
            ratio_synced: u64::MAX,
            request_synced: u64::MAX,
            headers_asked_gen: None,
        }
    }
}

impl StripState {
    /// Applies a real painted strip width: finishes deferred initial centring
    /// (when `relist` ran before the first layout) and re-centres the open
    /// frame when the window or inspector column resizes (`L25`).
    pub fn sync_width(&mut self, visible: f64) -> bool {
        if visible <= 0.5 {
            return false;
        }
        let width_changed = self.last_width > 0.5 && (visible - self.last_width).abs() > 0.5;
        let should_centre = self.needs_centre || (width_changed && self.glide.is_none());
        self.last_width = visible;
        if should_centre {
            self.needs_centre = false;
            if let Some(i) = self.open_index() {
                self.glide = None;
                self.scroll = rules::centred(self.layout.middle(i), visible, self.layout.width);
                self.clamp();
                return true;
            }
        }
        self.clamp();
        false
    }
    /// The width the strip shows, DIPs (an estimate before its first paint).
    pub fn visible_width(&self) -> f64 {
        f32::from(self.bounds.get().size.width) as f64
    }

    pub fn open_index(&self) -> Option<usize> {
        self.cells.iter().position(|c| c.open)
    }

    /// A frame's rect in the window (DIPs), as painted now.
    pub fn frame_in_window(&self, index: usize) -> Option<Bounds<Pixels>> {
        let b = self.bounds.get();
        if index >= self.layout.count() || f32::from(b.size.width) <= 0.0 {
            return None;
        }
        let x = f32::from(b.origin.x) + (self.layout.xs[index] - self.scroll) as f32;
        let y = f32::from(b.origin.y) + rules::STRIP_TOP as f32;
        Some(Bounds { origin: point(px(x), px(y)), size: size(px(self.layout.widths[index] as f32), px(rules::PICTURE as f32)) })
    }

    /// The frames in view (no margin), for flights and the bench.
    pub fn on_screen(&self) -> std::ops::Range<usize> {
        let w = self.visible_width();
        self.layout.indices(self.scroll, self.scroll + w)
    }

    pub fn gliding(&self) -> bool {
        self.glide.is_some()
    }

    /// Scrolls to `x` at once (the bench's sweeps).
    pub fn set_scroll(&mut self, x: f64) {
        self.glide = None;
        self.scroll = x;
        self.clamp();
    }

    /// Whether the pre-library folder scan needs to start or be drained.
    pub fn needs_scan(&self, model: &Model) -> bool {
        self.scan.is_some()
            || (model.shelf.library.is_none()
                && model.source.is_some()
                && self.listed != model.source.as_deref().and_then(Path::parent).map(Path::to_path_buf))
    }

    fn clamp(&mut self) {
        let visible = self.visible_width();
        self.scroll = self.scroll.max(0.0).min((self.layout.width - visible).max(0.0));
    }

    /// The horizontal overlay scroll bar's `(left, length)` in strip-local DIPs,
    /// or `None` when the whole row fits in view.
    pub fn knob(&self) -> Option<(f64, f64)> {
        rules::bar_knob(self.scroll, self.layout.width, self.visible_width())
    }

    /// Whether a window point lies inside the bottom hit-strip for the overlay
    /// scroll bar.
    pub fn on_bar(&self, at: Point<Pixels>) -> bool {
        let b = self.bounds.get();
        let (w, h) = (f32::from(b.size.width) as f64, f32::from(b.size.height) as f64);
        let (x, y) = (f32::from(at.x - b.origin.x) as f64, f32::from(at.y - b.origin.y) as f64);
        self.knob().is_some() && x >= 0.0 && x < w && y >= h - rules::BAR_REACH && y <= h
    }

    /// Whether the user is currently dragging the overlay scroll bar's knob.
    pub fn bar_dragging(&self) -> bool {
        self.bar_drag.is_some()
    }

    /// The overlay scroll bar's current `(opacity, wide)`.
    fn bar_look(&self) -> (f32, bool) {
        if self.knob().is_none() {
            return (0.0, false);
        }
        if self.bar_hover || self.bar_drag.is_some() {
            return (1.0, true);
        }
        let since = self.scrolled_at.map_or(f64::INFINITY, |t| t.elapsed().as_secs_f64() * 1000.0);
        (rules::bar_opacity(since) as f32, false)
    }
}

/// The strip shows: a photograph open, the strip on (F6), no tray open.
pub fn shown(app: &NegsApp) -> bool {
    // Compare has no strip: its height goes to the photographs.
    app.model.prefs.filmstrip_visible && app.model.source.is_some() && (app.model.comparison().is_none() || app.grid.covers())
}

/// Explorer's / Finder's order: `IMG_2` before `IMG_10`, case folded.
pub fn natural_order(a: &str, b: &str) -> std::cmp::Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (Some(p), Some(q)) if p.is_ascii_digit() && q.is_ascii_digit() => {
                let take = |it: &mut std::iter::Peekable<std::str::Chars>| {
                    let mut s = String::new();
                    while let Some(c) = it.peek().copied().filter(char::is_ascii_digit) {
                        s.push(c);
                        it.next();
                    }
                    s
                };
                let (m, n) = (take(&mut x), take(&mut y));
                let (mt, nt) = (m.trim_start_matches('0'), n.trim_start_matches('0'));
                let order = mt.len().cmp(&nt.len()).then_with(|| mt.cmp(nt));
                if order != std::cmp::Ordering::Equal {
                    return order;
                }
            }
            (Some(p), Some(q)) => {
                let order = p.to_lowercase().cmp(q.to_lowercase());
                if order != std::cmp::Ordering::Equal {
                    return order;
                }
                x.next();
                y.next();
            }
        }
    }
}

fn scan(folder: &Path) -> Vec<PathBuf> {
    let Ok(read) = std::fs::read_dir(folder) else { return vec![] };
    let mut files: Vec<PathBuf> = read
        .flatten()
        .filter(|e| e.metadata().is_ok_and(|m| m.is_file()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .map(|e| folder.join(e.file_name()))
        .filter(|p| is_photo(p))
        .collect();
    files.sort_by(|a, b| natural_order(&a.file_name().unwrap_or_default().to_string_lossy(), &b.file_name().unwrap_or_default().to_string_lossy()));
    files
}

/// The cells the model shows: the library's, else the folder's files.
pub fn cells(model: &Model, files: &[PathBuf]) -> Vec<Cell> {
    match &model.shelf.library {
        Some(library) => {
            let open = library.open_item().cloned();
            let mut cells: Vec<Cell> = model
                .shown_items()
                .into_iter()
                .map(|item| Cell {
                    want: thumbs::want(model, &item, thumbs::unedited_look(model, &item.photo)),
                    name: library.name(&item),
                    summary: library.summary(&item),
                    open: open.as_ref() == Some(&item),
                    pair: library.companion(&item.photo).is_some(),
                    version: library.version(&item),
                    lone: None,
                })
                .collect();
            name_lone_files(&mut cells);
            cells
        }
        None => files
            .iter()
            .map(|path| Cell {
                want: Want { item: Item::photo(path), key: None, loose: None },
                name: negs_app::model::file_name(path),
                summary: Summary::default(),
                open: model.source.as_ref().is_some_and(|s| negs_app::session::same_path(s, path)),
                pair: false,
                version: None,
                lone: None,
            })
            .collect(),
    }
}

/// Says RAW or JPG of the photographs with one file, where others have both or
/// the other: in a folder of one kind it says nothing new.
fn name_lone_files(cells: &mut [Cell]) {
    let jpeg = |c: &Cell| c.want.item.photo.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"));
    let raw = |c: &Cell| negs_app::model::is_raw(&c.want.item.photo);
    if !cells.iter().any(|c| c.pair) && !(cells.iter().any(jpeg) && cells.iter().any(raw)) {
        return;
    }
    for cell in cells.iter_mut().filter(|c| !c.pair) {
        cell.lone = if jpeg(cell) { Some("JPG") } else { raw(cell).then_some("RAW") };
    }
}

/// Follows the model: what it lists, the open frame, and the marks; asks for
/// the thumbnails in view and around it.
pub fn sync(app: &mut NegsApp) {
    if !shown(app) {
        return;
    }
    let folder = app.model.source.as_ref().and_then(|s| s.parent()).map(Path::to_path_buf);
    if app.model.shelf.library.is_none() && folder.is_some() && app.strip.listed != folder {
        app.strip.listed = folder.clone();
        app.strip.files.clear();
        let folder = folder.unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(scan(&folder));
            negs_app::host::post(|m| m.dirty |= dirty::STRIP);
        });
        app.strip.scan = Some(rx);
    }
    if let Some(rx) = &app.strip.scan {
        if let Ok(files) = rx.try_recv() {
            app.strip.files = files;
            app.strip.scan = None;
        }
    }
    relist(app);
    request(app);
}

/// Re-lays out the strip after aspect ratios changed, without rebuilding cells.
pub fn relayout_and_request(app: &mut NegsApp) {
    if !shown(app) {
        return;
    }
    relayout(app);
    request(app);
}

/// Kicks the background thumbnail pump for the strip without rebuilding cells or layout.
pub fn pump_now(app: &mut NegsApp) {
    if !shown(app) || app.strip.cells.is_empty() {
        return;
    }
    let range = app.strip.on_screen();
    let open = app.strip.open_index();
    app.thumbs.pump(&mut app.model, &app.strip.cells, range, open);
}

/// Keeps `anchor` at the same on-screen X across a strip layout update,
/// shifting any active glide target by the same offset so gliding never pulls
/// backward.
fn hold_with_glide(strip: &mut StripState, layout: &StripLayout, anchor: usize, visible: f64) {
    let old_scroll = strip.scroll;
    strip.scroll = rules::hold(&strip.layout, layout, anchor, strip.scroll, visible);
    let delta = strip.scroll - old_scroll;
    let max_scroll = (layout.width - visible).max(0.0);
    if let Some(glide) = &mut strip.glide {
        match glide {
            Glide::Wheel { to, .. } => *to = (*to + delta).clamp(0.0, max_scroll),
            Glide::Centre { from, to, .. } => {
                *from = (*from + delta).clamp(0.0, max_scroll);
                *to = (*to + delta).clamp(0.0, max_scroll);
            }
        }
    }
}

fn relayout(app: &mut NegsApp) {
    let widths: Vec<f64> = app.strip.cells.iter().map(|c| rules::frame_width(app.thumbs.ratio(&c.want))).collect();
    let strip = &mut app.strip;
    let layout = StripLayout::new(widths);
    let visible = strip.visible_width();
    if strip.layout != layout {
        if visible > 0.0 && strip.layout.count() == layout.count() {
            let anchor = strip.open_index().or_else(|| strip.layout.index_at(strip.scroll + visible / 2.0)).unwrap_or(0);
            if anchor < layout.count() {
                hold_with_glide(strip, &layout, anchor, visible);
            }
        }
        strip.layout = layout;
        if strip.glide.is_none() {
            strip.clamp();
        }
    }
    strip.ratio_synced = app.thumbs.ratio_revision;
}

fn relist(app: &mut NegsApp) {
    let cells = cells(&app.model, &app.strip.files);
    let widths: Vec<f64> = cells.iter().map(|c| rules::frame_width(app.thumbs.ratio(&c.want))).collect();
    let strip = &mut app.strip;
    let layout = StripLayout::new(widths);
    let visible = strip.visible_width();
    let open_index = cells.iter().position(|c| c.open);
    let open_item = open_index.map(|i| cells[i].want.item.clone());
    let same_list = strip.cells.len() == cells.len() && strip.cells.iter().zip(&cells).all(|(a, b)| a.want.item == b.want.item);
    let same_keys = same_list && strip.cells.iter().zip(&cells).all(|(a, b)| a.want.key == b.want.key);
    if open_item != strip.open {
        // Another photograph opened: it glides to the middle (at once the
        // first time, or when it's far away). If real bounds haven't arrived
        // yet (`visible <= 0.5`), defer centring until the first paint (`L25`).
        if visible <= 0.5 {
            strip.needs_centre = open_index.is_some();
            strip.glide = None;
            strip.scroll = 0.0;
        } else {
            let target = open_index.map_or(0.0, |i| rules::centred(layout.middle(i), visible, layout.width));
            let near = strip.open.is_some() && (target - strip.scroll).abs() < visible * 1.5;
            let moved = strip.open.is_some() && (target - strip.scroll).abs() > 0.5;
            strip.glide = near.then(|| Glide::Centre { from: strip.scroll, to: target, started: Instant::now() });
            if !near {
                strip.scroll = target;
            }
            if moved {
                strip.scrolled_at = Some(Instant::now());
            }
            strip.needs_centre = false;
        }
        strip.open = open_item;
    } else if let (false, true, Some(i)) = (same_list, strip.cells.len() == cells.len(), open_index) {
        // The same photographs in another order: the open one stays in the middle.
        strip.glide = None;
        strip.scroll = rules::centred(layout.middle(i), visible, layout.width);
        strip.needs_centre |= visible <= 0.5;
    } else if same_list && strip.layout != layout && visible > 0.0 {
        // Shapes were read: the frame in the middle stays where it is.
        let anchor = open_index.or_else(|| strip.layout.index_at(strip.scroll + visible / 2.0)).unwrap_or(0);
        if anchor < layout.count() {
            hold_with_glide(strip, &layout, anchor, visible);
        }
    }
    if !same_keys {
        strip.headers_asked_gen = None;
    }
    strip.cells = cells;
    strip.layout = layout;
    strip.list_dirty = false;
    strip.ratio_synced = app.thumbs.ratio_revision;
    if strip.glide.is_none() {
        strip.clamp();
    }
    app.thumbs.follow_jpegs(&app.model, strip.cells.iter().map(|c| &c.want.item.photo));
    app.thumbs.reset_pump();
}

/// Asks for the thumbnails in view now (the bench's scrolling).
pub fn request_now(app: &mut NegsApp) {
    request(app);
}

/// The thumbnails in view first, then ±32 around the middle; the pump
/// develops what's missing.
fn request(app: &mut NegsApp) {
    let strip = &app.strip;
    let range = strip.on_screen();
    let on_screen: Vec<usize> = range.clone().collect();
    let open = strip.open_index();
    let ahead = rules::prefetch_order(strip.cells.len(), &on_screen, open);
    let wants: Vec<&Want> = on_screen.iter().chain(&ahead).map(|&i| &strip.cells[i].want).collect();
    // Launch's develop first: reading previews beside it cost it 3 %.
    if app.model.first_render_shown || app.model.render_failed || app.model.shelf.library.is_some() {
        app.thumbs.read(&wants, ThumbSize::Strip);
    }
    if !strip.cells.is_empty() && strip.headers_asked_gen != Some(app.thumbs.folder_generation) {
        app.thumbs.read_headers(&strip.cells, open.unwrap_or_else(|| rules::thumbnail_centre(&on_screen, None)));
        app.strip.headers_asked_gen = Some(app.thumbs.folder_generation);
    }
    // Under an open grid, the small thumbnails follow the grid's place.
    if !app.grid.shown {
        app.thumbs.read_small(&app.strip.cells, rules::thumbnail_centre(&on_screen, open));
    }
    app.thumbs.pump(&mut app.model, &app.strip.cells, range, open);
    app.strip.request_synced = app.thumbs.request_revision;
}

/// Scrolls the open frame to the middle at once.
pub fn centre_open(app: &mut NegsApp) {
    let strip = &mut app.strip;
    if let Some(i) = strip.open_index() {
        let visible = strip.visible_width();
        strip.set_scroll(rules::centred(strip.layout.middle(i), visible, strip.layout.width));
    }
}

/// Brings the strip up to date at once, a glide to its end: under a folding
/// sheet, whose flyers land on its frames.
pub fn settle(app: &mut NegsApp) {
    sync(app);
    if let Some(glide) = app.strip.glide.take() {
        app.strip.scroll = glide.target();
        app.strip.clamp();
    }
    let visible = app.strip.visible_width();
    if visible > 0.5 && app.strip.sync_width(visible) {
        request(app);
    }
}

/// Steps any active glide. Returns `(still_gliding, scroll_moved)`.
fn step_glide(strip: &mut StripState, now: Instant) -> (bool, bool) {
    let Some(glide) = strip.glide.take() else { return (false, false) };
    let before = strip.scroll;
    match glide {
        Glide::Centre { from, to, started } => {
            let t = now.saturating_duration_since(started).as_secs_f64() * 1000.0 / rules::GLIDE_MS;
            strip.scroll = from + (to - from) * rules::smoothstep(t);
            strip.clamp();
            let moved = (strip.scroll - before).abs() > 1e-6;
            if moved {
                strip.scrolled_at = Some(now);
            }
            if t >= 1.0 {
                (false, moved)
            } else {
                strip.glide = Some(Glide::Centre { from, to, started });
                (true, moved)
            }
        }
        Glide::Wheel { to, ticked } => {
            let dt = now.saturating_duration_since(ticked).as_secs_f64() * 1000.0;
            strip.scroll = rules::wheel_glide(strip.scroll, to, dt);
            strip.clamp();
            let moved = strip.scroll != before;
            if moved {
                strip.scrolled_at = Some(now);
            }
            if strip.scroll == to || !moved {
                (false, moved)
            } else {
                strip.glide = Some(Glide::Wheel { to, ticked: now });
                (true, moved)
            }
        }
    }
}

pub fn scroll_by(app: &mut NegsApp, delta: f64) {
    app.strip.glide = None;
    app.strip.scroll += delta;
    app.strip.clamp();
    app.strip.scrolled_at = Some(Instant::now());
    request(app);
}

/// A mouse wheel's notch glides horizontally, adding to a glide under way; a
/// touchpad's fine steps (already coasting) go at once, as everything does
/// with motion reduced.
fn wheel(app: &mut NegsApp, step: f64, notch: bool) {
    if !notch || crate::motion::reduced() {
        return scroll_by(app, step);
    }
    let strip = &mut app.strip;
    let end = (strip.layout.width - strip.visible_width()).max(0.0);
    let now = Instant::now();
    let (base, ticked) = match strip.glide {
        Some(Glide::Wheel { to, ticked }) => (to, ticked),
        _ => (strip.scroll, now),
    };
    let to = (base + step).clamp(0.0, end);
    strip.glide = Some(Glide::Wheel { to, ticked });
    strip.scrolled_at = Some(now);
}

/// Updates scroll while dragging the overlay scroll bar's knob. Returns `true`
/// if a drag is active.
pub fn bar_drag_move(app: &mut NegsApp, at: Point<Pixels>) -> bool {
    let Some(grab) = app.strip.bar_drag else {
        return false;
    };
    if !shown(app) || app.grid.covers() {
        app.strip.bar_drag = None;
        app.strip.bar_hover = false;
        return true;
    }
    let b = app.strip.bounds.get();
    let viewport = f32::from(b.size.width) as f64;
    let local_x = f32::from(at.x - b.origin.x) as f64;
    app.strip.scroll = rules::bar_scroll(local_x - grab, app.strip.layout.width, viewport);
    app.strip.clamp();
    app.strip.scrolled_at = Some(Instant::now());
    request(app);
    true
}

/// Ends an active overlay scroll bar drag. Returns `true` if a drag ended.
pub fn bar_drag_end(app: &mut NegsApp, at: Point<Pixels>) -> bool {
    if app.strip.bar_drag.take().is_none() {
        return false;
    }
    app.strip.bar_hover = app.strip.on_bar(at);
    app.strip.scrolled_at = Some(Instant::now());
    true
}

/// ← and → in the photograph view: the previous or next photograph.
pub fn open_neighbour(app: &mut NegsApp, step: isize) {
    if app.model.cropping() {
        return;
    }
    if app.model.shelf.library.is_some() {
        return app.model.step_photo(step);
    }
    let Some(index) = app.strip.open_index() else { return };
    let next = index as isize + step;
    if next >= 0 && (next as usize) < app.strip.cells.len() {
        let path = app.strip.cells[next as usize].want.item.photo.clone();
        app.model.open(&path);
    }
}

/// A click (`EditorModel.click`): ⌘/Ctrl adds or takes it from the
/// selection, Shift selects up to it, and a plain click selects it and, in
/// the strip, opens it.
pub fn click(model: &mut Model, item: &Item, modifiers: &Modifiers, open: bool) {
    let before_current = model.shelf.selection.current().cloned();
    let plain = click_selection(&mut model.shelf.selection, item, modifiers, || {
        let Some(library) = &model.shelf.library else { return vec![] };
        library.shown(if model.shelf.in_grid { before_current.as_ref() } else { library.open_item() })
    });
    if plain && open {
        model.open_item(item.clone());
    }
    model.dirty |= dirty::CHROME;
    // When a filter is active in the grid, `shown_items` pins `current`, so
    // changing `current` may add or remove a filtered-out photograph from the list.
    if model.shelf.in_grid
        && model.shelf.library.as_ref().is_some_and(|l| l.filter().active())
        && model.shelf.selection.current() != before_current.as_ref()
    {
        model.dirty |= dirty::STRIP;
    }
}

/// A click's change to the selection; true for a plain click (it opens).
/// `order` is computed lazily only when needed (toggling the current item or
/// extending a Shift range), keeping plain clicks and non-current toggles O(1).
pub fn click_selection(selection: &mut Selection, item: &Item, modifiers: &Modifiers, order: impl FnOnce() -> Vec<Item>) -> bool {
    let toggle = if cfg!(target_os = "macos") { modifiers.platform } else { modifiers.control };
    if toggle {
        if selection.current() == Some(item) {
            let items = order();
            selection.toggle(item, Some(&items));
        } else {
            selection.toggle(item, None);
        }
    } else if modifiers.shift {
        let items = order();
        selection.extend_to(item, &items);
    } else {
        selection.select(item);
        return true;
    }
    false
}

// MARK: Painting

/// The inks a frame needs, resolved once per paint.
#[derive(Clone, Copy)]
pub struct Inks {
    pub film: Hsla,
    pub blank: Hsla,
    pub paper: Hsla,
    pub label: Hsla,
    pub accent: Hsla,
    pub selection: Hsla,
    pub plain: bool,
    pub highlighter: bool,
    pub highlighter_ink: Hsla,
}

impl Inks {
    pub fn of(theme: &GpuiTheme) -> Self {
        let f = theme.tokens.film;
        Self {
            film: hex(f.film),
            blank: hex(f.panel),
            paper: hex(f.paper),
            label: hex(f.label),
            accent: hex(f.accent),
            selection: theme.accent,
            plain: theme.tokens.plain,
            highlighter: theme.tokens.highlighter,
            highlighter_ink: theme.highlighter_ink,
        }
    }
}

/// A frame's marks as cached sprites (`marks_raster`); a `None` where one's
/// wanted is drawn as paths this frame (the sprite budget ran out).
#[derive(Clone, Default)]
pub struct FrameSprites {
    pub stars: Option<Arc<Sprite>>,
    pub cross: Option<Arc<Sprite>>,
    pub pick: Option<Arc<Sprite>>,
    pub selection: Option<Arc<Sprite>>,
}

/// What one frame paints, taken from its cell for a paint closure.
#[derive(Clone)]
pub struct FramePaint {
    pub thumb: Option<Arc<Thumb>>,
    pub name: SharedString,
    pub rating: u8,
    pub flag: Option<Flag>,
    pub edited: bool,
    pub pair: bool,
    pub version: Option<Version>,
    pub lone: Option<&'static str>,
    pub open: bool,
    pub selected: bool,
    pub sprites: FrameSprites,
}

impl FramePaint {
    pub fn of(cell: &Cell, thumbs: &Thumbs, size: ThumbSize, selected: bool) -> Self {
        let thumb = thumbs.shown(&cell.want, size).or_else(|| (size != ThumbSize::Strip).then(|| thumbs.shown(&cell.want, ThumbSize::Strip)).flatten());
        Self {
            thumb,
            name: cell.name.clone().into(),
            rating: cell.summary.rating,
            flag: cell.summary.flag,
            edited: cell.summary.edited,
            pair: cell.pair,
            version: cell.version,
            lone: cell.lone,
            open: cell.open,
            selected,
            sprites: FrameSprites::default(),
        }
    }

    /// Looks up (or makes, within the frame's budget) the sprites for a
    /// `w` × `h` picture. `grid`: the grid's boxes, else the strip's.
    pub fn with_sprites(mut self, sprites: &mut MarkSprites, w: f32, h: f32, scale: f32, inks: &Inks, grid: bool) -> Self {
        if self.rating > 0 {
            self.sprites.stars = if inks.plain {
                sprites.plain_stars(self.rating.min(5), scale, crate::marks_gpui::plain_mark_ink())
            } else {
                sprites.stars(&self.name, self.rating.min(5), scale, inks.paper)
            };
        }
        match self.flag {
            Some(Flag::Reject) if !inks.plain => self.sprites.cross = sprites.cross(&self.name, w, h, scale, inks.paper),
            Some(Flag::Pick) if !inks.plain => {
                let kind = if grid { BoxInk::Grid } else { BoxInk::Strip };
                self.sprites.pick = sprites.pick_box(kind, &self.name, w, h, scale, inks.paper);
            }
            _ => {}
        }
        if grid && self.selected && !inks.plain {
            self.sprites.selection = sprites.pick_box(BoxInk::Selection, &self.name, w, h, scale, inks.selection);
        }
        self
    }
}

/// A thumbnail filling `r` (cropped to fill, as the views do), faded to
/// `opacity` over `under` (the ground it lies on), else bare film.
pub fn paint_picture(window: &mut Window, thumb: Option<&Arc<Thumb>>, r: Bounds<Pixels>, opacity: f32, under: Hsla, blank: Hsla) -> bool {
    match thumb {
        Some(t) => {
            t.mark_sent();
            window.with_content_mask(Some(ContentMask { bounds: r }), |window| {
                let _ = window.paint_image(cover_bounds(r, t.width, t.height), cover_bounds(r, t.width, t.height), Default::default(), t.image().clone(), 0, false);
                if opacity < 0.999 {
                    window.paint_quad(fill(r, under.opacity(1.0 - opacity)));
                }
            });
            true
        }
        None => {
            window.paint_quad(fill(r, blank.opacity(opacity)));
            false
        }
    }
}

/// The two halves of a pair's badge in the picture `r`, the RAW's and the
/// JPEG's, and whether only their initials fit.
fn badge(r: Bounds<Pixels>, in_strip: bool) -> ([Bounds<Pixels>; 2], bool) {
    let small = r.size.width < px(100.0);
    let half = size(px(if small { 15.0 } else { 30.0 }), px(15.0));
    let inset = px(if in_strip { 5.0 } else { 7.0 });
    let (right, top) = (r.origin.x + r.size.width - inset, r.origin.y + r.size.height - inset - half.height);
    ([2.0, 1.0].map(|n| Bounds { origin: point(right - half.width * n, top), size: half }), small)
}

/// The half of a pair's badge at a point of the picture `r`, with a little
/// room around it.
pub fn badge_at(cell: &Cell, r: Bounds<Pixels>, at: Point<Pixels>, in_strip: bool) -> Option<Version> {
    cell.version?;
    let ([raw, jpeg], _) = badge(r, in_strip);
    if !raw.union(&jpeg).dilate(px(4.0)).contains(&at) {
        return None;
    }
    Some(if at.x < jpeg.origin.x { Version::Raw } else { Version::Jpeg })
}

/// `PhotoMarks`: the reject's cross over the picture, the stars at its foot
/// with their halo, the edited dot, and the RAW and JPG badge. Plain: a small
/// round cross badge, and filled stars on a dark pill.
pub fn paint_marks(window: &mut Window, cx: &mut App, f: &FramePaint, r: Bounds<Pixels>, inks: &Inks, ui: &SharedString, in_strip: bool) {
    let (x, y, w, h) = (f32::from(r.origin.x), f32::from(r.origin.y), f32::from(r.size.width), f32::from(r.size.height));
    if inks.plain {
        if f.flag == Some(Flag::Reject) {
            crate::marks_gpui::paint_plain_reject(window, r, crate::marks_gpui::plain_mark_ink());
        }
        if f.rating > 0 {
            crate::marks_gpui::paint_plain_stars(window, r, f.rating, f.sprites.stars.as_deref(), crate::marks_gpui::plain_mark_ink());
        }
    } else if f.flag == Some(Flag::Reject) {
        match &f.sprites.cross {
            Some(s) => s.paint(window, r.origin),
            None => paint_cross(window, r, &f.name, inks.paper, true),
        }
    }
    if f.rating > 0 && !inks.plain {
        let first = point(px(x + 10.0 + STAR / 2.0), px(y + h - 10.0 - STAR / 2.0));
        match &f.sprites.stars {
            Some(s) => s.paint(window, first),
            None => {
                for i in 0..f.rating.min(5) as usize {
                    paint_star(window, &f.name, i, point(first.x + px(i as f32 * (STAR + STAR_GAP)), first.y), inks.paper, true);
                }
            }
        }
    }
    if f.edited {
        paint_dot(window, point(px(x + w - 11.0 - 3.5), px(y + 11.0 + 3.5)), 3.5, inks.accent);
    }
    // RAW and JPG, what's kept of them lit; or the one file there is.
    let words = f.version.is_some() || f.lone.is_some() || f.pair;
    let ([raw, jpeg], small) = badge(r, in_strip);
    if words {
        let ground = if f.version.is_some() { raw.union(&jpeg) } else { jpeg };
        window.paint_quad(fill(ground, gpui::black().opacity(0.6)).corner_radii(px(3.0)));
    }
    let mut part = |word: &'static str, r: Bounds<Pixels>, lit: bool, quiet: bool| {
        let color = if lit { inks.film } else { inks.paper.opacity(if quiet { 0.6 } else { 0.9 }) };
        let run = TextRun {
            len: word.len(),
            font: Font { weight: FontWeight::SEMIBOLD, ..font(ui.clone()) },
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let line = window.text_system().shape_line(word.into(), px(10.0), &[run], None);
        if lit {
            window.paint_quad(fill(r, inks.paper).corner_radii(px(3.0)));
        }
        let left = r.origin.x + (r.size.width - line.width) / 2.0;
        let _ = line.paint(point(left, r.origin.y + px(1.5)), px(12.0), gpui::TextAlign::Left, None, window, cx);
    };
    if let Some(version) = f.version {
        part(if small { "R" } else { "RAW" }, raw, version.raw(), true);
        part(if small { "J" } else { "JPG" }, jpeg, version.jpeg(), true);
    } else if let Some(word) = f.lone.or(f.pair.then_some(if in_strip { "+J" } else { "+JPG" })) {
        part(word, jpeg, false, false);
    }
}

/// A frame's pick box (or, `selection`, its selection box): a sprite, or
/// paths when faded (a flight's) or past the sprite budget. Plain draws a
/// straight rounded line instead of the pencil.
pub fn paint_frame_box(window: &mut Window, f: &FramePaint, r: Bounds<Pixels>, kind: BoxInk, color: Hsla, alpha: f32, plain: bool) {
    if alpha <= 0.0 {
        return;
    }
    if plain {
        crate::marks_gpui::paint_plain_box(window, kind, r, color.opacity(color.a * alpha));
        return;
    }
    let sprite = if kind == BoxInk::Selection { &f.sprites.selection } else { &f.sprites.pick };
    match sprite {
        Some(s) if alpha >= 0.999 => s.paint(window, r.origin),
        _ => paint_box(window, kind, r, &f.name, color.opacity(color.a * alpha)),
    }
}

/// One strip frame: picture, dimming, marks, and the open frame's pencil
/// or the selection's plain rule under it. Pick boxes are drawn after all
/// frames (they reach over the neighbours).
pub fn paint_strip_frame(window: &mut Window, cx: &mut App, f: &FramePaint, r: Bounds<Pixels>, opacity: f32, inks: &Inks, ui: &SharedString) {
    paint_picture(window, f.thumb.as_ref(), r, opacity, inks.film, inks.blank);
    paint_marks(window, cx, f, r, inks, ui, true);
    let under_y = r.origin.y + r.size.height + px(rules::PENCIL_DROP as f32);
    if f.open {
        // 4.0 pt pencil under the open frame (`PhotoBrowser.swift:238`, `L25`),
        // or Light Table yellow highlighter (`lift: 0`).
        let pencil = Bounds { origin: point(r.origin.x, under_y), size: size(r.size.width, px(rules::PENCIL_WIDTH as f32 + 2.0)) };
        if inks.highlighter {
            paint_highlighter(window, pencil, inks.plain, 0.0, inks.highlighter_ink);
        } else {
            paint_pencil(window, pencil, inks.plain, rules::PENCIL_WIDTH as f32, inks.accent);
        }
    } else if f.selected {
        window.paint_quad(fill(Bounds { origin: point(r.origin.x, under_y), size: size(r.size.width, px(1.5)) }, inks.label));
    }
}

/// Renders the slanted film-leader fold tab (`StripLeader`, `L25`) anchored at
/// the bottom-right corner of the canvas column directly above the film strip
/// (or directly above the status line when the strip is hidden).
pub fn render_strip_leader(app: &NegsApp, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if app.model.source.is_none()
        || app.model.cropping()
        || app.model.comparison().is_some()
        || app.canvas.image_only
        || app.grid.covers()
    {
        return None;
    }
    let strip_open = app.model.prefs.filmstrip_visible;
    let hovered = app.strip.leader_hovered;
    let h = if hovered { LEADER_RAISED } else { LEADER_HEIGHT };
    let film_bg = app.theme.film;
    let arrow_col = if hovered {
        app.theme.film_paper
    } else {
        app.theme.film_label
    };
    let tip = if strip_open {
        if cfg!(target_os = "macos") {
            "Hide Film Strip (⌥⌘F)"
        } else {
            "Hide Film Strip (F6)"
        }
    } else if cfg!(target_os = "macos") {
        "Show Film Strip (⌥⌘F)"
    } else {
        "Show Film Strip (F6)"
    };

    let leader_canvas = canvas(
        |_b, _w, _cx| {},
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let x0 = f32::from(bounds.origin.x);
            let y0 = f32::from(bounds.origin.y) + (LEADER_RAISED - h);
            let w = LEADER_WIDTH;
            let bottom = y0 + h;

            // Slanted tongue polygon: (0, h), (28, 0), (92, 0), (92, h)
            let mut poly = PathBuilder::fill();
            poly.move_to(point(px(x0), px(bottom)));
            poly.line_to(point(px(x0 + LEADER_SLANT), px(y0)));
            poly.line_to(point(px(x0 + w), px(y0)));
            poly.line_to(point(px(x0 + w), px(bottom)));
            poly.close();
            if let Ok(path) = poly.build() {
                window.paint_path(path, film_bg);
            }

            // 2 px miter chevron (`12.7 × 6.4`), 22 pt from right, 10 pt from top
            let cx_p = x0 + w - 22.0 - 4.5;
            let cy_p = y0 + 10.0 + 4.5 - if hovered { 1.0 } else { 0.0 };
            let hw = 6.35f32;
            let hh = 3.2f32;
            let mut chev = PathBuilder::stroke(px(2.0));
            if strip_open {
                // Pointing down
                chev.move_to(point(px(cx_p - hw), px(cy_p - hh)));
                chev.line_to(point(px(cx_p), px(cy_p + hh)));
                chev.line_to(point(px(cx_p + hw), px(cy_p - hh)));
            } else {
                // Pointing up
                chev.move_to(point(px(cx_p - hw), px(cy_p + hh)));
                chev.line_to(point(px(cx_p), px(cy_p - hh)));
                chev.line_to(point(px(cx_p + hw), px(cy_p + hh)));
            }
            if let Ok(path) = chev.build() {
                window.paint_path(path, arrow_col);
            }
        },
    )
    .w(px(LEADER_WIDTH))
    .h(px(LEADER_RAISED));

    Some(
        div()
            .id("strip-leader-tab")
            .tooltip(crate::tooltip::tip(tip, &app.theme))
            .absolute()
            .bottom_0()
            .right_0()
            .w(px(LEADER_WIDTH))
            .h(px(LEADER_RAISED))
            .cursor_pointer()
            .on_hover(cx.listener(|this, &inside, _window, cx| {
                if this.strip.leader_hovered != inside {
                    this.strip.leader_hovered = inside;
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _window, cx| {
                this.toggle_filmstrip(cx);
            }))
            .child(leader_canvas)
            .into_any_element(),
    )
}

/// The strip's opacity for a frame (`rules::strip_opacity`).
pub fn strip_opacity(f: &FramePaint, hovered: bool, pressed: bool, plain: bool) -> f32 {
    rules::strip_opacity(f.open, f.selected, f.flag == Some(Flag::Reject), hovered, pressed, plain) as f32
}

pub fn render_strip(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !shown(app) {
        app.strip.bar_drag = None;
        app.strip.bar_hover = false;
        return None;
    }
    if app.grid.covers() {
        app.strip.bar_drag = None;
        app.strip.bar_hover = false;
        let bounds_cell = app.strip.bounds.clone();
        let placeholder = canvas(
            move |bounds, _window, _cx| {
                let old = bounds_cell.get();
                if (f32::from(old.size.width) - f32::from(bounds.size.width)).abs() > 0.5 || old.origin != bounds.origin {
                    bounds_cell.set(bounds);
                }
            },
            |_, (), _, _| {},
        )
        .size_full();
        return Some(
            div()
                .id("filmstrip")
                .w_full()
                .h(px(rules::STRIP as f32))
                .flex_shrink_0()
                .bg(app.theme.film)
                .child(placeholder)
                .into_any_element(),
        );
    }
    let now = Instant::now();
    let (gliding, glide_moved) = step_glide(&mut app.strip, now);
    if gliding {
        window.request_animation_frame();
    }
    if app.strip.list_dirty
        || app.strip.needs_scan(&app.model)
        || (app.model.dirty & dirty::STRIP) != 0
        || (app.strip.cells.is_empty() && (app.model.shelf.library.is_some() || !app.strip.files.is_empty()))
    {
        sync(app);
    } else if app.strip.ratio_synced != app.thumbs.ratio_revision {
        relayout_and_request(app);
    } else if glide_moved || app.strip.request_synced != app.thumbs.request_revision {
        request(app);
    }
    let real_width = app.strip.visible_width();
    if real_width > 0.5 && app.strip.sync_width(real_width) {
        request(app);
    }
    // Schedule the overlay scroll bar's fade (a wake-up timer during the 1 s
    // hold, then animation frames across the 0.3 s fade-out).
    let held = app.strip.bar_hover || app.strip.bar_drag.is_some();
    if app.strip.knob().is_some()
        && let Some(at) = app.strip.scrolled_at.filter(|_| !held)
    {
        let since = now.saturating_duration_since(at).as_secs_f64() * 1000.0;
        if since < rules::BAR_SHOWN_MS {
            let wake = at + Duration::from_millis(rules::BAR_SHOWN_MS as u64);
            if app.strip.wake != Some(wake) {
                app.strip.wake = Some(wake);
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
    // Before the first paint, the window's width (the canvas column is at most that).
    let width = if real_width > 0.0 { real_width } else { f32::from(window.viewport_size().width) as f64 };
    let scale = window.scale_factor();
    let inks = Inks::of(&app.theme);
    let NegsApp { strip, thumbs, sprites, model, .. } = app;
    let range = strip.layout.indices(strip.scroll - rules::STRIP_MARGIN, strip.scroll + width + rules::STRIP_MARGIN);
    let frames: Vec<(f32, f32, FramePaint, f32)> = range
        .map(|i| {
            let cell = &strip.cells[i];
            let w = strip.layout.widths[i] as f32;
            let selected = model.shelf.selection.contains(&cell.want.item);
            let f = FramePaint::of(cell, thumbs, ThumbSize::Strip, selected).with_sprites(sprites, w, rules::PICTURE as f32, scale, &inks, false);
            let opacity = strip_opacity(&f, strip.hover == Some(i), strip.pressed == Some(i), inks.plain);
            ((strip.layout.xs[i] - strip.scroll) as f32, w, f, opacity)
        })
        .collect();
    let bar = strip.bar_look();
    let scroll = strip.scroll;
    let content_width = strip.layout.width;
    app.strip.painted = app.thumbs.revision;
    let ui = app.theme.ui_family.clone();
    let bounds_cell = app.strip.bounds.clone();

    let picture = canvas(
        move |bounds, window, _cx| {
            let old = bounds_cell.get();
            if (f32::from(old.size.width) - f32::from(bounds.size.width)).abs() > 0.5 || old.origin != bounds.origin {
                bounds_cell.set(bounds);
                window.refresh();
            }
            bounds
        },
        move |bounds: Bounds<Pixels>, _: Bounds<Pixels>, window, cx| {
            window.paint_quad(fill(bounds, inks.film));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let rect = |x: f32, w: f32| Bounds {
                    origin: point(bounds.origin.x + px(x), bounds.origin.y + px(rules::STRIP_TOP as f32)),
                    size: size(px(w), px(rules::PICTURE as f32)),
                };
                for (x, w, f, opacity) in &frames {
                    paint_strip_frame(window, cx, f, rect(*x, *w), *opacity, &inks, &ui);
                }
                // A pick's box reaches past its frame, over the gap and the
                // frames beside it, so the boxes are drawn above every frame.
                for (x, w, f, _) in &frames {
                    if f.flag == Some(Flag::Pick) {
                        paint_frame_box(window, f, rect(*x, *w), BoxInk::Strip, inks.paper, 1.0, inks.plain);
                    }
                }
                // The horizontal overlay scroll bar along the bottom edge.
                let (opacity, wide) = bar;
                if opacity > 0.0
                    && let Some((x, length)) = rules::bar_knob(scroll, content_width, f32::from(bounds.size.width) as f64)
                {
                    let height = if wide { rules::BAR_WIDE } else { rules::BAR_WIDTH } as f32;
                    let r = Bounds {
                        origin: point(
                            bounds.origin.x + px(x as f32),
                            bounds.origin.y + bounds.size.height - px(rules::BAR_INSET as f32 + height),
                        ),
                        size: size(px(length as f32), px(height)),
                    };
                    window.paint_quad(fill(r, inks.paper.opacity(0.5 * opacity)).corner_radii(px(height / 2.0)));
                }
            });
        },
    )
    .size_full();

    Some(
        div()
            .id("filmstrip")
            .w_full()
            .h(px(rules::STRIP as f32))
            .flex_shrink_0()
            .bg(app.theme.film)
            .when(app.strip.on_badge, |d| d.cursor_pointer())
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
                if this.strip.bar_dragging() {
                    return;
                }
                let bar_hover = this.strip.pressed.is_none() && this.strip.on_bar(event.position);
                let mut changed = false;
                if bar_hover != this.strip.bar_hover {
                    this.strip.bar_hover = bar_hover;
                    this.strip.scrolled_at = Some(Instant::now());
                    changed = true;
                }
                let hover = if bar_hover { None } else { index_at(&this.strip, event.position) };
                let on_badge = hover.is_some() && strip_badge(&this.strip, event.position).is_some();
                if this.strip.on_badge != on_badge {
                    this.strip.on_badge = on_badge;
                    changed = true;
                }
                if this.strip.hover != hover {
                    this.strip.hover = hover;
                    changed = true;
                }
                if changed {
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, hovering: &bool, _window, cx| {
                if !*hovering {
                    let mut changed = std::mem::take(&mut this.strip.on_badge);
                    if this.strip.hover.take().is_some() || this.strip.pressed.take().is_some() {
                        changed = true;
                    }
                    if this.strip.bar_hover {
                        this.strip.bar_hover = false;
                        this.strip.scrolled_at = Some(Instant::now());
                        changed = true;
                    }
                    if changed {
                        cx.notify();
                    }
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    this.close_menu();
                    window.focus(&this.focus_handle.clone(), cx);
                    if this.strip.on_bar(event.position) {
                        if let Some((left, length)) = this.strip.knob() {
                            let local_x = f32::from(event.position.x - this.strip.bounds.get().origin.x) as f64;
                            if local_x >= left && local_x < left + length {
                                this.strip.bar_drag = Some(local_x - left);
                                this.strip.glide = None;
                                this.strip.scrolled_at = Some(Instant::now());
                            } else {
                                let page = this.strip.visible_width();
                                scroll_by(this, if local_x < left { -page } else { page });
                            }
                            this.strip.pressed = None;
                            this.strip.hover = None;
                            cx.stop_propagation();
                            cx.notify();
                            return;
                        }
                    }
                    if this.model.cropping() {
                        return;
                    }
                    this.strip.pressed = index_at(&this.strip, event.position);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &MouseUpEvent, _window, cx| {
                    if bar_drag_end(this, event.position) {
                        cx.notify();
                        return;
                    }
                    let pressed = this.strip.pressed.take();
                    cx.notify();
                    let Some(index) = pressed.filter(|&i| index_at(&this.strip, event.position) == Some(i)) else { return };
                    let cell = this.strip.cells[index].clone();
                    if let Some((_, half)) = strip_badge(&this.strip, event.position).filter(|_| !event.modifiers.modified()) {
                        this.model.pick_version(&cell.want.item, half);
                    } else if this.model.shelf.library.is_some() {
                        click(&mut this.model, &cell.want.item, &event.modifiers, !cell.open);
                    } else if !cell.open {
                        this.model.open(&cell.want.item.photo);
                    }
                    this.after_model_update(cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    if this.model.cropping() || this.model.shelf.library.is_none() || this.strip.on_bar(event.position) {
                        return;
                    }
                    let Some(index) = index_at(&this.strip, event.position) else { return };
                    let item = this.strip.cells[index].want.item.clone();
                    this.open_library_menu(item, event.position, cx);
                }),
            )
            .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
                let (dx, dy, notch) = match event.delta {
                    ScrollDelta::Pixels(p) => (f32::from(p.x) as f64, f32::from(p.y) as f64, false),
                    ScrollDelta::Lines(l) => (l.x as f64, l.y as f64, true),
                };
                // Sideways first (a touchpad's), else the wheel's turn.
                let raw = if dx.abs() > dy.abs() { -dx } else { -dy };
                if notch {
                    wheel(this, raw * rules::WHEEL_STEP, true);
                } else {
                    wheel(this, raw, false);
                }
                cx.notify();
            }))
            .child(picture)
            .into_any_element(),
    )
}

/// The pair whose badge is under a window point, and which half.
fn strip_badge(strip: &StripState, at: Point<Pixels>) -> Option<(usize, Version)> {
    let index = index_at(strip, at)?;
    let origin = strip.bounds.get().origin + point(px((strip.layout.xs[index] - strip.scroll) as f32), px(rules::STRIP_TOP as f32));
    let picture = Bounds { origin, size: size(px(strip.layout.widths[index] as f32), px(rules::PICTURE as f32)) };
    Some((index, badge_at(&strip.cells[index], picture, at, true)?))
}

/// The frame under a window point, if it's on a picture.
pub fn index_at(strip: &StripState, at: Point<Pixels>) -> Option<usize> {
    let b = strip.bounds.get();
    let (x, y) = (f32::from(at.x - b.origin.x) as f64, f32::from(at.y - b.origin.y) as f64);
    (y >= rules::STRIP_TOP && y <= rules::STRIP_TOP + rules::PICTURE && x >= 0.0 && x < f32::from(b.size.width) as f64)
        .then(|| strip.layout.hit(x + strip.scroll))
        .flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clicks_select_open_toggle_and_extend() {
        let items: Vec<Item> = (0..5).map(|i| Item::photo(format!("/roll/DSC_{i:04}.NEF"))).collect();
        let mut selection = Selection::default();
        let plain = Modifiers::default();
        let toggle = if cfg!(target_os = "macos") { Modifiers { platform: true, ..Default::default() } } else { Modifiers { control: true, ..Default::default() } };
        let shift = Modifiers { shift: true, ..Default::default() };
        let order_calls = StdCell::new(0usize);
        let order = || {
            order_calls.set(order_calls.get() + 1);
            items.clone()
        };
        assert!(click_selection(&mut selection, &items[1], &plain, order), "a plain click opens");
        assert_eq!(order_calls.get(), 0, "plain click does not build order");
        assert!(!click_selection(&mut selection, &items[3], &toggle, order), "a toggle doesn't");
        assert_eq!(order_calls.get(), 0, "non-current toggle does not build order");
        assert_eq!(selection.selected().len(), 2);
        assert_eq!(selection.current(), Some(&items[1]));
        click_selection(&mut selection, &items[3], &toggle, order);
        assert_eq!(selection.selected().len(), 1, "toggled off again");
        assert!(!click_selection(&mut selection, &items[4], &shift, order));
        assert_eq!(order_calls.get(), 1, "shift click builds order");
        // The toggle moved the anchor to 3, as in Finder and Explorer.
        assert_eq!(selection.selected(), &std::collections::HashSet::from([items[1].clone(), items[3].clone(), items[4].clone()]));
        click_selection(&mut selection, &items[0], &plain, order);
        assert_eq!(selection.selected().len(), 1);
        assert_eq!(order_calls.get(), 1);
    }

    #[test]
    fn natural_order_matches_explorer_and_finder() {
        let mut names = vec!["IMG_10.jpg", "img_2.JPG", "IMG_1.jpg", "DSC_0100.NEF", "DSC_099.NEF", "a.jpg"];
        names.sort_by(|a, b| natural_order(a, b));
        assert_eq!(names, vec!["a.jpg", "DSC_099.NEF", "DSC_0100.NEF", "IMG_1.jpg", "img_2.JPG", "IMG_10.jpg"]);
    }

    #[test]
    fn the_badge_says_which_files_there_are_and_picks_one() {
        let cell = |name: &str, pair: bool| Cell {
            want: Want { item: Item::photo(name), key: None, loose: None },
            name: name.into(),
            summary: Summary::default(),
            open: false,
            pair,
            version: pair.then_some(Version::Jpeg),
            lone: None,
        };
        let words = |cells: &[(&str, bool)]| {
            let mut cells: Vec<Cell> = cells.iter().map(|(name, pair)| cell(name, *pair)).collect();
            name_lone_files(&mut cells);
            cells.iter().map(|c| c.lone).collect::<Vec<_>>()
        };
        assert_eq!(words(&[("/a.DNG", true), ("/b.DNG", false), ("/c.JPG", false), ("/d.tif", false)]), [None, Some("RAW"), Some("JPG"), None]);
        assert_eq!(words(&[("/b.DNG", false), ("/c.jpeg", false)]), [Some("RAW"), Some("JPG")]);
        assert_eq!(words(&[("/a.jpg", false), ("/b.jpg", false)]), [None, None], "one kind: nothing to tell apart");

        for (width, in_strip) in [(240.0, false), (60.0, true)] {
            let r = Bounds { origin: point(px(10.0), px(20.0)), size: size(px(width), px(100.0)) };
            let ([raw, jpeg], _) = badge(r, in_strip);
            assert!(r.contains(&raw.origin) && r.contains(&jpeg.center()), "inside the picture");
            let pair = cell("/a.DNG", true);
            assert_eq!(badge_at(&pair, r, raw.center(), in_strip), Some(Version::Raw));
            assert_eq!(badge_at(&pair, r, jpeg.center(), in_strip), Some(Version::Jpeg));
            assert_eq!(badge_at(&pair, r, r.origin, in_strip), None);
            assert_eq!(badge_at(&cell("/b.DNG", false), r, jpeg.center(), in_strip), None, "one file: nothing to pick");
        }
    }

    #[test]
    fn hit_testing_follows_scroll_and_ignores_the_rebate() {
        let mut strip = StripState::default();
        strip.layout = StripLayout::new(vec![100.0, 200.0, 150.0]);
        strip.bounds.set(Bounds { origin: point(px(10.0), px(500.0)), size: size(px(300.0), px(rules::STRIP as f32)) });
        let y = px(500.0 + rules::STRIP_TOP as f32 + 20.0);
        assert_eq!(index_at(&strip, point(px(15.0), y)), Some(0));
        assert_eq!(index_at(&strip, point(px(10.0 + 150.0), y)), Some(1));
        assert_eq!(index_at(&strip, point(px(15.0), px(500.0 + rules::STRIP as f32 - 2.0))), None, "the rebate under the frames");
        strip.scroll = 200.0;
        strip.clamp();
        assert_eq!(index_at(&strip, point(px(10.0 + 150.0), y)), Some(2));
        let r = strip.frame_in_window(2).unwrap();
        assert!((f32::from(r.origin.x) - (10.0 + strip.layout.xs[2] as f32 - strip.scroll as f32)).abs() < 0.01);
        assert!(strip.on_screen().contains(&2));
    }

    #[test]
    fn glide_eases_to_its_target() {
        let mut strip = StripState::default();
        strip.layout = StripLayout::new(vec![200.0; 20]);
        strip.bounds.set(Bounds { origin: point(px(0.0), px(0.0)), size: size(px(600.0), px(158.0)) });
        let now = Instant::now();
        strip.glide = Some(Glide::Centre { from: 0.0, to: 1000.0, started: now - Duration::from_millis(rules::GLIDE_MS as u64 / 2) });
        assert!(step_glide(&mut strip, now).0);
        assert!(strip.scroll > 300.0 && strip.scroll < 700.0, "halfway along the smoothstep: {}", strip.scroll);
        strip.glide = Some(Glide::Centre { from: 0.0, to: 1000.0, started: now - Duration::from_millis(rules::GLIDE_MS as u64 + 10) });
        assert!(!step_glide(&mut strip, now).0);
        assert!((strip.scroll - 1000.0).abs() < 1e-6);
    }

    #[test]
    fn wheel_glide_and_overlay_scrollbar_behave_as_expected() {
        let mut strip = StripState::default();
        strip.layout = StripLayout::new(vec![200.0; 20]);
        strip.bounds.set(Bounds { origin: point(px(10.0), px(500.0)), size: size(px(600.0), px(rules::STRIP as f32)) });

        // Overlay bar is hidden until scrolled or hovered.
        assert_eq!(strip.bar_look(), (0.0, false));
        assert!(strip.knob().is_some());

        // Bottom reach zone hits the bar; above it does not.
        assert!(strip.on_bar(point(px(100.0), px(500.0 + rules::STRIP as f32 - 4.0))));
        assert!(!strip.on_bar(point(px(100.0), px(500.0 + 40.0))));

        // Wheel glide advances smoothly and shows the bar.
        let now = Instant::now();
        strip.glide = Some(Glide::Wheel { to: 300.0, ticked: now - Duration::from_millis(40) });
        let (gliding, moved) = step_glide(&mut strip, now);
        assert!(gliding && moved);
        assert!(strip.scroll > 100.0 && strip.scroll < 300.0);
        assert_eq!(strip.bar_look(), (1.0, false));

        // Hovering widens the bar and keeps it opaque even long after scrolling.
        strip.scrolled_at = Some(now - Duration::from_secs(10));
        assert_eq!(strip.bar_look(), (0.0, false));
        strip.bar_hover = true;
        assert_eq!(strip.bar_look(), (1.0, true));

        // When everything fits, no bar is shown or hit-tested.
        strip.layout = StripLayout::new(vec![100.0; 3]);
        assert!(strip.knob().is_none());
        assert!(!strip.on_bar(point(px(100.0), px(500.0 + rules::STRIP as f32 - 4.0))));
        assert_eq!(strip.bar_look(), (0.0, false));
    }

    #[test]
    fn launch_and_resize_centre_the_open_frame() {
        let mut strip = StripState::default();
        strip.cells = (0..10)
            .map(|i| Cell {
                want: Want { item: Item::photo(format!("/roll/DSC_{i:04}.NEF")), key: None, loose: None },
                name: format!("DSC_{i:04}.NEF"),
                summary: Summary::default(),
                open: i == 5,
                pair: false,
                version: None,
                lone: None,
            })
            .collect();
        strip.layout = StripLayout::new(vec![180.0; 10]);
        // First relist happened before bounds were measured (`visible_width == 0`).
        strip.needs_centre = true;
        assert!(!strip.sync_width(0.0));
        assert!(strip.needs_centre);

        // Once the strip paints with real width 600 px, open frame #5 centres immediately.
        strip.bounds.set(Bounds { origin: point(px(0.0), px(0.0)), size: size(px(600.0), px(158.0)) });
        assert!(strip.sync_width(600.0));
        assert!(!strip.needs_centre);
        let expected_600 = rules::centred(strip.layout.middle(5), 600.0, strip.layout.width);
        assert!((strip.scroll - expected_600).abs() < 1e-6);

        // Window/inspector resize to 800 px re-centres cleanly.
        strip.bounds.set(Bounds { origin: point(px(0.0), px(0.0)), size: size(px(800.0), px(158.0)) });
        assert!(strip.sync_width(800.0));
        let expected_800 = rules::centred(strip.layout.middle(5), 800.0, strip.layout.width);
        assert!((strip.scroll - expected_800).abs() < 1e-6);
    }

    #[test]
    fn grid_click_does_not_dirty_strip_unless_filter_current_changes() {
        let dir = std::env::temp_dir().join(format!("negs-strip-click-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("photos")).unwrap();
        for name in ["a.jpg", "b.jpg", "c.jpg"] {
            std::fs::write(dir.join("photos").join(name), b"jpg").unwrap();
        }
        let config = negs_library::Config {
            data: Path::new(env!("CARGO_MANIFEST_DIR")).join("../data"),
            app: "test".into(),
            bin: Box::new(negs_library::FolderBin::new(dir.join("bin"))),
            pairing: true,
            jpeg_until_edited: true,
            sidecars: true,
            id_seed: Some(11),
        };
        let mut model = Model::new(negs_app::session::Preferences::default());
        let mut library = negs_library::Library::new(dir.join("photos"), config).unwrap();
        let a = Item::photo(dir.join("photos/a.jpg"));
        let b = Item::photo(dir.join("photos/b.jpg"));
        library.set_flag(&[b.clone()], Some(Flag::Pick));
        model.shelf.library = Some(library);
        model.shelf.in_grid = true;
        model.shelf.selection.select(&a);

        // Unfiltered plain click: only CHROME dirty, never STRIP.
        model.dirty = 0;
        click(&mut model, &b, &Modifiers::default(), false);
        assert_eq!(model.dirty, dirty::CHROME);
        assert_eq!(model.shelf.selection.current(), Some(&b));

        // Unfiltered toggle click: only CHROME dirty, never STRIP.
        model.dirty = 0;
        let toggle = if cfg!(target_os = "macos") { Modifiers { platform: true, ..Default::default() } } else { Modifiers { control: true, ..Default::default() } };
        click(&mut model, &a, &toggle, false);
        assert_eq!(model.dirty, dirty::CHROME);
        assert!(model.shelf.selection.contains(&a) && model.shelf.selection.contains(&b));

        // Filtered grid: changing current MUST dirty STRIP (pinned photo changes).
        let mut filter = negs_library::Filter::default();
        filter.toggle_flag(negs_library::FlagFilter::Pick);
        model.shelf.library.as_mut().unwrap().set_filter(filter);
        model.dirty = 0;
        click(&mut model, &a, &Modifiers::default(), false);
        assert_eq!(model.dirty, dirty::CHROME | dirty::STRIP);

        // Filtered grid: clicking the already-current photo does NOT dirty STRIP.
        model.dirty = 0;
        click(&mut model, &a, &Modifiers::default(), false);
        assert_eq!(model.dirty, dirty::CHROME);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn hold_with_glide_shifts_wheel_target_instead_of_pulling_backward() {
        let mut strip = StripState::default();
        strip.layout = StripLayout::new(vec![150.0; 20]);
        strip.bounds.set(Bounds { origin: point(px(0.0), px(0.0)), size: size(px(600.0), px(rules::STRIP as f32)) });
        strip.scroll = 1000.0;
        let now = Instant::now();
        strip.glide = Some(Glide::Wheel { to: 1100.0, ticked: now - Duration::from_millis(16) });

        // Frames to the left widen by +100 each (total +500), shifting anchor right.
        let mut widths = vec![150.0; 20];
        for w in widths.iter_mut().take(5) {
            *w = 250.0;
        }
        let next = StripLayout::new(widths);
        hold_with_glide(&mut strip, &next, 10, 600.0);
        strip.layout = next;
        let after_hold = strip.scroll;
        assert!(after_hold > 1100.0, "hold shifted scroll past old wheel target");

        let (gliding, moved) = step_glide(&mut strip, now);
        assert!(gliding && moved);
        assert!(strip.scroll > after_hold, "strip wheel glide continues right instead of jumping back");
    }
}
