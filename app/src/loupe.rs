//! A larger view of the grid's selection. A cold miss reads the embedded
//! preview, never the image engine. Keep only the current frame and neighbours,
//! as large as the window shows them; zooming in reads the current one whole.
//! Of a RAW and its camera JPEG it shows the version kept, or both side by
//! side. The RAW is developed: its embedded preview is the camera's picture too.
//! Under it, the photographs either side (`filmstrip`).
mod filmstrip;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{AnyElement, Bounds, Context, CursorStyle, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Point, Styled, Window, div, prelude::FluentBuilder, px};
use negs_app::{edited_store, sheet_rules::ThumbSize, thumbnail, transfer};
use negs_library::{Flag, Item, Version};

use crate::{
    NegsApp, grid, library_view,
    theme_gpui::scale,
    thumbs::{self, Thumb},
    widgets::controls::{GUTTER, ROW_HEIGHT},
};

/// Below the title bar and the filter's sentence.
const TOP: f32 = crate::titlebar::TITLEBAR_HEIGHT + negs_app::sheet_rules::SENTENCE as f32;
/// The longest side read for a zoom: every pixel of a 45 MP picture.
const FULL: u32 = 8192;
/// Sizes to fit the window are rounded up to this, so dragging its edge
/// doesn't read the photograph again at each step.
const STEP: u32 = 256;

/// What a frame shows of its photograph.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum View {
    /// A photograph without a camera JPEG beside it.
    Whole,
    Raw,
    Jpeg,
}

type Key = (Item, View);

/// The RAW's own picture, after the camera's.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum Develop {
    #[default]
    Wanted,
    Running,
    Shown,
    Failed,
}

#[derive(Default)]
struct Frame {
    /// The edits it was read for: they may turn the camera's picture.
    look: Option<String>,
    /// As large as the window needs.
    fit: Option<Arc<Thumb>>,
    /// Every pixel, kept only while zoomed in.
    full: Option<Arc<Thumb>>,
    /// None until `fit` was read, or couldn't be.
    info: Option<String>,
    /// The size `fit` was last asked for at.
    asked: u32,
    /// `fit` is all there is.
    whole: bool,
    reading_full: bool,
    develop: Develop,
}

impl Frame {
    fn zoomed(&self) -> Option<&Arc<Thumb>> {
        self.full.as_ref().or(self.fit.as_ref().filter(|_| self.whole))
    }
}

/// The long side to read for a view of this size, in points.
fn fitting(width: f32, height: f32, scale: f32) -> u32 {
    ((width.max(height) * scale).ceil().max(1.) as u32).next_multiple_of(STEP).min(FULL)
}

/// A JPEG may be read up to 1/8 short of the size asked for, never more:
/// a smaller one has no more pixels to give.
fn is_whole(long_side: u32, asked: u32) -> bool {
    u64::from(long_side) * 8 < u64::from(asked) * 7
}

/// A press on the zoomed photograph. It drags the photograph; released where
/// it began, it zooms out.
struct Grab {
    at: Point<Pixels>,
    moved: bool,
}

/// A press moves this far before it's a drag.
const DRAG_START: f64 = 3.;
/// A mouse wheel's notch, in points.
const NOTCH: f32 = 60.;

/// How far along a zoomed photograph the view is (0…1), after moving it by
/// `by`: `whole` is its length, `shown` that of the fitted one.
fn panned(at: f32, by: f32, shown: f32, whole: f32) -> f32 {
    if whole <= shown { at } else { (at - by / (whole - shown)).clamp(0., 1.) }
}

#[derive(Default)]
pub struct Loupe {
    pub shown: bool,
    pinned: Option<Item>,
    current: Option<Item>,
    /// What's shown of `current`: both of a pair while comparing them.
    views: Vec<View>,
    /// Comparing the RAW with its JPEG, whichever photograph is current.
    versions: bool,
    frames: HashMap<Key, Frame>,
    zoom: Option<(f32, f32)>,
    grab: Option<Grab>,
    /// Where each of `views` is.
    bounds: Rc<[Cell<Option<Bounds<Pixels>>>; 2]>,
    small: bool,
    pending: usize,
    /// One develop at a time: arrowing past photographs doesn't queue them.
    developing: bool,
    film: filmstrip::Filmstrip,
}

