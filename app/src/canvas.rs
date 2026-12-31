//! Color-managed exact-fit photo canvas with zoom/pan, Before/After toggle,
//! draggable Split-Screen divider, vector `negs-marks` overlay, drag-and-drop,
//! and VRAM-safe `RenderImage` caching.
//!
//! The photograph lies on the viewer sheet (`sheet.rs`) as a print
//! (`print.rs`): fitted between the caption's band above and the label's
//! below, with a light under it when its edge sinks into the sheet, trim
//! marks beside its corners that start cropping, and the label's names that
//! open the stock tray. Crop mode (`crop_view.rs`) takes the canvas over;
//! Prep's pickers take the next click; hold T to see it upside down.

use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::{
    BoxShadow, Bounds, ContentMask, Context, Corners, CursorStyle, DragMoveEvent, ExternalPaths, HitboxBehavior, MouseButton, MouseDownEvent,
    AnyElement, MouseMoveEvent, MouseUpEvent, PathBuilder, Pixels, Point, RenderImage, ScrollDelta, ScrollEvent,
    Window, canvas, div, fill, point, prelude::*, px, size,
};
use negs_app::border::{BorderSettings, BorderStyle};
use negs_app::crop::{CropSession, CropSettings, Orientation, Rect, Size};
use negs_app::picture::Picture;
use spektrafilm_io::vignette::VignetteParams;

use crate::NegsApp;
use crate::color_display::{
    DisplayColorProfile, PreparedImage, SourceRegion, color_manage_border_hsla, prepare_film_frame_overlay,
    oriented_cropped_dimensions, prepare_exact_fit, prepare_exact_fit_region, prepare_zoomed_tile,
};
use crate::crop_view::{self, CropDrag, CropImages, CropTarget};
use crate::print::{self, PrintWords, Target};
use crate::sheet::{self, SheetInk, ViewerSheet};
use crate::theme_gpui::{hex, hex_alpha};
const MIN_ZOOM: f64 = 0.05;
const MAX_ZOOM: f64 = 16.0;
const SPLIT_HIT_HALF_WIDTH: f32 = 12.0;
/// Idle time after the last zoom/pan/resize input before exact resampling runs.
const SETTLE_DELAY: Duration = Duration::from_millis(90);
/// Minimum interval between progressive background native-tile upgrades while actively zooming in.
const PROGRESSIVE_INTERVAL: Duration = Duration::from_millis(140);
/// Exponential decay time constant (ms) for notched wheel & keyboard zoom glide (matches grid wheel glide).
const ZOOM_GLIDE_TAU_MS: f64 = 55.0;
/// How quickly the fitted print resizes for the stock list, and back.
const COVER_TAU_MS: f64 = 45.0;
/// Largest zoomed (non-Fit) whole-document exact resample before switching to visible-region exact tiles.
const MAX_WHOLE_EXACT_DIM: u32 = 3072;
const MAX_WHOLE_EXACT_PIXELS: u64 = 4_500_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageSlotKind {
    Primary,
    Original,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct BorderKey {
    style: u8,
    instagram: bool,
    width_bits: u64,
    line_bits: u64,
    color: [u8; 3],
    line_color: [u8; 3],
}

impl BorderKey {
    fn from_settings(b: BorderSettings) -> Option<Self> {
        if !b.enabled || !matches!(b.style, BorderStyle::Solid | BorderStyle::Keyline) {
            return None;
        }
        let style = match b.style {
            BorderStyle::Solid => 1,
            BorderStyle::Keyline => 2,
            _ => return None,
        };
        Some(Self {
            style,
            instagram: b.instagram,
            width_bits: b.width.to_bits(),
            line_bits: b.line.to_bits(),
            color: b.color.0,
            line_color: b.line_color.0,
        })
    }
}

/// Content identity of a displayed photograph independent of zoom, pan, and viewport size.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ContentKey {
    picture_id: u64,
    wide: bool,
    turns: i32,
    flip: bool,
    crop_bits: [u64; 5],
    vignette_bits: [u32; 4],
    border: Option<BorderKey>,
    film: String,
    icc_label: String,
    display_key: u64,
    /// Retouch › Show dust (`dust.rs`).
    dust: bool,
}

impl ContentKey {
    fn new(
        picture: &Picture,
        orientation: Orientation,
        crop: &CropSettings,
        vignette: VignetteParams,
        border: Option<BorderSettings>,
        film: &str,
        profile: &DisplayColorProfile,
    ) -> Self {
        Self {
            picture_id: picture.id,
            wide: picture.wide,
            turns: orientation.turns,
            flip: orientation.flip,
            crop_bits: [
                crop.rect.x.to_bits(),
                crop.rect.y.to_bits(),
                crop.rect.width.to_bits(),
                crop.rect.height.to_bits(),
                crop.angle.to_bits(),
            ],
            vignette_bits: vignette.to_bits(),
            border: border.and_then(BorderKey::from_settings),
            film: film.to_string(),
            icc_label: profile.label.clone(),
            display_key: profile.display_key,
            dust: false,
        }
    }

    /// True when the two keys describe the exact same image geometry, border,
    /// and display profile (differing at most in post-crop vignette). Keeping
    /// the previous texture visible while a background job applies the new
    /// vignette avoids UI-thread stalls when dragging vignette sliders.
    fn same_geometry(&self, other: &Self) -> bool {
        self.picture_id == other.picture_id
            && self.wide == other.wide
            && self.turns == other.turns
            && self.flip == other.flip
            && self.crop_bits == other.crop_bits
            && self.border == other.border
            && self.film == other.film
            && self.icc_label == other.icc_label
            && self.display_key == other.display_key
            && self.dust == other.dust
    }
}

/// Resolution / region specification of a prepared GPU texture.
#[derive(Clone, Debug, PartialEq, Eq)]
enum DetailSpec {
    /// Whole document (including active Solid/Keyline border) resampled to exact physical pixels.
    WholeExact { target_w: u32, target_h: u32 },
    /// Sub-region of the oriented photo resampled to exact physical pixels (zoomed `< 100%`).
    RegionExact { region: SourceRegion, target_w: u32, target_h: u32 },
    /// Native 1:1 source pixels of a sub-region of the oriented photo (zoomed `>= 100%`).
    RegionNative { region: SourceRegion },
}

#[derive(Clone)]
struct CachedWhole {
    content: ContentKey,
    size: (u32, u32),
    image: Arc<RenderImage>,
}

#[derive(Clone)]
struct CachedDetail {
    content: ContentKey,
    spec: DetailSpec,
    image: Arc<RenderImage>,
}

/// Per-slot (Primary or Original) two-tier GPU texture cache with async background refinement.
///
/// `whole` stays resident at Fit resolution across zoom/pan gestures so GPU scaling runs at
/// full display refresh rate with zero CPU stalls; `detail` is built off the UI thread for
/// settled exact-fit zooms and zoomed-in native tiles.
#[derive(Default)]
struct ImageSlot {
    whole: Option<CachedWhole>,
    detail: Option<CachedDetail>,
    generation: u64,
    in_flight: Option<(ContentKey, DetailSpec)>,
    last_progressive_at: Option<Instant>,
}

impl ImageSlot {
    fn clear(&mut self, pending_drops: &mut Vec<Arc<RenderImage>>) {
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = None;
        if let Some(old) = self.whole.take() {
            pending_drops.push(old.image);
        }
        if let Some(old) = self.detail.take() {
            pending_drops.push(old.image);
        }
    }

    fn invalidate_if_content_changed(&mut self, content: &ContentKey, pending_drops: &mut Vec<Arc<RenderImage>>) {
        let mut hard_changed = false;
        if self.whole.as_ref().is_some_and(|w| !w.content.same_geometry(content)) {
            if let Some(old) = self.whole.take() {
                pending_drops.push(old.image);
            }
            hard_changed = true;
        }
        if self.detail.as_ref().is_some_and(|d| !d.content.same_geometry(content)) {
            if let Some(old) = self.detail.take() {
                pending_drops.push(old.image);
            }
            hard_changed = true;
        }
        if self.in_flight.as_ref().is_some_and(|(c, _)| !c.same_geometry(content)) {
            self.in_flight = None;
            hard_changed = true;
        }
        if hard_changed {
            self.generation = self.generation.wrapping_add(1);
            self.last_progressive_at = None;
        }
    }
}

/// What a film border overlay depends on, apart from its size on screen.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FrameKey {
    style: u8,
    instagram: bool,
    film_width_bits: u64,
    film: String,
    film_seed: u32,
    photo: (u32, u32),
    icc_label: String,
    display_key: u64,
}

impl FrameKey {
    fn new(b: BorderSettings, film: &str, film_seed: u32, photo: (u32, u32), profile: &DisplayColorProfile) -> Option<Self> {
        let style = match b.style {
            BorderStyle::Film => 1,
            BorderStyle::Film35 => 2,
            _ => return None,
        };
        Some(Self {
            style,
            instagram: b.instagram,
            film_width_bits: b.film_width.to_bits(),
            // Only the 35mm strip prints the film's name.
            film: if b.style == BorderStyle::Film35 { film.to_string() } else { String::new() },
            // Only the procedural 120 frame varies with the photo's seed.
            film_seed: if b.style == BorderStyle::Film { film_seed } else { 0 },
            photo,
            icc_label: profile.label.clone(),
            display_key: profile.display_key,
        })
    }
}

#[derive(Clone)]
struct CachedFrame {
    key: FrameKey,
    size: (u32, u32),
    image: Arc<RenderImage>,
}

/// The film border overlay (Film, 35mm), built off the UI thread at the
/// document's size on screen and GPU-scaled while zooming.
#[derive(Default)]
struct FrameSlot {
    cached: Option<CachedFrame>,
    generation: u64,
    in_flight: Option<(FrameKey, (u32, u32))>,
    /// The last build that came back empty, not asked for again.
    failed: Option<(FrameKey, (u32, u32))>,
}

impl FrameSlot {
    fn clear(&mut self, pending_drops: &mut Vec<Arc<RenderImage>>) {
        self.generation = self.generation.wrapping_add(1);
        self.in_flight = None;
        if let Some(old) = self.cached.take() {
            pending_drops.push(old.image);
        }
    }
}

/// Longest side of a film border overlay; past it, zooming in scales it up.
const MAX_FRAME_DIM: u32 = 4096;

/// The film border overlay for `border` around an `oriented` photograph,
/// wanted at `target` physical pixels: the cached one (perhaps at another
/// size until the new one is built), building a new one off the UI thread
/// once motion settles.
#[allow(clippy::too_many_arguments)]
fn resolve_frame(
    canvas: &mut CanvasState,
    border: BorderSettings,
    film: &str,
    film_seed: u32,
    oriented: (u32, u32),
    target: (u32, u32),
    data: Option<std::path::PathBuf>,
    in_motion: bool,
    profile: &DisplayColorProfile,
    cx: &mut Context<NegsApp>,
) -> Option<CachedFrame> {
    let key = FrameKey::new(border, film, film_seed, oriented, profile)?;
    let slot = &mut canvas.frame;
    if slot.cached.as_ref().is_some_and(|c| c.key != key) {
        if let Some(old) = slot.cached.take() {
            canvas.pending_drops.push(old.image);
        }
        slot.generation = slot.generation.wrapping_add(1);
        slot.in_flight = None;
    }
    let long = target.0.max(target.1).max(1);
    let wanted = if long > MAX_FRAME_DIM {
        let s = MAX_FRAME_DIM as f64 / long as f64;
        (((target.0 as f64 * s).round() as u32).max(1), ((target.1 as f64 * s).round() as u32).max(1))
    } else {
        target
    };
    let stale = slot.cached.as_ref().is_none_or(|c| c.size != wanted);
    let failed = slot.failed.as_ref().is_some_and(|(k, size)| k == &key && *size == wanted);
    if let Some(data) = data
        && stale
        && !failed
        && slot.in_flight.is_none()
        && (slot.cached.is_none() || !in_motion)
    {
        slot.generation = slot.generation.wrapping_add(1);
        let generation = slot.generation;
        slot.in_flight = Some((key.clone(), wanted));
        let film = film.to_string();
        let transform = profile.transform.clone();
        let bg = cx.background_executor().spawn(async move {
            prepare_film_frame_overlay(border, &film, film_seed, oriented.0, oriented.1, wanted.0, wanted.1, &data, transform.as_deref())
        });
        cx.spawn(async move |this, cx| {
            let built = bg.await;
            let _ = this.update(cx, |app, cx| {
                let canvas = &mut app.canvas;
                if canvas.frame.generation != generation {
                    return;
                }
                let asked = canvas.frame.in_flight.take();
                // Couldn't be drawn (no textures, a strip that doesn't fit): keep the old one.
                let Some((image, _)) = built else {
                    canvas.frame.failed = asked;
                    return;
                };
                if let Some(old) = canvas.frame.cached.replace(CachedFrame { key, size: wanted, image }) {
                    canvas.pending_drops.push(old.image);
                }
                cx.notify();
            });
        })
        .detach();
    }
    canvas.frame.cached.clone()
}

/// Smooth exponential glide for discrete zoom steps (notched mouse wheel, keyboard `⌘+`/`⌘-`).
#[derive(Clone, Copy, Debug)]
struct ZoomGlide {
    target_zoom: f64,
    anchor: (f64, f64),
    last_tick: Instant,
}

/// Interactive viewport, zoom/pan, split-screen, and `RenderImage` cache state.
pub struct CanvasState {
    pub fit: bool,
    /// Physical screen pixels per oriented photo pixel (`1.0` = crisp 100% 1:1).
    pub zoom: f64,
    /// Offset from photo center in oriented photo pixels.
    pub pan: (f64, f64),
    /// `\` toggle: show Original instead of Developed.
    pub before_after: bool,
    /// `Shift+\` toggle: show split-screen Original | Developed with draggable bar.
    pub split_mode: bool,
    /// Fraction across the drawn photo where the split divider sits (`0.05..=0.95`).
    pub split_fraction: f32,
    /// Active drag state for panning when zoomed.
    pub dragging_pan: Option<(Point<Pixels>, (f64, f64))>,
    /// Active drag state for the split-screen divider.
    pub dragging_split: bool,
    /// Last measured canvas element bounds in window DIPs.
    pub last_canvas_bounds: Bounds<Pixels>,
    /// Last drawn photo rectangle in window DIPs (used for split hit-testing & cursor zoom).
    pub last_photo_bounds: Bounds<Pixels>,
    /// The photograph alone on screen (no border), for Prep's pickers.
    pub last_image_rect: Rect,
    /// The shown fraction under the pointer while picking white balance.
    pub pick_pointer: Option<[f64; 2]>,
    /// Space held while picking white balance: drag pans, it doesn't pick.
    pub pick_space: bool,
    /// Last window scale factor.
    pub scale_factor: f32,
    /// The photograph isn't drawn: it's flying to or from the grid.
    pub hide_photo: bool,
    /// Active monitor's color profile.
    pub display_profile: DisplayColorProfile,
    /// The sheet the print lies on (Settings › Viewer, View › Viewer Sheet).
    pub sheet: ViewerSheet,
    /// Where the label's names, the lock, the trim marks and crop's turn
    /// arrows were last drawn, and the print itself (window DIPs).
    pub targets: Vec<(Target, Rect)>,
    pub print_rect: Option<Rect>,
    /// Files are being dragged over the canvas (`dropping`).
    pub dropping: bool,
    /// The target under the pointer, and whether it's over the print.
    pub hot: Option<Target>,
    pub over_print: bool,
    /// A press on a target: it acts when the button comes up over it.
    pub pressed: Option<(Target, (f64, f64))>,
    /// Crop mode: the drag in progress and what's under the pointer.
    pub crop_drag: Option<CropDrag>,
    pub crop_hover: Option<CropTarget>,
    pub crop_images: CropImages,
    /// The pointer's cursor over Compare.
    pub compare_cursor: CursorStyle,
    /// T held: the photograph upside down.
    pub upside_down: bool,
    /// View › Image Only (F): no strip, status line or panel.
    pub image_only: bool,
    /// Zoomed in or out from fitting (not a zoom that happens to fit).
    pub zoomed: bool,
    /// How many DIPs of the canvas's right side the open stock list wants to
    /// cover, and how many are currently reserved for it.
    pub cover: Option<f64>,
    pub(crate) cover_inset: f64,
    cover_tick: Option<Instant>,
    /// True while a touchpad pinch gesture is actively in progress on the canvas.
    pinching: bool,
    /// Smooth glide target for notched wheel or keyboard zoom steps.
    zoom_glide: Option<ZoomGlide>,
    /// Timestamp of last zoom, pan, or viewport resize motion (for deferred sharp settle).
    last_motion_at: Option<Instant>,
    /// Scheduled wake-up timestamp for the post-motion settle timer.
    settle_wake: Option<Instant>,
    /// Last band size in physical pixels (to detect live window/inspector resizes).
    last_band_size: (u32, u32),
    /// Two-tier GPU texture slot for the primary (developed/placeholder) image.
    primary: ImageSlot,
    /// Two-tier GPU texture slot for the Original ("Before") image.
    original: ImageSlot,
    /// Old `RenderImage` handles queued for `window.drop_image(...)` to keep GPU VRAM clean.
    pending_drops: Vec<Arc<RenderImage>>,
    /// The film border (Film, 35mm) drawn over the photograph.
    frame: FrameSlot,
    /// The photograph is drawn as Retouch › Show dust has it.
    dust: bool,
}

