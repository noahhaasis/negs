//! Colour sampler UI: canvas pin markers & patch hover ring, floating readout
//! card anchored above `Sample ⌄`, and upward Format / Patch menu.
//!
//! All pin coordinates are stored in normalized `[0, 1]` coordinates of the
//! uncropped, unrotated, unflipped photograph so pins stick across zoom, pan,
//! crop, straightening, rotation, flip, and upside-down (`T`).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use gpui::{
    AnyElement, Bounds, ContentMask, Context, Corners, CursorStyle, Edges, FontWeight, Hsla,
    IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder, Pixels, RenderImage,
    Rgba, SharedString, TextRun, Window, canvas, div, fill, point, prelude::*, px, size,
};
use negs_app::crop::{self, CropSettings, Orientation, Point, Size};
use negs_app::picture::Picture;
use negs_app::sampler::{
    self, PatchSize, PinSet, SKIN_BAND_BAR_RANGE, SampleFormat, SampledColor, SkinToneReading,
    SkinToneZone,
};
use negs_app::session::Preferences;
use spektrafilm_io::vignette::VignetteParams;

use crate::NegsApp;
use crate::color_display::{
    bgra_to_render_image, color_manage_linear_to_bgra, oriented_cropped_dimensions,
};
use crate::print;
use crate::status::STATUS_HEIGHT;

/// Hit radius (in DIPs) for picking up or right-clicking a placed pin.
const PIN_HIT_RADIUS: f64 = 11.0;
/// Pin crosshair ring radius in DIPs.
const PIN_RING_RADIUS: f32 = 5.5;
/// Minimum hover patch ring radius in DIPs so the reticle stays visible when zoomed out.
const MIN_HOVER_RING_RADIUS: f32 = 6.0;

/// Side of a swatch's flat image. GPUI's atlas filters linearly, so an image
/// drawn larger than it is blends into its atlas neighbours at the edges (a
/// single pixel all over). Painted at 10 DIPs, this stays larger up to 3×.
const SWATCH_PIXELS: u32 = 32;

/// Transient per-photo colour sampler state (never persisted to sidecars or undo).
#[derive(Default)]
pub struct SamplerState {
    /// Whether the `Sample` tool is currently active on the canvas.
    pub active: bool,
    /// Whether the `Sample ⌄` upward menu popover is open.
    pub menu_open: bool,
    /// Up to 4 placed numbered sample pins (`1`–`4`).
    pub pins: PinSet,
    /// Normalized whole-photo `[x, y]` currently under the pointer (while `active`).
    pub hover: Option<[f64; 2]>,
    /// Window DIP coordinates of the live hover cursor (for painting the patch ring).
    pub hover_screen: Option<(f64, f64)>,
    /// Pin id (`1..=4`) currently being dragged to a new position.
    pub dragging_pin: Option<u8>,
    /// Pin id (`1..=4`) currently under the pointer.
    pub hot_pin: Option<u8>,
    /// Space held while `Sample` is active to temporarily pan a zoomed photograph.
    pub space: bool,
}

impl SamplerState {
    /// Clears per-photo pins and interaction state when switching or closing photos.
    pub fn clear_for_photo(&mut self, keep_active: bool) {
        self.pins.clear();
        self.hover = None;
        self.hover_screen = None;
        self.dragging_pin = None;
        self.hot_pin = None;
        self.menu_open = false;
        self.space = false;
        if !keep_active {
            self.active = false;
        }
    }

    /// Puts the `Sample` tool down while leaving placed pins visible on the photo.
    pub fn deactivate(&mut self) {
        self.active = false;
        self.hover = None;
        self.hover_screen = None;
        self.space = false;
        self.menu_open = false;
    }
}

pub fn format(prefs: &Preferences) -> SampleFormat {
    SampleFormat::from_key(&prefs.sample_format)
}

pub fn patch(prefs: &Preferences) -> PatchSize {
    PatchSize::from_key(prefs.sample_patch)
}

pub fn skin_indicator(prefs: &Preferences) -> bool {
    prefs.sample_skin_indicator
}

pub fn set_format(app: &mut NegsApp, fmt: SampleFormat) {
    app.model.prefs.sample_format = fmt.key().into();
    app.model.prefs.save();
}

pub fn set_patch(app: &mut NegsApp, p: PatchSize) {
    app.model.prefs.sample_patch = p.key();
    app.model.prefs.save();
}

pub fn set_skin_indicator(app: &mut NegsApp, show: bool) {
    app.model.prefs.sample_skin_indicator = show;
    app.model.prefs.save();
}

pub fn zones(prefs: &Preferences) -> bool {
    prefs.sample_zones
}

pub fn set_zones(app: &mut NegsApp, show: bool) {
    app.model.prefs.sample_zones = show;
    app.model.prefs.save();
}

/// Public read-only access to the active rendered image & presentation geometry
/// for the rendered-grain loupe.
pub struct LoupeSource {
    pub picture: Picture,
    pub crop: CropSettings,
    pub vignette: VignetteParams,
    pub orientation: Orientation,
}

pub fn loupe_source(app: &NegsApp) -> Option<LoupeSource> {
    let src = current_source(app)?;
    Some(LoupeSource {
        picture: src.picture,
        crop: src.crop,
        vignette: src.vignette,
        orientation: src.orientation,
    })
}

/// True when the single-photo canvas is visible and ready for sampling / pins.
pub fn can_sample(app: &NegsApp) -> bool {
    app.model.source.is_some()
        && !app.model.cropping()
        && !app.model.render_failed
        && app.model.comparison().is_none()
        && !app.grid.covers()
        && !app.canvas.hide_photo
        && !app.canvas.image_only
        && app.model.negative_pick().is_none()
}

/// Toggles the `Sample` tool (`Sample` status button or `Shift+I`).
pub fn toggle(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if app.model.source.is_none()
        || app.model.cropping()
        || app.model.render_failed
        || app.model.comparison().is_some()
        || app.grid.covers()
    {
        return;
    }
    app.original_menu_open = false;
    app.sampler.menu_open = false;
    if app.sampler.active {
        app.sampler.deactivate();
    } else {
        app.loupe.deactivate();
        app.canvas.image_only = false;
        app.sampler.active = true;
    }
    cx.notify();
}

