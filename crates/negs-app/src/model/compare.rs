//! Compare and Original ⌄ (ticket 46; `Compare.swift`'s model side): two
//! photographs side by side or in one frame, or the open one against its
//! original. The open photograph is the one the panel edits, developed as
//! ever; the other is developed once from its sidecar, as opening it would
//! develop it, in a helper of its own once the open one has settled. Rules and geometry are in `crate::compare`; the view in
//! `ui::compare`.

use super::*;
use crate::compare::{self as rules, Comparison, Layout, Origin, OriginalMode, OriginalReference, Side};
use negs_library::Item;

/// What the open photograph's picture is made from: its source's
/// generation, the frame (`Picture::id`), and the crop and turn.
pub type OpenKey = (u64, u64, String);

#[derive(Default)]
pub struct ComparedDevelopment {
    pub label: (String, Option<String>),
    pub external: Option<(String, String)>,
    pub lab_scan: bool,
}

/// The longest side a picture in the view keeps.
const MAX_SHOWN: u32 = 3072;

/// Pixels as shown: cropped, mirrored and turned, in sRGB (or Rec. 2020 if `wide`).
#[derive(Clone)]
pub struct Shown {
    pub rgba: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub wide: bool,
    /// Never the same for two pictures: what the view's pictures are made from.
    pub id: u64,
    /// The size it is laid out at: its own, or for a frame rendered smaller
    /// while a slider moves, the settled develop's, so neither the frame nor
    /// the zoom at 100% moves with it.
    pub full: (u32, u32),
    /// The open photograph's develop: its `source_generation`. Pictures with
    /// the same one show the same photograph, so an older one may stand in
    /// for a newer one until that is made.
    pub open: Option<u64>,
}

/// A frame of the open photograph for its side: a settled develop's pixels,
/// or those of the last frame rendered since (a slider moving, a discrete
/// edit's quick frame).
#[derive(Clone)]
pub(super) struct OpenFrame {
    picture: u64,
    generation: u64,
    pixels: Arc<Vec<u8>>,
    width: u32,
    height: u32,
    wide: bool,
    /// The settled develop's size.
    full: (u32, u32),
}

impl Shown {
    pub fn aspect(&self) -> f64 {
        self.full.0 as f64 / self.full.1.max(1) as f64
    }

    /// `rgba` (width × height) cropped to `pixels` and straightened by the
    /// crop's angle (degrees, as the canvas turns it), mirrored, turned, and
    /// vignetted in linear light.
    fn of(
        rgba: &[u8],
        width: u32,
        height: u32,
        pixels: Option<(crate::crop::Rect, f64)>,
        orientation: crate::crop::Orientation,
        vignette: spektrafilm_io::vignette::VignetteParams,
        wide: bool,
    ) -> Option<Shown> {
        // Read in place: a develop is 100 MB.
        let source = image::ImageBuffer::<image::Rgba<u8>, &[u8]>::from_raw(width, height, rgba)?;
        let image = match pixels {
            Some((r, angle)) if angle != 0.0 => straightened(&source, r, angle),
            Some((r, _)) => {
                let x = (r.x.round().max(0.0) as u32).min(width.saturating_sub(1));
                let y = (r.y.round().max(0.0) as u32).min(height.saturating_sub(1));
                let w = (r.width.round() as u32).clamp(1, width - x);
                let h = (r.height.round() as u32).clamp(1, height - y);
                let stride = width as usize * 4;
                let rows = (y as usize..(y + h) as usize).flat_map(|row| rgba[row * stride + x as usize * 4..][..w as usize * 4].iter().copied());
                image::RgbaImage::from_raw(w, h, rows.collect())?
            }
            None if width.max(height) > MAX_SHOWN && width.max(height) / 2 >= MAX_SHOWN * 3 / 4 => halved(&source),
            None => image::RgbaImage::from_raw(width, height, rgba.to_vec())?,
        };
        // Halved while that keeps three quarters of the size wanted: a
        // fraction of a filtered resize's time.
        let mut image = image;
        while image.width().max(image.height()) > MAX_SHOWN && image.width().max(image.height()) / 2 >= MAX_SHOWN * 3 / 4 {
            image = halved(&image);
        }
        let image = if orientation.flip { image::imageops::flip_horizontal(&image) } else { image };
        let image = match orientation.turns.rem_euclid(4) {
            1 => image::imageops::rotate90(&image),
            2 => image::imageops::rotate180(&image),
            3 => image::imageops::rotate270(&image),
            _ => image,
        };
        // Half a large screen at most; the view draws through GDI, 4096 at most.
        let (w, h) = image.dimensions();
        let image = if w.max(h) > MAX_SHOWN {
            let scale = MAX_SHOWN as f64 / w.max(h) as f64;
            image::imageops::resize(&image, ((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1), image::imageops::FilterType::Triangle)
        } else {
            image
        };
        let (width, height) = image.dimensions();
        let mut raw = image.into_raw();
        if !vignette.is_identity() {
            spektrafilm_io::vignette::apply_rgba8_srgb(&mut raw, width, height, &vignette);
        }
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Some(Shown { rgba: Arc::new(raw), width, height, wide, id, full: (width, height), open: None })
    }

    /// The size `of` gives a `width` × `height` photograph (cropped) turned by `turns`.
    fn size_of(mut width: u32, mut height: u32, turns: i32) -> (u32, u32) {
        while width.max(height) > MAX_SHOWN && width.max(height) / 2 >= MAX_SHOWN * 3 / 4 {
            (width, height) = ((width / 2).max(1), (height / 2).max(1));
        }
        if turns.rem_euclid(2) == 1 {
            (width, height) = (height, width);
        }
        let long = width.max(height);
        if long <= MAX_SHOWN {
            return (width, height);
        }
        let scaled = |side: u32| ((side as f64 * (MAX_SHOWN as f64 / long as f64)).round() as u32).max(1);
        (scaled(width), scaled(height))
    }
}

/// The size `Shown::of` cuts `pixels` to.
fn cut_size(pixels: Option<(crate::crop::Rect, f64)>, width: u32, height: u32) -> (u32, u32) {
    match pixels {
        Some((r, angle)) if angle != 0.0 => ((r.width.round() as u32).max(1), (r.height.round() as u32).max(1)),
        Some((r, _)) => {
            let x = (r.x.round().max(0.0) as u32).min(width.saturating_sub(1));
            let y = (r.y.round().max(0.0) as u32).min(height.saturating_sub(1));
            ((r.width.round() as u32).clamp(1, width - x), (r.height.round() as u32).clamp(1, height - y))
        }
        None => (width, height),
    }
}

/// `image` at half its size, each pixel the mean of four.
fn halved<C: std::ops::Deref<Target = [u8]>>(image: &image::ImageBuffer<image::Rgba<u8>, C>) -> image::RgbaImage {
    let (width, height) = image.dimensions();
    let (w, h) = ((width / 2).max(1), (height / 2).max(1));
    let source: &[u8] = image.as_raw();
    let stride = width as usize * 4;
    let mut out = vec![0u8; w as usize * h as usize * 4];
    for (y, row) in out.chunks_exact_mut(w as usize * 4).enumerate() {
        let y0 = (2 * y).min(height as usize - 1);
        let y1 = (2 * y + 1).min(height as usize - 1);
        for (x, pixel) in row.chunks_exact_mut(4).enumerate() {
            let x0 = (2 * x).min(width as usize - 1) * 4;
            let x1 = (2 * x + 1).min(width as usize - 1) * 4;
            for c in 0..4 {
                let sum = source[y0 * stride + x0 + c] as u32 + source[y0 * stride + x1 + c] as u32 + source[y1 * stride + x0 + c] as u32 + source[y1 * stride + x1 + c] as u32;
                pixel[c] = ((sum + 2) / 4) as u8;
            }
        }
    }
    image::RgbaImage::from_raw(w, h, out).expect("sized")
}

/// The crop `r` (pixels) of `image` straightened by `angle` degrees about
/// the photograph's centre, as the canvas's shader samples it: each pixel
/// of the crop reads the photograph turned back by the angle.
fn straightened<C: std::ops::Deref<Target = [u8]>>(image: &image::ImageBuffer<image::Rgba<u8>, C>, r: crate::crop::Rect, angle: f64) -> image::RgbaImage {
    let (width, height) = image.dimensions();
    let (w, h) = ((r.width.round() as u32).max(1), (r.height.round() as u32).max(1));
    let (s, k) = angle.to_radians().sin_cos();
    let (cx, cy) = (width as f64 / 2.0, height as f64 / 2.0);
    let (max_x, max_y) = ((width.max(1) - 1) as f64, (height.max(1) - 1) as f64);
    image::RgbaImage::from_fn(w, h, |x, y| {
        let (dx, dy) = (r.x + x as f64 + 0.5 - cx, r.y + y as f64 + 0.5 - cy);
        let (gx, gy) = (cx + dx * k + dy * s - 0.5, cy - dx * s + dy * k - 0.5);
        image::imageops::interpolate_bilinear(image, gx.clamp(0.0, max_x) as f32, gy.clamp(0.0, max_y) as f32).unwrap_or(image::Rgba([0, 0, 0, 255]))
    })
}

#[derive(Default)]
pub struct Memory {
    pub comparison: Option<Comparison>,
    /// The photograph that isn't open (or isn't the original), and its
    /// develop once in.
    other: Option<(Item, Option<Shown>)>,
    /// Never label an embedded preview as a successful external develop.
    other_failed: bool,
    /// Counts the other's develops: a late one for another is dropped.
    request: u64,
    /// The open photograph as last shown, kept for the side it moves to
    /// when the other is clicked.
    kept: Option<(Item, Shown)>,
    /// What the open photograph's picture was shown from: its id and edit.
    shown_key: Option<(u64, u64, String)>,
    /// The open photograph's picture, and the photograph it is of: never
    /// shown for another (a comparison left, or the other one clicked).
    shown: Option<(Item, Shown)>,
    /// What the picture being made off the UI thread is made from.
    making: Option<(u64, u64, String)>,
    /// The frame shown since the last settled develop (`KeptDevelop`), while
    /// comparing: a slider moves, or an edit's quick frame is up.
    pub(super) live: Option<OpenFrame>,
    /// The original as shown, with what it was made from: the decode's id
    /// and the crop and turn; and what the one being made is made from.
    original_shown: Option<((u64, String), Shown)>,
    making_original: Option<(u64, String)>,
    /// What the last context menu offered.
    offered: Option<rules::Offer>,
    /// The other photograph's develop, once the edited one has settled.
    waiting: Option<Waiting>,
    developing: bool,
    /// Compare's own helper, so the open photograph's decode stays.
    engine: Option<Arc<EngineClient>>,
    /// Compare's warm pool of external plugin workers.
    external: Option<Arc<crate::plugin::PluginPool>>,
}

impl Memory {
    pub(super) fn stop_external_pool(&mut self) {
        if let Some(pool) = self.external.take() {
            std::thread::spawn(move || pool.stop_all());
        }
    }
}

/// Whose stand-in is being read: the other photograph's, for its request,
/// or the open one's, while it's open (its `source_generation`).
#[derive(Clone, Copy, Debug)]
enum StandInFor {
    Other(u64),
    Open(u64),
}

/// A develop of the other photograph waiting its turn.
struct Waiting {
    item: Item,
    state: EditState,
    needs_match: bool,
    request: u64,
}

impl Model {
    pub fn comparison(&self) -> Option<&Comparison> {
        self.compare.comparison.as_ref()
    }