impl Loupe {
    pub fn comparing(&self) -> bool {
        self.pinned.is_some() || self.comparing_versions()
    }

    pub fn comparing_versions(&self) -> bool {
        self.versions && self.views.len() != 1
    }

    /// The current photograph's frame in one of `views`, and where it is.
    fn placed(&self, place: usize) -> Option<(&Frame, Bounds<Pixels>)> {
        let key = (self.current.clone()?, *self.views.get(place)?);
        Some((self.frames.get(&key)?, self.bounds[place].get()?))
    }

    /// The one under `at`, else the first.
    fn under(&self, at: Point<Pixels>) -> Option<(&Frame, Bounds<Pixels>)> {
        self.placed(1).filter(|(_, b)| b.contains(&at)).or_else(|| self.placed(0))
    }

    /// False while it's fitted, or not read whole yet.
    fn pan(&mut self, by: Point<Pixels>, scale: f32) -> bool {
        // Side by side, one may be whole before the other.
        let whole = |place| self.placed(place).and_then(|(frame, shown)| Some((frame.zoomed()?, shown)));
        let Some((whole, shown)) = whole(0).or_else(|| whole(1)) else { return false };
        let (width, height) = (whole.width as f32 / scale, whole.height as f32 / scale);
        let Some((x, y)) = &mut self.zoom else { return false };
        *x = panned(*x, by.x.into(), shown.size.width.into(), width);
        *y = panned(*y, by.y.into(), shown.size.height.into(), height);
        true
    }
}

pub fn show(app: &mut NegsApp) {
    if let Some(item) = app.model.shelf.selection.current().cloned() {
        app.model.shelf.selection.select(&item);
        app.library_view.loupe.shown = true;
    }
}

/// The grid asks for its own thumbnails again.
fn leave(app: &mut NegsApp) {
    app.library_view.loupe = Loupe::default();
    app.thumbs.end_large();
    app.grid.request_synced = u64::MAX;
}

pub fn hide(app: &mut NegsApp) {
    leave(app);
    if let Some(index) = app.grid.cells.iter().position(|c| Some(&c.want.item) == app.model.shelf.selection.current()) {
        grid::reveal(app, index);
    }
}

/// Something in the grid for `compare`: two photographs, or a RAW and its JPEG.
pub fn can_compare(app: &NegsApp) -> bool {
    let selected = app.model.shelf.selection.selected();
    selected.len() == 2 || selected.len() == 1 && app.model.chosen_version().is_some()
}

/// Shows `item`'s RAW and JPEG side by side.
pub fn compare_versions(app: &mut NegsApp, item: &Item) {
    app.model.shelf.selection.select(item);
    show(app);
    let loupe = &mut app.library_view.loupe;
    (loupe.pinned, loupe.versions, loupe.zoom) = (None, true, None);
}

/// With two selected, C pins the other photo; with one, it's the RAW beside
/// its JPEG. The editor's comparison is still available for an open
/// photograph.
pub fn compare(app: &mut NegsApp) -> bool {
    if !app.grid.shown {
        return false;
    }
    if std::mem::take(&mut app.library_view.loupe.versions) {
        return true;
    }
    if app.library_view.loupe.comparing() {
        hide(app);
        return true;
    }
    let items = app.model.ordered_selection();
    if let [item] = items.as_slice()
        && app.model.version(item).is_some()
    {
        compare_versions(app, item);
        return true;
    }
    if items.len() != 2 {
        return false;
    }
    app.library_view.loupe.pinned = items.into_iter().find(|i| Some(i) != app.model.shelf.selection.current());
    show(app);
    true
}

pub fn key(app: &mut NegsApp, event: &KeyDownEvent, window: &Window) -> bool {
    let active = app.library_view.loupe.shown;
    match event.keystroke.key.as_str() {
        // As in Lightroom: it opens Loupe, then zooms.
        "space" if active => {
            if !event.is_held {
                zoom(app, window.mouse_position(), window.scale_factor());
            }
        }
        "space" | "e" => {
            if !event.is_held {
                if active {
                    hide(app);
                } else {
                    show(app);
                }
            }
        }
        "escape" if active => {
            if !std::mem::take(&mut app.library_view.loupe.versions) {
                hide(app);
            }
        }
        // One row of photographs here, so up and down follow it too.
        "left" | "up" if active => app.model.step_photo(-1),
        "right" | "down" if active => app.model.step_photo(1),
        _ => return false,
    }
    true
}