/// Cursor style override when sampling or hovering/dragging a pin.
pub fn cursor(app: &NegsApp) -> Option<CursorStyle> {
    if !can_sample(app) {
        return None;
    }
    if app.sampler.dragging_pin.is_some() {
        return Some(CursorStyle::ClosedHand);
    }
    if app.sampler.active && app.sampler.space {
        return Some(if app.canvas.dragging_pan.is_some() {
            CursorStyle::ClosedHand
        } else {
            CursorStyle::OpenHand
        });
    }
    if app.sampler.hot_pin.is_some() {
        return Some(CursorStyle::OpenHand);
    }
    if app.sampler.active {
        return Some(CursorStyle::Crosshair);
    }
    None
}

// MARK: Coordinate & pixel sampling

/// Which `Picture` is currently drawn on the single-photo canvas, along with
/// whether it is already cropped (`shown_trial`) and its post-crop vignette.
struct SampleSource {
    picture: Picture,
    crop: CropSettings,
    vignette: VignetteParams,
    orientation: Orientation,
    already_cropped: bool,
}

fn current_source(app: &NegsApp) -> Option<SampleSource> {
    let orientation = app.model.state.orientation();
    let shown_crop = app.model.shown_crop();
    if app.canvas.before_after
        && let Some(orig) = app.model.original.clone()
    {
        return Some(SampleSource {
            picture: orig,
            crop: shown_crop,
            vignette: VignetteParams::default(),
            orientation,
            already_cropped: false,
        });
    }
    if let Some(trial) = app.model.shown_trial() {
        return Some(SampleSource {
            picture: trial.picture.clone(),
            crop: CropSettings::default(),
            vignette: VignetteParams::default(),
            orientation,
            already_cropped: true,
        });
    }
    let is_filed_stand_in = app.model.image.is_none()
        && app.model.placeholder.is_none()
        && app.model.stand_in.is_some();
    let picture = app
        .model
        .image
        .clone()
        .or_else(|| app.model.placeholder.clone())
        .or_else(|| app.model.stand_in.clone())?;
    let vignette = if is_filed_stand_in {
        VignetteParams::default()
    } else {
        app.model.state.vignette()
    };
    Some(SampleSource {
        picture,
        crop: shown_crop,
        vignette,
        orientation,
        already_cropped: false,
    })
}

/// Whole-photograph dimensions as turned (matching `crop::shown_point` / `unshown_point`).
fn turned_photo_size(app: &NegsApp) -> Option<Size> {
    let orientation = app.model.state.orientation();
    let base = if app.model.image_size.width > 0.0 && app.model.image_size.height > 0.0 {
        app.model.image_size
    } else {
        let pic = app
            .model
            .image
            .as_ref()
            .or(app.model.placeholder.as_ref())
            .or(app.model.stand_in.as_ref())?;
        Size::new(pic.width as f64, pic.height as f64)
    };
    Some(if orientation.turns.rem_euclid(2) == 1 {
        Size::new(base.height, base.width)
    } else {
        base
    })
}

/// Maps a normalized whole-photo point `[x, y]` to window DIP coordinates on
/// the shown photograph. Returns `None` if the point lies outside the crop.
pub fn photo_to_screen(app: &NegsApp, pos: [f64; 2]) -> Option<(f64, f64)> {
    let rect = app.canvas.last_image_rect;
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let turned = turned_photo_size(app)?;
    let orientation = app.model.state.orientation();
    let crop = app.model.shown_crop();
    let [mut u, mut v] = crop::shown_point(orientation, &crop, turned, Point { x: pos[0], y: pos[1] });
    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
        return None;
    }
    if app.canvas.upside_down {
        (u, v) = (1.0 - u, 1.0 - v);
    }
    Some((rect.x + u * rect.width, rect.y + v * rect.height))
}

/// Maps window DIP coordinates `(x, y)` inside the visible photograph to
/// normalized whole-photo `[x, y]`. Returns `None` outside the photo or band.
pub fn screen_to_photo(app: &NegsApp, at: (f64, f64)) -> Option<[f64; 2]> {
    let rect = app.canvas.last_image_rect;
    let band = app.canvas.print_band();
    let pt = Point { x: at.0, y: at.1 };
    if !rect.contains(pt) || !band.contains(pt) {
        return None;
    }
    screen_to_photo_clamped(app, at)
}

/// Maps window DIP coordinates `(x, y)` to normalized whole-photo `[x, y]`,
/// clamping to the visible cropped photograph edges (used while dragging a pin).
fn screen_to_photo_clamped(app: &NegsApp, at: (f64, f64)) -> Option<[f64; 2]> {
    let rect = app.canvas.last_image_rect;
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return None;
    }
    let turned = turned_photo_size(app)?;
    let orientation = app.model.state.orientation();
    let crop = app.model.shown_crop();
    let mut u = ((at.0 - rect.x) / rect.width).clamp(0.0, 1.0);
    let mut v = ((at.1 - rect.y) / rect.height).clamp(0.0, 1.0);
    if app.canvas.upside_down {
        (u, v) = (1.0 - u, 1.0 - v);
    }
    let p = crop::unshown_anywhere(orientation, &crop, turned, [u, v]);
    Some([p.x.clamp(0.0, 1.0), p.y.clamp(0.0, 1.0)])
}

/// Samples the currently displayed photograph at normalized whole-photo `pos`.
pub fn sample_at(app: &NegsApp, pos: [f64; 2]) -> Option<SampledColor> {
    let src = current_source(app)?;
    let patch_size = patch(&app.model.prefs);
    let output_space = app.model.preview_space();
    if src.already_cropped {
        // Trial stand-ins are already cropped by the engine (unturned): convert
        // whole-photo `pos` into shown `[u, v]` using the full photo's crop, then
        // un-orient into the cropped trial picture.
        let turned_full = turned_photo_size(app)?;
        let full_crop = app.model.shown_crop();
        let [u, v] = crop::shown_point(src.orientation, &full_crop, turned_full, Point { x: pos[0], y: pos[1] });
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
            return None;
        }
        let trial_pt = src.orientation.unshown(Point { x: u, y: v });
        return sampler::sample_picture(
            &src.picture,
            src.orientation,
            &CropSettings::default(),
            &VignetteParams::default(),
            output_space,
            [trial_pt.x, trial_pt.y],
            patch_size,
        );
    }
    sampler::sample_picture(
        &src.picture,
        src.orientation,
        &src.crop,
        &src.vignette,
        output_space,
        pos,
        patch_size,
    )
}