impl Default for CanvasState {
    fn default() -> Self {
        Self {
            fit: true,
            zoom: 1.0,
            pan: (0.0, 0.0),
            before_after: false,
            split_mode: false,
            split_fraction: 0.5,
            dragging_pan: None,
            dragging_split: false,
            last_canvas_bounds: Bounds::default(),
            last_photo_bounds: Bounds::default(),
            last_image_rect: Rect::new(0.0, 0.0, 0.0, 0.0),
            pick_pointer: None,
            pick_space: false,
            scale_factor: 1.0,
            hide_photo: false,
            display_profile: DisplayColorProfile::default(),
            sheet: ViewerSheet::Theme,
            targets: Vec::new(),
            print_rect: None,
            dropping: false,
            hot: None,
            over_print: false,
            pressed: None,
            crop_drag: None,
            crop_hover: None,
            crop_images: CropImages::default(),
            compare_cursor: CursorStyle::Arrow,
            upside_down: false,
            image_only: false,
            zoomed: false,
            cover: None,
            cover_inset: 0.0,
            cover_tick: None,
            pinching: false,
            zoom_glide: None,
            last_motion_at: None,
            settle_wake: None,
            last_band_size: (0, 0),
            primary: ImageSlot::default(),
            original: ImageSlot::default(),
            pending_drops: Vec::new(),
            frame: FrameSlot::default(),
            dust: false,
        }
    }
}

impl CanvasState {
    pub fn with_display_profile(display_profile: DisplayColorProfile) -> Self {
        Self {
            display_profile,
            ..Self::default()
        }
    }

    fn slot_mut(&mut self, kind: ImageSlotKind) -> &mut ImageSlot {
        match kind {
            ImageSlotKind::Primary => &mut self.primary,
            ImageSlotKind::Original => &mut self.original,
        }
    }

    /// Queues any cached GPU images for VRAM cleanup (`window.drop_image`).
    pub fn invalidate_images(&mut self) {
        self.primary.clear(&mut self.pending_drops);
        self.original.clear(&mut self.pending_drops);
        self.frame.clear(&mut self.pending_drops);
        self.crop_images.clear();
    }

    /// Releases any replaced `RenderImage`s from GPUI's sprite atlas.
    pub fn flush_drops(&mut self, window: &mut Window) {
        for img in self.pending_drops.drain(..).chain(self.crop_images.drops.drain(..)) {
            let _ = window.drop_image(img);
        }
    }

    /// The whole photograph as drawn now (fit, not a zoomed tile), for the
    /// grid's flight from it.
    pub fn whole_image(&self) -> Option<Arc<RenderImage>> {
        self.primary.whole.as_ref().map(|w| w.image.clone())
    }

    /// Resets view to fit-to-canvas with centered pan.
    pub fn reset_fit(&mut self) {
        self.fit = true;
        self.pan = (0.0, 0.0);
        self.zoom_glide = None;
        self.pinching = false;
        self.last_motion_at = None;
    }

    /// Switches to crisp 100% (1:1 physical pixels) centered view.
    pub fn set_actual_size(&mut self) {
        self.fit = false;
        self.zoom = 1.0;
        self.pan = (0.0, 0.0);
        self.zoom_glide = None;
        self.pinching = false;
        self.last_motion_at = None;
    }

    /// 100% keeping the photograph's point under `at` (window DIPs) where it
    /// is, as a double click on it does; from fitted, `zoom` holds the
    /// fitted scale the last frame drew.
    pub fn set_actual_size_at(&mut self, at: (f64, f64)) {
        let shown = self.zoom.max(MIN_ZOOM);
        let pan = self.pan;
        self.set_actual_size();
        self.zoom = shown;
        self.pan = pan;
        self.apply_zoom_at(1.0 / shown, at);
    }