/// Space, a click, or Z (`ToggleZoomFit`, whose key binding comes before `key`).
pub fn zoom(app: &mut NegsApp, at: Point<Pixels>, scale: f32) {
    let loupe = &mut app.library_view.loupe;
    loupe.grab = None;
    if loupe.zoom.take().is_some() {
        for frame in loupe.frames.values_mut() {
            frame.full = None;
        }
        return;
    }
    let Some((frame, b)) = loupe.under(at) else { return };
    let Some(thumb) = &frame.fit else { return };
    let w = f32::from(b.size.width);
    let h = f32::from(b.size.height);
    if frame.whole && thumb.width as f32 <= w * scale && thumb.height as f32 <= h * scale {
        loupe.small = true;
        return;
    }
    loupe.zoom = Some(if b.contains(&at) { (f32::from(at.x - b.origin.x) / w, f32::from(at.y - b.origin.y) / h) } else { (0.5, 0.5) });
}

fn press(app: &mut NegsApp, at: Point<Pixels>, scale: f32) {
    let fitted = app.library_view.loupe.zoom.is_none();
    if fitted {
        zoom(app, at, scale);
    }
    // The press that zoomed in can go on dragging, but not zoom out again.
    let loupe = &mut app.library_view.loupe;
    loupe.grab = loupe.zoom.is_some().then_some(Grab { at, moved: fitted });
}

fn drag(app: &mut NegsApp, to: Point<Pixels>, scale: f32) -> bool {
    let loupe = &mut app.library_view.loupe;
    let Some(grab) = &mut loupe.grab else { return false };
    let by = to - grab.at;
    if !grab.moved && by.magnitude() < DRAG_START {
        return false;
    }
    (grab.at, grab.moved) = (to, true);
    loupe.pan(by, scale)
}

fn release(app: &mut NegsApp, at: Point<Pixels>, scale: f32) {
    if app.library_view.loupe.grab.take().is_some_and(|g| !g.moved) {
        zoom(app, at, scale);
    }
}

fn cached(store: &edited_store::Store, key: Option<String>) -> Option<(Vec<u8>, u32, u32)> {
    edited_store::decode(&std::fs::read(store.path(&key?)).ok()?)
}

/// Before each paint: the size to read at follows the window's.
pub fn fit(app: &mut NegsApp, window: &Window, cx: &mut Context<NegsApp>) {
    let size = window.viewport_size();
    let (width, height) = (f32::from(size.width), f32::from(size.height));
    let mut width = width - library_view::width(app, width as f64) as f32;
    let halves = app.library_view.loupe.pinned.is_some()
        || app.library_view.loupe.versions && app.model.shelf.selection.current().is_some_and(|i| app.model.version(i).is_some());
    if halves {
        width /= 2.;
    }
    let film = if filmstrip::shown(app) { filmstrip::HEIGHT } else { 0. };
    let height = height - TOP - library_view::TOOLBAR_HEIGHT - ROW_HEIGHT - film;
    app.library_view.loupe_pixels = fitting(width, height, window.scale_factor());
    sync(app, cx);
}

/// The version kept of `item`: the RAW, of both.
fn kept(app: &NegsApp, item: &Item) -> View {
    match app.model.version(item) {
        None => View::Whole,
        Some(Version::Jpeg) => View::Jpeg,
        Some(_) => View::Raw,
    }
}

/// The camera's picture stands in for the RAW of one neither edited nor
/// chosen: looking through a card shouldn't develop each.
fn develops(app: &NegsApp, (item, view): &Key) -> bool {
    if *view != View::Raw {
        return false;
    }
    let summary = app.model.shelf.library.as_ref().map(|l| l.summary(item)).unwrap_or_default();
    app.library_view.loupe.versions || summary.edited || summary.version.is_some()
}