/// Screen radius (in DIPs) corresponding to half of the active averaging patch.
fn patch_radius_dips(app: &NegsApp) -> f32 {
    let Some(src) = current_source(app) else {
        return MIN_HOVER_RING_RADIUS;
    };
    let rect = app.canvas.last_image_rect;
    if rect.width <= 0.0 || rect.height <= 0.0 {
        return MIN_HOVER_RING_RADIUS;
    }
    let (ow, _oh) = oriented_cropped_dimensions(
        src.picture.width,
        src.picture.height,
        src.orientation,
        &src.crop,
    );
    let dips_per_px = rect.width / ow.max(1) as f64;
    let r = (patch(&app.model.prefs).side() as f64 * 0.5) * dips_per_px;
    (r as f32).clamp(MIN_HOVER_RING_RADIUS, 72.0)
}

/// Returns the pin id (`1..=4`) under window DIP point `at`, if any.
pub fn pin_at(app: &NegsApp, at: (f64, f64)) -> Option<u8> {
    let band = app.canvas.print_band();
    if !band.contains(Point { x: at.0, y: at.1 }) {
        return None;
    }
    let mut best: Option<(u8, f64)> = None;
    for pin in app.sampler.pins.pins() {
        let Some((sx, sy)) = photo_to_screen(app, pin.pos) else {
            continue;
        };
        let d = (at.0 - sx).hypot(at.1 - sy);
        if d <= PIN_HIT_RADIUS && best.is_none_or(|(_, bd)| d < bd) {
            best = Some((pin.id, d));
        }
    }
    best.map(|(id, _)| id)
}

/// Returns a cached 1×1 colour-managed `RenderImage` for a sampled colour swatch.
///
/// Painted as an image rather than `Hsla` so macOS Display P3 swatches bypass
/// GPUI's sRGB→P3 shader and preserve out-of-sRGB colours.
fn swatch_image(color: SampledColor, app: &NegsApp) -> Arc<RenderImage> {
    let bgra = color_manage_linear_to_bgra(
        color.proxy_linear,
        color.wide,
        app.canvas.display_profile.transform.as_deref(),
    );
    static CACHE: OnceLock<Mutex<HashMap<[u8; 4], Arc<RenderImage>>>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(Mutex::default).lock().unwrap_or_else(|e| e.into_inner());
    if let Some(img) = cache.get(&bgra) {
        return img.clone();
    }
    if cache.len() >= 64 {
        for (_, old) in cache.drain() {
            crate::thumbs::release(old);
        }
    }
    let img = bgra_to_render_image(bgra.repeat((SWATCH_PIXELS * SWATCH_PIXELS) as usize), SWATCH_PIXELS, SWATCH_PIXELS);
    cache.insert(bgra, img.clone());
    img
}

// MARK: Pointer interactions

/// Handles a left mouse press on the canvas. Returns true if consumed by the sampler.
pub fn mouse_down(app: &mut NegsApp, event: &MouseDownEvent, cx: &mut Context<NegsApp>) -> bool {
    if !can_sample(app) {
        return false;
    }
    let at = (f32::from(event.position.x) as f64, f32::from(event.position.y) as f64);

    // Space + drag pans while Sample is active and zoomed in.
    if app.sampler.active && app.sampler.space {
        if !app.canvas.fit {
            app.canvas.dragging_pan = Some((event.position, app.canvas.pan));
        }
        cx.notify();
        return true;
    }

    // Drag an existing pin (works even after putting Sample down).
    if let Some(id) = pin_at(app, at) {
        app.sampler.dragging_pin = Some(id);
        app.sampler.hot_pin = Some(id);
        cx.notify();
        return true;
    }

    if !app.sampler.active {
        return false;
    }

    let Some(pos) = screen_to_photo(app, at) else {
        return false;
    };
    if let Some(id) = app.sampler.pins.add(pos) {
        app.sampler.dragging_pin = Some(id);
        app.sampler.hot_pin = Some(id);
        app.sampler.hover = Some(pos);
        app.sampler.hover_screen = Some(at);
        cx.notify();
    }
    true
}

/// Handles a right click on the canvas: removes a pin directly under the cursor.
pub fn right_down(app: &mut NegsApp, event: &MouseDownEvent, cx: &mut Context<NegsApp>) -> bool {
    if !can_sample(app) {
        return false;
    }
    let at = (f32::from(event.position.x) as f64, f32::from(event.position.y) as f64);
    let Some(id) = pin_at(app, at) else {
        return false;
    };
    app.sampler.pins.remove(id);
    if app.sampler.dragging_pin == Some(id) {
        app.sampler.dragging_pin = None;
    }
    if app.sampler.hot_pin == Some(id) {
        app.sampler.hot_pin = None;
    }
    cx.notify();
    true
}

/// Handles mouse motion anywhere in the window while dragging a pin, or over
/// the canvas for live hover readout and pin hit highlighting.
/// Returns true if an active pin drag consumed the event.
pub fn drag_move(app: &mut NegsApp, event: &MouseMoveEvent, cx: &mut Context<NegsApp>) -> bool {
    let Some(id) = app.sampler.dragging_pin else {
        return false;
    };
    if event.pressed_button != Some(MouseButton::Left) {
        app.sampler.dragging_pin = None;
        cx.notify();
        return false;
    }
    let at = (f32::from(event.position.x) as f64, f32::from(event.position.y) as f64);
    if let Some(pos) = screen_to_photo_clamped(app, at) {
        app.sampler.pins.move_pin(id, pos);
        app.sampler.hover = Some(pos);
        app.sampler.hover_screen = photo_to_screen(app, pos);
        cx.notify();
    }
    true
}

/// Updates hover readout and hot pin highlight on canvas mouse move.
pub fn hover_move(app: &mut NegsApp, event: &MouseMoveEvent, cx: &mut Context<NegsApp>) {
    if !can_sample(app) || (!app.sampler.active && app.sampler.pins.is_empty()) {
        return;
    }
    if app.sampler.dragging_pin.is_some() {
        return;
    }
    let at = (f32::from(event.position.x) as f64, f32::from(event.position.y) as f64);
    let hot = pin_at(app, at);
    let (hover, hover_screen) = if app.sampler.active && !app.sampler.space {
        match screen_to_photo(app, at) {
            Some(pos) => (Some(pos), Some(at)),
            None => (None, None),
        }
    } else {
        (None, None)
    };
    if (hot, hover, hover_screen) != (app.sampler.hot_pin, app.sampler.hover, app.sampler.hover_screen) {
        app.sampler.hot_pin = hot;
        app.sampler.hover = hover;
        app.sampler.hover_screen = hover_screen;
        cx.notify();
    }
}