    /// Multiplies zoom by `factor`, clamping to `MIN_ZOOM..=MAX_ZOOM`.
    pub fn zoom_by(&mut self, factor: f64) {
        self.zoom_glide = None;
        self.fit = false;
        self.zoom = (self.zoom * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.last_motion_at = Some(Instant::now());
    }

    /// Zooms by `factor` keeping the photograph's point under `at` (window
    /// DIPs) where it is, as a pinch does.
    pub fn zoom_at(&mut self, factor: f64, at: (f64, f64)) {
        self.zoom_glide = None;
        self.apply_zoom_at(factor, at);
        self.last_motion_at = Some(Instant::now());
    }

    /// Where the print shows: the canvas less the caption and the label, and
    /// less an open stock list.
    pub fn print_band(&self) -> Rect {
        let (stage, _) = print::uncovered(rect_of(self.last_canvas_bounds), self.cover_inset);
        print::band(stage)
    }

    /// Internal zoom-about-anchor used by both direct zoom and smooth glide ticks.
    fn apply_zoom_at(&mut self, factor: f64, at: (f64, f64)) {
        let before = self.zoom.max(MIN_ZOOM);
        self.fit = false;
        self.zoom = (before * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        // The print centres in its band, `pan` (document pixels) off it.
        let band = self.print_band();
        let sf = self.scale_factor.max(1.0) as f64;
        let (dx, dy) = ((at.0 - band.mid_x()) * sf, (at.1 - band.mid_y()) * sf);
        let change = 1.0 / self.zoom - 1.0 / before;
        self.pan = (self.pan.0 + dx * change, self.pan.1 + dy * change);
    }

    /// Smoothly glides zoom by `factor` about `at` (window DIPs), or jumps immediately
    /// when Reduce Motion is enabled.
    pub fn glide_zoom_at(&mut self, factor: f64, at: (f64, f64)) {
        if crate::motion::reduced() {
            self.zoom_at(factor, at);
            return;
        }
        let now = Instant::now();
        let base = self.zoom_glide.map_or(self.zoom.max(MIN_ZOOM), |g| g.target_zoom);
        let target_zoom = (base * factor).clamp(MIN_ZOOM, MAX_ZOOM);
        self.fit = false;
        self.zoom_glide = Some(ZoomGlide {
            target_zoom,
            anchor: at,
            last_tick: self.zoom_glide.map_or(now, |g| g.last_tick),
        });
        self.last_motion_at = Some(now);
    }

    /// Smoothly glides zoom by `factor` about the centre of the print band (keyboard `⌘+`/`⌘-`).
    pub fn zoom_step(&mut self, factor: f64) {
        let band = self.print_band();
        self.glide_zoom_at(factor, (band.mid_x(), band.mid_y()));
    }

    /// How many DIPs of the canvas's right side are reserved for the open
    /// stock list while fitted (or comparing), so the photographs stay visible.
    fn cover_inset_goal(&self, comparing: bool) -> f64 {
        let Some(raw) = self.cover.filter(|_| self.fit || comparing) else {
            return 0.0;
        };
        let canvas = rect_of(self.last_canvas_bounds);
        if canvas.width <= 1.0 {
            return 0.0;
        }
        let sf = self.scale_factor.max(1.0) as f64;
        (raw.max(0.0) * sf).round() / sf
    }

    /// Glides the reserved right inset for the open stock list, or back.
    fn step_cover(&mut self, window: &mut Window, comparing: bool) {
        let goal = self.cover_inset_goal(comparing);
        let now = Instant::now();
        let dt_ms = self.cover_tick.map_or(1000.0 / 60.0, |t| (now - t).as_secs_f64() * 1000.0);
        let alpha = 1.0 - (-dt_ms.clamp(0.0, 50.0) / COVER_TAU_MS).exp();
        let next = self.cover_inset + (goal - self.cover_inset) * alpha;
        if crate::motion::reduced() || (goal - next).abs() < 0.25 {
            self.cover_inset = goal;
            self.cover_tick = None;
        } else {
            self.cover_inset = next;
            self.cover_tick = Some(now);
            window.request_animation_frame();
        }
    }

    /// Advances an active smooth zoom glide by one display frame.
    fn step_glide(&mut self, window: &mut Window) {
        let Some(mut glide) = self.zoom_glide else {
            return;
        };
        let now = Instant::now();
        let dt_ms = (now - glide.last_tick).as_secs_f64() * 1000.0;
        glide.last_tick = now;
        let (next_zoom, done) = step_zoom_glide(self.zoom.max(MIN_ZOOM), glide.target_zoom, dt_ms);
        let factor = next_zoom / self.zoom.max(MIN_ZOOM);
        self.apply_zoom_at(factor, glide.anchor);
        if done {
            self.zoom_glide = None;
            self.last_motion_at = None;
        } else {
            self.zoom_glide = Some(glide);
            self.last_motion_at = Some(now);
            window.request_animation_frame();
        }
    }

    /// Installs a background-built `PreparedImage` if its generation is still current.
    fn accept_background(
        &mut self,
        kind: ImageSlotKind,
        generation: u64,
        content: ContentKey,
        spec: DetailSpec,
        prepared: Option<PreparedImage>,
        update_whole: bool,
    ) -> bool {
        let slot = match kind {
            ImageSlotKind::Primary => &mut self.primary,
            ImageSlotKind::Original => &mut self.original,
        };
        if slot.generation != generation {
            return false;
        }
        slot.in_flight = None;
        let Some(prepared) = prepared else {
            return false;
        };
        let spec = match (spec, prepared.region) {
            (DetailSpec::RegionNative { .. }, Some(region)) => DetailSpec::RegionNative { region },
            (DetailSpec::RegionExact { target_w, target_h, .. }, Some(region)) => {
                DetailSpec::RegionExact {
                    region,
                    target_w,
                    target_h,
                }
            }
            (other, _) => other,
        };
        match (&spec, update_whole) {
            (DetailSpec::WholeExact { target_w, target_h }, true) => {
                if let Some(old) = slot.whole.replace(CachedWhole {
                    content: content.clone(),
                    size: (*target_w, *target_h),
                    image: prepared.render_image,
                }) {
                    self.pending_drops.push(old.image);
                }
                if let Some(old_detail) = slot.detail.take() {
                    if matches!(old_detail.spec, DetailSpec::WholeExact { .. }) || old_detail.content != content {
                        self.pending_drops.push(old_detail.image);
                    } else {
                        slot.detail = Some(old_detail);
                    }
                }
            }
            _ => {
                if let Some(old) = slot.detail.replace(CachedDetail {
                    content,
                    spec,
                    image: prepared.render_image,
                }) {
                    self.pending_drops.push(old.image);
                }
            }
        }
        true
    }

    /// Computes fit zoom (`physical_pixels_per_doc_pixel`, capped at 1.0 so small images aren't blurred).
    pub fn compute_fit_zoom(&self, doc_w: f64, doc_h: f64) -> f64 {
        fit_zoom(rect_of(self.last_canvas_bounds), self.scale_factor, doc_w, doc_h)
    }

    /// Computes the live physical screen pixels per photo pixel to report via `Host::canvas_scale()`.
    pub fn live_canvas_scale(&self, photo_w: f64, photo_h: f64) -> Option<f64> {
        if photo_w <= 0.0 || photo_h <= 0.0 {
            return None;
        }
        let z = if self.fit {
            self.compute_fit_zoom(photo_w, photo_h)
        } else {
            self.zoom
        };
        (z.is_finite() && z > 0.0).then_some(z)
    }

    fn is_over_split_divider(&self, pos: Point<Pixels>) -> bool {
        if !self.split_mode {
            return false;
        }
        let pb = self.last_photo_bounds;
        if f32::from(pb.size.width) <= 0.0 || f32::from(pb.size.height) <= 0.0 {
            return false;
        }
        let div_x = f32::from(pb.origin.x) + f32::from(pb.size.width) * self.split_fraction;
        let px_x = f32::from(pos.x);
        let px_y = f32::from(pos.y);
        (px_x - div_x).abs() <= SPLIT_HIT_HALF_WIDTH
            && px_y >= f32::from(pb.origin.y) - 16.0
            && px_y <= f32::from(pb.origin.y) + f32::from(pb.size.height) + 16.0
    }

    fn update_split_from_x(&mut self, x: Pixels) {
        let pb = self.last_photo_bounds;
        let w = f32::from(pb.size.width);
        if w > 1.0 {
            let frac = (f32::from(x) - f32::from(pb.origin.x)) / w;
            self.split_fraction = frac.clamp(0.05, 0.95);
        }
    }
}

/// One exponential step in log-zoom space toward `target_zoom`.
/// Returns `(next_zoom, finished)`.
fn step_zoom_glide(current_zoom: f64, target_zoom: f64, dt_ms: f64) -> (f64, bool) {
    let cur_ln = current_zoom.max(MIN_ZOOM).ln();
    let dst_ln = target_zoom.max(MIN_ZOOM).ln();
    let alpha = 1.0 - (-dt_ms.clamp(0.0, 50.0) / ZOOM_GLIDE_TAU_MS).exp();
    let next_ln = cur_ln + (dst_ln - cur_ln) * alpha;
    if (dst_ln - next_ln).abs() < 5e-4 {
        (target_zoom.clamp(MIN_ZOOM, MAX_ZOOM), true)
    } else {
        (next_ln.exp().clamp(MIN_ZOOM, MAX_ZOOM), false)
    }
}

/// True if `outer` completely covers `inner`.
fn region_contains(outer: SourceRegion, inner: SourceRegion) -> bool {
    inner.x >= outer.x
        && inner.y >= outer.y
        && inner.x.saturating_add(inner.width) <= outer.x.saturating_add(outer.width)
        && inner.y.saturating_add(inner.height) <= outer.y.saturating_add(outer.height)
}

/// Expands `region` by `margin_frac` on each side (at least `min_margin` source pixels),
/// clamped to `0..oriented_w × 0..oriented_h`.
fn pad_region(
    region: SourceRegion,
    oriented_w: u32,
    oriented_h: u32,
    margin_frac: f64,
    min_margin: u32,
) -> SourceRegion {
    let margin_x = ((region.width as f64 * margin_frac).round() as u32).max(min_margin);
    let margin_y = ((region.height as f64 * margin_frac).round() as u32).max(min_margin);
    let x0 = region.x.saturating_sub(margin_x);
    let y0 = region.y.saturating_sub(margin_y);
    let x1 = region.x.saturating_add(region.width).saturating_add(margin_x).min(oriented_w);
    let y1 = region.y.saturating_add(region.height).saturating_add(margin_y).min(oriented_h);
    SourceRegion {
        x: x0,
        y: y0,
        width: x1.saturating_sub(x0).max(1),
        height: y1.saturating_sub(y0).max(1),
    }
}

/// Source-buffer sampling geometry for one image slot (`Primary` or `Original`)
/// mapped onto the photograph's reference display rectangle.
///
/// Interactive drag frames and quick preview frames have fewer pixels than
/// `model.image_size`, while display layout (`effective_zoom`, `pan`,
/// `last_image_rect`) stays anchored to the full photograph dimensions so the
/// image never shrinks or jumps under the cursor while updating.
#[derive(Clone, Copy, Debug, PartialEq)]
struct SlotView {
    /// Oriented cropped dimensions of this slot's pixel buffer.
    pic_w: u32,
    pic_h: u32,
    /// Physical screen pixels per pixel of this slot's oriented buffer.
    zoom_x: f64,
    zoom_y: f64,
    /// Visible region of this slot's oriented buffer inside `band`.
    visible_region: SourceRegion,
    /// True when native source tiles (no downsampling) should be painted.
    use_native: bool,
}

impl SlotView {
    #[allow(clippy::too_many_arguments)]
    fn new(
        pic_w: u32,
        pic_h: u32,
        photo_ox_phys: f64,
        photo_oy_phys: f64,
        photo_w_phys: f64,
        photo_h_phys: f64,
        band: Rect,
        sf_f64: f64,
        force_exact_fit: bool,
    ) -> Self {
        let pic_w = pic_w.max(1);
        let pic_h = pic_h.max(1);
        let zoom_x = photo_w_phys / pic_w as f64;
        let zoom_y = photo_h_phys / pic_h as f64;
        let vp_x0 = band.x * sf_f64;
        let vp_y0 = band.y * sf_f64;
        let vp_x1 = vp_x0 + band.width * sf_f64;
        let vp_y1 = vp_y0 + band.height * sf_f64;
        let sx0 = (((vp_x0 - photo_ox_phys) / zoom_x).floor() as i64)
            .clamp(0, pic_w.saturating_sub(1) as i64) as u32;
        let sy0 = (((vp_y0 - photo_oy_phys) / zoom_y).floor() as i64)
            .clamp(0, pic_h.saturating_sub(1) as i64) as u32;
        let sx1 = (((vp_x1 - photo_ox_phys) / zoom_x).ceil() as i64)
            .clamp(sx0 as i64 + 1, pic_w as i64) as u32;
        let sy1 = (((vp_y1 - photo_oy_phys) / zoom_y).ceil() as i64)
            .clamp(sy0 as i64 + 1, pic_h as i64) as u32;
        let photo_target_w = (photo_w_phys.round() as u32).max(1);
        let photo_target_h = (photo_h_phys.round() as u32).max(1);
        let use_native = !force_exact_fit
            && (zoom_x.max(zoom_y) >= 0.999
                || (pic_w <= photo_target_w && pic_h <= photo_target_h));
        Self {
            pic_w,
            pic_h,
            zoom_x,
            zoom_y,
            visible_region: SourceRegion {
                x: sx0,
                y: sy0,
                width: (sx1 - sx0).max(1),
                height: (sy1 - sy0).max(1),
            },
            use_native,
        }
    }
}

/// Reference oriented cropped dimensions of the displayed photograph.
///
/// For developed frames (including interactive drag frames and quick previews
/// rendered at `interactive_scale < 1.0`), layout uses `model.image_size`
/// (`photo_width × photo_height`) so the photograph stays the exact same size
/// and position on screen across interactive and settled frames.
fn reference_oriented_dimensions(
    primary_w: u32,
    primary_h: u32,
    model_image_size: negs_app::crop::Size,
    is_developed_frame: bool,
    is_trial_stand_in: bool,
    trial_photo_dims: (f64, f64),
    orientation: Orientation,
    crop: &CropSettings,
    primary_crop: &CropSettings,
) -> (u32, u32) {
    if is_trial_stand_in {
        let (tw, th) = oriented_cropped_dimensions(primary_w, primary_h, orientation, primary_crop);
        let (sw, sh) = negs_app::tray_rules::stand_in_size((tw, th), trial_photo_dims);
        ((sw.round() as u32).max(1), (sh.round() as u32).max(1))
    } else if is_developed_frame && model_image_size.width > 0.0 && model_image_size.height > 0.0 {
        oriented_cropped_dimensions(
            model_image_size.width.round() as u32,
            model_image_size.height.round() as u32,
            orientation,
            crop,
        )
    } else {
        oriented_cropped_dimensions(primary_w, primary_h, orientation, crop)
    }
}

/// True if a `RegionExact` tile's pixel density matches `(zoom_x, zoom_y)` closely enough
/// to render 1:1 without noticeable scaling softness.
fn region_scale_matches(region: SourceRegion, target_w: u32, target_h: u32, zoom_x: f64, zoom_y: f64) -> bool {
    if region.width == 0 || region.height == 0 || zoom_x <= 0.0 || zoom_y <= 0.0 {
        return false;
    }
    let sx = (target_w as f64 / region.width as f64) / zoom_x;
    let sy = (target_h as f64 / region.height as f64) / zoom_y;
    (sx - 1.0).abs() < 0.004 && (sy - 1.0).abs() < 0.004
}

/// Determines the crisp target `DetailSpec` for the current view.
#[allow(clippy::too_many_arguments)]
fn wanted_detail_spec(
    fit: bool,
    view: SlotView,
    target_w: u32,
    target_h: u32,
    fit_w: u32,
    fit_h: u32,
    force_exact_fit: bool,
) -> DetailSpec {
    if force_exact_fit {
        return DetailSpec::WholeExact {
            target_w: fit_w,
            target_h: fit_h,
        };
    }
    if view.use_native {
        let small_photo = view.pic_w <= MAX_WHOLE_EXACT_DIM
            && view.pic_h <= MAX_WHOLE_EXACT_DIM
            && (view.pic_w as u64 * view.pic_h as u64) <= MAX_WHOLE_EXACT_PIXELS;
        let region = if small_photo {
            SourceRegion {
                x: 0,
                y: 0,
                width: view.pic_w,
                height: view.pic_h,
            }
        } else {
            pad_region(view.visible_region, view.pic_w, view.pic_h, 0.40, 128)
        };
        return DetailSpec::RegionNative { region };
    }
    let whole_compact = fit
        || (target_w <= MAX_WHOLE_EXACT_DIM
            && target_h <= MAX_WHOLE_EXACT_DIM
            && (target_w as u64 * target_h as u64) <= MAX_WHOLE_EXACT_PIXELS);
    if whole_compact {
        DetailSpec::WholeExact { target_w, target_h }
    } else {
        let padded = pad_region(view.visible_region, view.pic_w, view.pic_h, 0.30, 64);
        let tile_tw = ((padded.width as f64 * view.zoom_x).round() as u32).max(1);
        let tile_th = ((padded.height as f64 * view.zoom_y).round() as u32).max(1);
        DetailSpec::RegionExact {
            region: padded,
            target_w: tile_tw,
            target_h: tile_th,
        }
    }
}

/// True if the slot already holds a texture that satisfies `wanted` and `content` for the current frame.
fn slot_satisfies(
    slot: &ImageSlot,
    content: &ContentKey,
    wanted: &DetailSpec,
    view: SlotView,
) -> bool {
    match wanted {
        DetailSpec::WholeExact { target_w, target_h } => {
            slot.whole.as_ref().is_some_and(|w| &w.content == content && w.size == (*target_w, *target_h))
                || slot.detail.as_ref().is_some_and(|d| &d.content == content && d.spec == *wanted)
        }
        DetailSpec::RegionNative { .. } => slot.detail.as_ref().is_some_and(|d| {
            &d.content == content
                && matches!(d.spec, DetailSpec::RegionNative { region } if region_contains(region, view.visible_region))
        }),
        DetailSpec::RegionExact { .. } => slot.detail.as_ref().is_some_and(|d| {
            &d.content == content
                && matches!(
                    d.spec,
                    DetailSpec::RegionExact { region, target_w, target_h }
                        if region_contains(region, view.visible_region)
                            && region_scale_matches(region, target_w, target_h, view.zoom_x, view.zoom_y)
                )
        }),
    }
}

/// Builds a `PreparedImage` for `spec` on whichever thread calls it, with
/// `dust` as Retouch's grey view.
#[allow(clippy::too_many_arguments)]
fn build_spec(
    picture: &Picture,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: VignetteParams,
    border: Option<BorderSettings>,
    film: &str,
    spec: &DetailSpec,
    cm: Option<&negs_app::icc::Transform>,
    dust: bool,
) -> Option<PreparedImage> {
    let mut built = build_photo(picture, orientation, crop, vignette, border, film, spec, cm)?;
    if dust {
        // Output pixels a pixel of the photograph takes.
        let scale = match *spec {
            DetailSpec::WholeExact { target_w, .. } => target_w as f32 / oriented_cropped_dimensions(picture.width, picture.height, orientation, crop).0.max(1) as f32,
            DetailSpec::RegionExact { region, target_w, .. } => target_w as f32 / region.width.max(1) as f32,
            DetailSpec::RegionNative { .. } => 1.0,
        };
        let long = picture.width.max(picture.height) as f32 * scale;
        if let Some(grey) = crate::dust::view(&built.render_image, long) {
            built.render_image = grey;
        }
    }
    Some(built)
}

#[allow(clippy::too_many_arguments)]
fn build_photo(
    picture: &Picture,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: VignetteParams,
    border: Option<BorderSettings>,
    film: &str,
    spec: &DetailSpec,
    cm: Option<&negs_app::icc::Transform>,
) -> Option<PreparedImage> {
    match *spec {
        DetailSpec::WholeExact { target_w, target_h } => {
            prepare_exact_fit(picture, orientation, crop, vignette, border, film, target_w, target_h, cm)
        }
        DetailSpec::RegionExact {
            region,
            target_w,
            target_h,
        } => prepare_exact_fit_region(picture, orientation, crop, vignette, region, target_w, target_h, cm),
        DetailSpec::RegionNative { region } => {
            prepare_zoomed_tile(picture, orientation, crop, vignette, region, cm)
        }
    }
}

/// Spawns a single background build for `slot_kind` on GPUI's background executor.
#[allow(clippy::too_many_arguments)]
fn spawn_slot_job(
    canvas: &mut CanvasState,
    slot_kind: ImageSlotKind,
    content: ContentKey,
    spec: DetailSpec,
    update_whole: bool,
    picture: Picture,
    orientation: Orientation,
    crop: CropSettings,
    vignette: VignetteParams,
    border: Option<BorderSettings>,
    film: String,
    profile: DisplayColorProfile,
    cx: &mut Context<NegsApp>,
) {
    let slot = canvas.slot_mut(slot_kind);
    slot.generation = slot.generation.wrapping_add(1);
    let generation = slot.generation;
    slot.in_flight = Some((content.clone(), spec.clone()));
    let dust = content.dust;

    let spec_bg = spec.clone();
    let bg = cx.background_executor().spawn(async move {
        build_spec(
            &picture,
            orientation,
            &crop,
            vignette,
            border,
            &film,
            &spec_bg,
            profile.transform.as_deref(),
            dust,
        )
    });
    cx.spawn(async move |this, cx| {
        let prepared = bg.await;
        let _ = this.update(cx, |app, cx| {
            if app.canvas.accept_background(
                slot_kind,
                generation,
                content,
                spec,
                prepared,
                update_whole,
            ) {
                cx.notify();
            }
        });
    })
    .detach();
}

/// Resolves the cached `(whole, detail)` pair for `slot_kind` without blocking the UI thread
/// during zoom, pan, or live resize. Only a cold content change (new photo / new develop)
/// performs a single fast synchronous fill so there is never a blank frame.
#[allow(clippy::too_many_arguments)]
fn resolve_slot(
    canvas: &mut CanvasState,
    slot_kind: ImageSlotKind,
    picture: &Picture,
    orientation: Orientation,
    crop: &CropSettings,
    vignette: VignetteParams,
    border: Option<BorderSettings>,
    film: &str,
    fit: bool,
    view: SlotView,
    target_w: u32,
    target_h: u32,
    fit_w: u32,
    fit_h: u32,
    force_exact_fit: bool,
    in_motion: bool,
    profile: &DisplayColorProfile,
    cx: &mut Context<NegsApp>,
) -> (Option<CachedWhole>, Option<CachedDetail>) {
    let dust = canvas.dust;
    let content = ContentKey { dust, ..ContentKey::new(picture, orientation, crop, vignette, border, film, profile) };
    let mut drops = std::mem::take(&mut canvas.pending_drops);
    canvas
        .slot_mut(slot_kind)
        .invalidate_if_content_changed(&content, &mut drops);
    canvas.pending_drops = drops;

    let wanted = wanted_detail_spec(
        fit,
        view,
        target_w,
        target_h,
        fit_w,
        fit_h,
        force_exact_fit,
    );

    // Cold start for new content: build one immediately usable texture so we never flash blank.
    let slot = canvas.slot_mut(slot_kind);
    if slot.whole.is_none() && slot.detail.is_none() {
        let cm = profile.transform.as_deref();
        if matches!(wanted, DetailSpec::RegionNative { .. }) {
            if let Some(prepared) = build_spec(picture, orientation, crop, vignette, border, film, &wanted, cm, dust) {
                let actual_spec = match (wanted.clone(), prepared.region) {
                    (DetailSpec::RegionNative { .. }, Some(region)) => {
                        DetailSpec::RegionNative { region }
                    }
                    (other, _) => other,
                };
                slot.detail = Some(CachedDetail {
                    content: content.clone(),
                    spec: actual_spec,
                    image: prepared.render_image,
                });
            }
            // Populate `whole` at Fit size in the background so zooming out is instant.
            spawn_slot_job(
                canvas,
                slot_kind,
                content.clone(),
                DetailSpec::WholeExact {
                    target_w: fit_w,
                    target_h: fit_h,
                },
                true,
                picture.clone(),
                orientation,
                *crop,
                vignette,
                border,
                film.to_string(),
                profile.clone(),
                cx,
            );
        } else {
            let init_spec = DetailSpec::WholeExact {
                target_w: fit_w,
                target_h: fit_h,
            };
            if let Some(prepared) = build_spec(picture, orientation, crop, vignette, border, film, &init_spec, cm, dust) {
                slot.whole = Some(CachedWhole {
                    content: content.clone(),
                    size: (fit_w, fit_h),
                    image: prepared.render_image,
                });
            }
        }
    }

    // Check whether cached textures already satisfy the current frame.
    let slot = canvas.slot_mut(slot_kind);
    let satisfied = slot_satisfies(slot, &content, &wanted, view);
    let has_in_flight = slot.in_flight.is_some();

    if !satisfied && !has_in_flight {
        if !in_motion {
            let update_whole = matches!(
                wanted,
                DetailSpec::WholeExact { target_w: w, target_h: h }
                    if fit || (w == fit_w && h == fit_h) || slot.whole.is_none()
            );
            spawn_slot_job(
                canvas,
                slot_kind,
                content.clone(),
                wanted,
                update_whole,
                picture.clone(),
                orientation,
                *crop,
                vignette,
                border,
                film.to_string(),
                profile.clone(),
                cx,
            );
        } else if matches!(wanted, DetailSpec::RegionNative { .. }) {
            // While zooming in >= 100% or panning fast, opportunistically upgrade native tiles
            // off the UI thread so even slow continuous pinches sharpen without dropping frames.
            let due = slot
                .last_progressive_at
                .is_none_or(|t| t.elapsed() >= PROGRESSIVE_INTERVAL);
            if due {
                slot.last_progressive_at = Some(Instant::now());
                spawn_slot_job(
                    canvas,
                    slot_kind,
                    content.clone(),
                    wanted,
                    false,
                    picture.clone(),
                    orientation,
                    *crop,
                    vignette,
                    border,
                    film.to_string(),
                    profile.clone(),
                    cx,
                );
            }
        }
    } else if !in_motion && !has_in_flight && slot.whole.is_none() {
        spawn_slot_job(
            canvas,
            slot_kind,
            content.clone(),
            DetailSpec::WholeExact {
                target_w: fit_w,
                target_h: fit_h,
            },
            true,
            picture.clone(),
            orientation,
            *crop,
            vignette,
            border,
            film.to_string(),
            profile.clone(),
            cx,
        );
    }

    let slot = canvas.slot_mut(slot_kind);
    let whole = slot.whole.clone();
    // Don't paint a stale-vignette detail tile over an already-updated whole texture.
    let detail = slot.detail.as_ref().filter(|d| {
        whole.as_ref().is_none_or(|w| d.content == content || w.content != content)
    }).cloned();
    (whole, detail)
}

/// Computes GPUI `Bounds<Pixels>` from continuous physical coordinates `(ox_phys, oy_phys, w_phys, h_phys)`.
///
/// When `exact_size` is `Some((ew, eh))` and matches `(w_phys, h_phys)` within 0.75px, snaps to
/// exact `(ew, eh)` physical pixels so 1:1 Lanczos images render with zero fractional-DPI blur.
/// Otherwise rounds both edges independently (`x0 = ox.round()`, `x1 = (ox + w).round()`) so
/// continuous zoom/pan stays within ±0.5 physical pixel with no odd/even width-parity jitter.
fn physical_rect_to_dip_bounds(
    ox_phys: f64,
    oy_phys: f64,
    w_phys: f64,
    h_phys: f64,
    exact_size: Option<(u32, u32)>,
    scale_factor: f64,
) -> Bounds<Pixels> {
    let sf = scale_factor.max(1.0);
    let x0 = ox_phys.round();
    let y0 = oy_phys.round();
    let (rw, rh) = match exact_size {
        Some((ew, eh))
            if (w_phys - ew as f64).abs() < 0.75 && (h_phys - eh as f64).abs() < 0.75 =>
        {
            (ew as f64, eh as f64)
        }
        _ => {
            let x1 = (ox_phys + w_phys).round();
            let y1 = (oy_phys + h_phys).round();
            ((x1 - x0).max(1.0), (y1 - y0).max(1.0))
        }
    };
    // Tiny ±1e-4 guard prevents GPUI's `floor` origin / `ceil` size from shifting by 1px at fractional DPI.
    let eps = 1e-4;
    Bounds {
        origin: point(px(((x0 + eps) / sf) as f32), px(((y0 + eps) / sf) as f32)),
        size: size(
            px((((rw - eps).max(1.0)) / sf) as f32),
            px((((rh - eps).max(1.0)) / sf) as f32),
        ),
    }
}

/// `b` as a `crop::Rect` (window DIPs).
pub fn rect_of(b: Bounds<Pixels>) -> Rect {
    Rect::new(f32::from(b.origin.x) as f64, f32::from(b.origin.y) as f64, f32::from(b.size.width) as f64, f32::from(b.size.height) as f64)
}

/// Physical pixels per document pixel that fit the print in the band
/// between the caption and the label with `margin` at each side, never past 1:1.
pub fn fit_zoom_with_margin(canvas: Rect, margin: f64, sf: f32, doc_w: f64, doc_h: f64) -> f64 {
    if doc_w <= 0.0 || doc_h <= 0.0 {
        return 1.0;
    }
    let sf = sf.max(1.0) as f64;
    let (aw, ah) = print::fit_room_with_margin(canvas, margin);
    ((aw.max(64.0) * sf) / doc_w).min((ah.max(64.0) * sf) / doc_h).clamp(MIN_ZOOM, 1.0)
}

/// Physical pixels per document pixel that fit the print in the band
/// between the caption and the label, never past 1:1.
pub fn fit_zoom(canvas: Rect, sf: f32, doc_w: f64, doc_h: f64) -> f64 {
    fit_zoom_with_margin(canvas, print::MARGIN, sf, doc_w, doc_h)
}

/// Zoomed in or out from fitting, not a zoom that happens to match the fit.
pub fn is_zoomed(fit: bool, zoom: f64, fit_zoom: f64) -> bool {
    !fit && (zoom / fit_zoom.max(1e-9) - 1.0).abs() > 0.005
}

/// A touchpad pinch over the photograph zooms it about the fingers, as the
/// Swift app's canvas did. Not over the grid, Compare or crop. True if it
/// changed anything.
pub fn pinch(app: &mut NegsApp, event: crate::pinch::Pinch) -> bool {
    if event.ended {
        if app.canvas.pinching {
            app.canvas.pinching = false;
            app.canvas.last_motion_at = None;
            return true;
        }
        return false;
    }
    let canvas = rect_of(app.canvas.last_canvas_bounds);
    let over = canvas.contains(negs_app::crop::Point { x: event.at.0, y: event.at.1 });
    if !over
        || app.grid.shown
        || app.model.source.is_none()
        || app.model.cropping()
        || app.model.comparison().is_some()
    {
        return false;
    }
    if event.began {
        app.canvas.pinching = true;
        app.canvas.zoom_glide = None;
        app.canvas.last_motion_at = Some(Instant::now());
    }
    if event.magnification == 0.0 {
        return false;
    }
    app.canvas.pinching = true;
    // Exponential magnification is symmetric between pinch-in and pinch-out and always positive.
    let factor = event.magnification.clamp(-0.6, 0.6).exp();
    app.canvas.zoom_at(factor, event.at);
    app.model.fit_image = false;
    true
}

/// Where a window point falls on the photograph (`photo`, its border left
/// out) as shown, as fractions from its top left; outside, beyond 0…1.
/// Upside down, the fractions turn with it.
pub fn shown_fraction(photo: Rect, p: (f64, f64), upside_down: bool) -> Option<[f64; 2]> {
    if photo.width <= 0.0 || photo.height <= 0.0 {
        return None;
    }
    let f = [(p.0 - photo.x) / photo.width, (p.1 - photo.y) / photo.height];
    Some(if upside_down { [1.0 - f[0], 1.0 - f[1]] } else { f })
}

/// The picker's box on screen: the square the pick will average, round
/// `whole`, never smaller than `LEAST_BOX` points a side. Corners outside
/// the crop still map, so the box shows at a cropped edge; the paint clips
/// it to the print band.
fn pick_box_points(
    rect: Rect,
    orientation: Orientation,
    crop: &CropSettings,
    turned: Size,
    whole: [f64; 2],
    size: f64,
    source: (u32, u32),
    upside_down: bool,
) -> Option<Vec<(f64, f64)>> {
    const LEAST_BOX: f64 = 8.0;
    let (width, height) = (source.0 as f64, source.1 as f64);
    if width <= 0.0 || height <= 0.0 || rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let half = (size / 2.0, size / 2.0);
    let corners = [
        [whole[0] - half.0 / width, whole[1] - half.1 / height],
        [whole[0] + half.0 / width, whole[1] - half.1 / height],
        [whole[0] + half.0 / width, whole[1] + half.1 / height],
        [whole[0] - half.0 / width, whole[1] + half.1 / height],
    ];
    let mut points: Vec<(f64, f64)> = corners
        .iter()
        .map(|corner| {
            let [mut u, mut v] = negs_app::crop::shown_point(orientation, crop, turned, negs_app::crop::Point { x: corner[0], y: corner[1] });
            if upside_down {
                (u, v) = (1.0 - u, 1.0 - v);
            }
            (rect.x + u * rect.width, rect.y + v * rect.height)
        })
        .collect();
    let (min_x, max_x) = points.iter().map(|p| p.0).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)));
    let (min_y, max_y) = points.iter().map(|p| p.1).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), y| (lo.min(y), hi.max(y)));
    let (cx, cy) = ((min_x + max_x) / 2.0, (min_y + max_y) / 2.0);
    let (fx, fy) = (LEAST_BOX / (max_x - min_x).max(f64::MIN_POSITIVE), LEAST_BOX / (max_y - min_y).max(f64::MIN_POSITIVE));
    for p in &mut points {
        p.0 = cx + (p.0 - cx) * fx.max(1.0);
        p.1 = cy + (p.1 - cy) * fy.max(1.0);
    }
    Some(points)
}