    pub fn can_compare(&self) -> bool {
        self.source.is_some() && self.has_catalog() && !self.cropping() && self.shelf.library.is_some()
    }

    /// The photograph's number on the roll (7, 7a).
    pub fn frame_number(&self, item: &Item) -> String {
        self.shelf.library.as_ref().map_or_else(String::new, |l| l.frame_number(item))
    }

    /// The selection in shown order.
    fn compare_selection(&self) -> Vec<Item> {
        self.ordered_selection()
    }

    /// The title bar's Compare word, the C key and View › Compare.
    pub fn compare_word(&self) -> (bool, String) {
        let Some(library) = &self.shelf.library else {
            return rules::word(&[], &|i| self.frame_number(i), self.can_compare());
        };
        let current = if self.shelf.in_grid { self.shelf.selection.current() } else { library.open_item() };
        // `rules::word` only needs exact order when 2 shown items are selected;
        // 0, 1, or 3+ all produce static messages without inspecting the rest.
        let mut shown: Vec<((usize, usize), &Item)> = Vec::with_capacity(3);
        for item in self.shelf.selection.selected() {
            if library.is_shown(item, current)
                && let Some(key) = library.item_order_key(item)
            {
                shown.push((key, item));
                if shown.len() == 3 {
                    break;
                }
            }
        }
        shown.sort_unstable_by_key(|(k, _)| *k);
        let items: Vec<Item> = shown.into_iter().map(|(_, item)| item.clone()).collect();
        rules::word(&items, &|i| self.frame_number(i), self.can_compare())
    }

    pub fn can_toggle_compare(&self) -> bool {
        self.comparison().is_some() || (!self.browsing() && self.compare_word().0)
    }

    /// C and View › Compare: in compare it leaves; else it compares the two
    /// selected. The UI closes the grid; `origin` is where it was entered.
    pub fn toggle_compare(&mut self, origin: Origin) {
        if self.browsing() {
            return;
        }
        if self.comparison().is_some() {
            return self.leave_compare();
        }
        if let [first, second] = self.compare_selection().as_slice() {
            self.compare(first.clone(), second.clone(), origin);
        }
    }

    /// Compares two photographs, `first` left or on top. The panel edits
    /// the open photograph if it's one of them, else the first, opened.
    pub fn compare(&mut self, first: Item, second: Item, origin: Origin) {
        if !self.can_compare() || first == second || self.comparison().is_some() {
            return;
        }
        let current = if origin == Origin::Grid { self.shelf.selection.current().cloned() } else { self.library_item() };
        let edited = if current.as_ref() == Some(&second) { second.clone() } else { first.clone() };
        self.begin_compare(Comparison::new(Side::Photo(first.clone()), Side::Photo(second), edited == first, origin), edited);
    }

    /// The open photograph against its original: developed first, side by
    /// side; on a split line the original is left of the line, as on the
    /// Mac's (`startSplit`).
    pub fn compare_with_original(&mut self, layout: Layout) {
        let Some(item) = self.library_item() else { return };
        if !self.can_compare() || self.comparison().is_some() {
            return;
        }
        let (photo, original) = (Side::Photo(item.clone()), Side::Original(item.clone()));
        let mut comparison =
            if layout == Layout::Slider { Comparison::new(original, photo, false, Origin::Photo) } else { Comparison::new(photo, original, true, Origin::Photo) };
        comparison.layout = layout;
        self.begin_compare(comparison, item);
    }

    fn begin_compare(&mut self, comparison: Comparison, edited: Item) {
        crate::trace::event("compare_begin", || json!({"developed": self.image.is_some(), "kept": self.kept.as_ref().is_some_and(|k| k.generation == self.source_generation)}));
        self.end_tray(true);
        self.hold_original(false);
        let original = comparison.against_original();
        self.compare.comparison = Some(comparison);
        if self.library_item().as_ref() != Some(&edited) {
            self.open_item(edited);
        }
        if original {
            self.prepare_original();
        }
        self.prepare_compared();
        self.mark(dirty::LAYOUT | dirty::CANVAS | dirty::CHROME | dirty::STATUS | dirty::COMPARE);
    }