/// Ends any active pin drag on mouse up.
pub fn mouse_up(app: &mut NegsApp, cx: &mut Context<NegsApp>) -> bool {
    if app.sampler.dragging_pin.take().is_some() {
        cx.notify();
        return true;
    }
    false
}

/// Clears live hover readout when the pointer leaves the canvas.
pub fn hover_leave(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if app.sampler.dragging_pin.is_some() {
        return;
    }
    if app.sampler.hover.is_some() || app.sampler.hover_screen.is_some() || app.sampler.hot_pin.is_some() {
        app.sampler.hover = None;
        app.sampler.hover_screen = None;
        app.sampler.hot_pin = None;
        cx.notify();
    }
}

// MARK: Canvas overlay painting (pins + hover patch ring)

struct PinDraw {
    id: u8,
    x: f32,
    y: f32,
    active: bool,
}

/// Canvas overlay drawing placed pins (`1`–`4`) and the live hover patch ring.
/// Reads `NegsApp` inside the paint closure so pin positions stay 0-frame locked
/// to `canvas.last_image_rect` during smooth zoom and pan.
pub fn overlay(app: &NegsApp, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !can_sample(app) || (!app.sampler.active && app.sampler.pins.is_empty()) {
        return None;
    }
    let entity = cx.entity().clone();

    Some(
        canvas(
            |_b, _w, _cx| {},
            move |_bounds: Bounds<Pixels>, (), window: &mut Window, cx| {
                let app = entity.read(cx);
                if !can_sample(app) || (!app.sampler.active && app.sampler.pins.is_empty()) {
                    return;
                }
                let band = app.canvas.print_band();
                let pins: Vec<PinDraw> = app
                    .sampler
                    .pins
                    .pins()
                    .iter()
                    .filter_map(|pin| {
                        let (sx, sy) = photo_to_screen(app, pin.pos)?;
                        let active = app.sampler.dragging_pin == Some(pin.id)
                            || app.sampler.hot_pin == Some(pin.id);
                        Some(PinDraw {
                            id: pin.id,
                            x: sx as f32,
                            y: sy as f32,
                            active,
                        })
                    })
                    .collect();

                let hover_ring = (app.sampler.active
                    && app.sampler.dragging_pin.is_none()
                    && !app.sampler.space)
                    .then_some(app.sampler.hover_screen)
                    .flatten()
                    .map(|(x, y)| (x as f32, y as f32, patch_radius_dips(app)));

                if pins.is_empty() && hover_ring.is_none() {
                    return;
                }

                let accent = app.theme.accent;
                let label_font = app.theme.ui_font(FontWeight::SEMIBOLD);

                let clip = print::bounds(band);
                window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                    // Live hover patch ring
                    if let Some((hx, hy, radius)) = hover_ring {
                        paint_circle_outline(
                            window,
                            hx,
                            hy,
                            radius,
                            1.15,
                            gpui::white().opacity(0.82),
                        );
                        paint_dot(window, hx, hy, 1.5, gpui::white().opacity(0.92));
                    }

                    // Placed numbered pins (1–4)
                    for pin in &pins {
                        let ring_color = if pin.active {
                            accent
                        } else {
                            gpui::white().opacity(0.94)
                        };
                        // Crosshair ticks outside the ring
                        let inner = PIN_RING_RADIUS + 1.5;
                        let outer = PIN_RING_RADIUS + 4.5;
                        paint_crosshair_ticks(window, pin.x, pin.y, inner, outer, ring_color);
                        paint_circle_outline(window, pin.x, pin.y, PIN_RING_RADIUS, 1.3, ring_color);
                        paint_dot(window, pin.x, pin.y, 1.25, ring_color);

                        // Number badge tucked neatly top-right of the crosshair
                        let badge_size = 15.0f32;
                        let mut bx = pin.x + PIN_RING_RADIUS + 3.0;
                        let mut by = pin.y - PIN_RING_RADIUS - badge_size - 1.0;
                        let band_right = (band.x + band.width) as f32 - badge_size - 4.0;
                        let band_top = band.y as f32 + 4.0;
                        if bx > band_right {
                            bx = pin.x - PIN_RING_RADIUS - badge_size - 3.0;
                        }
                        if by < band_top {
                            by = pin.y + PIN_RING_RADIUS + 3.0;
                        }
                        let badge_bounds = Bounds {
                            origin: point(px(bx), px(by)),
                            size: size(px(badge_size), px(badge_size)),
                        };
                        let bg = gpui::black().opacity(0.76);
                        let border = if pin.active {
                            accent
                        } else {
                            gpui::white().opacity(0.42)
                        };
                        window.paint_quad(gpui::quad(
                            badge_bounds,
                            Corners::all(px(badge_size * 0.5)),
                            bg,
                            Edges::all(px(1.0)),
                            border,
                            gpui::BorderStyle::Solid,
                        ));
                        let text = pin.id.to_string();
                        let run = TextRun {
                            len: text.len(),
                            font: label_font.clone(),
                            color: gpui::white().opacity(0.95),
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        };
                        let shaped = window.text_system().shape_line(
                            SharedString::from(text),
                            px(9.5),
                            &[run],
                            None,
                        );
                        let tw = f32::from(shaped.width);
                        let th = f32::from(shaped.ascent + shaped.descent);
                        let tx = bx + (badge_size - tw) * 0.5;
                        let ty = by + (badge_size - th) * 0.5 - 0.5;
                        let _ = shaped.paint(point(px(tx), px(ty)), px(th), gpui::TextAlign::Left, None, window, cx);
                    }
                });
            },
        )
        .absolute()
        .inset_0()
        .into_any_element(),
    )
}

fn circle_points(cx: f32, cy: f32, radius: f32, steps: usize) -> Vec<(f32, f32)> {
    (0..steps)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / steps as f32;
            (cx + radius * a.cos(), cy + radius * a.sin())
        })
        .collect()
}