/// The white balance picker's faint outline: the square the pick will
/// average, round the pointer.
fn pick_box(app: &NegsApp, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if app.model.negative_pick() != Some(negs_app::negative::Pick::WhiteBalance) {
        return None;
    }
    let entity = cx.entity().clone();
    Some(
        canvas(
            |_, _, _| {},
            move |_: Bounds<Pixels>, (), window: &mut Window, cx| {
                let app = entity.read(cx);
                let Some(shown) = app.canvas.pick_pointer else { return };
                let Some(whole) = app.model.picked_shown_fraction(shown) else { return };
                let Some(points) = pick_box_points(
                    app.canvas.last_image_rect,
                    app.model.state.orientation(),
                    &app.model.shown_crop(),
                    app.model.shown_size(),
                    whole,
                    app.model.white_balance_pick_size() as f64,
                    app.model.source_size,
                    app.canvas.upside_down,
                ) else {
                    return;
                };
                let band = app.canvas.print_band();
                window.with_content_mask(Some(ContentMask { bounds: print::bounds(band) }), |window| {
                    for (width, color) in [(3.15, gpui::black().opacity(0.45)), (1.15, gpui::white().opacity(0.45))] {
                        let mut path = PathBuilder::stroke(px(width));
                        path.move_to(point(px(points[0].0 as f32), px(points[0].1 as f32)));
                        for p in &points[1..] {
                            path.line_to(point(px(p.0 as f32), px(p.1 as f32)));
                        }
                        path.close();
                        if let Ok(path) = path.build() {
                            window.paint_path(path, color);
                        }
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element(),
    )
}

/// The caption's and the label's words for the open photograph.
pub fn print_words(app: &NegsApp) -> PrintWords {
    let model = &app.model;
    let Some(source) = model.source.clone() else { return PrintWords::default() };
    let decimal = negs_app::host::decimal_separator();
    let lab_scan = model.lab_scan_active();
    PrintWords {
        facts: app.facts.get(&source).map(|f| f.items(decimal)).unwrap_or_default(),
        file: negs_app::model::file_name(&source),
        film: model.film_name(),
        paper: if lab_scan { model.lab_scanner_label() } else { model.paper_name() },
        scanning: !lab_scan && negs_app::json::boolean(model.value("io.scan_film")),
        lab_scan,
        original: model.holding_original && model.original.is_some(),
        keep_paper: model.prefs.keep_paper,
        tray: model.tray_shown().filter(|_| !model.tray().is_some_and(|t| t.read_as)),
        negative: model.is_negative(),
        read_as_open: model.tray_shown() == Some(false) && model.tray().is_some_and(|t| t.read_as),
        prompt: model.negative_pick().map(|p| p.prompt()),
    }
}

/// What the paint closure draws, gathered before layout.
#[derive(Clone)]
struct Scene {
    words: PrintWords,
    ink: SheetInk,
    serif: gpui::SharedString,
    plain: bool,
    theme_paper: u32,
    cropping: Option<CropSession>,
    /// The developed picture crop mode shows.
    developed: Option<Picture>,
    image_only: bool,
    upside_down: bool,
    croppable: bool,
    failed: bool,
    high_contrast: bool,
    hot: Option<Target>,
    over_print: bool,
    shown_crop: CropSettings,
    cursor: CursorStyle,
}

/// Renders either the darkroom empty state or the live color-managed photo canvas.
pub fn render_canvas(
    app: &mut NegsApp,
    window: &mut Window,
    cx: &mut Context<NegsApp>,
) -> impl IntoElement {
    let theme = app.theme.clone();
    app.canvas.flush_drops(window);
    app.canvas.step_glide(window);
    let comparing = app.model.comparison().is_some();
    let canvas_w = f32::from(app.canvas.last_canvas_bounds.size.width) as f64;
    app.canvas.cover = if app.canvas.image_only {
        None
    } else {
        app.tray.cover_width(&app.model, canvas_w).or(app.lens_view.cover_width(&app.model, canvas_w))
    };
    app.canvas.step_cover(window, comparing);
    let cover_inset = app.canvas.cover_inset;
    app.canvas.dust = app.model.shows_dust() && !app.canvas.image_only;
    app.canvas.sheet = sheet::from_prefs(&app.model.prefs);
    let ink = sheet::ink(app.canvas.sheet, &theme.tokens);

    if app.model.source.is_none() {
        return render_empty_state(app, &ink, window, cx).into_any_element();
    }

    if comparing {
        return render_compare(app, ink, cover_inset, cx).into_any_element();
    }

    let (photo_name, _, _) = app.current_marks();

    let entity = cx.entity().clone();
    let accent = theme.accent;
    let badge_bg = theme.badge_bg;
    let canvas_bg = hex(ink.sheet);
    // A develop that failed says so where the photograph would be.
    let failure = app.model.render_failed.then(|| app.model.develop_error.clone().unwrap_or_else(|| "The develop stopped.".to_string()));
    let dropping = app.canvas.dropping;
    let canvas_origin = rect_of(app.canvas.last_canvas_bounds);
    let shown_print = app.canvas.print_rect.map(|r| Rect::new(r.x - canvas_origin.x, r.y - canvas_origin.y, r.width, r.height));
    let hide_photo = app.canvas.hide_photo;
    let cropping = app.model.crop_session.clone();
    let badge = app.model.badge().filter(|_| cropping.is_none() && !dropping);
    let picking = app.model.negative_pick().is_some();
    let cursor = if let Some(_) = &cropping {
        crop_view::cursor_for(app.canvas.crop_hover)
    } else if picking {
        CursorStyle::Crosshair
    } else if let Some(c) = crate::sampler_view::cursor(app) {
        c
    } else if app.canvas.hot.is_some() {
        CursorStyle::PointingHand
    } else if !app.canvas.fit {
        if app.canvas.dragging_pan.is_some() { CursorStyle::ClosedHand } else { CursorStyle::OpenHand }
    } else {
        CursorStyle::Arrow
    };
    let scene = Scene {
        words: print_words(app),
        ink,
        serif: theme.serif_family.clone(),
        plain: theme.tokens.plain,
        theme_paper: theme.tokens.hex.paper,
        cropping,
        developed: app.model.image.clone(),
        image_only: app.canvas.image_only,
        upside_down: app.canvas.upside_down,
        croppable: app.model.image.is_some() && !app.model.render_failed,
        failed: app.model.render_failed,
        high_contrast: false,
        hot: app.canvas.hot,
        over_print: app.canvas.over_print,
        shown_crop: app.model.shown_crop(),
        cursor,
    };
    let whole = app.model.negative_pick() == Some(negs_app::negative::Pick::Base);

    let retouch_marks = crate::retouch_view::overlay(app, cx);
    let sampler_marks = crate::sampler_view::overlay(app, cx);
    let pick_marks = pick_box(app, cx);
    let photo_canvas = canvas(
        {
            let entity = entity.clone();
            move |bounds, window, cx| {
                let sf = window.scale_factor();
                entity.update(cx, |this, _cx| {
                    this.canvas.last_canvas_bounds = bounds;
                    this.canvas.scale_factor = sf;
                    let photo_size = this.model.photo_size();
                    let (pw, ph) = if this.model.rotation().rem_euclid(2) == 1 {
                        (photo_size.height, photo_size.width)
                    } else {
                        (photo_size.width, photo_size.height)
                    };
                    if pw > 0.0 && ph > 0.0 {
                        this.host
                            .set_canvas_scale(this.canvas.live_canvas_scale(pw, ph));
                    }
                });
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            }
        },
        {
            let entity = entity.clone();
            move |bounds: Bounds<Pixels>, hitbox: gpui::Hitbox, window, cx| {
                window.set_cursor_style(scene.cursor, &hitbox);
                let sf = window.scale_factor().max(1.0);
                let canvas_rect = rect_of(bounds);
                // Crop mode takes the canvas over.
                if let (Some(session), Some(developed)) = (&scene.cropping, &scene.developed) {
                    let profile = entity.read(cx).canvas.display_profile.clone();
                    let mut images = std::mem::take(&mut entity.update(cx, |this, _| std::mem::take(&mut this.canvas.crop_images)));
                    let targets = {
                        let mut p = print::Painter { window, cx, serif: scene.serif.clone(), plain: scene.plain };
                        crop_view::paint(&mut images, &mut p, canvas_rect, developed, session, &scene.words, &scene.ink, scene.theme_paper, &profile, scene.hot)
                    };
                    entity.update(cx, |this, _| {
                        this.canvas.crop_images = images;
                        this.canvas.targets = targets;
                        this.canvas.print_rect = None;
                    });
                    return;
                }
                let (
                    developed_pic,
                    original_pic,
                    model_image_size,
                    is_developed_frame,
                    is_trial_stand_in,
                    is_filed_stand_in,
                    trial_photo_dims,
                    orientation,
                    crop,
                    vignette,
                    border,
                    film,
                    fit,
                    zoom,
                    pan,
                    before_after,
                    split_mode,
                    split_fraction,
                    profile,
                    data_dir,
                ) = entity.update(cx, |this, cx| {
                    this.refresh_display_profile(window, cx);
                    this.canvas.flush_drops(window);
                    this.stamp_startup("first_window_composited");

                    let mut orientation = this.model.state.orientation();
                    if scene.upside_down {
                        orientation = Orientation::new(orientation.turns + 2, orientation.flip);
                    }
                    let crop = scene.shown_crop;
                    let vignette = if whole { VignetteParams::default() } else { this.model.state.vignette() };
                    let border = if whole { None } else { Some(this.model.state.border) };
                    let film = this.model.state.film.clone();

                    let (primary, is_dev, is_trial, is_stand_in, photo_dims) =
                        if let Some(trial) = this.model.shown_trial() {
                            let ps = this.model.photo_size();
                            let dims = if ps.width > 0.0 && ps.height > 0.0 {
                                let (ow, oh) = oriented_cropped_dimensions(
                                    ps.width.round() as u32,
                                    ps.height.round() as u32,
                                    orientation,
                                    &crop,
                                );
                                (ow as f64, oh as f64)
                            } else {
                                (0.0, 0.0)
                            };
                            (Some(trial.picture.clone()), false, true, false, dims)
                        } else {
                            let is_dev = this.model.image.is_some();
                            let is_stand_in = this.model.image.is_none()
                                && this.model.placeholder.is_none()
                                && this.model.stand_in.is_some();
                            let primary = this
                                .model
                                .image
                                .clone()
                                .or_else(|| this.model.placeholder.clone())
                                .or_else(|| this.model.stand_in.clone());
                            (primary, is_dev, false, is_stand_in, (0.0, 0.0))
                        };
                    let original = this.model.original.clone();
                    (
                        primary,
                        original,
                        this.model.image_size,
                        is_dev,
                        is_trial,
                        is_stand_in,
                        photo_dims,
                        orientation,
                        crop,
                        vignette,
                        border,
                        film,
                        this.canvas.fit,
                        this.canvas.zoom,
                        this.canvas.pan,
                        this.canvas.before_after,
                        this.canvas.split_mode,
                        this.canvas.split_fraction,
                        this.canvas.display_profile.clone(),
                        this.model.engine_paths().map(|p| p.data.clone()),
                    )
                });

                let Some(primary_pic) = developed_pic else {
                    return;
                };

                // Stock trial stand-ins are already cropped by the engine (only unturned),
                // and scale to the photograph's oriented cropped size until full-res finishes.
                let primary_crop = if is_trial_stand_in {
                    CropSettings::default()
                } else {
                    crop
                };
                let (oriented_w, oriented_h) = reference_oriented_dimensions(
                    primary_pic.width,
                    primary_pic.height,
                    model_image_size,
                    is_developed_frame,
                    is_trial_stand_in,
                    trial_photo_dims,
                    orientation,
                    &crop,
                    &primary_crop,
                );
                let active_border = border.and_then(|b| {
                    b.shown(oriented_w, oriented_h)
                        .filter(|s| matches!(s.style, BorderStyle::Solid | BorderStyle::Keyline))
                });
                // The film borders (Film, 35mm) are drawn over the photograph,
                // which is drawn alone under them.
                let frame_border = border.and_then(|b| {
                    b.shown(oriented_w, oriented_h)
                        .filter(|s| matches!(s.style, BorderStyle::Film | BorderStyle::Film35))
                });
                // The print's edge: its border's colour, or the photograph's own.
                let light_edge = sheet::light_table::edge(border.and_then(|b| b.shown(oriented_w, oriented_h)).as_ref());
                let (doc_w, doc_h) = match active_border.or(frame_border) {
                    Some(b) => b.document(oriented_w, oriented_h, &film),
                    None => (oriented_w, oriented_h),
                };
                // What the slots' images cover: the photograph with its mat,
                // or the photograph alone under a film border.
                let (slot_w, slot_h) = if frame_border.is_some() { (oriented_w, oriented_h) } else { (doc_w, doc_h) };

                // Effective zoom (physical pixels per document pixel): fitted
                // in the uncovered part of the canvas so the full photograph
                // remains visible beside an open stock list.
                let sf_f64 = sf as f64;
                let (stage_canvas, stage_margin) = print::uncovered(canvas_rect, cover_inset);
                let fitted_zoom = fit_zoom_with_margin(stage_canvas, stage_margin, sf, doc_w as f64, doc_h as f64);
                let effective_zoom = if fit { fitted_zoom } else { zoom };
                let zoomed = is_zoomed(fit, effective_zoom, fitted_zoom);

                let target_w = ((slot_w as f64 * effective_zoom).round() as u32).max(1);
                let target_h = ((slot_h as f64 * effective_zoom).round() as u32).max(1);
                let fit_w = ((slot_w as f64 * fitted_zoom).round() as u32).max(1);
                let fit_h = ((slot_h as f64 * fitted_zoom).round() as u32).max(1);

                // The print centres in its band. Keep all geometry in f64 to avoid
                // parity jumps and high-zoom precision drift.
                let band = print::band(stage_canvas);
                let canvas_cx_phys = band.mid_x() * sf_f64;
                let canvas_cy_phys = band.mid_y() * sf_f64;
                let pan_x_phys = pan.0 * effective_zoom;
                let pan_y_phys = pan.1 * effective_zoom;

                let doc_w_phys = doc_w as f64 * effective_zoom;
                let doc_h_phys = doc_h as f64 * effective_zoom;
                let doc_ox_phys = canvas_cx_phys - doc_w_phys * 0.5 + pan_x_phys;
                let doc_oy_phys = canvas_cy_phys - doc_h_phys * 0.5 + pan_y_phys;
                let photo_bounds = physical_rect_to_dip_bounds(
                    doc_ox_phys,
                    doc_oy_phys,
                    doc_w_phys,
                    doc_h_phys,
                    None,
                    sf_f64,
                );
                // The photograph alone (no border), for Prep's pickers and tile alignment.
                let photo_w_phys = oriented_w as f64 * effective_zoom;
                let photo_h_phys = oriented_h as f64 * effective_zoom;
                let photo_ox_phys = canvas_cx_phys - photo_w_phys * 0.5 + pan_x_phys;
                let photo_oy_phys = canvas_cy_phys - photo_h_phys * 0.5 + pan_y_phys;
                let doc = rect_of(photo_bounds);
                let slot_w_phys = slot_w as f64 * effective_zoom;
                let slot_h_phys = slot_h as f64 * effective_zoom;
                let slot_ox_phys = canvas_cx_phys - slot_w_phys * 0.5 + pan_x_phys;
                let slot_oy_phys = canvas_cy_phys - slot_h_phys * 0.5 + pan_y_phys;
                let image_rect = Rect::new(
                    photo_ox_phys / sf_f64,
                    photo_oy_phys / sf_f64,
                    photo_w_phys / sf_f64,
                    photo_h_phys / sf_f64,
                );

                // Per-slot source sampling geometry onto the reference photo rectangle
                // (so lower-res interactive/quick frames stay anchored without shrinking or jumping).
                let (primary_pic_w, primary_pic_h) = oriented_cropped_dimensions(
                    primary_pic.width,
                    primary_pic.height,
                    orientation,
                    &primary_crop,
                );
                let primary_view = SlotView::new(
                    primary_pic_w,
                    primary_pic_h,
                    photo_ox_phys,
                    photo_oy_phys,
                    photo_w_phys,
                    photo_h_phys,
                    band,
                    sf_f64,
                    is_trial_stand_in,
                );
                let original_view = original_pic.as_ref().map(|orig_pic| {
                    let (ow, oh) = oriented_cropped_dimensions(orig_pic.width, orig_pic.height, orientation, &crop);
                    SlotView::new(
                        ow,
                        oh,
                        photo_ox_phys,
                        photo_oy_phys,
                        photo_w_phys,
                        photo_h_phys,
                        band,
                        sf_f64,
                        false,
                    )
                });
                let band_size = (
                    (band.width * sf_f64).round().max(1.0) as u32,
                    (band.height * sf_f64).round().max(1.0) as u32,
                );

                let (primary_slot, original_slot, frame) = entity.update(cx, |this, cx| {
                    let now = Instant::now();
                    if this.canvas.pinching
                        && this
                            .canvas
                            .last_motion_at
                            .is_some_and(|t| now.saturating_duration_since(t) >= Duration::from_millis(250))
                    {
                        this.canvas.pinching = false;
                    }
                    if this.canvas.last_band_size != band_size {
                        if this.canvas.last_band_size != (0, 0) {
                            this.canvas.last_motion_at = Some(now);
                        }
                        this.canvas.last_band_size = band_size;
                    }
                    let in_motion = this.canvas.pinching
                        || this.canvas.zoom_glide.is_some()
                        || this.canvas.dragging_pan.is_some()
                        || this.canvas.cover_tick.is_some()
                        || this
                            .canvas
                            .last_motion_at
                            .is_some_and(|t| now.saturating_duration_since(t) < SETTLE_DELAY);

                    // Schedule a single post-motion wake-up so exact resampling runs once input pauses
                    // (and as a safety net if a trackpad pinch's `ended` event is dropped).
                    if let Some(at) = this.canvas.last_motion_at
                        && this.canvas.zoom_glide.is_none()
                        && this.canvas.dragging_pan.is_none()
                    {
                        let delay = if this.canvas.pinching {
                            Duration::from_millis(250)
                        } else {
                            SETTLE_DELAY
                        };
                        let wake = at + delay;
                        if wake > now {
                            if this.canvas.settle_wake != Some(wake) {
                                this.canvas.settle_wake = Some(wake);
                                let wait = wake.saturating_duration_since(now);
                                cx.spawn(async move |this, cx| {
                                    cx.background_executor().timer(wait).await;
                                    let _ = this.update(cx, |app, cx| {
                                        if app.canvas.settle_wake == Some(wake) {
                                            app.canvas.settle_wake = None;
                                        }
                                        cx.notify();
                                    });
                                })
                                .detach();
                            }
                        } else if !this.canvas.pinching {
                            this.canvas.last_motion_at = None;
                        }
                    }

                    this.canvas.zoom = effective_zoom;
                    this.canvas.zoomed = zoomed;
                    this.canvas.last_photo_bounds = photo_bounds;
                    this.canvas.last_image_rect = image_rect;
                    // Opening, closing or resizing the canvas/list may change the inset goal.
                    let canvas_w = f32::from(bounds.size.width) as f64;
                    this.canvas.cover = if this.canvas.image_only {
                        None
                    } else {
                        this.tray.cover_width(&this.model, canvas_w).or(this.lens_view.cover_width(&this.model, canvas_w))
                    };
                    if this.canvas.cover_tick.is_none() && (this.canvas.cover_inset_goal(false) - this.canvas.cover_inset).abs() > 0.01 {
                        window.request_animation_frame();
                    }

                    let need_primary = !before_after || split_mode || original_pic.is_none();
                    let need_original = (before_after || split_mode) && original_pic.is_some();

                    let primary_vignette = if is_trial_stand_in || is_filed_stand_in {
                        VignetteParams::default()
                    } else {
                        vignette
                    };
                    let prim = if need_primary {
                        resolve_slot(
                            &mut this.canvas,
                            ImageSlotKind::Primary,
                            &primary_pic,
                            orientation,
                            &primary_crop,
                            primary_vignette,
                            active_border,
                            &film,
                            fit,
                            primary_view,
                            target_w,
                            target_h,
                            fit_w,
                            fit_h,
                            is_trial_stand_in,
                            in_motion,
                            &profile,
                            cx,
                        )
                    } else {
                        (None, None)
                    };

                    let orig = if need_original {
                        if let (Some(orig_pic), Some(orig_view)) = (original_pic.as_ref(), original_view) {
                            resolve_slot(
                                &mut this.canvas,
                                ImageSlotKind::Original,
                                orig_pic,
                                orientation,
                                &crop,
                                VignetteParams::default(),
                                active_border,
                                &film,
                                fit,
                                orig_view,
                                target_w,
                                target_h,
                                fit_w,
                                fit_h,
                                false,
                                in_motion,
                                &profile,
                                cx,
                            )
                        } else {
                            (None, None)
                        }
                    } else {
                        (None, None)
                    };
                    let film_seed = this.model.source.as_deref().map(spektrafilm_io::film120::seed_from_path).unwrap_or(0);
                    let frame = frame_border.and_then(|b| {
                        let target = (
                            ((doc_w as f64 * effective_zoom).round() as u32).max(1),
                            ((doc_h as f64 * effective_zoom).round() as u32).max(1),
                        );
                        resolve_frame(&mut this.canvas, b, &film, film_seed, (oriented_w, oriented_h), target, data_dir.clone(), in_motion, &profile, cx)
                    });
                    if frame_border.is_none() && (this.canvas.frame.cached.is_some() || this.canvas.frame.in_flight.is_some()) {
                        let mut drops = std::mem::take(&mut this.canvas.pending_drops);
                        this.canvas.frame.clear(&mut drops);
                        this.canvas.pending_drops = drops;
                    }
                    (prim, orig, frame)
                });

                // The print on screen, cut to its band.
                let print_rect = {
                    let r = doc.intersection(&band);
                    (r.width > 0.0 && r.height > 0.0).then_some(r)
                };
                // A light under the print when its edge sinks into the sheet;
                // fitted only: zoomed in, the print has no edges on screen.
                if let Some(print) = print_rect.filter(|_| !zoomed && !scene.failed && !scene.high_contrast && !hide_photo)
                    && let Some(light) = sheet::light_table::light(scene.ink.sheet, light_edge)
                {
                    use sheet::light_table::{BLUR, CORNER_RADIUS, SPREAD};
                    window.paint_drop_shadows(
                        print::bounds(print),
                        Corners::all(px(CORNER_RADIUS as f32)),
                        &[BoxShadow { color: hex(light), offset: point(px(0.0), px(0.0)), blur_radius: px(BLUR as f32), spread_radius: px(SPREAD as f32), inset: false }],
                    );
                }

                // Clip the photograph to its band.
                window.with_content_mask(Some(ContentMask { bounds: print::bounds(band) }), |window| {
                    let paint_border_quads = |window: &mut Window| {
                        let Some(b) = active_border else {
                            return;
                        };
                        let cm = profile.transform.as_deref();
                        let mat_color = color_manage_border_hsla(b.color, cm);
                        window.paint_quad(fill(photo_bounds, mat_color));
                        if b.style == BorderStyle::Keyline {
                            let k_phys = (b.keyline(oriented_w, oriented_h) as f64 * effective_zoom)
                                .round()
                                .max(1.0);
                            let line_color = color_manage_border_hsla(b.line_color, cm);
                            let keyline_bounds = physical_rect_to_dip_bounds(
                                photo_ox_phys - k_phys,
                                photo_oy_phys - k_phys,
                                photo_w_phys + k_phys * 2.0,
                                photo_h_phys + k_phys * 2.0,
                                None,
                                sf_f64,
                            );
                            window.paint_quad(fill(keyline_bounds, line_color));
                        }
                    };

                    let paint_slot = |window: &mut Window, (whole, detail): &(Option<CachedWhole>, Option<CachedDetail>), view: SlotView| {
                        if hide_photo {
                            return;
                        }
                        if let Some(d) = detail {
                            match d.spec {
                                DetailSpec::WholeExact { target_w: ew, target_h: eh }
                                    if !view.use_native =>
                                {
                                    let b = physical_rect_to_dip_bounds(
                                        slot_ox_phys,
                                        slot_oy_phys,
                                        slot_w_phys,
                                        slot_h_phys,
                                        Some((ew, eh)),
                                        sf_f64,
                                    );
                                    let _ = window.paint_image(
                                        b,
                                        b,
                                        Corners::default(),
                                        d.image.clone(),
                                        0,
                                        false,
                                    );
                                    return;
                                }
                                DetailSpec::RegionExact {
                                    region,
                                    target_w: ew,
                                    target_h: eh,
                                } if !view.use_native
                                    && region_contains(region, view.visible_region)
                                    && region_scale_matches(region, ew, eh, view.zoom_x, view.zoom_y) =>
                                {
                                    paint_border_quads(window);
                                    let tile_ox = photo_ox_phys + region.x as f64 * view.zoom_x;
                                    let tile_oy = photo_oy_phys + region.y as f64 * view.zoom_y;
                                    let tile_w = region.width as f64 * view.zoom_x;
                                    let tile_h = region.height as f64 * view.zoom_y;
                                    let b = physical_rect_to_dip_bounds(
                                        tile_ox,
                                        tile_oy,
                                        tile_w,
                                        tile_h,
                                        Some((ew, eh)),
                                        sf_f64,
                                    );
                                    let _ = window.paint_image(
                                        b,
                                        b,
                                        Corners::default(),
                                        d.image.clone(),
                                        0,
                                        false,
                                    );
                                    return;
                                }
                                DetailSpec::RegionNative { region } if view.use_native => {
                                    let covers_visible = region_contains(region, view.visible_region);
                                    if !covers_visible {
                                        if let Some(w) = whole {
                                            let wb = physical_rect_to_dip_bounds(
                                                slot_ox_phys,
                                                slot_oy_phys,
                                                slot_w_phys,
                                                slot_h_phys,
                                                Some(w.size),
                                                sf_f64,
                                            );
                                            let _ = window.paint_image(
                                                wb,
                                                wb,
                                                Corners::default(),
                                                w.image.clone(),
                                                0,
                                                false,
                                            );
                                        } else {
                                            paint_border_quads(window);
                                        }
                                    } else {
                                        paint_border_quads(window);
                                    }
                                    let tile_ox = photo_ox_phys + region.x as f64 * view.zoom_x;
                                    let tile_oy = photo_oy_phys + region.y as f64 * view.zoom_y;
                                    let tile_w = region.width as f64 * view.zoom_x;
                                    let tile_h = region.height as f64 * view.zoom_y;
                                    let exact = ((view.zoom_x - 1.0).abs() < 1e-4 && (view.zoom_y - 1.0).abs() < 1e-4)
                                        .then_some((region.width, region.height));
                                    let b = physical_rect_to_dip_bounds(
                                        tile_ox, tile_oy, tile_w, tile_h, exact, sf_f64,
                                    );
                                    let _ = window.paint_image(
                                        b,
                                        b,
                                        Corners::default(),
                                        d.image.clone(),
                                        0,
                                        false,
                                    );
                                    return;
                                }
                                _ => {}
                            }
                        }
                        if let Some(w) = whole {
                            let b = physical_rect_to_dip_bounds(
                                slot_ox_phys,
                                slot_oy_phys,
                                slot_w_phys,
                                slot_h_phys,
                                Some(w.size),
                                sf_f64,
                            );
                            let _ = window.paint_image(
                                b,
                                b,
                                Corners::default(),
                                w.image.clone(),
                                0,
                                false,
                            );
                        }
                    };

                    if frame_border.is_some() && !hide_photo {
                        window.paint_quad(fill(photo_bounds, gpui::black()));
                    }
                    if split_mode {
                        paint_slot(window, &primary_slot, primary_view);
                        let div_x =
                            photo_bounds.origin.x + photo_bounds.size.width * split_fraction;
                        if let Some(orig_view) = original_view
                            && (original_slot.0.is_some() || original_slot.1.is_some())
                        {
                            let left_mask = Bounds {
                                origin: bounds.origin,
                                size: size(
                                    (div_x - bounds.origin.x).max(px(0.0)),
                                    bounds.size.height,
                                ),
                            };
                            window.with_content_mask(
                                Some(ContentMask { bounds: left_mask }),
                                |window| {
                                    paint_slot(window, &original_slot, orig_view);
                                },
                            );
                        }
                        // Crisp vertical divider line + center grip handle.
                        let line_bounds = Bounds {
                            origin: point(div_x - px(1.0), photo_bounds.origin.y),
                            size: size(px(2.0), photo_bounds.size.height),
                        };
                        window.paint_quad(fill(line_bounds, accent));

                        let grip_h = px(34.0);
                        let grip_w = px(12.0);
                        let grip_y =
                            photo_bounds.origin.y + (photo_bounds.size.height - grip_h) * 0.5;
                        let grip_bounds = Bounds {
                            origin: point(div_x - grip_w * 0.5, grip_y),
                            size: size(grip_w, grip_h),
                        };
                        window.paint_quad(gpui::quad(
                            grip_bounds,
                            Corners::all(px(6.0)),
                            badge_bg,
                            gpui::Edges::all(px(1.5)),
                            accent,
                            gpui::BorderStyle::Solid,
                        ));
                    } else if before_after {
                        if let Some(orig_view) = original_view
                            && (original_slot.0.is_some() || original_slot.1.is_some())
                        {
                            paint_slot(window, &original_slot, orig_view);
                        } else {
                            paint_slot(window, &primary_slot, primary_view);
                        }
                    } else {
                        paint_slot(window, &primary_slot, primary_view);
                    }
                    // The film border over the photograph, stretched to the
                    // document while a sharper one is built.
                    if let Some(frame) = frame.as_ref().filter(|_| !hide_photo) {
                        let b = physical_rect_to_dip_bounds(
                            doc_ox_phys,
                            doc_oy_phys,
                            doc_w_phys,
                            doc_h_phys,
                            Some(frame.size),
                            sf_f64,
                        );
                        let _ = window.paint_image(b, b, Corners::default(), frame.image.clone(), 0, false);
                    }
                    // Couldn't develop: the last develop all but gone under
                    // the sheet (SwiftUI greys it at 0.12).
                    if scene.failed && !hide_photo {
                        window.paint_quad(fill(photo_bounds, hex_alpha(scene.ink.sheet, 0.88)));
                    }
                });

                // The caption over the print, a picker's prompt under it, the
                // trim marks. The film and paper are the inspector's cards.
                let mut targets = vec![];
                if let Some(print) = print_rect.filter(|_| !hide_photo) {
                    let portrait = !zoomed && print.height > print.width;
                    let mut p = print::Painter { window, cx, serif: scene.serif.clone(), plain: scene.plain };
                    print::paint_caption_with_margin(&mut p, stage_canvas, print, portrait, stage_margin, &scene.words, &scene.ink);
                    print::paint_prompt_with_margin(&mut p, stage_canvas, print, stage_margin, &scene.words, &scene.ink);
                    if !zoomed && !scene.image_only && scene.croppable && !scene.failed && scene.words.prompt.is_none() {
                        targets.extend(print::paint_trim_marks(window, print, &scene.ink, scene.hot, scene.over_print));
                    }
                }
                entity.update(cx, |this, _| {
                    this.canvas.targets = targets;
                    this.canvas.print_rect = print_rect;
                });

                // Record `first_image_on_screen` once the first developed RenderImage paints!
                if primary_slot.0.is_some() || primary_slot.1.is_some() {
                    entity.update(cx, |this, _cx| {
                        // The camera's embedded preview (or a cached
                        // develop) first, as the GTK app's preview frame.
                        this.stamp_startup("first_picture_on_screen");
                        if is_developed_frame {
                            this.stamp_startup("first_image_on_screen");
                        }
                    });
                }
            }
        },
    )
    .size_full();

    div()
        .id("photo-canvas-root")
        .relative()
        .flex_1()
        .w_full()
        .min_h_0()
        .bg(canvas_bg)
        .overflow_hidden()
        .on_drag_move::<ExternalPaths>(cx.listener(track_drop))
        .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
            this.canvas.dropping = false;
            this.open_dropped_paths(paths.paths(), cx);
        }))
        .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
            if this.model.cropping() {
                return;
            }
            let (dy, notch) = match event.delta {
                ScrollDelta::Pixels(p) => (f32::from(p.y) as f64, false),
                ScrollDelta::Lines(l) => (l.y as f64 * 28.0, true),
            };
            if crate::retouch_view::scroll(this, &event.modifiers, dy, cx) {
                return;
            }
            if dy.abs() > 0.01 && this.model.source.is_some() {
                let factor = (dy * 0.0025).clamp(-0.35, 0.35).exp();
                let anchor = xy(event.position);
                if notch {
                    this.canvas.glide_zoom_at(factor, anchor);
                } else {
                    this.canvas.zoom_at(factor, anchor);
                }
                this.model.fit_image = false;
                cx.notify();
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                mouse_down(this, event, window, cx);
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                right_down(this, event, window, cx);
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
            hover(this, event, cx);
            if this.canvas.dragging_split {
                this.canvas.update_split_from_x(event.position.x);
                cx.notify();
            } else if let Some((start_pos, start_pan)) = this.canvas.dragging_pan {
                let sf = this.canvas.scale_factor.max(1.0) as f64;
                let z = this.canvas.zoom.max(MIN_ZOOM);
                let dx_photo =
                    (f32::from(event.position.x) - f32::from(start_pos.x)) as f64 * sf / z;
                let dy_photo =
                    (f32::from(event.position.y) - f32::from(start_pos.y)) as f64 * sf / z;
                this.canvas.pan = (start_pan.0 + dx_photo, start_pan.1 + dy_photo);
                this.canvas.last_motion_at = Some(Instant::now());
                cx.notify();
            }
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, event: &MouseUpEvent, _window, cx| {
                if let Some((target, _)) = this.canvas.pressed.take() {
                    let p = negs_app::crop::Point { x: f32::from(event.position.x) as f64, y: f32::from(event.position.y) as f64 };
                    if print::hit(&this.canvas.targets, p) == Some(target) {
                        act(this, target, event.position, cx);
                    }
                    cx.notify();
                }
                if this.canvas.dragging_split || this.canvas.dragging_pan.is_some() {
                    this.canvas.dragging_split = false;
                    this.canvas.dragging_pan = None;
                    this.canvas.last_motion_at = None;
                    cx.notify();
                }
            }),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _event: &MouseUpEvent, _window, cx| {
                if this.canvas.dragging_split || this.canvas.dragging_pan.is_some() {
                    this.canvas.dragging_split = false;
                    this.canvas.dragging_pan = None;
                    this.canvas.last_motion_at = None;
                    cx.notify();
                }
            }),
        )
        .on_hover(cx.listener(|this, hovered: &bool, _window, cx| {
            if !*hovered {
                crate::retouch_view::hover(this, None, cx);
                crate::sampler_view::hover_leave(this, cx);
                if this.canvas.pick_pointer.take().is_some() {
                    cx.notify();
                }
            }
            if !*hovered && (this.canvas.hot.is_some() || this.canvas.over_print) {
                this.canvas.hot = None;
                this.canvas.over_print = false;
                cx.notify();
            }
        }))
        .child(photo_canvas)
        .children(retouch_marks)
        .children(sampler_marks)
        .children(pick_marks)
        // Couldn't develop: said where the photograph would be.
        .when_some(failure.filter(|_| !dropping), |el, reason| el.child(develop_failure(&photo_name, reason, &ink, &theme, cx)))
        // Files over the canvas: the photograph gives way to where it'd go.
        .when(dropping, |el| {
            let place = shown_print.unwrap_or_else(|| print::fit_rect(Rect::new(0.0, 0.0, canvas_origin.width, canvas_origin.height), Some(1.5)).unwrap_or_default());
            el.child(div().absolute().inset_0().bg(canvas_bg)).child(drop_target(place, &ink, &theme))
        })
        // Developing, Updating or Loading original, 16 below the top of
        // the photograph's visible part, centred on it.
        .when_some(badge, |el, title| {
            let canvas = Rect::new(0.0, 0.0, canvas_origin.width, canvas_origin.height);
            let visible = shown_print.map(|p| p.intersection(&canvas)).filter(|v| v.width > 0.0).unwrap_or(Rect::new(0.0, print::CAPTION_BAND, canvas.width, 0.0));
            el.child(
                div()
                    .absolute()
                    .top(px((visible.y + 16.0) as f32))
                    .left(px(visible.x as f32))
                    .w(px(visible.width.max(1.0) as f32))
                    .flex()
                    .justify_center()
                    .child(develop_tag(title, &theme, window)),
            )
        })
        .into_any_element()
}