    /// Done, Esc or C: back to where compare was entered.
    pub fn leave_compare(&mut self) {
        if self.compare.comparison.take().is_none() {
            return;
        }
        self.compare.other = None;
        self.compare.kept = None;
        // The open photograph's own picture stays, for comparing it again at
        // once; never another's (`open_picture` checks).
        if self.compare.shown.as_ref().is_some_and(|(item, _)| Some(item) != self.library_item().as_ref()) {
            self.compare.shown = None;
            self.compare.shown_key = None;
        }
        self.compare.live = None;
        self.compare.original_shown = None;
        self.compare.making_original = None;
        self.compare.request += 1;
        self.stop_compare_engine();
        // Holding Original needs only the texture.
        if let Some((_, picture)) = &self.original_cache {
            picture.release_kept();
        }
        self.mark(dirty::LAYOUT | dirty::CANVAS | dirty::CHROME | dirty::STATUS | dirty::COMPARE);
    }

    /// Leaves a comparison that no longer holds: another photograph was
    /// opened than the one it edits, or one of its two is gone (deleted).
    pub(super) fn leave_stale_compare(&mut self) {
        let Some(c) = self.comparison() else { return };
        let holds = self.source.is_some()
            && self.library_item().as_ref() == Some(c.edited())
            && self.shelf.library.as_ref().is_some_and(|library| {
                let items = library.items();
                items.contains(c.first.item()) && items.contains(c.second.item())
            });
        if !holds {
            self.leave_compare();
        }
    }

    /// S: side by side ↔ slider.
    pub fn set_compare_layout(&mut self, layout: Layout) {
        if let Some(c) = &mut self.compare.comparison {
            c.layout = layout;
            self.mark(dirty::COMPARE | dirty::STATUS);
        }
    }

    pub fn toggle_compare_layout(&mut self) {
        if let Some(layout) = self.comparison().map(|c| c.layout) {
            self.set_compare_layout(if layout == Layout::SideBySide { Layout::Slider } else { Layout::SideBySide });
        }
    }

    pub fn move_split(&mut self, fraction: f64) {
        if let Some(c) = &mut self.compare.comparison {
            c.split = fraction.clamp(0.0, 1.0);
            self.mark(dirty::COMPARE);
        }
    }

    /// Swap: the two change places; the same photograph stays edited.
    pub fn swap_compared(&mut self) {
        if let Some(c) = &mut self.compare.comparison {
            std::mem::swap(&mut c.first, &mut c.second);
            c.active_first = !c.active_first;
            self.mark(dirty::COMPARE | dirty::STATUS | dirty::CHROME);
        }
    }

    /// A click on a photograph edits it instead; the one edited until now
    /// keeps its last develop on its side.
    pub fn activate_compared(&mut self, first: bool) {
        let Some(c) = &mut self.compare.comparison else { return };
        if c.active_first == first {
            return;
        }
        c.active_first = first;
        let side = if first { c.first.clone() } else { c.second.clone() };
        self.mark(dirty::COMPARE | dirty::STATUS);
        let Side::Photo(item) = side else { return };
        if self.library_item().as_ref() == Some(&item) {
            return;
        }
        // The one open until now keeps its picture; the other's is the open one's stand-in.
        // A frame of an edit that hasn't settled only stands in: developed
        // again once the photograph opened now has settled (`prepare_compared`).
        let open = self.library_item();
        let settled = self.preview_current && self.kept.as_ref().is_some_and(|k| k.revision == self.revision && k.generation == self.source_generation);
        let shown = if self.state.developer.is_none() || settled { self.compared_open_now() } else { None };
        let other = self.compare.other.take();
        self.compare.kept = None;
        if let (Some(open), Some(shown)) = (open, shown) {
            self.compare.kept = Some((open.clone(), shown.clone()));
            if settled {
                self.compare.other = Some((open, Some(shown)));
            }
        }
        if let Some((other, Some(picture))) = other {
            self.compare.shown = Some((other, picture));
            self.compare.shown_key = None;
        }
        self.open_item(item);
        self.prepare_compared();
    }

    /// ← →: the second photograph steps through the shown ones, skipping the first.
    pub fn step_compared(&mut self, offset: isize) {
        let Some(c) = self.comparison().cloned() else { return };
        if c.against_original() {
            return;
        }
        let Some(next) = rules::step(c.second.item(), c.first.item(), &self.shown_items(), offset) else { return };
        let edited_stepped = !c.active_first;
        if let Some(c) = &mut self.compare.comparison {
            c.second = Side::Photo(next.clone());
        }
        if edited_stepped {
            self.compare.shown = None;
            self.open_item(next);
        }
        self.prepare_compared();
        self.mark(dirty::COMPARE | dirty::STATUS);
    }

    /// The side that isn't open: the original, or another photograph to develop.
    fn prepare_compared(&mut self) {
        let Some(c) = self.comparison().cloned() else { return };
        self.prepare_open_stand_in();
        let side = c.inactive().clone();
        let Side::Photo(item) = side else { return };
        if item == *c.edited() || self.compare.other.as_ref().is_some_and(|(i, _)| *i == item) {
            return;
        }
        let kept = self.compare.kept.as_ref().filter(|(i, _)| *i == item).map(|(_, s)| s.clone());
        self.compare.other = Some((item.clone(), kept.clone()));
        self.compare.other_failed = false;
        self.compare.request += 1;
        let request = self.compare.request;
        self.compare.waiting = None;
        let Some((state, needs_match)) = self.compared_state(&item) else { return };
        if let Some(dev) = &state.developer
            && self.plugins.resolve(&item.photo, &dev.plugin).is_ok()
            && self.plugins.catalog_error(&dev.plugin).is_none()
        {
            self.ensure_plugin_catalog(&dev.plugin);
        }
        if kept.is_none() {
            self.load_compared_stand_in(&item, &state, StandInFor::Other(request));
        }
        // Without a film the camera's picture is what there is of it.
        if state.undeveloped && state.developer.is_none() {
            return;
        }
        self.compare.waiting = Some(Waiting { item, state, needs_match, request });
        self.pump_compared();
    }

    /// A reloaded catalog can change the pixels of a profile with the same id.
    pub(super) fn refresh_compared_plugin(&mut self, plugin_id: &str) {
        let Some((item, _)) = &self.compare.other else { return };
        if self.compared_state(item).and_then(|(state, _)| state.developer).is_some_and(|dev| dev.plugin == plugin_id) {
            self.compare.other = None;
            self.compare.kept = None;
            self.prepare_compared();
            self.mark(dirty::COMPARE);
        }
    }

    /// `item`'s edits as opening it would restore them, or a new
    /// photograph's (`comparedState`), and whether its match is to be
    /// solved: wanted, possible, and not solved for these edits. The same
    /// edits as opening it, so its solve is the one opening it looks up.
    pub(super) fn compared_state(&self, item: &Item) -> Option<(EditState, bool)> {
        let library = self.shelf.library.as_ref()?;
        let limit = self.state.limit_preview;
        let raw = is_raw(&item.photo);
        let matchable = |s: &EditState| s.brightness_match.is_some() && (raw || json::string(s.value("io.input_interpretation.mode")) == "auto");
        let (stored, solved) = match library.export_edits(item) {
            Some(stored) => (stored.state, stored.match_solved),
            None => {
                let previous = library.state().cloned().unwrap_or_else(negs_library::EditState::empty);
                (library.defaults().new_state_of(&item.photo, &previous), false)
            }
        };
        let mut state = library_map::from_library(&stored, limit).ok()?;
        state.params = self.restored_session_params(&state.params);
        let state = self.with_preferences(state);
        let needs = state.developer.is_none() && !solved && matchable(&state);
        Some((state, needs))
    }