fn paint_circle_outline(
    window: &mut Window,
    cx: f32,
    cy: f32,
    radius: f32,
    width: f32,
    color: Hsla,
) {
    let steps = ((std::f32::consts::TAU * radius / 2.5).ceil() as usize).clamp(24, 96);
    let pts = circle_points(cx, cy, radius, steps);
    for (w, c) in [(width + 1.8, gpui::black().opacity(0.55)), (width, color)] {
        let mut path = PathBuilder::stroke(px(w));
        path.move_to(point(px(pts[0].0), px(pts[0].1)));
        for &(x, y) in &pts[1..] {
            path.line_to(point(px(x), px(y)));
        }
        path.close();
        if let Ok(built) = path.build() {
            window.paint_path(built, c);
        }
    }
}

fn paint_crosshair_ticks(
    window: &mut Window,
    cx: f32,
    cy: f32,
    inner: f32,
    outer: f32,
    color: Hsla,
) {
    let segs = [
        ((cx - outer, cy), (cx - inner, cy)),
        ((cx + inner, cy), (cx + outer, cy)),
        ((cx, cy - outer), (cx, cy - inner)),
        ((cx, cy + inner), (cx, cy + outer)),
    ];
    for (w, c) in [(2.6f32, gpui::black().opacity(0.55)), (1.1, color)] {
        let mut path = PathBuilder::stroke(px(w));
        for ((x0, y0), (x1, y1)) in segs {
            path.move_to(point(px(x0), px(y0)));
            path.line_to(point(px(x1), px(y1)));
        }
        if let Ok(built) = path.build() {
            window.paint_path(built, c);
        }
    }
}

fn paint_dot(window: &mut Window, cx: f32, cy: f32, radius: f32, color: Hsla) {
    let outer = radius + 0.9;
    window.paint_quad(fill(
        Bounds {
            origin: point(px(cx - outer), px(cy - outer)),
            size: size(px(outer * 2.0), px(outer * 2.0)),
        },
        gpui::black().opacity(0.55),
    ));
    window.paint_quad(fill(
        Bounds {
            origin: point(px(cx - radius), px(cy - radius)),
            size: size(px(radius * 2.0), px(radius * 2.0)),
        },
        color,
    ));
}

// MARK: Floating readout card & upward menu

/// Perceptually muted hue-bar colour along CIE LCh `15°–95°`
/// (`t = 0.0` magenta-red, `0.375..=0.625` skin band `45°–65°`, `1.0` yellow-green).
fn skin_bar_rgb(t: f32) -> [f32; 3] {
    const STOPS: [(f32, [f32; 3]); 7] = [
        (0.0000, [0.788, 0.361, 0.478]), // 15° magenta-red
        (0.2500, [0.820, 0.427, 0.392]), // 35° red-pink
        (0.3750, [0.824, 0.510, 0.416]), // 45° rosy skin edge
        (0.5000, [0.831, 0.584, 0.451]), // 55° skin centre
        (0.6250, [0.812, 0.647, 0.451]), // 65° golden skin edge
        (0.8125, [0.769, 0.710, 0.416]), // 80° ochre yellow
        (1.0000, [0.612, 0.722, 0.424]), // 95° yellow-green
    ];
    let t = t.clamp(0.0, 1.0);
    for w in STOPS.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let u = ((t - t0) / (t1 - t0)).clamp(0.0, 1.0);
            return [
                c0[0] + (c1[0] - c0[0]) * u,
                c0[1] + (c1[1] - c0[1]) * u,
                c0[2] + (c1[2] - c0[2]) * u,
            ];
        }
    }
    STOPS[STOPS.len() - 1].1
}