/// Before a file is read on a background thread.
fn reading() {
    #[cfg(windows)]
    {
        thread_local! { static COM: () = thumbnail::com_thread(); }
        COM.with(|_| ());
    }
}

/// Develops the RAW shown, once what's kept of it is on screen; whole when
/// zoomed in. The camera's picture stays if it can't be.
fn develop(app: &mut NegsApp, key: &Key, pixels: u32, cx: &mut Context<NegsApp>) {
    let loupe = &app.library_view.loupe;
    let Some(frame) = loupe.frames.get(key) else { return };
    let full = match frame.develop {
        Develop::Wanted => false,
        Develop::Shown if loupe.zoom.is_some() && !frame.whole && frame.full.is_none() => true,
        _ => return,
    };
    if loupe.developing || frame.info.is_none() {
        return;
    }
    let asked = if full { FULL } else { pixels };
    let Some(work) = app.thumbs.develop_large(&app.model, &key.0, asked) else {
        if let Some(frame) = app.library_view.loupe.frames.get_mut(key) {
            frame.develop = Develop::Failed;
        }
        return;
    };
    let loupe = &mut app.library_view.loupe;
    loupe.developing = true;
    let frame = loupe.frames.get_mut(key).expect("just read");
    if full {
        frame.reading_full = true;
    } else {
        frame.develop = Develop::Running;
    }
    let (key, look, owner) = (key.clone(), frame.look.clone(), loupe.bounds.clone());
    let task = cx.background_executor().spawn(async move {
        reading();
        work()
    });
    cx.spawn(async move |this, cx| {
        let thumb = task.await;
        let _ = this.update(cx, |app, cx| {
            let loupe = &mut app.library_view.loupe;
            if !Rc::ptr_eq(&owner, &loupe.bounds) {
                return;
            }
            loupe.developing = false;
            let zoomed = loupe.zoom.is_some() && loupe.current.as_ref() == Some(&key.0);
            if let Some(frame) = loupe.frames.get_mut(&key).filter(|f| f.look == look) {
                if full {
                    frame.reading_full = false;
                    let more = thumb.as_ref().zip(frame.fit.as_ref()).is_some_and(|(all, fit)| all.width > fit.width);
                    if !more {
                        frame.whole = true;
                    } else if zoomed {
                        frame.full = thumb;
                    }
                } else if let Some(thumb) = thumb {
                    frame.whole = is_whole(thumb.width.max(thumb.height), asked);
                    frame.fit = Some(thumb);
                    // The window grew meanwhile: again, as large.
                    frame.develop = if frame.asked > asked && !frame.whole { Develop::Wanted } else { Develop::Shown };
                } else {
                    frame.develop = Develop::Failed;
                }
            }
            cx.notify();
            sync(app, cx);
        });
    })
    .detach();
}