    /// The open photograph's stand-in until a picture of its develop is
    /// made, as the photo view shows one (`openPicture`): never the picture
    /// of the photograph open before it.
    fn prepare_open_stand_in(&mut self) {
        let Some(open) = self.library_item() else { return };
        // Developed, it shows its develop (`compared_open`), made ahead
        // while compare is offered (`prepare_compared_open`).
        if self.open_picture().is_some() || self.open_developed() {
            return;
        }
        let state = self.state.clone();
        self.load_compared_stand_in(&open, &state, StandInFor::Open(self.source_generation));
    }

    /// A photograph's stand-in at once, as opening it would show one
    /// (`load(_ other:)`): its last develop if kept, else its developed
    /// thumbnail, else the camera's preview.
    fn load_compared_stand_in(&self, item: &Item, state: &EditState, target: StandInFor) {
        // A saved external profile can change outside the app. Its camera
        // preview stands in until that developer has produced a new frame.
        let (kept, thumbnail) = if state.developer.is_some() {
            (None, None)
        } else {
            (self.kept_key(item), self.filed_key(crate::edited_store::thumbnails(), item))
        };
        let (crop, orientation, vignette, photo, item) = (state.crop, state.orientation(), state.vignette(), item.photo.clone(), item.clone());
        // Pictures leave the CPU once on the GPU: these are read as pixels.
        let as_shown = move |(rgba, width, height): (Vec<u8>, u32, u32), wide: bool| {
            let pixels = crop.cropped().then(|| (crop.pixels(Size::new(width as f64, height as f64)), crop.angle));
            Shown::of(&rgba, width, height, pixels, orientation, vignette, wide)
        };
        #[cfg(test)]
        let background = host::testing::background();
        std::thread::spawn(move || {
            #[cfg(test)]
            let _background = background;
            let shown = kept
                .and_then(|(key, loose)| KeptDevelop::pixels(&key, loose.as_deref()))
                .and_then(|(rgba, w, h, space, _)| as_shown((rgba, w, h), crate::picture::is_wide(&space)))
                .map(|shown| (shown, "kept"))
                .or_else(|| {
                    // Finished: cropped, turned, vignetted and bordered.
                    let (rgba, w, h) = thumbnail.and_then(|(key, loose)| stand_in_pixels(&key, loose.as_deref()))?;
                    Some((Shown::of(&rgba, w, h, None, Default::default(), Default::default(), false)?, "thumbnail"))
                })
                .or_else(|| {
                    let (rgba, w, h, _) = crate::thumbnail::placeholder_pixels(&photo)?;
                    Some((as_shown((rgba, w, h), false)?, "embedded"))
                });
            crate::trace::event("compare_stand_in", || json!({"for": format!("{target:?}"), "shown": shown.as_ref().map(|(_, kind)| *kind)}));
            let Some((shown, _)) = shown else { return };
            host::post(move |model: &mut Model| {
                match target {
                    StandInFor::Other(request) => {
                        if request != model.compare.request {
                            return;
                        }
                        // Never over the develop or the open one's last picture.
                        if let Some((other, picture @ None)) = &mut model.compare.other
                            && *other == item
                        {
                            *picture = Some(shown);
                            model.mark(dirty::COMPARE);
                        }
                    }
                    StandInFor::Open(generation) => {
                        // Still open, still compared, and nothing better made of it yet.
                        let open = generation == model.source_generation && model.library_item().as_ref() == Some(&item);
                        if open && model.compare.comparison.is_some() && model.open_picture().is_none() {
                            model.compare.shown = Some((item, shown));
                            model.compare.shown_key = None;
                            model.mark(dirty::COMPARE);
                        }
                    }
                }
            });
        });
    }