/// Compact horizontal skin-tone hue indicator (`48 × 12` DIPs) showing where
/// the sampled CIE LCh hue sits relative to the `45°–65°` human skin band
/// (left = red/magenta, centre bracket = skin band, right = yellow/green).
fn render_skin_bar(
    id: SharedString,
    reading: Option<SkinToneReading>,
    theme: &crate::theme_gpui::GpuiTheme,
) -> AnyElement {
    let tip_text = match reading {
        Some(r) => r.tooltip(),
        None => "Skin-tone hue band (CIE LCh 45°–65°)".to_string(),
    };
    let dark = theme.tokens.dark;
    let panel = theme.panel;
    let track = theme.track;
    let dim = theme.dim;
    let label = theme.label;
    let paper = theme.paper;

    div()
        .id(id)
        .w(px(48.0))
        .h(px(12.0))
        .flex_shrink_0()
        .tooltip(crate::tooltip::tip(tip_text, theme))
        .child(
            canvas(
                |_b, _w, _cx| {},
                move |bounds: Bounds<Pixels>, (), window: &mut Window, _cx| {
                    let x = f32::from(bounds.origin.x);
                    let y = f32::from(bounds.origin.y);
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    let x0 = x + 3.0;
                    let track_w = (w - 6.0).max(1.0);
                    let x1 = x0 + track_w;
                    let cy = y + h * 0.5;
                    let bar_h = 4.0f32;
                    let bar_y = cy - bar_h * 0.5;

                    let active = reading.is_some_and(|r| r.bar_pos.is_some());
                    let in_band = reading.is_some_and(|r| r.zone == SkinToneZone::InBand);
                    let (band_start, band_end) = SKIN_BAND_BAR_RANGE;

                    // Subtle track backing so the bar stays legible on all 6 themes.
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(px(x0), px(bar_y)),
                            size: size(px(track_w), px(bar_h)),
                        },
                        track.opacity(if active { 0.45 } else { 0.30 }),
                    ));

                    // Smooth muted hue gradient from 15° (magenta-red) to 95° (yellow-green).
                    const STEPS: usize = 21;
                    let step_w = track_w / STEPS as f32;
                    for i in 0..STEPS {
                        let t = (i as f32 + 0.5) / STEPS as f32;
                        let inside_band = t >= band_start && t <= band_end;
                        let alpha = match (active, in_band, inside_band, dark) {
                            (_, true, true, true) => 0.80,
                            (_, true, true, false) => 0.86,
                            (true, _, true, true) => 0.48,
                            (true, _, true, false) => 0.56,
                            (true, _, false, true) => 0.36,
                            (true, _, false, false) => 0.44,
                            (false, _, true, true) => 0.28,
                            (false, _, true, false) => 0.34,
                            (false, _, false, true) => 0.18,
                            (false, _, false, false) => 0.24,
                        };
                        let [r, g, b] = skin_bar_rgb(t);
                        let col = Hsla::from(Rgba { r, g, b, a: alpha });
                        let sx = x0 + i as f32 * step_w;
                        // Overlap by 0.25 px so subpixel rounding never leaves hairline seams.
                        let sw = if i + 1 == STEPS { x1 - sx } else { step_w + 0.25 };
                        window.paint_quad(fill(
                            Bounds {
                                origin: point(px(sx), px(bar_y)),
                                size: size(px(sw.max(0.5)), px(bar_h)),
                            },
                            col,
                        ));
                    }

                    // Target skin-tone band boundary ticks (45° and 65°) + faint 55° centre tick.
                    let bx0 = x0 + band_start * track_w;
                    let bx1 = x0 + band_end * track_w;
                    let bmid = x0 + 0.5 * track_w;
                    let tick_color = if in_band {
                        label.opacity(0.90)
                    } else if active {
                        dim.opacity(0.65)
                    } else {
                        dim.opacity(0.38)
                    };
                    for tx in [bx0, bx1] {
                        window.paint_quad(fill(
                            Bounds {
                                origin: point(px(tx - 0.5), px(cy - 4.0)),
                                size: size(px(1.0), px(8.0)),
                            },
                            tick_color,
                        ));
                    }
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(px(bmid - 0.5), px(cy - 3.0)),
                            size: size(px(1.0), px(6.0)),
                        },
                        dim.opacity(if active { 0.30 } else { 0.20 }),
                    ));

                    // Sampled hue needle (or clamped edge chevron when 40° < |Δh°| <= 90°).
                    let Some(r) = reading else {
                        return;
                    };
                    let Some(pos) = r.bar_pos else {
                        return;
                    };
                    if r.clamped {
                        let left_edge = pos <= 0.5;
                        let tip_x = if left_edge { x0 - 1.5 } else { x1 + 1.5 };
                        let arm_x = if left_edge { tip_x + 3.0 } else { tip_x - 3.0 };
                        for (sw, col) in [(2.6f32, panel.opacity(0.90)), (1.35, paper)] {
                            let mut path = PathBuilder::stroke(px(sw));
                            path.move_to(point(px(arm_x), px(cy - 3.0)));
                            path.line_to(point(px(tip_x), px(cy)));
                            path.line_to(point(px(arm_x), px(cy + 3.0)));
                            if let Ok(built) = path.build() {
                                window.paint_path(built, col);
                            }
                        }
                    } else {
                        let nx = x0 + pos * track_w;
                        // Subtle panel-coloured halo so the needle pops cleanly on every theme.
                        window.paint_quad(gpui::quad(
                            Bounds {
                                origin: point(px(nx - 1.7), px(cy - 5.4)),
                                size: size(px(3.4), px(10.8)),
                            },
                            Corners::all(px(1.5)),
                            panel.opacity(0.88),
                            Edges::default(),
                            gpui::transparent_black(),
                            gpui::BorderStyle::Solid,
                        ));
                        window.paint_quad(gpui::quad(
                            Bounds {
                                origin: point(px(nx - 0.9), px(cy - 4.5)),
                                size: size(px(1.8), px(9.0)),
                            },
                            Corners::all(px(0.9)),
                            paper,
                            Edges::default(),
                            gpui::transparent_black(),
                            gpui::BorderStyle::Solid,
                        ));
                    }
                },
            )
            .w_full()
            .h_full(),
        )
        .into_any_element()
}

/// The sampled colour's Ansel Adams zone: its numeral on the zone's own grey.
fn render_zone_tile(id: SharedString, sampled: Option<SampledColor>, theme: &crate::theme_gpui::GpuiTheme) -> AnyElement {
    let tile = div()
        .id(id)
        .w(px(27.0))
        .h(px(15.0))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(2.5))
        .border_1()
        .border_color(theme.track)
        .font(theme.ui_font(FontWeight::SEMIBOLD))
        .text_size(px(10.0))
        .line_height(px(13.0));
    let Some(color) = sampled else {
        return tile.text_color(theme.dim).child("—").into_any_element();
    };
    let zone = color.zone();
    let v = zone.grey();
    let tip = format!("Zone {}: {} (L {:.1})", zone.numeral(), zone.description(), color.lab[0]);
    tile.bg(Rgba { r: v, g: v, b: v, a: 1.0 })
        .text_color(if zone.dark_ink() { gpui::black() } else { gpui::white() })
        .tooltip(crate::tooltip::tip(tip, theme))
        .child(zone.numeral())
        .into_any_element()
}

fn short_space_tag(space: &str) -> Option<&'static str> {
    match space {
        "sRGB" => None,
        "Display P3" => Some("P3"),
        "Adobe RGB (1998)" => Some("Adobe RGB"),
        "ProPhoto RGB" => Some("ProPhoto"),
        _ => None,
    }
}