pub fn sync(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    let pixels = app.library_view.loupe_pixels;
    if !app.library_view.loupe.shown || pixels == 0 {
        return;
    }
    let Some(current) = app.model.shelf.selection.current().cloned().filter(|_| app.grid.shown) else {
        leave(app);
        return;
    };
    let shown = kept(app, &current);
    let paired = shown != View::Whole;
    let loupe = &mut app.library_view.loupe;
    if let Some(pin) = &loupe.pinned
        && !app.model.shelf.library.as_ref().is_some_and(|l| l.is_shown(pin, None))
    {
        loupe.pinned = None;
    }
    if loupe.current.as_ref() != Some(&current) {
        loupe.current = Some(current.clone());
        loupe.zoom = None;
        loupe.grab = None;
        loupe.small = false;
        loupe.bounds.iter().for_each(|b| b.set(None));
        for frame in loupe.frames.values_mut() {
            frame.full = None;
        }
    }
    loupe.views = if loupe.versions && paired { vec![View::Raw, View::Jpeg] } else { vec![shown] };
    let mut wanted: Vec<Key> = loupe.views.iter().map(|v| (current.clone(), *v)).collect();
    let views = wanted.len();
    // The other version, for J.
    if paired && views == 1 {
        wanted.push((current.clone(), if shown == View::Raw { View::Jpeg } else { View::Raw }));
    }
    let mut others: Vec<Item> = loupe.pinned.clone().into_iter().collect();
    if let Some(i) = app.grid.cells.iter().position(|c| c.want.item == current) {
        for j in [i.wrapping_sub(1), i + 1] {
            if let Some(cell) = app.grid.cells.get(j) {
                others.push(cell.want.item.clone());
            }
        }
    }
    wanted.extend(others.into_iter().map(|item| {
        let view = kept(app, &item);
        (item, view)
    }));
    for key in &wanted[..views] {
        if develops(app, key) {
            develop(app, key, pixels, cx);
        }
    }
    let raws: Vec<bool> = wanted.iter().map(|key| develops(app, key)).collect();
    let loupe = &mut app.library_view.loupe;
    loupe.frames.retain(|i, _| wanted.contains(i));
    for (place, (key, develops)) in wanted.into_iter().zip(raws).enumerate() {
        let (item, view) = &key;
        if loupe.pending == 3 {
            break;
        }
        let library = app.model.shelf.library.as_ref();
        let summary = library.map(|l| l.summary(item)).unwrap_or_default();
        // Of the edits, only a turn shows on the camera's JPEG.
        let look = match view {
            View::Jpeg => Some(format!("{} {}", summary.flip, summary.turns)),
            _ => library.and_then(|l| l.look(item)).map(str::to_owned),
        };
        let frame = loupe.frames.entry(key.clone()).or_default();
        if frame.look != look {
            // Edited: what's shown stays until it's read again.
            *frame = Frame { fit: frame.fit.take(), look: look.clone(), ..Frame::default() };
        }
        let full = frame.fit.is_some() && !frame.whole && frame.full.is_none() && !frame.reading_full && loupe.zoom.is_some() && place < views && !(develops && frame.develop != Develop::Failed);
        if full {
            frame.reading_full = true;
        } else if frame.asked < pixels && !frame.whole {
            frame.asked = pixels;
        } else {
            continue;
        }
        loupe.pending += 1;
        let asked = if full { FULL } else { pixels };
        let kept = app.model.kept_key(item).map(|k| k.0).filter(|_| *view != View::Jpeg);
        let edited = thumbs::developed_want(&app.model, item, None).key.filter(|_| *view != View::Jpeg);
        let path = match view {
            View::Jpeg => library.and_then(|l| l.camera_jpeg(&item.photo)).unwrap_or(&item.photo).to_path_buf(),
            _ => item.photo.clone(),
        };
        let display = app.canvas.display_profile.transform.clone();
        let task = cx.background_executor().spawn(async move {
            reading();
            // A frame read whole for a zoom had no develop kept: it stays the
            // camera's picture.
            let kept = if full { None } else { cached(edited_store::renders(), kept).or_else(|| cached(edited_store::thumbnails(), edited)) };
            let developed = kept.is_some();
            let camera = || {
                let (bgra, w, h) = thumbnail::read(&path, asked)?;
                Some(if summary.flip || summary.turns != 0 { thumbs::turn(&bgra, w, h, summary.flip, summary.turns) } else { (bgra, w, h) })
            };
            let thumb = kept.or_else(camera).and_then(|(bgra, w, h)| thumbs::make_thumb(bgra, w, h, false, display.as_deref()));
            let whole = developed || thumb.as_ref().is_none_or(|t| is_whole(t.width.max(t.height), asked));
            let info = (!full).then(|| {
                let (date, camera) = transfer::info(&path);
                format!("{date}  {camera}")
            });
            (thumb, whole, info, developed)
        });
        let owner = loupe.bounds.clone();
        cx.spawn(async move |this, cx| {
            let (thumb, whole, info, developed) = task.await;
            let _ = this.update(cx, |app, cx| {
                let loupe = &mut app.library_view.loupe;
                if !Rc::ptr_eq(&owner, &loupe.bounds) {
                    return;
                }
                loupe.pending -= 1;
                let zoomed = loupe.zoom.is_some() && loupe.current.as_ref() == Some(&key.0);
                if let Some(frame) = loupe.frames.get_mut(&key).filter(|f| f.look == look) {
                    if full {
                        frame.reading_full = false;
                        let more = thumb.as_ref().zip(frame.fit.as_ref()).is_some_and(|(all, fit)| all.width > fit.width);
                        if !more {
                            frame.whole = true;
                        } else if zoomed {
                            frame.full = thumb;
                        }
                    } else if frame.asked == asked && develops && frame.develop != Develop::Failed {
                        // A develop kept as large as this will do; another
                        // stays until there's one.
                        let large = developed && thumb.as_ref().is_some_and(|t| !is_whole(t.width.max(t.height), asked));
                        if large || frame.fit.is_none() {
                            frame.fit = thumb;
                        }
                        frame.info = info;
                        if frame.develop != Develop::Running {
                            frame.develop = if large { Develop::Shown } else { Develop::Wanted };
                        }
                    } else if frame.asked == asked {
                        (frame.fit, frame.whole, frame.info) = (thumb, whole, info);
                    }
                    cx.notify();
                }
                sync(app, cx);
            });
        })
        .detach();
    }
}