    /// Develops the other photograph once the edited one has settled, never
    /// two develops at once (`scheduleCompareDevelop`). Each side uses its
    /// own developer. Film solves the match first, as opening it would.
    pub fn pump_compared(&mut self) {
        let open_settled = self.preview_current || self.render_failed || self.state.undeveloped;
        if self.compare.comparison.is_none() || !open_settled || self.matching_brightness || self.compare.developing {
            return;
        }
        let Some(Waiting { item, state, needs_match, request }) = self.compare.waiting.take() else { return };
        if request != self.compare.request {
            return;
        }
        if let Some(dev) = &state.developer {
            let job = self.external_job(&item.photo, dev);
            let space = self.preview_space().to_string();
            let pool = self.compare.external.get_or_insert_with(|| Arc::new(crate::plugin::PluginPool::open())).clone();
            self.compare.developing = true;
            #[cfg(test)]
            let background = host::testing::background();
            std::thread::spawn(move || {
                #[cfg(test)]
                let _background = background;
                let result = job.and_then(|job| job.preview_with(&pool, 2_000_000_000 + request, MAX_SHOWN, &space));
                crate::trace::event("compare_external_developed", || json!({"request": request, "error": result.as_ref().err().map(|error| format!("{error:#}"))}));
                let shown = result.ok().and_then(|(rgba, w, h, wide)| {
                    let crop = state.crop;
                    let pixels = crop.cropped().then(|| (crop.pixels(Size::new(w as f64, h as f64)), crop.angle));
                    Shown::of(&rgba, w, h, pixels, state.orientation(), state.vignette(), wide)
                });
                host::post(move |model: &mut Model| {
                    if request == model.compare.request && shown.is_none() {
                        model.compare.other_failed = true;
                        model.mark(dirty::COMPARE);
                    }
                    model.compared_developed(request, item, shown);
                });
            });
            return;
        }
        let Some(paths) = self.engine_paths().cloned() else { return };
        let engine = match &self.compare.engine {
            Some(engine) => engine.clone(),
            None => match EngineClient::start(paths) {
                Ok(engine) => {
                    let engine = Arc::new(engine);
                    self.compare.engine = Some(engine.clone());
                    engine
                }
                Err(error) => return self.report(&error),
            },
        };
        let solving = self.solving();
        let space = self.preview_space().to_string();
        crate::trace::event("compare_develop", || json!({"item": item.photo, "request": request, "match": needs_match}));
        self.compare.developing = true;
        #[cfg(test)]
        let background = host::testing::background();
        std::thread::spawn(move || {
            #[cfg(test)]
            let _background = background;
            let generation = 2_000_000_000 + request;
            // Unmatched if the solve fails, as the photograph would open.
            let state = if needs_match {
                super::batch::solve_match(&engine, &item.photo, &state, true, &solving, generation, "compare", None).map_or(state, |(solved, _)| solved)
            } else {
                state
            };
            let mut rendered = state.clone();
            json::set(&mut rendered.params, "io.output_color_space", json!(space));
            let buffer = spektrafilm_io::frame_buffer::FrameBuffer::new(engine.directory(), &format!("compare-{request}.rgba"));
            let mut command = json!({
                "command": "render", "input": item.photo, "source_generation": generation,
                "film": rendered.film, "paper": rendered.paper, "params": rendered.params,
                "limit_preview": rendered.limit_preview, "preview_path": buffer.path(),
            });
            rendered.add_retouching(&mut command);
            let crop = state.crop;
            // It sizes the frame from the crop, and renders the whole frame.
            if state::size_mode(&state.params) == state::SizeMode::LongestSide && crop.cropped() {
                let r = crop.rect;
                command["crop"] = json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height, "angle": crop.angle});
            }
            let (sender, receiver) = std::sync::mpsc::channel();
            engine.request(command, engine::timeout_for("render"), move |result| {
                let _ = sender.send(result);
            });
            let result = receiver.recv().map_err(|_| anyhow!("The helper stopped")).and_then(|r| r);
            crate::trace::event("compare_developed", || match &result {
                Ok((_, r)) => json!({"request": request, "width": r["width"], "height": r["height"], "matched": state.brightness_match.as_ref().and_then(|m| m.ev)}),
                Err(error) => json!({"request": request, "error": format!("{error:#}")}),
            });
            let shown = result.ok().and_then(|(_, r)| {
                let rgba = buffer.take().ok()?;
                let (w, h) = (json::number(&r["width"]) as u32, json::number(&r["height"]) as u32);
                let pixels = crop.cropped().then(|| (crop.pixels(Size::new(w as f64, h as f64)), crop.angle));
                Shown::of(&rgba, w, h, pixels, state.orientation(), state.vignette(), crate::picture::is_wide(json::string(&r["display_color_space"])))
            });
            host::post(move |model: &mut Model| model.compared_developed(request, item, shown));
        });
    }

    fn compared_developed(&mut self, request: u64, item: Item, shown: Option<Shown>) {
        self.compare.developing = false;
        if request != self.compare.request {
            return self.pump_compared();
        }
        if let Some((other, picture)) = &mut self.compare.other
            && *other == item
            && shown.is_some()
        {
            *picture = shown;
            self.mark(dirty::COMPARE);
        }
        self.pump_compared();
    }

    /// The commands Compare's own helper was sent, in order.
    #[cfg(test)]
    pub fn compare_commands(&self) -> Vec<String> {
        self.compare.engine.as_ref().map_or_else(Vec::new, |e| e.commands.lock().unwrap().iter().map(|c| json::string(&c["command"]).to_string()).collect())
    }

    /// Compare's helpers, once compare is left.
    fn stop_compare_engine(&mut self) {
        self.compare.waiting = None;
        if let Some(engine) = self.compare.engine.take() {
            std::thread::spawn(move || engine.stop());
        }
        self.compare.stop_external_pool();
    }

    /// Keeps a frame the canvas would show now for the open photograph's
    /// side: `picture` is its id, size and whether it's wide.
    pub(super) fn compare_live_frame(&mut self, (picture, width, height, wide): (u64, u32, u32, bool), pixels: Option<Vec<u8>>, interactive: bool) {
        let Some(pixels) = pixels.filter(|_| self.comparison().is_some()) else { return };
        let photo = (self.image_size.width, self.image_size.height);
        // As large as it settles: the last develop's size if it's of the same frame.
        let settled = self.kept.as_ref().filter(|k| k.generation == self.source_generation && k.photo == photo).map(|k| (k.width, k.height));
        let full = if interactive { settled.unwrap_or(((photo.0 as u32).max(1), (photo.1 as u32).max(1))) } else { (width, height) };
        self.compare.live = Some(OpenFrame { picture, generation: self.source_generation, pixels: Arc::new(pixels), width, height, wide, full });
        self.mark(dirty::COMPARE);
    }

    /// The open photograph's last frame: the one a moving slider rendered,
    /// else its settled develop (the preview's pixels leave memory once on
    /// the GPU).
    fn open_frame(&self) -> Option<OpenFrame> {
        if let Some(live) = self.compare.live.as_ref().filter(|f| f.generation == self.source_generation) {
            return Some(live.clone());
        }
        let k = self.kept.as_ref().filter(|k| k.generation == self.source_generation)?;
        Some(OpenFrame {
            picture: k.picture,
            generation: k.generation,
            pixels: k.pixels.clone(),
            width: k.width,
            height: k.height,
            wide: crate::picture::is_wide(&k.space),
            full: (k.width, k.height),
        })
    }

    /// The open photograph as shown: its last frame (`open_frame`), cropped,
    /// mirrored and turned. Made off the UI thread, one at a time: the
    /// picture last made shows until then, and the next is made from the
    /// newest frame, so a moving slider neither queues pictures up nor shows
    /// an older one after a newer one.
    pub fn compared_open(&mut self) -> Option<Shown> {
        let Some((key, job)) = self.open_shown_job() else { return self.open_picture() };
        if self.compare.making.as_ref().is_none_or(|(generation, ..)| *generation != key.0) {
            self.compare.making = Some(key.clone());
            #[cfg(test)]
            let background = host::testing::background();
            std::thread::spawn(move || {
                #[cfg(test)]
                let _background = background;
                let started = std::time::Instant::now();
                let shown = job();
                crate::trace::event("compare_open_made", || json!({"ms": started.elapsed().as_secs_f64() * 1000.0, "size": shown.as_ref().map(|s| [s.width, s.height])}));
                host::post(move |model: &mut Model| model.compared_open_made(key, shown));
            });
        }
        self.open_picture()
    }

    /// The picture last made of the open photograph, or its stand-in.
    fn open_picture(&self) -> Option<Shown> {
        let open = self.library_item()?;
        self.compare.shown.as_ref().filter(|(item, _)| *item == open).map(|(_, shown)| shown.clone())
    }

    /// The open photograph has a settled develop to show.
    fn open_developed(&self) -> bool {
        self.kept.as_ref().is_some_and(|k| k.generation == self.source_generation)
    }

    /// Compare is offered on the open photograph, developed: two selected
    /// with it the one to edit, or the context menu's Compare. Its picture
    /// is then made ahead (`open_job_ahead`), so compare opens on its
    /// develop at once, as the Mac's does. `in_grid` as for `compare_offer`.
    pub fn compare_likely(&self, in_grid: bool) -> bool {
        if self.comparison().is_some() || !self.open_developed() {
            return false;
        }
        let Some(open) = self.library_item() else { return false };
        // The one `compare` edits: the current photograph if it's the second.
        let current = if in_grid { self.shelf.selection.current() } else { Some(&open) };
        let edits_open = |first: &Item, second: &Item| *(if current == Some(second) { second } else { first }) == open;
        let offered = self.compare.offered.as_ref().filter(|o| o.enabled).is_some_and(|o| match &o.pair {
            Some((first, second)) => edits_open(first, second),
            None => o.with_original,
        });
        // Two selected, counted before they are put in order.
        offered || self.shelf.selection.selected().len() == 2 && self.compare_word().0 && matches!(self.compare_selection().as_slice(), [first, second] if edits_open(first, second))
    }

    /// The open photograph's picture to make ahead of compare, and what
    /// it's made from; None once it's made or being made.
    pub fn open_job_ahead(&mut self) -> Option<(OpenKey, impl FnOnce() -> Option<Shown> + Send + 'static + use<>)> {
        let (key, job) = self.open_shown_job()?;
        if self.compare.making.as_ref() == Some(&key) {
            return None;
        }
        self.compare.making = Some(key.clone());
        Some((key, job))
    }

    /// The id of the open photograph's picture, made or being shown.
    pub fn open_picture_id(&self) -> Option<u64> {
        self.open_picture().map(|s| s.id)
    }

    /// `compared_open` at once, for a photograph about to be closed.
    fn compared_open_now(&mut self) -> Option<Shown> {
        if let Some((key, job)) = self.open_shown_job() {
            self.compare.making = Some(key.clone());
            self.compared_open_made(key, job());
        }
        self.open_picture()
    }

    /// What the open photograph's picture would be made from now, and the
    /// making; None while the one shown is current.
    fn open_shown_job(&self) -> Option<((u64, u64, String), impl FnOnce() -> Option<Shown> + Send + 'static + use<>)> {
        let orientation = self.state.orientation();
        let crop = self.state.crop;
        let vignette = self.state.vignette();
        let OpenFrame { picture, generation, pixels: rgba, width, height, wide, full } = self.open_frame()?;
        let key = (generation, picture, format!("{crop:?}{orientation:?}{:?}", vignette.to_bits()));
        if self.compare.shown_key.as_ref() == Some(&key) {
            return None;
        }
        let cut = move |(w, h): (u32, u32)| crop.cropped().then(|| (crop.pixels(Size::new(w as f64, h as f64)), crop.angle));
        let (cw, ch) = cut_size(cut(full), full.0, full.1);
        let laid_out = Shown::size_of(cw, ch, orientation.turns);
        Some((key, move || {
            let shown = Shown::of(&rgba, width, height, cut((width, height)), orientation, vignette, wide)?;
            Some(Shown { full: laid_out, open: Some(generation), ..shown })
        }))
    }

    pub fn compared_open_made(&mut self, key: OpenKey, shown: Option<Shown>) {
        // Superseded (`compared_open_now`, another photograph opened): never
        // over a newer one.
        if self.compare.making.as_ref() != Some(&key) {
            return;
        }
        self.compare.making = None;
        // Made from a frame of the photograph still open: in this
        // comparison, or ahead of one (`open_job_ahead`).
        let current = key.0 == self.source_generation;
        if let (Some(shown), Some(open), true) = (shown, self.library_item(), current) {
            self.compare.shown_key = Some(key);
            self.compare.shown = Some((open, shown));
            self.mark(dirty::COMPARE);
        }
    }

    /// What the original's side says while nothing is shown on it yet
    /// (`loadingOriginal`): Loading original, unless its decode failed.
    pub fn compared_original_loading(&self) -> Option<&'static str> {
        let against = self.comparison().is_some_and(|c| c.against_original());
        (against && !self.original_failed).then(|| self.loading_original_title())
    }

    /// The original as shown beside the open photograph: cropped, mirrored
    /// and turned from the decode's pixels off the UI thread, once for each
    /// crop and turn, like `compared_open`. Until it's made, the last one
    /// made from the same decode shows.
    pub fn compared_original(&mut self) -> Option<Shown> {
        let (_, picture) = self.original_cache.as_ref()?;
        let (crop, orientation) = (self.state.crop, self.state.orientation());
        let key = (picture.id, format!("{crop:?}{orientation:?}"));
        let last = self.compare.original_shown.as_ref().filter(|((id, _), _)| *id == picture.id);
        if last.is_some_and(|(made, _)| *made == key) || self.compare.making_original.as_ref() == Some(&key) {
            return last.map(|(_, shown)| shown.clone());
        }
        let last = last.map(|(_, shown)| shown.clone());
        self.compare.making_original = Some(key.clone());
        let picture = picture.clone();
        let pixels = crop.cropped().then(|| (crop.pixels(Size::new(picture.width as f64, picture.height as f64)), crop.angle));
        #[cfg(test)]
        let background = host::testing::background();
        std::thread::spawn(move || {
            #[cfg(test)]
            let _background = background;
            let shown = picture.with_pixels(|rgba| Shown::of(rgba, picture.width, picture.height, pixels, orientation, Default::default(), picture.wide)).flatten();
            host::post(move |model: &mut Model| model.compared_original_made(key, shown));
        });
        last
    }

    fn compared_original_made(&mut self, key: (u64, String), shown: Option<Shown>) {
        if self.compare.making_original.as_ref() == Some(&key) {
            self.compare.making_original = None;
        }
        if shown.is_some() && self.comparison().is_some_and(|c| c.against_original()) {
            self.compare.original_shown = shown.map(|shown| (key, shown));
            self.mark(dirty::COMPARE);
        }
    }

    /// The other photograph's develop, once in.
    pub fn compared_other(&self) -> Option<Shown> {
        self.compare.other.as_ref().and_then(|(_, s)| s.clone())
    }

    /// A side's picture: the open photograph's, its original's or the other's.
    pub fn compared_side(&mut self, side: &Side) -> Option<Shown> {
        match side {
            Side::Original(_) => self.compared_original(),
            Side::Photo(item) if self.library_item().as_ref() == Some(item) => self.compared_open(),
            Side::Photo(item) => self.compare.other.as_ref().filter(|(other, _)| other == item).and_then(|(_, shown)| shown.clone()),
        }
    }

    // MARK: Original ⌄

    pub fn original_mode(&self) -> OriginalMode {
        OriginalMode::from_key(&self.prefs.original_mode)
    }

    pub fn set_original_mode(&mut self, mode: OriginalMode) {
        self.prefs.original_mode = mode.key().into();
        self.prefs.save();
        self.mark(dirty::STATUS);
    }

    /// The RAW's camera JPEG (RAW+JPEG), when there is one.
    pub fn camera_jpeg(&self) -> Option<PathBuf> {
        let source = self.source.as_ref().filter(|_| self.is_raw)?;
        self.shelf.library.as_ref()?.companion(source).map(Path::to_path_buf)
    }

    pub fn original_reference(&self) -> OriginalReference {
        OriginalReference::from_key(&self.prefs.original_reference)
    }

    pub fn set_original_reference(&mut self, reference: OriginalReference) {
        if self.original_reference() == reference {
            return;
        }
        self.prefs.original_reference = reference.key().into();
        self.prefs.save();
        // The original decodes again, from the other file.
        self.original_cache = None;
        self.original = None;
        self.compare.original_shown = None;
        self.compare.making_original = None;
        self.mark(dirty::STATUS | dirty::CANVAS | dirty::COMPARE);
        if self.comparison().is_some_and(|c| c.against_original()) {
            self.prepare_original();
        }
    }

    /// Original shows the camera's JPEG rather than the RAW.
    pub fn shows_camera_jpeg(&self) -> bool {
        self.original_reference() == OriginalReference::CameraJpeg && self.camera_jpeg().is_some()
    }

    /// "Original" or "Camera JPEG".
    pub fn original_word(&self) -> &'static str {
        if self.shows_camera_jpeg() { "Camera JPEG" } else { "Original" }
    }

    /// A click on Original in Split or Side by side mode: in and out of
    /// compare with the original.
    pub fn toggle_original_compare(&mut self) {
        if self.comparison().is_some_and(|c| c.against_original()) {
            return self.leave_compare();
        }
        let layout = if self.original_mode() == OriginalMode::Split { Layout::Slider } else { Layout::SideBySide };
        self.compare_with_original(layout);
    }

    /// What developed the photograph, from its sidecar unless it's open.
    pub fn compared_development(&self, item: &Item) -> ComparedDevelopment {
        let stored;
        let state = if self.library_item().as_ref() == Some(item) {
            &self.state
        } else {
            let Some(library) = &self.shelf.library else { return Default::default() };
            let (edits, _) = library.thumbnail_state(item).unwrap_or_else(|| (library.unedited_state_of(&item.photo), false));
            let Ok(state) = library_map::from_library(&edits, false) else { return Default::default() };
            stored = state;
            &stored
        };
        let external = state.developer.as_ref().map(|dev| {
            let profile = if dev.profile.is_empty() {
                self.plugins.catalog(&dev.plugin).map_or("", |catalog| catalog.default_profile.as_str())
            } else {
                &dev.profile
            };
            (dev.plugin.clone(), profile.to_string())
        });
        let lab_scan = external.is_none() && json::boolean(state.value("lab_scan.active"));
        let mut label = self.development_label(state);
        if let Some((plugin, _)) = &external {
            let failed = if self.library_item().as_ref() == Some(item) {
                self.render_failed
            } else {
                self.compare.other_failed && self.compare.other.as_ref().is_some_and(|(other, _)| other == item)
            };
            label.1 = Some(if failed {
                "Preview unavailable".to_string()
            } else {
                self.plugins.get(plugin).map_or_else(|| plugin.clone(), |installed| installed.name().to_owned())
            });
        }
        ComparedDevelopment { label, external, lab_scan }
    }

    /// The profile alone for an external developer, or the Film stock pair.
    pub fn compared_stocks(&self, item: &Item) -> (String, Option<String>) {
        let ComparedDevelopment { mut label, external, .. } = self.compared_development(item);
        if external.is_some() {
            label.1 = None;
        }
        label
    }

    /// True when `item` is developed in Lab Scanner mode (for "scanned on" wording).
    pub fn compared_is_lab_scan(&self, item: &Item) -> bool {
        self.compared_development(item).lab_scan
    }

    /// The context menu's Compare for a right-click on `item`: the selection
    /// it's in, or itself.
    pub fn compare_offer(&self, item: &Item, in_grid: bool) -> rules::Offer {
        let selected = self.compare_selection();
        let targets = if selected.contains(item) { selected } else { vec![item.clone()] };
        let current = if in_grid { self.shelf.selection.current().cloned() } else { self.library_item() };
        let with_original = !in_grid && self.library_item().as_ref() == Some(item) && self.image.is_some();
        rules::offer(&targets, current.as_ref(), item, &|i| self.frame_number(i), self.can_compare(), with_original, self.original_word())
    }

    /// The offer the context menu showed, for its command.
    pub fn offer_compare(&mut self, offer: rules::Offer) {
        self.compare.offered = Some(offer);
    }

    /// Acts on the offer the context menu showed; true if compare began.
    pub fn take_compare_offer(&mut self, origin: Origin) -> bool {
        let Some(offer) = self.compare.offered.take().filter(|o| o.enabled) else { return false };
        match offer.pair {
            Some((first, second)) => self.compare(first, second, origin),
            None if offer.with_original => {
                let layout = if self.original_mode() == OriginalMode::Split { Layout::Slider } else { Layout::SideBySide };
                self.compare_with_original(layout)
            }
            None => {}
        }
        self.comparison().is_some()
    }

    /// The title bar's name while comparing two photographs: "A.NEF and B.NEF".
    pub fn compare_title(&self) -> Option<String> {
        let c = self.comparison()?;
        let (Side::Photo(a), Side::Photo(b)) = (&c.first, &c.second) else { return None };
        let library = self.shelf.library.as_ref()?;
        Some(format!("{} and {}", library.name(a), library.name(b)))
    }

    /// The status line's words in compare: the two, by number and stock.
    pub fn compare_summary(&self) -> String {
        let Some(c) = self.comparison() else { return String::new() };
        let name = |side: &Side| match side {
            Side::Original(_) => self.original_word().to_string(),
            Side::Photo(item) => self.frame_number(item),
        };
        // The photograph first, wherever its original is.
        let (a, b) = if c.first.is_original() { (&c.second, &c.first) } else { (&c.first, &c.second) };
        format!("Comparing {} and {}", name(a), name(b))
    }
}