/// Compact floating readout card anchored bottom-right directly above the
/// status bar (`Sample ⌄`). Visible whenever `Sample` is active or at least
/// one pin exists; non-blocking outside the card so inspector sliders remain
/// freely interactive.
pub fn render_card(app: &NegsApp, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    let exporting_or_batch = app.model.exporting
        || app.model.batch.as_ref().is_some_and(|b| b.running);
    if exporting_or_batch
        || !can_sample(app)
        || (!app.sampler.active && app.sampler.pins.is_empty())
    {
        return None;
    }

    let theme = &app.theme;
    let fmt = format(&app.model.prefs);
    let patch_sz = patch(&app.model.prefs);
    let show_skin = skin_indicator(&app.model.prefs);
    let show_zones = zones(&app.model.prefs);
    let ui_font = theme.ui_font(FontWeight::NORMAL);
    let ui_med = theme.ui_font(FontWeight::MEDIUM);
    let (hint_font, hint_size) = theme.serif_spec(13.0, 400.0, true);
    let hover_paper = theme.paper;
    let dim = theme.dim;
    let label = theme.label;
    let paper = theme.paper;
    let track = theme.track;
    let line = theme.line;

    // Channel value column width tuned per format so digits never jump.
    let val_w: f32 = match fmt {
        SampleFormat::Rgb => 26.0,
        SampleFormat::RgbPercent => 32.0,
        SampleFormat::Lab => 38.0,
        SampleFormat::Lch => 32.0,
        SampleFormat::Hsl => 32.0,
    };

    let space_tag = match fmt {
        SampleFormat::Rgb | SampleFormat::RgbPercent | SampleFormat::Hsl => {
            short_space_tag(app.model.preview_space())
        }
        SampleFormat::Lab | SampleFormat::Lch => None,
    };

    let pins = app.sampler.pins.pins();
    let hover_sample = if app.sampler.active {
        app.sampler.hover.and_then(|pos| sample_at(app, pos))
    } else {
        None
    };

    let render_channels = |sampled: Option<SampledColor>| {
        let triples: [(&'static str, String); 3] = match sampled {
            Some(c) => c.channels(fmt),
            None => match fmt {
                SampleFormat::Rgb | SampleFormat::RgbPercent => {
                    [("R", "—".into()), ("G", "—".into()), ("B", "—".into())]
                }
                SampleFormat::Lab => [("L", "—".into()), ("a", "—".into()), ("b", "—".into())],
                SampleFormat::Lch => [("L", "—".into()), ("C", "—".into()), ("h", "—".into())],
                SampleFormat::Hsl => [("H", "—".into()), ("S", "—".into()), ("L", "—".into())],
            },
        };
        div()
            .flex()
            .items_center()
            .gap(px(9.0))
            .children(triples.into_iter().map(|(ch, val)| {
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(3.0))
                    .child(
                        div()
                            .font(ui_font.clone())
                            .text_size(px(10.5))
                            .text_color(dim)
                            .child(ch),
                    )
                    .child(
                        div()
                            .w(px(val_w))
                            .text_right()
                            .font(ui_font.clone())
                            .text_size(px(11.5))
                            .text_color(if sampled.is_some() { paper } else { dim })
                            .child(val),
                    )
            }))
    };

    let render_swatch = |sampled: Option<SampledColor>| {
        let mut box_el = div()
            .w(px(12.0))
            .h(px(12.0))
            .rounded(px(2.5))
            .border_1()
            .border_color(track)
            .overflow_hidden()
            .flex_shrink_0();
        if let Some(c) = sampled {
            let img = swatch_image(c, app);
            box_el = box_el.child(
                canvas(
                    |_b, _w, _cx| {},
                    move |bounds: Bounds<Pixels>, (), window, _cx| {
                        let _ = window.paint_image(bounds, bounds, Corners::all(px(1.5)), img.clone(), 0, false);
                    },
                )
                .size_full(),
            );
        }
        box_el
    };

    let caret = canvas(
        |_b, _w, _cx| {},
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let cx_p = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
            let cy_p = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
            let mut b = PathBuilder::stroke(px(1.1));
            b.move_to(point(px(cx_p - 2.6), px(cy_p - 1.2)));
            b.line_to(point(px(cx_p), px(cy_p + 1.4)));
            b.line_to(point(px(cx_p + 2.6), px(cy_p - 1.2)));
            if let Ok(path) = b.build() {
                window.paint_path(path, dim);
            }
        },
    )
    .w(px(9.0))
    .h(px(10.0));

    let mut body = div().flex().flex_col().px(px(10.0)).py(px(6.0)).gap(px(5.0));

    for pin in pins {
        let id = pin.id;
        let sampled = sample_at(app, pin.pos);
        body = body.child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(render_swatch(sampled))
                .child(
                    div()
                        .w(px(11.0))
                        .font(ui_med.clone())
                        .text_size(px(10.5))
                        .text_color(dim)
                        .child(id.to_string()),
                )
                .child(render_channels(sampled))
                .when(show_zones, |el| {
                    el.child(render_zone_tile(
                        SharedString::from(format!("sample-zone-pin-{id}")),
                        sampled,
                        theme,
                    ))
                })
                .when(show_skin, |el| {
                    el.child(render_skin_bar(
                        SharedString::from(format!("sample-skin-pin-{id}")),
                        sampled.map(|c| c.skin_tone()),
                        theme,
                    ))
                })
                .child(
                    div()
                        .id(SharedString::from(format!("sample-remove-{id}")))
                        .w(px(14.0))
                        .h(px(14.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .font(ui_font.clone())
                        .text_size(px(12.0))
                        .text_color(dim)
                        .hover(move |s| s.text_color(hover_paper))
                        .on_click(cx.listener(move |this, _, _w, cx| {
                            this.sampler.pins.remove(id);
                            cx.notify();
                        }))
                        .child("×"),
                ),
        );
    }

    if app.sampler.active {
        if let Some(live) = hover_sample {
            if !pins.is_empty() {
                body = body.child(div().my(px(1.0)).w_full().h(px(1.0)).bg(line));
            }
            body = body.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .child(render_swatch(Some(live)))
                    .child(
                        div()
                            .w(px(11.0))
                            .font(ui_font.clone())
                            .text_size(px(11.0))
                            .text_color(dim)
                            .child("+"),
                    )
                    .child(render_channels(Some(live)))
                    .when(show_zones, |el| {
                        el.child(render_zone_tile(SharedString::from("sample-zone-live"), Some(live), theme))
                    })
                    .when(show_skin, |el| {
                        el.child(render_skin_bar(
                            SharedString::from("sample-skin-live"),
                            Some(live.skin_tone()),
                            theme,
                        ))
                    })
                    .child(div().w(px(14.0))),
            );
        } else if pins.is_empty() {
            body = body.child(
                div()
                    .py(px(1.0))
                    .font(hint_font)
                    .text_size(px(hint_size))
                    .text_color(dim)
                    .child("Hover to read, click to pin"),
            );
        }
    }

    let right_offset = 18.0 + app.canvas.cover_inset as f32;

    Some(
        div()
            .id("sample-readout-card")
            .absolute()
            .bottom(px(STATUS_HEIGHT + 8.0))
            .right(px(right_offset))
            .min_w(px(210.0))
            .rounded(px(6.0))
            .bg(theme.panel)
            .border_1()
            .border_color(track)
            .shadow_md()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            // Header: Format ⌄ [space]  ···  patch  Clear
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .border_b_1()
                    .border_color(line)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.0))
                            .child(
                                div()
                                    .id("sample-card-format")
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .cursor_pointer()
                                    .font(ui_med.clone())
                                    .text_size(px(11.0))
                                    .text_color(label)
                                    .hover(move |s| s.text_color(hover_paper))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _event, _w, cx| {
                                            cx.stop_propagation();
                                            this.original_menu_open = false;
                                            this.sampler.menu_open = !this.sampler.menu_open;
                                            cx.notify();
                                        }),
                                    )
                                    .child(fmt.short_title())
                                    .child(caret),
                            )
                            .when_some(space_tag, |el, tag| {
                                el.child(
                                    div()
                                        .font(ui_font.clone())
                                        .text_size(px(10.0))
                                        .text_color(dim)
                                        .child(tag),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("sample-card-patch")
                                    .cursor_pointer()
                                    .font(ui_font.clone())
                                    .text_size(px(10.5))
                                    .text_color(dim)
                                    .hover(move |s| s.text_color(label))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _event, _w, cx| {
                                            cx.stop_propagation();
                                            this.original_menu_open = false;
                                            this.sampler.menu_open = !this.sampler.menu_open;
                                            cx.notify();
                                        }),
                                    )
                                    .child(patch_sz.title()),
                            )
                            .when(!pins.is_empty(), |el| {
                                el.child(
                                    div()
                                        .id("sample-card-clear")
                                        .cursor_pointer()
                                        .font(ui_font.clone())
                                        .text_size(px(10.5))
                                        .text_color(dim)
                                        .hover(move |s| s.text_color(hover_paper))
                                        .on_click(cx.listener(|this, _, _w, cx| {
                                            this.sampler.pins.clear();
                                            cx.notify();
                                        }))
                                        .child("Clear"),
                                )
                            }),
                    ),
            )
            .child(body)
            .into_any_element(),
    )
}