/// Files dragged over the canvas: whether they're over it now.
fn track_drop(this: &mut NegsApp, event: &DragMoveEvent<ExternalPaths>, _window: &mut Window, cx: &mut Context<NegsApp>) {
    let inside = event.bounds.contains(&event.event.position);
    if this.canvas.dropping != inside {
        this.canvas.dropping = inside;
        cx.notify();
    }
}

/// Where a dropped file goes (`EmptyCanvas`, dropping): an accent outline
/// 12 outside the print's place, r 4, and "drop to open it" in it.
fn drop_target(place: Rect, ink: &SheetInk, theme: &crate::theme_gpui::GpuiTheme) -> impl IntoElement {
    let ring = Rect::new(place.x - 12.0, place.y - 12.0, place.width + 24.0, place.height + 24.0);
    let (font, size_) = theme.serif_spec(22.0, 400.0, true);
    div()
        .absolute()
        .left(px(ring.x as f32))
        .top(px(ring.y as f32))
        .w(px(ring.width as f32))
        .h(px(ring.height as f32))
        .rounded(px(4.0))
        .border(px(1.5))
        .border_color(hex(ink.accent))
        .flex()
        .items_center()
        .justify_center()
        .font(font)
        .text_size(px(size_))
        .text_color(hex(ink.paper))
        .child("drop to open it")
}