/// `place`: which of the current photograph's views it is, if it is one.
fn photo(app: &NegsApp, key: &Key, place: Option<usize>, window: &Window) -> impl IntoElement + use<> {
    let t = &app.theme;
    let loupe = &app.library_view.loupe;
    let (item, view) = key;
    let active = place.is_some();
    let frame = loupe.frames.get(key);
    // Fitted until every pixel is read.
    let zoom = loupe.zoom.filter(|_| active).and_then(|at| Some((at, frame?.zoomed()?.clone())));
    let thumb = zoom.as_ref().map(|z| z.1.clone()).or_else(|| frame?.fit.clone()).or_else(|| {
        let unedited = thumbs::unedited_look(&app.model, &item.photo);
        let want = if *view == View::Raw { thumbs::developed_want(&app.model, item, unedited) } else { thumbs::want(&app.model, item, unedited) };
        app.thumbs.shown(&want, ThumbSize::Large)
    });
    let summary = app.model.shelf.library.as_ref().map(|lib| lib.summary(item)).unwrap_or_default();
    let flag = match summary.flag {
        Some(Flag::Pick) => "Picked",
        Some(Flag::Reject) => "Rejected",
        None => "",
    };
    let status = if active && loupe.small {
        "Preview too small for 100%"
    } else {
        match frame.and_then(|f| f.info.as_ref().map(|info| (f, info))) {
            None => "Loading…",
            Some((f, _)) if f.fit.is_none() => "Preview unavailable",
            Some((f, _)) if f.reading_full && zoom.is_none() => "Loading…",
            // Until then it's the camera's picture, or a small one.
            Some((f, _)) if develops(app, key) && matches!(f.develop, Develop::Wanted | Develop::Running) => "Developing the RAW…",
            Some((_, info)) => info,
        }
    };
    let version = match view {
        View::Whole => None,
        View::Raw => Some(("RAW", Version::raw as fn(Version) -> bool)),
        View::Jpeg => Some(("Camera JPEG", Version::jpeg as fn(Version) -> bool)),
    };
    // Side by side, the one kept stands out.
    let version = version.map(|(word, keeps)| (word, !loupe.versions || app.model.version(item).is_some_and(keeps)));
    let caption = format!("{}    {}/5  {flag}    {status}", negs_app::model::file_name(&item.photo), summary.rating);
    let bounds = loupe.bounds.clone();
    let scale = window.scale_factor();
    let picture = gpui::canvas(
        |_, _, _| {},
        move |b, _, w, _| {
            let Some(thumb) = thumb else { return };
            let (width, height) = (thumb.width as f32, thumb.height as f32);
            let fit = (f32::from(b.size.width) / width).min(f32::from(b.size.height) / height);
            let rect = Bounds::centered_at(b.center(), gpui::size(px(width * fit), px(height * fit)));
            if let Some(place) = place {
                bounds[place].set(Some(rect));
            }
            let rect = if let Some(((x, y), _)) = zoom {
                let (dw, dh) = (px(width / scale), px(height / scale));
                let offset = gpui::point((rect.size.width - dw) * x, (rect.size.height - dh) * y);
                Bounds::new(rect.origin + offset, gpui::size(dw, dh))
            } else {
                rect
            };
            let _ = w.paint_image(rect, rect, Default::default(), thumb.image().clone(), 0, false);
        },
    )
    .size_full();
    div().flex_1().min_w_0().flex().flex_col().overflow_hidden().child(div().flex_1().min_h_0().overflow_hidden().child(picture)).child(
        div()
            .h(px(ROW_HEIGHT))
            .flex_shrink_0()
            .flex()
            .items_center()
            .px(px(GUTTER))
            .text_size(px(scale::STATUS))
            .text_color(t.label)
            .children(version.map(|(word, kept)| {
                let word = if loupe.versions && kept { format!("{word} · kept") } else { word.to_string() };
                div().flex_shrink_0().mr(px(GUTTER / 2.)).text_color(if kept { t.paper } else { t.dim }).child(word)
            }))
            .child(div().truncate().child(caption)),
    )
}