/// The camera's JPEG laid over the RAW's frame (`width` × `height`), so it
/// lines up with the developed image: one of the same shape (within 1%) is
/// stretched to it, another sits centred on black.
pub fn over_frame(rgba: &[u8], width: u32, height: u32, frame: (u32, u32)) -> Option<(Vec<u8>, u32, u32)> {
    let picture = image::RgbaImage::from_raw(width, height, rgba.to_vec())?;
    let aspect = frame.0 as f64 / frame.1.max(1) as f64;
    let long = width.max(height) as f64;
    let out = if aspect >= 1.0 { (long as u32, (long / aspect).round() as u32) } else { ((long * aspect).round() as u32, long as u32) };
    let same = ((width as f64 / height as f64) / aspect - 1.0).abs() < 0.01;
    if same {
        let resized = image::imageops::resize(&picture, out.0.max(1), out.1.max(1), image::imageops::FilterType::Triangle);
        return Some((resized.into_raw(), out.0, out.1));
    }
    let scale = (out.0 as f64 / width as f64).min(out.1 as f64 / height as f64);
    let (w, h) = (((width as f64 * scale).round() as u32).max(1), ((height as f64 * scale).round() as u32).max(1));
    let resized = image::imageops::resize(&picture, w, h, image::imageops::FilterType::Triangle);
    let mut canvas = image::RgbaImage::from_pixel(out.0.max(1), out.1.max(1), image::Rgba([0, 0, 0, 255]));
    image::imageops::overlay(&mut canvas, &resized, ((out.0 - w.min(out.0)) / 2) as i64, ((out.1 - h.min(out.1)) / 2) as i64);
    Some((canvas.into_raw(), out.0, out.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    super::super::harness::lifecycle_test! {
        fn compared_duplicate_uses_its_external_profile_and_refreshes_with_its_catalog() {
            let dir = crate::session::settings_dir();
            let plugins = dir.join("test-plugins");
            let plugin = plugins.join("mock");
            std::fs::create_dir_all(&plugin).unwrap();
            std::fs::write(plugin.join("plugin.json"), br#"{
                "id":"mock", "name":"Mock", "executable":"/usr/bin/env",
                "args":["python3","worker.py"], "extensions":["png"]
            }"#).unwrap();
            std::fs::write(plugin.join("worker.py"), r#"
import json, pathlib, sys
for line in sys.stdin:
    request = json.loads(line)
    version = pathlib.Path('version').read_text()
    if request['command'] in ('catalog', 'reload_catalog'):
        profiles = [dict(id='default', name='Default', group='Test')]
        if version != '3':
            profiles += [dict(id='saved', name='Look ' + version, group='Test', revision=version)]
        result = dict(id='mock', name='Mock', default_profile='default', profiles=profiles)
        sys.stdout.buffer.write((json.dumps(dict(id=request['id'], result=result)) + '\n').encode('utf-8'))
        sys.stdout.buffer.flush()
    else:
        assert request['command'] == 'render' and request['profile'] == 'saved', request
        assert request['profile_revision'] == version, request
        frame = bytes([10 * int(version), 0, 0] * 6)
        result = dict(width=3, height=2, channels=3, bytes=len(frame), display_color_space='sRGB')
        sys.stdout.buffer.write((json.dumps(dict(id=request['id'], result=result)) + '\n').encode('utf-8'))
        sys.stdout.buffer.write(frame)
        sys.stdout.buffer.flush()
"#).unwrap();
            let version = plugin.join("version");
            std::fs::write(&version, "1").unwrap();

            let photos = dir.join("compare-photos");
            std::fs::create_dir_all(&photos).unwrap();
            let base = Item::photo(photos.join("same.png"));
            image::RgbaImage::from_pixel(5, 4, image::Rgba([1, 0, 0, 255])).save(&base.photo).unwrap();
            let config = negs_library::Config {
                data: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data"),
                app: "test".into(),
                bin: Box::new(negs_library::FolderBin::new(dir.join("bin"))),
                pairing: true,
                jpeg_until_edited: true,
                sidecars: true,
                id_seed: Some(42),
            };
            let mut library = negs_library::Library::new(photos, config).unwrap();
            let duplicate = library.duplicate(&[base.clone()]).select.pop().unwrap();
            let mut edits = library.open(&duplicate).state;
            edits.developer = Some(negs_library::Developer { plugin: "mock".into(), profile: "saved".into(), params: negs_library::Json::Object(Default::default()) });
            library.edit(edits);
            library.save().unwrap();
            let state = library.open(&base).state;

            host::testing::clear();
            let mut model = Model::new(crate::session::Preferences::default());
            model.plugins = crate::plugin::PluginManager::from_installed(crate::plugin::discover_in(&plugins));
            model.state = library_map::from_library(&state, false).unwrap();
            model.source = Some(base.photo.clone());
            model.shelf.library = Some(library);
            model.preview_current = true;
            model.compare.comparison = Some(Comparison::new(Side::Photo(base.clone()), Side::Photo(duplicate.clone()), true, Origin::Photo));
            assert!(model.plugins.catalog("mock").is_none());
            assert!(model.compared_development(&base).external.is_none());
            assert_eq!(model.compared_development(&duplicate).label, ("saved".into(), Some("Mock".into())));
            model.prepare_compared();
            let wait = |model: &mut Model, profile: &str, width: u32, red: Option<u8>| {
                let until = Instant::now() + Duration::from_secs(10);
                while model.compare.developing
                    || model.compared_development(&duplicate).label.0 != profile
                    || model.compared_other().is_none_or(|shown| shown.width != width || red.is_some_and(|red| shown.rgba[0] != red))
                {
                    assert!(Instant::now() < until, "timed out waiting for {profile}");
                    if !host::testing::run_posted(model) {
                        std::thread::sleep(Duration::from_millis(2));
                    }
                }
            };
            wait(&mut model, "Look 1", 3, Some(10));
            assert_eq!(model.compare_title().as_deref(), Some("same.png and same.png (2)"));
            model.swap_compared();
            assert_eq!(model.compare_title().as_deref(), Some("same.png (2) and same.png"));
            assert_eq!(model.comparison().unwrap().edited(), &base);
            assert_eq!(model.compared_side(&Side::Photo(duplicate.clone())).unwrap().rgba[0], 10);

            std::fs::write(&version, "2").unwrap();
            model.reload_plugin_catalog("mock");
            wait(&mut model, "Look 2", 3, Some(20));
            std::fs::write(&version, "3").unwrap();
            model.reload_plugin_catalog("mock");
            wait(&mut model, "saved (unavailable)", 5, None);
            assert_eq!(model.compared_development(&duplicate).label.1.as_deref(), Some("Preview unavailable"));
            assert!(model.compare_commands().is_empty());
            assert_eq!(model.compared_development(&duplicate).external, Some(("mock".into(), "saved".into())));
            model.leave_compare();
        }
    }

    /// The open side's crop is straightened as the canvas shows it: a half
    /// turn about the photograph's centre reads the opposite corner.
    #[test]
    fn compare_straightens_the_crop() {
        let (w, h) = (4u32, 2u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| [i as u8 * 10, 0, 0, 255]).collect();
        let rect = crate::crop::Rect { x: 0.0, y: 0.0, width: 2.0, height: 1.0 };
        let plain = Shown::of(&rgba, w, h, Some((rect, 0.0)), Default::default(), Default::default(), false).unwrap();
        assert_eq!((plain.width, plain.height, plain.rgba[0], plain.rgba[4]), (2, 1, 0, 10));
        let turned = Shown::of(&rgba, w, h, Some((rect, 180.0)), Default::default(), Default::default(), false).unwrap();
        // The top left 2 × 1 read through a half turn: the bottom right, backwards.
        assert_eq!((turned.width, turned.height), (2, 1));
        let near = |v: u8, want: u8| (v as i32 - want as i32).abs() <= 1;
        assert!(near(turned.rgba[0], 70) && near(turned.rgba[4], 60), "{:?}", &turned.rgba[..8]);
    }

    /// A develop larger than the view keeps is halved, each pixel the mean
    /// of four, while that keeps three quarters of the size; then filtered.
    #[test]
    fn compare_halves_a_large_develop() {
        let (w, h) = (MAX_SHOWN * 2, 4u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|i| [if i % 2 == 0 { 100 } else { 201 }, 0, 0, 255]).collect();
        let shown = Shown::of(&rgba, w, h, None, Default::default(), Default::default(), false).unwrap();
        assert_eq!((shown.width, shown.height), (MAX_SHOWN, 2));
        assert_eq!(&shown.rgba[..4], &[151, 0, 0, 255]);
        let cropped = Shown::of(&rgba, w, h, Some((crate::crop::Rect { x: 1.0, y: 0.0, width: (w - 2) as f64, height: 4.0 }, 0.0)), Default::default(), Default::default(), false).unwrap();
        assert_eq!((cropped.width, cropped.height, cropped.rgba[0]), (MAX_SHOWN - 1, 2, 151));
        let (w, h) = (MAX_SHOWN + 100, 2u32);
        let shown = Shown::of(&vec![9u8; (w * h * 4) as usize], w, h, None, Default::default(), Default::default(), false).unwrap();
        assert_eq!((shown.width, shown.rgba[0]), (MAX_SHOWN, 9));
    }

    /// The size a smaller frame is laid out at is the one the settled
    /// develop's picture has: cropped, halved, turned and scaled alike.
    #[test]
    fn a_laid_out_size_is_the_pictures_size() {
        let rect = |x: f64, y: f64, width: f64, height: f64| crate::crop::Rect { x, y, width, height };
        for (w, h) in [(600u32, 400u32), (3072, 20), (3073, 21), (4000, 30), (4607, 31), (4608, 33), (6145, 17), (9300, 25), (12289, 9), (15, 6001)] {
            let (fw, fh) = (w as f64, h as f64);
            for cut in [None, Some((rect(0.4, 0.6, fw * 0.8, fh * 0.7), 0.0)), Some((rect(fw - 2.0, fh - 2.0, 9.0, 9.0), 0.0)), Some((rect(fw * 0.1, fh * 0.1, fw * 0.7, fh * 0.6), 1.5))] {
                for turns in 0..4 {
                    let orientation = crate::crop::Orientation { turns, flip: turns == 2 };
                    let shown = Shown::of(&vec![7u8; (w * h * 4) as usize], w, h, cut, orientation, Default::default(), false).unwrap();
                    let (cw, ch) = cut_size(cut, w, h);
                    assert_eq!(Shown::size_of(cw, ch, turns), (shown.width, shown.height), "{w} × {h}, {cut:?}, {turns} turns");
                    assert_eq!(shown.full, (shown.width, shown.height));
                }
            }
        }
    }

    #[test]
    fn compare_word_and_ordered_selection_match_full_scan_with_filters_and_duplicates() {
        let dir = std::env::temp_dir().join(format!("negs-compare-fast-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("photos")).unwrap();
        for name in ["a.jpg", "b.jpg", "c.jpg", "d.jpg"] {
            std::fs::write(dir.join("photos").join(name), b"jpg").unwrap();
        }
        let config = negs_library::Config {
            data: std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../data"),
            app: "test".into(),
            bin: Box::new(negs_library::FolderBin::new(dir.join("bin"))),
            pairing: true,
            jpeg_until_edited: true,
            sidecars: true,
            id_seed: Some(9),
        };
        let mut library = negs_library::Library::new(dir.join("photos"), config).unwrap();
        let a = Item::photo(dir.join("photos/a.jpg"));
        let b = Item::photo(dir.join("photos/b.jpg"));
        let c = Item::photo(dir.join("photos/c.jpg"));
        let d = Item::photo(dir.join("photos/d.jpg"));
        let dup = library.duplicate(&[b.clone()]).select.into_iter().next().unwrap();
        library.set_flag(&[a.clone(), c.clone(), dup.clone()], Some(negs_library::Flag::Pick));

        let mut model = Model::new(crate::session::Preferences::default());
        model.source = Some(dir.join("photos/a.jpg"));
        model.shelf.library = Some(library);
        model.shelf.in_grid = true;

        let check = |model: &Model| {
            let all_items = model.shelf.library.as_ref().unwrap().items();
            let shown = model.shown_items();
            let expected_sel = model.shelf.selection.ordered(&shown);
            assert_eq!(model.ordered_selection(), expected_sel);
            for item in &all_items {
                assert_eq!(model.frame_number(item), rules::frame_number(&all_items, item));
            }
            let expected_word = rules::word(&expected_sel, &|i| rules::frame_number(&all_items, i), model.can_compare());
            assert_eq!(model.compare_word(), expected_word);
        };

        check(&model);
        model.shelf.selection.select(&d);
        check(&model);
        model.shelf.selection.toggle(&dup, None);
        check(&model);
        model.shelf.selection.toggle(&a, None);
        check(&model);
        let shown = model.shown_items();
        model.shelf.selection.select_all(&shown);
        check(&model);
        let mut filter = negs_library::Filter::default();
        filter.toggle_flag(negs_library::FlagFilter::Pick);
        model.shelf.library.as_mut().unwrap().set_filter(filter);
        check(&model);
        model.shelf.selection.select(&d);
        model.shelf.selection.toggle(&b, None);
        model.shelf.selection.toggle(&dup, None);
        check(&model);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