/// `DevelopTag`: the word in serif 17 italic over a short accent mark
/// running along a line, on the theme's ground at 0.78.
fn develop_tag(title: impl Into<gpui::SharedString>, theme: &crate::theme_gpui::GpuiTheme, window: &mut Window) -> impl IntoElement {
    let (font, size_) = theme.serif_spec(17.0, 400.0, true);
    let still = crate::motion::reduced();
    if !still {
        window.request_animation_frame();
    }
    let (track, accent) = (theme.track, theme.accent);
    let line = canvas(
        |_b, _w, _cx| {},
        move |b: Bounds<Pixels>, (), window, _cx| {
            let w = f32::from(b.size.width);
            let seg = w * 0.3;
            // From just off the left end to the right end every 1.1 s, or
            // standing a third along with Reduce Motion.
            let x = if still {
                w * 0.3
            } else {
                let t = (running_epoch().elapsed().as_secs_f32() % 1.1) / 1.1;
                -seg + t * (w + seg)
            };
            window.paint_quad(fill(b, track));
            window.with_content_mask(Some(ContentMask { bounds: b }), |window| {
                window.paint_quad(fill(Bounds { origin: point(b.origin.x + px(x), b.origin.y), size: size(px(seg), px(1.0)) }, accent));
            });
        },
    )
    .w(px(64.0))
    .h(px(1.0));
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(5.0))
        .pt(px(7.0))
        .pb(px(9.0))
        .px(px(16.0))
        .rounded(px(3.0))
        .bg(hex_alpha(theme.tokens.hex.bg, 0.78))
        .border_1()
        .border_color(theme.paper.opacity(0.08))
        .shadow(vec![BoxShadow { color: gpui::black().opacity(0.4 * theme.tokens.shadow_strength()), offset: point(px(0.0), px(4.0)), blur_radius: px(8.0), spread_radius: px(0.0), inset: false }])
        .child(div().font(font).text_size(px(size_)).text_color(theme.paper).whitespace_nowrap().child(title.into()))
        .child(line)
}

fn running_epoch() -> &'static std::time::Instant {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    EPOCH.get_or_init(std::time::Instant::now)
}

/// `DevelopFailure`: "DSC_2650.NEF couldn't be developed" in serif 24 600,
/// the reason in serif 16 italic, and Try Again, centred between the
/// caption's and the label's bands in the sheet's inks.
fn develop_failure(name: &str, reason: String, ink: &SheetInk, theme: &crate::theme_gpui::GpuiTheme, cx: &mut Context<NegsApp>) -> impl IntoElement {
    let (head_font, head_size) = theme.serif_spec(24.0, 600.0, false);
    let (reason_font, reason_size) = theme.serif_spec(16.0, 400.0, true);
    let (button_font, button_size) = theme.serif_spec(crate::theme_gpui::scale::OUTLINED_BUTTON, 500.0, false);
    let name = if name.is_empty() { "The photograph".to_string() } else { name.to_string() };
    let (track, dim, paper) = (hex(ink.track), hex(ink.dim), hex(ink.paper));
    div()
        .absolute()
        .left_0()
        .right_0()
        .top(px(print::CAPTION_BAND as f32))
        .bottom(px(print::LABEL_BAND as f32))
        .px(px(60.0))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(10.0))
        .text_center()
        .child(div().font(head_font).text_size(px(head_size)).text_color(paper).child(format!("{name} couldn\u{2019}t be developed")))
        .child(div().font(reason_font).text_size(px(reason_size)).line_height(px(reason_size * 1.25 + 4.0)).text_color(hex(ink.label)).child(reason))
        .child(
            div()
                .id("develop-retry")
                .tooltip(crate::tooltip::tip("Develop the photograph again", theme))
                .mt(px(12.0))
                .h(px(23.0))
                .px(px(12.0))
                .pt(px(1.5))
                .rounded_full()
                .flex()
                .items_center()
                .border_1()
                .border_color(track)
                .cursor_pointer()
                .hover(move |s| s.bg(paper.opacity(0.04)).border_color(dim))
                .active(move |s| s.bg(paper.opacity(0.09)).border_color(dim))
                .font(button_font)
                .text_size(px(button_size))
                .text_color(paper)
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(|this, _, _w, cx| {
                    this.model.retry_develop();
                    this.after_model_update(cx);
                    cx.notify();
                }))
                .child("Try Again"),
        )
}