pub fn render(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    let film = filmstrip::render(app, window, cx);
    let loupe = &app.library_view.loupe;
    if !loupe.shown || !app.grid.shown {
        return None;
    }
    let current = app.model.shelf.selection.current()?;
    let left = app.grid.left();
    let mut photos = div()
        .flex_1()
        .min_h_0()
        .w_full()
        .flex()
        .gap(px(GUTTER / 2.))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|app, e: &gpui::MouseDownEvent, w, cx| {
                w.focus(&app.focus_handle.clone(), cx);
                press(app, e.position, w.scale_factor());
                cx.notify();
            }),
        )
        .on_mouse_move(cx.listener(|app, e: &gpui::MouseMoveEvent, w, cx| {
            if e.pressed_button != Some(MouseButton::Left) {
                app.library_view.loupe.grab = None;
            } else if drag(app, e.position, w.scale_factor()) {
                cx.notify();
            }
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(|app, e: &gpui::MouseUpEvent, w, cx| {
            release(app, e.position, w.scale_factor());
            cx.notify();
        }))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|app, _, _, _| app.library_view.loupe.grab = None))
        .on_scroll(cx.listener(|app, e: &gpui::ScrollEvent, w, cx| {
            if app.library_view.loupe.pan(e.delta.pixel_delta(px(NOTCH)), w.scale_factor()) {
                cx.notify();
            }
        }))
        .when(loupe.zoom.is_some(), |d| d.cursor(if loupe.grab.is_some() { CursorStyle::ClosedHand } else { CursorStyle::OpenHand }));
    if let Some(other) = &loupe.pinned {
        photos = photos.child(photo(app, &(other.clone(), kept(app, other)), None, window));
    }
    for (place, view) in loupe.views.iter().enumerate() {
        photos = photos.child(photo(app, &(current.clone(), *view), Some(place), window));
    }
    let overlay = div()
        .absolute()
        .left(px(left as f32))
        .right_0()
        .top(px(TOP))
        .bottom(px(library_view::TOOLBAR_HEIGHT))
        .flex()
        .flex_col()
        .bg(app.theme.canvas)
        .occlude();
    Some(overlay.child(photos).children(film).into_any_element())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dragging_a_zoomed_photograph_follows_the_pointer_to_its_edges() {
        // 4000 points of photograph where 1000 are fitted: from the middle, a
        // drag of 300 to the right shows what is 300 further left.
        let place = |at: f32| (1000. - 4000.) * at;
        let to = panned(0.5, 300., 1000., 4000.);
        assert!((place(to) - place(0.5) - 300.).abs() < 0.01);
        assert_eq!(panned(0.5, 9999., 1000., 4000.), 0.);
        assert_eq!(panned(0.5, -9999., 1000., 4000.), 1.);
        assert_eq!(panned(0.3, 50., 1000., 800.), 0.3, "nothing outside the view");
    }

    #[test]
    fn a_frame_is_read_as_large_as_the_window_shows_it() {
        assert_eq!(fitting(1112., 700., 2.), 2304);
        // Portrait, a small window, and a drag of a few points.
        assert_eq!(fitting(400., 700., 1.), 768);
        assert_eq!(fitting(1112., 700., 2.), fitting(1120., 700., 2.));
        assert_eq!(fitting(9000., 700., 2.), FULL);
        // A JPEG decoded a little short has more to give. A small one hasn't.
        assert!(!is_whole(2304, 2304) && !is_whole(2016, 2304));
        assert!(is_whole(2015, 2304) && is_whole(1616, 2304));
    }
}