/// Upward-opening `Sample ⌄` menu anchored over the bottom-right of the canvas
/// column directly above the status bar, matching `status::render_original_menu`.
pub fn render_menu(app: &NegsApp, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !app.sampler.menu_open || app.model.source.is_none() || app.model.comparison().is_some() {
        return None;
    }
    let theme = &app.theme;
    let active_fmt = format(&app.model.prefs);
    let active_patch = patch(&app.model.prefs);
    let show_skin = skin_indicator(&app.model.prefs);
    let show_zones = zones(&app.model.prefs);
    let has_pins = !app.sampler.pins.is_empty();
    let (item_font, item_size) = theme.serif_spec(14.5, 400.0, true);
    let check_font = theme.ui_font(FontWeight::MEDIUM);
    let hover_bg = theme.subtle_hover;
    let paper = theme.paper;
    let label = theme.label;

    Some(
        div()
            .id("sample-menu-backdrop")
            .absolute()
            .inset_0()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _event, _window, cx| {
                    cx.stop_propagation();
                    this.sampler.menu_open = false;
                    cx.notify();
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _event, _window, cx| {
                    cx.stop_propagation();
                    this.sampler.menu_open = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .id("sample-menu-popover")
                    .absolute()
                    .bottom(px(STATUS_HEIGHT + 4.0))
                    .right(px(164.0))
                    .min_w(px(188.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.track)
                    .shadow_md()
                    .flex()
                    .flex_col()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    // Format choices
                    .children(SampleFormat::ALL.into_iter().enumerate().map(|(i, f)| {
                        let checked = f == active_fmt;
                        div()
                            .id(SharedString::from(format!("sample-fmt-{i}")))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(12.0))
                            .py(px(5.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.sampler.menu_open = false;
                                set_format(this, f);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(12.0))
                                    .font(check_font.clone())
                                    .text_size(px(11.0))
                                    .text_color(paper)
                                    .child(if checked { "✓" } else { "" }),
                            )
                            .child(
                                div()
                                    .font(item_font.clone())
                                    .text_size(px(item_size))
                                    .text_color(if checked { paper } else { label })
                                    .child(f.menu_title()),
                            )
                    }))
                    // Patch size section
                    .child(div().my(px(4.0)).w_full().h(px(1.0)).bg(theme.line))
                    .children(PatchSize::ALL.into_iter().enumerate().map(|(i, p)| {
                        let checked = p == active_patch;
                        div()
                            .id(SharedString::from(format!("sample-patch-{i}")))
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(12.0))
                            .py(px(5.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.sampler.menu_open = false;
                                set_patch(this, p);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(12.0))
                                    .font(check_font.clone())
                                    .text_size(px(11.0))
                                    .text_color(paper)
                                    .child(if checked { "✓" } else { "" }),
                            )
                            .child(
                                div()
                                    .font(item_font.clone())
                                    .text_size(px(item_size))
                                    .text_color(if checked { paper } else { label })
                                    .child(format!("{} patch", p.title())),
                            )
                    }))
                    // Skin-tone hue indicator toggle
                    .child(div().my(px(4.0)).w_full().h(px(1.0)).bg(theme.line))
                    .child(
                        div()
                            .id("sample-menu-skin-indicator")
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(12.0))
                            .py(px(5.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.sampler.menu_open = false;
                                set_skin_indicator(this, !show_skin);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(12.0))
                                    .font(check_font.clone())
                                    .text_size(px(11.0))
                                    .text_color(paper)
                                    .child(if show_skin { "✓" } else { "" }),
                            )
                            .child(
                                div()
                                    .font(item_font.clone())
                                    .text_size(px(item_size))
                                    .text_color(if show_skin { paper } else { label })
                                    .child("Skin-tone indicator"),
                            ),
                    )
                    // Ansel Adams zone tile toggle
                    .child(
                        div()
                            .id("sample-menu-zones")
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .px(px(12.0))
                            .py(px(5.0))
                            .cursor_pointer()
                            .hover(move |s| s.bg(hover_bg))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.sampler.menu_open = false;
                                set_zones(this, !show_zones);
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .w(px(12.0))
                                    .font(check_font.clone())
                                    .text_size(px(11.0))
                                    .text_color(paper)
                                    .child(if show_zones { "✓" } else { "" }),
                            )
                            .child(
                                div()
                                    .font(item_font.clone())
                                    .text_size(px(item_size))
                                    .text_color(if show_zones { paper } else { label })
                                    .child("Zones"),
                            ),
                    )
                    // Clear pins action (when any pins exist)
                    .when(has_pins, |el| {
                        el.child(div().my(px(4.0)).w_full().h(px(1.0)).bg(theme.line))
                            .child(
                                div()
                                    .id("sample-menu-clear")
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(hover_bg))
                                    .on_click(cx.listener(|this, _, _window, cx| {
                                        this.sampler.menu_open = false;
                                        this.sampler.pins.clear();
                                        cx.notify();
                                    }))
                                    .child(div().w(px(12.0)))
                                    .child(
                                        div()
                                            .font(item_font.clone())
                                            .text_size(px(item_size))
                                            .text_color(label)
                                            .child("Clear Pins"),
                                    ),
                            )
                    }),
            )
            .into_any_element(),
    )
}