fn xy(p: Point<Pixels>) -> (f64, f64) {
    (f32::from(p.x) as f64, f32::from(p.y) as f64)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum DoubleClickAction {
    ZoomToggle,
    ShowGrid,
    None,
}

fn double_click_action(
    print_rect: Option<Rect>,
    p: negs_app::crop::Point,
    over_split: bool,
    can_grid: bool,
) -> DoubleClickAction {
    if print_rect.is_some_and(|r| r.contains(p)) {
        DoubleClickAction::ZoomToggle
    } else if !over_split && can_grid {
        DoubleClickAction::ShowGrid
    } else {
        DoubleClickAction::None
    }
}

/// A press on the canvas: Prep's pickers, crop's handles and dial, the
/// label's names and marks, else the split line, a pan, a double-click zoom
/// on the photograph, or a double-click around it to return to the grid.
fn mouse_down(this: &mut NegsApp, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) {
    let (x, y) = xy(event.position);
    let p = negs_app::crop::Point { x, y };
    if this.model.negative_pick().is_some() {
        // Space held pans, as while retouching or sampling.
        if this.canvas.pick_space && !this.canvas.fit {
            this.canvas.dragging_pan = Some((event.position, this.canvas.pan));
            cx.notify();
            return;
        }
        match shown_fraction(this.canvas.last_image_rect, (x, y), this.canvas.upside_down) {
            Some(shown) => this.model.picked_shown_point(shown),
            None => {
                this.model.cancel_negative_pick();
            }
        }
        this.after_model_update(cx);
        cx.notify();
        return;
    }
    if this.model.cropping() {
        // The dial's turn arrows act when the button comes up over them.
        if let Some(target) = print::hit(&this.canvas.targets, p) {
            this.canvas.pressed = Some((target, (x, y)));
            return;
        }
        let canvas = rect_of(this.canvas.last_canvas_bounds);
        if let Some(session) = this.model.crop_session.as_mut()
            && let Some(drag) = crop_view::press(canvas, session, p, event.click_count >= 2)
        {
            this.canvas.crop_drag = drag;
            this.model.crop_changed();
            this.after_model_update(cx);
            cx.notify();
        }
        return;
    }
    if this.sampler.active && crate::sampler_view::mouse_down(this, event, cx) {
        return;
    }
    // The brush in the hand takes the photograph.
    if crate::retouch_view::press(this, event, cx) {
        return;
    }
    if !this.sampler.active && crate::sampler_view::mouse_down(this, event, cx) {
        return;
    }
    if let Some(target) = print::hit(&this.canvas.targets, p) {
        this.canvas.pressed = Some((target, (x, y)));
        cx.notify();
        return;
    }
    if event.click_count >= 2 && this.model.source.is_some() {
        let over_split = this.canvas.is_over_split_divider(event.position);
        let can_grid = this.model.shelf.library.is_some()
            && !this.model.shelf.in_grid
            && !this.canvas.hide_photo
            && !this.canvas.dropping;
        match double_click_action(this.canvas.print_rect, p, over_split, can_grid) {
            DoubleClickAction::ZoomToggle => this.toggle_zoom_fit(Some((x, y)), cx),
            DoubleClickAction::ShowGrid => this.show_grid(window, cx),
            DoubleClickAction::None => {}
        }
        return;
    }
    if this.canvas.is_over_split_divider(event.position) {
        this.canvas.dragging_split = true;
        this.canvas.update_split_from_x(event.position.x);
        cx.notify();
    } else if !this.canvas.fit {
        this.canvas.dragging_pan = Some((event.position, this.canvas.pan));
    }
}

/// A right click on the displayed photograph opens its context menu.
fn right_down(this: &mut NegsApp, event: &MouseDownEvent, _window: &mut Window, cx: &mut Context<NegsApp>) {
    if this.model.cropping()
        || this.model.negative_pick().is_some()
        || this.canvas.dropping
        || this.canvas.hide_photo
        || this.model.render_failed
    {
        return;
    }
    if crate::sampler_view::right_down(this, event, cx) {
        return;
    }
    let (x, y) = xy(event.position);
    let p = negs_app::crop::Point { x, y };
    if !this.canvas.print_rect.is_some_and(|r| r.contains(p)) {
        return;
    }
    let Some(item) = this.model.library_item() else { return };
    this.open_photo_menu(item, event.position, cx);
}

/// The pointer over the canvas: the target it's over lights, the trim marks
/// lift while it's over the print; crop's cursor follows its handles. A
/// drag inward from a trim mark starts cropping.
fn hover(this: &mut NegsApp, event: &MouseMoveEvent, cx: &mut Context<NegsApp>) {
    let (x, y) = xy(event.position);
    let p = negs_app::crop::Point { x, y };
    if let Some((Target::Mark(handle), start)) = this.canvas.pressed
        && print::inward(handle, start, x, y) > print::MARK_DRAG
    {
        this.canvas.pressed = None;
        this.model.begin_crop();
        this.after_model_update(cx);
        cx.notify();
        return;
    }
    if this.dodge_burn.erasing != event.modifiers.alt {
        this.dodge_burn.erasing = event.modifiers.alt;
        if crate::dodge_burn_view::in_use(this) {
            cx.notify();
        }
    }
    crate::retouch_view::hover(this, Some((x, y)), cx);
    crate::sampler_view::hover_move(this, event, cx);
    let hot = print::hit(&this.canvas.targets, p);
    let over = this.canvas.print_rect.is_some_and(|r| r.contains(p));
    let crop_hover = match (&this.model.crop_session, this.canvas.crop_drag) {
        (Some(session), None) => crop_view::target_at(rect_of(this.canvas.last_canvas_bounds), session, p),
        _ => this.canvas.crop_hover,
    };
    let pick_pointer = (this.model.negative_pick() == Some(negs_app::negative::Pick::WhiteBalance))
        .then(|| shown_fraction(this.canvas.last_image_rect, (x, y), this.canvas.upside_down))
        .flatten();
    if pick_pointer != this.canvas.pick_pointer {
        this.canvas.pick_pointer = pick_pointer;
        cx.notify();
    }
    if (hot, over, crop_hover) != (this.canvas.hot, this.canvas.over_print, this.canvas.crop_hover) {
        this.canvas.hot = hot;
        this.canvas.over_print = over;
        this.canvas.crop_hover = crop_hover;
        cx.notify();
    }
}

/// A crop drag anywhere in the window (from the root's mouse move).
pub fn crop_drag_move(this: &mut NegsApp, position: Point<Pixels>, cx: &mut Context<NegsApp>) -> bool {
    let Some(drag) = this.canvas.crop_drag else { return false };
    let canvas = rect_of(this.canvas.last_canvas_bounds);
    let (x, y) = xy(position);
    if let Some(session) = this.model.crop_session.as_mut() {
        crop_view::drag(canvas, session, drag, negs_app::crop::Point { x, y });
    }
    this.model.crop_changed();
    cx.notify();
    true
}

/// The crop drag's button came up.
pub fn crop_drag_end(this: &mut NegsApp, cx: &mut Context<NegsApp>) -> bool {
    let Some(drag) = this.canvas.crop_drag.take() else { return false };
    if let Some(session) = this.model.crop_session.as_mut() {
        crop_view::release(session, drag);
    }
    this.model.crop_changed();
    cx.notify();
    true
}

/// Opens or toggles the film/paper/read-as tray from a label click. In Image
/// Only mode, exits Image Only so the stock list is visible and opens the tray.
fn open_tray_from_label(model: &mut negs_app::model::Model, image_only: &mut bool, paper: bool, read_as: bool) {
    if read_as {
        if *image_only {
            *image_only = false;
            if !model.tray().is_some_and(|t| !t.paper && t.read_as) {
                model.toggle_read_as_tray();
            }
        } else {
            model.toggle_read_as_tray();
        }
    } else if *image_only {
        *image_only = false;
        if model.tray().is_some_and(|t| t.read_as) {
            model.end_tray(true);
        }
        model.open_tray(paper);
    } else {
        model.toggle_tray(paper);
    }
}

/// A click on the print's words, a trim mark or a turn arrow.
pub fn act(this: &mut NegsApp, target: Target, at: gpui::Point<Pixels>, cx: &mut Context<NegsApp>) {
    match target {
        Target::Film | Target::Paper => {
            let paper = target == Target::Paper;
            // Its tray, keeping the other's stock; a second click keeps
            // this one and closes it. With the tiles off: the stock menu.
            if this.model.can_open_tray(paper) {
                open_tray_from_label(&mut this.model, &mut this.canvas.image_only, paper, false);
            } else if this.model.source.is_some() && !this.model.cropping() {
                return this.open_stock_menu(paper, false, at, cx);
            }
        }
        Target::ReadAs => {
            if this.model.can_open_tray(false) {
                open_tray_from_label(&mut this.model, &mut this.canvas.image_only, false, true);
            } else if this.model.source.is_some() && !this.model.cropping() {
                return this.open_stock_menu(false, true, at, cx);
            }
        }
        Target::Lock => {
            let keep = !this.model.prefs.keep_paper;
            this.model.set_keep_paper(keep);
            this.model.dirty |= negs_app::model::dirty::CANVAS;
        }
        Target::Mark(_) => this.model.begin_crop(),
        Target::TurnLeft => this.model.turn(false),
        Target::TurnRight => this.model.turn(true),
    }
    this.after_model_update(cx);
}

/// Compare in the canvas's place (`compare_view.rs`).
fn render_compare(app: &mut NegsApp, ink: SheetInk, cover_inset: f64, cx: &mut Context<NegsApp>) -> impl IntoElement {
    let entity = cx.entity().clone();
    let tokens = app.theme.tokens.clone();
    let serif = app.theme.serif_family.clone();
    let plain = tokens.plain;
    let cursor = app.canvas.compare_cursor;
    let sheet = hex(ink.sheet);
    let in_motion = app.canvas.cover_tick.is_some();
    let view = canvas(
        {
            let entity = entity.clone();
            move |bounds, window, cx| {
                let sf = window.scale_factor();
                entity.update(cx, |this, _| {
                    this.canvas.last_canvas_bounds = bounds;
                    this.canvas.scale_factor = sf;
                });
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            }
        },
        move |bounds: Bounds<Pixels>, hitbox: gpui::Hitbox, window, cx| {
            window.set_cursor_style(cursor, &hitbox);
            entity.update(cx, |this, cx| {
                this.refresh_display_profile(window, cx);
                this.canvas.flush_drops(window);
                for image in this.compare.drops.drain(..) {
                    let _ = window.drop_image(image);
                }
                // Opening, closing or resizing the canvas/list may change the inset goal.
                let canvas_w = f32::from(bounds.size.width) as f64;
                this.canvas.cover = if this.canvas.image_only {
                    None
                } else {
                    this.tray.cover_width(&this.model, canvas_w).or(this.lens_view.cover_width(&this.model, canvas_w))
                };
                if this.canvas.cover_tick.is_none()
                    && (this.canvas.cover_inset_goal(true) - this.canvas.cover_inset).abs() > 0.01
                {
                    window.request_animation_frame();
                }
            });
            let (stage_canvas, _) = print::uncovered(rect_of(bounds), cover_inset);
            let mut p = print::Painter { window, cx, serif: serif.clone(), plain };
            crate::compare_view::paint(&entity, &mut p, stage_canvas, in_motion, &ink, &tokens);
        },
    )
    .size_full();
    div()
        .id("compare-canvas")
        .relative()
        .flex_1()
        .w_full()
        .min_h_0()
        .bg(sheet)
        .overflow_hidden()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                let (x, y) = xy(event.position);
                let p = negs_app::crop::Point { x, y };
                if let Some(target) = crate::compare_view::mouse_down(this, p, event.click_count) {
                    this.canvas.pressed = Some((target, (x, y)));
                }
                this.after_model_update(cx);
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                let (x, y) = xy(event.position);
                let p = negs_app::crop::Point { x, y };
                if let Some(item) = crate::compare_view::photo_at(this, p) {
                    this.open_photo_menu(item, event.position, cx);
                }
            }),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, event: &MouseUpEvent, _window, cx| {
                if let Some((target, _)) = this.canvas.pressed.take() {
                    let (x, y) = xy(event.position);
                    if print::hit(&this.compare.targets, negs_app::crop::Point { x, y }) == Some(target) {
                        act(this, target, event.position, cx);
                    }
                    cx.notify();
                }
            }),
        )
        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _window, cx| {
            let (x, y) = xy(event.position);
            let p = negs_app::crop::Point { x, y };
            let cursor = crate::compare_view::cursor(this, p);
            let hot = print::hit(&this.compare.targets, p);
            if cursor != this.canvas.compare_cursor || hot != this.compare.hot {
                this.canvas.compare_cursor = cursor;
                this.compare.hot = hot;
                cx.notify();
            }
        }))
        .child(view)
}

/// The canvas column with nothing open (`SmallStates.swift`): the trim
/// marks where the print will go, "Open a photograph" with Open the word
/// to click, a line about the app, where to drop a file, and the recent
/// photographs where the label goes.
fn render_empty_state(app: &NegsApp, ink: &SheetInk, window: &mut Window, cx: &mut Context<NegsApp>) -> impl IntoElement {
    let theme = &app.theme;
    let canvas = rect_of(app.canvas.last_canvas_bounds);
    let entity = cx.entity().clone();
    let dropping = app.canvas.dropping;
    let mut root = div()
        .id("empty-canvas")
        .relative()
        .flex_1()
        .w_full()
        .min_h_0()
        .bg(hex(ink.sheet))
        .overflow_hidden()
        .on_drag_move::<ExternalPaths>(cx.listener(track_drop))
        .on_drop(cx.listener(|this, paths: &ExternalPaths, _window, cx| {
            this.canvas.dropping = false;
            this.open_dropped_paths(paths.paths(), cx);
        }))
        .child(canvas_probe(entity));
    // Nothing until the canvas has its size: no first frame laid out on 0 × 0.
    if canvas.width < 1.0 || canvas.height < 1.0 {
        return root;
    }
    let local = Rect::new(0.0, 0.0, canvas.width, canvas.height);
    let place = print::fit_rect(local, Some(1.5)).unwrap_or_default();
    if dropping {
        return root.child(drop_target(place, ink, theme));
    }
    for (m, _) in print::trim_marks(place) {
        root = root.child(div().absolute().left(px(m.x as f32)).top(px(m.y as f32)).w(px(m.width as f32)).h(px(m.height as f32)).bg(hex(ink.track)));
    }
    let (head_font, head_size) = theme.serif_spec(26.0, 600.0, false);
    let (tag_font, tag_size) = theme.serif_spec(16.0, 400.0, true);
    let (drop_font, drop_size) = theme.serif_spec(14.0, 400.0, true);
    let (track, dim) = (hex(ink.track), hex(ink.dim));
    let open_help = if cfg!(target_os = "macos") {
        "Open a photograph or a folder (⌘O)"
    } else {
        "Open a folder (Ctrl+O) or a photograph (Ctrl+Alt+O)"
    };
    // Off the Mac the dialog picks one or the other: the folder first.
    let mac = cfg!(target_os = "macos");
    // The words, centred on the whole canvas, 24 in from its sides.
    root = root.child(
        div()
            .absolute()
            .inset_0()
            .px(px(24.0))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .text_center()
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .whitespace_nowrap()
                    .font(head_font)
                    .text_size(px(head_size))
                    .text_color(hex(ink.paper))
                    .child(
                        div()
                            .id("empty-open")
                            .relative()
                            .cursor_pointer()
                            .tooltip(crate::tooltip::tip(open_help, theme))
                            .group("empty-open")
                            .on_click(cx.listener(move |this, _, _window, cx| this.prompt_open(mac, cx)))
                            .child(div().absolute().left_0().right_0().bottom(px(-1.0)).h(px(1.5)).bg(track).group_hover("empty-open", move |s| s.bg(dim)))
                            .child("Open"),
                    )
                    .child(div().child(if mac { "\u{a0}a photograph or a folder" } else { "\u{a0}a folder or a photograph" })),
            )
            .child(div().pt(px(10.0)).font(tag_font).text_size(px(tag_size)).text_color(hex(ink.label)).child("Explore film stocks, shape the print, and make it your own."))
            .child(div().pt(px(16.0)).font(drop_font.clone()).text_size(px(drop_size)).text_color(dim).child("or drop a RAW, TIFF, PNG or JPEG file, or a folder of them, here")),
    );
    // The recent photographs where the label goes: as many as fit whole.
    let recent: Vec<std::path::PathBuf> = app.model.prefs.recent_files.iter().take(5).cloned().collect();
    if !recent.is_empty() {
        let (name_font, name_size) = theme.serif_spec(17.5, 400.0, false);
        let room = (canvas.width - place.x - print::MARGIN) as f32;
        let measure = |window: &mut Window, text: &str, font: &gpui::Font, size_: f32| {
            let run = gpui::TextRun { len: text.len(), font: font.clone(), color: dim, background_color: None, underline: None, strikethrough: None };
            f32::from(window.text_system().shape_line(text.to_string().into(), px(size_), &[run], None).width)
        };
        let mut used = measure(window, "Recent", &drop_font, drop_size);
        let mut row = div()
            .absolute()
            .left(px(place.x as f32))
            .top(px((place.max_y() + 14.0) as f32))
            .flex()
            .items_baseline()
            .gap(px(18.0))
            .whitespace_nowrap()
            .child(div().font(drop_font).text_size(px(drop_size)).text_color(dim).child("Recent"));
        for (i, path) in recent.into_iter().enumerate() {
            let name = negs_app::model::file_name(&path);
            used += 18.0 + measure(window, &name, &name_font, name_size);
            if used > room {
                break;
            }
            let (paper, label) = (hex(ink.paper), hex(ink.label));
            let group: gpui::SharedString = format!("recent-{i}").into();
            let full = path.display().to_string();
            row = row.child(
                div()
                    .id(("recent", i))
                    .group(group.clone())
                    .relative()
                    .cursor_pointer()
                    .tooltip(crate::tooltip::tip(full, theme))
                    .font(name_font.clone())
                    .text_size(px(name_size))
                    .text_color(label)
                    .hover(move |s| s.text_color(paper))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.model.open(&path);
                        this.after_model_update(cx);
                        cx.notify();
                    }))
                    .child(div().absolute().left_0().right_0().bottom(px(-1.0)).h(px(1.0)).group_hover(group, move |s| s.bg(track)))
                    .child(name),
            );
        }
        root = root.child(row);
    }
    root
}

/// An invisible canvas that keeps `last_canvas_bounds` current with
/// nothing open, so the empty state lays out on the canvas's size.
fn canvas_probe(entity: gpui::Entity<NegsApp>) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let sf = window.scale_factor();
            entity.update(cx, |this, cx| {
                if this.canvas.last_canvas_bounds != bounds {
                    this.canvas.last_canvas_bounds = bounds;
                    cx.notify();
                }
                this.canvas.scale_factor = sf;
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fitting_never_enlarges_past_one_to_one_and_leaves_the_bands() {
        let canvas = Rect::new(0.0, 0.0, 1000.0, 722.0);
        // A small photograph stays 1:1.
        assert_eq!(fit_zoom(canvas, 2.0, 300.0, 200.0), 1.0);
        // A large one fits 904 × 600 DIPs at 2×.
        let z = fit_zoom(canvas, 2.0, 6000.0, 4000.0);
        assert!((z - (600.0 * 2.0 / 4000.0)).abs() < 1e-9, "{z}");
        assert!(!is_zoomed(true, 5.0, z));
        assert!(!is_zoomed(false, z * 1.004, z));
        assert!(is_zoomed(false, z * 1.25, z));
    }

    #[test]
    fn a_click_reads_where_it_fell_on_the_photograph() {
        let photo = Rect::new(100.0, 50.0, 400.0, 200.0);
        assert_eq!(shown_fraction(photo, (300.0, 100.0), false), Some([0.5, 0.25]));
        assert_eq!(shown_fraction(photo, (300.0, 100.0), true), Some([0.5, 0.75]));
        let outside = shown_fraction(photo, (90.0, 100.0), false).unwrap();
        assert!(outside[0] < 0.0);
        assert_eq!(shown_fraction(Rect::new(0.0, 0.0, 0.0, 0.0), (1.0, 1.0), false), None);
    }

    #[test]
    fn zoom_at_keeps_anchor_point_fixed() {
        let mut state = CanvasState::default();
        state.last_canvas_bounds = Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(1000.0), px(722.0)),
        };
        state.scale_factor = 2.0;
        state.zoom = 0.5;
        state.fit = false;

        let anchor = (720.0, 290.0);
        let band = print::band(rect_of(state.last_canvas_bounds));
        let sf = 2.0;
        let doc_point = |s: &CanvasState| {
            (
                (anchor.0 - band.mid_x()) * sf / s.zoom - s.pan.0,
                (anchor.1 - band.mid_y()) * sf / s.zoom - s.pan.1,
            )
        };
        let before = doc_point(&state);
        for mag in [0.15_f64, 0.25, 0.4, -0.3, -0.5] {
            state.zoom_at(mag.exp(), anchor);
            let after = doc_point(&state);
            assert!((after.0 - before.0).abs() < 1e-9, "x drifted: {before:?} vs {after:?}");
            assert!((after.1 - before.1).abs() < 1e-9, "y drifted: {before:?} vs {after:?}");
        }
    }

    #[test]
    fn actual_size_at_keeps_the_point_double_clicked_where_it_was() {
        let mut state = CanvasState::default();
        state.last_canvas_bounds = Bounds {
            origin: point(px(0.0), px(0.0)),
            size: size(px(1000.0), px(722.0)),
        };
        state.scale_factor = 2.0;
        // Fitted: the last frame drew it at a quarter.
        state.zoom = 0.25;
        state.fit = true;

        let at = (300.0, 520.0);
        let band = print::band(rect_of(state.last_canvas_bounds));
        let doc_point = |s: &CanvasState| {
            ((at.0 - band.mid_x()) * 2.0 / s.zoom - s.pan.0, (at.1 - band.mid_y()) * 2.0 / s.zoom - s.pan.1)
        };
        let before = doc_point(&state);
        state.set_actual_size_at(at);
        assert!(!state.fit);
        assert_eq!(state.zoom, 1.0);
        let after = doc_point(&state);
        assert!((after.0 - before.0).abs() < 1e-9 && (after.1 - before.1).abs() < 1e-9, "{before:?} vs {after:?}");
    }

    #[test]
    fn zoom_glide_converges_smoothly_in_log_space() {
        let mut z = 0.4;
        let target = 1.6;
        let mut steps = 0;
        let mut finished = false;
        while !finished && steps < 200 {
            let (next, done) = step_zoom_glide(z, target, 8.33);
            assert!(next >= z && next <= target + 1e-12);
            z = next;
            finished = done;
            steps += 1;
        }
        assert!(finished, "glide should finish within 200 frames");
        assert!((z - target).abs() < 1e-9);
        assert!(steps > 10 && steps < 100, "unexpected glide length: {steps} frames");
    }

    #[test]
    fn wanted_detail_spec_avoids_oversized_whole_resamples() {
        let vis = SourceRegion { x: 1800, y: 1200, width: 1600, height: 1000 };
        let view = |z: f64, use_native: bool| SlotView {
            pic_w: 6000,
            pic_h: 4000,
            zoom_x: z,
            zoom_y: z,
            visible_region: vis,
            use_native,
        };
        // At Fit, always exact whole document.
        assert_eq!(
            wanted_detail_spec(true, view(0.3, false), 1800, 1200, 1800, 1200, false),
            DetailSpec::WholeExact { target_w: 1800, target_h: 1200 }
        );
        // Zoomed to 0.85× on a 24MP photo (5100×3400 whole doc) -> visible-region exact tile.
        match wanted_detail_spec(false, view(0.85, false), 5100, 3400, 1800, 1200, false) {
            DetailSpec::RegionExact { region, target_w, target_h } => {
                assert!(region_contains(region, vis));
                assert!(target_w < 5100 && target_h < 3400);
                assert!(region_scale_matches(region, target_w, target_h, 0.85, 0.85));
            }
            other => panic!("expected RegionExact, got {other:?}"),
        }
        // Zoomed >= 1.0 -> native region tile covering visible region with margin.
        match wanted_detail_spec(false, view(1.5, true), 9000, 6000, 1800, 1200, false) {
            DetailSpec::RegionNative { region } => {
                assert!(region_contains(region, vis));
                assert!(region.width > vis.width && region.height > vis.height);
            }
            other => panic!("expected RegionNative, got {other:?}"),
        }
    }

    #[test]
    fn interactive_frame_keeps_reference_layout_size_and_maps_tiles_one_to_one() {
        let crop = CropSettings::default();
        let full = negs_app::crop::Size::new(6000.0, 4000.0);
        // A 0.5× interactive drag frame of a 6000×4000 photograph stays 6000×4000 in layout
        // coordinates (never shrinking to 3000×2000 * 0.5 = 1500×1000 under the cursor).
        let (ref_w, ref_h) = reference_oriented_dimensions(
            3000,
            2000,
            full,
            true,
            false,
            (0.0, 0.0),
            Orientation::default(),
            &crop,
            &crop,
        );
        assert_eq!((ref_w, ref_h), (6000, 4000));

        // Zoomed to 0.5× (photo is 3000×2000 physical px), the 3000×2000 drag buffer maps 1:1.
        let band = Rect::new(0.0, 54.0, 1000.0, 600.0);
        let sf = 2.0;
        let photo_w_phys = ref_w as f64 * 0.5;
        let photo_h_phys = ref_h as f64 * 0.5;
        let photo_ox_phys = band.mid_x() * sf - photo_w_phys * 0.5;
        let photo_oy_phys = band.mid_y() * sf - photo_h_phys * 0.5;
        let view = SlotView::new(3000, 2000, photo_ox_phys, photo_oy_phys, photo_w_phys, photo_h_phys, band, sf, false);
        assert!((view.zoom_x - 1.0).abs() < 1e-9);
        assert!((view.zoom_y - 1.0).abs() < 1e-9);
        assert!(view.use_native);
        assert!(view.visible_region.x + view.visible_region.width <= 3000);
        assert!(view.visible_region.y + view.visible_region.height <= 2000);
        // Painting the visible region lands on the exact same physical pixels as the settled frame.
        let settled_view = SlotView::new(6000, 4000, photo_ox_phys, photo_oy_phys, photo_w_phys, photo_h_phys, band, sf, false);
        assert!((settled_view.zoom_x - 0.5).abs() < 1e-9);
        assert_eq!(
            (view.pic_w as f64 * view.zoom_x).round(),
            (settled_view.pic_w as f64 * settled_view.zoom_x).round(),
        );
    }

    #[test]
    fn physical_rect_bounds_stay_aligned_across_subpixel_origins() {
        let sf = 2.0;
        // Exact 1:1 target preserves exact physical dimensions through GPUI's floor/ceil.
        let b = physical_rect_to_dip_bounds(100.3, 50.7, 1553.0, 1035.0, Some((1553, 1035)), sf);
        let ox = (f32::from(b.origin.x) * sf as f32).floor();
        let oy = (f32::from(b.origin.y) * sf as f32).floor();
        let w = (f32::from(b.size.width) * sf as f32).ceil();
        let h = (f32::from(b.size.height) * sf as f32).ceil();
        assert_eq!((ox, oy, w, h), (100.0, 51.0, 1553.0, 1035.0));

        // Continuous edge rounding keeps both left and right edges within 0.5px.
        let b2 = physical_rect_to_dip_bounds(100.4, 20.4, 500.4, 300.4, None, sf);
        let x0 = (f32::from(b2.origin.x) * sf as f32).floor() as f64;
        let x1 = x0 + (f32::from(b2.size.width) * sf as f32).ceil() as f64;
        assert!((x0 - 100.4).abs() <= 0.5);
        assert!((x1 - 600.8).abs() <= 0.5);
    }

    #[test]
    fn double_click_routes_photo_to_zoom_and_surround_to_grid() {
        let print = Some(Rect::new(100.0, 60.0, 400.0, 300.0));
        let on_photo = negs_app::crop::Point { x: 250.0, y: 200.0 };
        let around = negs_app::crop::Point { x: 40.0, y: 200.0 };

        assert_eq!(double_click_action(print, on_photo, false, true), DoubleClickAction::ZoomToggle);
        assert_eq!(double_click_action(print, on_photo, false, false), DoubleClickAction::ZoomToggle);
        assert_eq!(double_click_action(print, around, false, true), DoubleClickAction::ShowGrid);
        assert_eq!(double_click_action(print, around, false, false), DoubleClickAction::None);
        assert_eq!(double_click_action(print, around, true, true), DoubleClickAction::None);
        assert_eq!(double_click_action(None, around, false, true), DoubleClickAction::ShowGrid);
    }

    #[test]
    fn cover_inset_goal_clears_stock_list_in_compare_view_even_when_zoomed() {
        let mut state = CanvasState::default();
        state.last_canvas_bounds = Bounds {
            origin: point(px(0.0), px(38.0)),
            size: size(px(1200.0), px(720.0)),
        };
        state.scale_factor = 2.0;
        state.cover = Some(424.0);

        state.fit = true;
        assert_eq!(state.cover_inset_goal(false), 424.0);
        assert_eq!(state.cover_inset_goal(true), 424.0);

        // Single-photo view doesn't reserve while zoomed, but compare frames still slide left.
        state.fit = false;
        assert_eq!(state.cover_inset_goal(false), 0.0);
        assert_eq!(state.cover_inset_goal(true), 424.0);

        state.cover = None;
        assert_eq!(state.cover_inset_goal(true), 0.0);
    }

    #[test]
    fn label_click_in_image_only_exits_image_only_and_opens_tray() {
        let mut model = negs_app::model::Model::new(negs_app::session::Preferences::default());
        model.source = Some(std::path::PathBuf::from("photo.dng"));
        let stock = |id: &str, name: &str, paper: bool| negs_app::state::Stock {
            id: id.into(),
            name: name.into(),
            paper,
            positive: false,
            bw: false,
            target: if paper { String::new() } else { "endura".into() },
            times: vec![1.0, 2.0],
            grain: serde_json::Value::Null,
            fotufilm: false,
            manufacturer_data: false,
            negs_built: false,
            cine_print: false,
        };
        model.stocks = vec![
            stock("portra", "Kodak Portra 400", false),
            stock("endura", "Kodak Endura", true),
        ];
        model.state.film = "portra".into();
        model.state.paper = "endura".into();

        // Clicking film in Image Only exits Image Only and opens the film tray.
        let mut image_only = true;
        open_tray_from_label(&mut model, &mut image_only, false, false);
        assert!(!image_only);
        assert_eq!(model.tray_shown(), Some(false));

        // Clicking film again outside Image Only closes it.
        open_tray_from_label(&mut model, &mut image_only, false, false);
        assert_eq!(model.tray_shown(), None);

        // Clicking paper in Image Only exits Image Only and opens the paper tray.
        image_only = true;
        open_tray_from_label(&mut model, &mut image_only, true, false);
        assert!(!image_only);
        assert_eq!(model.tray_shown(), Some(true));
    }

    #[test]
    fn the_pick_box_never_shrinks_below_eight_points() {
        // A 5 × 5 pick on an 8192 px photo fitted to about 1100 points.
        let rect = Rect::new(0.0, 0.0, 1100.0, 733.0);
        let points = pick_box_points(rect, Orientation::new(0, false), &CropSettings::default(), Size::new(8192.0, 5461.0), [0.5, 0.5], 5.0, (8192, 5461), false).unwrap();
        assert_eq!(points.len(), 4);
        let (min_x, max_x) = points.iter().map(|p| p.0).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), x| (lo.min(x), hi.max(x)));
        let (min_y, max_y) = points.iter().map(|p| p.1).fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), y| (lo.min(y), hi.max(y)));
        assert!((max_x - min_x - 8.0).abs() < 1e-9 && (max_y - min_y - 8.0).abs() < 1e-9, "{points:?}");
        assert!((min_x + max_x) / 2.0 == 550.0 && (min_y + max_y) / 2.0 == 366.5, "round the pointer: {points:?}");
    }

    #[test]
    fn the_pick_box_shows_at_a_cropped_edge() {
        // The left quarter is cropped off; a corner of the box falls in it.
        let rect = Rect::new(0.0, 0.0, 1100.0, 733.0);
        let crop = CropSettings { rect: Rect::new(0.25, 0.0, 0.75, 1.0), ..Default::default() };
        let points = pick_box_points(rect, Orientation::new(0, false), &crop, Size::new(8192.0, 5461.0), [0.2502, 0.5], 5.0, (8192, 5461), false).unwrap();
        assert_eq!(points.len(), 4);
        assert!(points.iter().any(|p| p.0 < 0.0), "a corner past the crop's edge: {points:?}");
    }
}
