//! Rendered-grain loupe UI (`View → Grain Loupe` or `Shift+G`):
//! - Magnifies the **actual rendered pixels** (`2×` / `4×` / `8×`, nearest-neighbor)
//!   or isolates their 5×5 high-pass `Residual` on neutral grey.
//! - Reports real measured grain metrics: luma RMS %, chroma RMS %, lag-1
//!   autocorrelation, R/G residual correlation, and µm/px pitch.
//! - Paints its objective reticle directly in **window coordinates** (matching
//!   `sampler_view.rs`), masked to the print band.
//! - No always-visible status-bar button; toggled from `View → Grain Loupe`
//!   or `Shift+G`.

use std::sync::Arc;

use gpui::{
    AnyElement, Bounds, ContentMask, Context, CursorStyle, FontWeight, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, PathBuilder, Pixels, RenderImage, Styled, Window, canvas, div,
    img, point, prelude::*, px,
};
use negs_app::sampler::{
    self,
    grain_loupe::{self, LoupeMode, LoupeOutput, LoupeZoom},
};

use crate::NegsApp;
use crate::color_display::{bgra_to_render_image, oriented_cropped_dimensions};
use crate::print;
use crate::sampler_view;
use crate::status::STATUS_HEIGHT;

/// Loupe display dimension in logical DIPs.
const VIEW_PX: u32 = 220;

#[derive(Clone, PartialEq, Eq)]
struct CacheKey {
    picture_id: u64,
    zoom: LoupeZoom,
    mode: LoupeMode,
    qx: i32,
    qy: i32,
}

/// Transient per-window rendered-grain loupe state.
pub struct LoupeState {
    pub active: bool,
    pub zoom: LoupeZoom,
    pub mode: LoupeMode,
    pub pin: Option<[f64; 2]>,
    pub hover: Option<[f64; 2]>,
    cached_key: Option<CacheKey>,
    cached_image: Option<Arc<RenderImage>>,
    cached_stats: Option<LoupeOutput>,
}

impl Default for LoupeState {
    fn default() -> Self {
        Self {
            active: false,
            zoom: LoupeZoom::X4,
            mode: LoupeMode::Rendered,
            pin: None,
            hover: None,
            cached_key: None,
            cached_image: None,
            cached_stats: None,
        }
    }
}

impl LoupeState {
    pub fn clear_for_photo(&mut self, keep_active: bool) {
        self.pin = None;
        self.hover = None;
        self.cached_key = None;
        self.cached_image = None;
        self.cached_stats = None;
        if !keep_active {
            self.active = false;
        }
    }

    pub fn deactivate(&mut self) {
        self.active = false;
        self.hover = None;
    }
}

pub fn toggle(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if !sampler_view::can_sample(app) && !app.loupe.active {
        return;
    }
    app.loupe.active = !app.loupe.active;
    if app.loupe.active {
        app.sampler.deactivate();
        app.original_menu_open = false;
        if app.loupe.pin.is_none() {
            app.loupe.pin = Some([0.5, 0.5]);
        }
    } else {
        app.loupe.hover = None;
    }
    cx.notify();
}

pub fn cursor(app: &NegsApp) -> Option<CursorStyle> {
    (app.loupe.active && sampler_view::can_sample(app)).then_some(CursorStyle::Crosshair)
}

pub fn mouse_down(app: &mut NegsApp, event: &MouseDownEvent, cx: &mut Context<NegsApp>) -> bool {
    if !app.loupe.active || !sampler_view::can_sample(app) || event.button != MouseButton::Left {
        return false;
    }
    let at = (f64::from(event.position.x), f64::from(event.position.y));
    let Some(pos) = sampler_view::screen_to_photo(app, at) else {
        return false;
    };
    app.loupe.pin = Some(pos);
    cx.notify();
    true
}

pub fn right_down(app: &mut NegsApp, _event: &MouseDownEvent, cx: &mut Context<NegsApp>) -> bool {
    if !app.loupe.active || app.loupe.pin.is_none() {
        return false;
    }
    app.loupe.pin = None;
    cx.notify();
    true
}

pub fn hover_move(app: &mut NegsApp, event: &MouseMoveEvent, cx: &mut Context<NegsApp>) {
    if !app.loupe.active || !sampler_view::can_sample(app) {
        return;
    }
    let at = (f64::from(event.position.x), f64::from(event.position.y));
    let pos = sampler_view::screen_to_photo(app, at);
    if pos != app.loupe.hover {
        app.loupe.hover = pos;
        cx.notify();
    }
}

pub fn hover_leave(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if app.loupe.hover.is_some() {
        app.loupe.hover = None;
        cx.notify();
    }
}

fn reticle_radius_dips(app: &NegsApp, zoom: LoupeZoom) -> f32 {
    let rect = app.canvas.last_image_rect;
    let src = app.model.image.as_ref().or(app.model.placeholder.as_ref());
    if let Some(pic) = src
        && rect.width > 0.0
        && pic.width > 0
    {
        let (ow, _oh) = oriented_cropped_dimensions(
            pic.width,
            pic.height,
            app.model.state.orientation(),
            &app.model.shown_crop(),
        );
        let screen_px_per_photo_px = rect.width / ow.max(1) as f64;
        let half_window = VIEW_PX as f64 / zoom.factor() as f64 / 2.0;
        return (half_window * screen_px_per_photo_px).clamp(8.0, 48.0) as f32;
    }
    14.0
}

/// Paints the circular loupe objective reticle directly in **window coordinates**
/// (matching `sampler_view::overlay`), masked to the print band.
pub fn overlay(app: &NegsApp, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !app.loupe.active || !sampler_view::can_sample(app) {
        return None;
    }
    let pos = app.loupe.hover.or(app.loupe.pin)?;
    let _ = sampler_view::photo_to_screen(app, pos)?;
    let entity = cx.entity().clone();

    Some(
        canvas(
            |_b, _w, _cx| {},
            move |_bounds: Bounds<Pixels>, (), window: &mut Window, cx| {
                let app = entity.read(cx);
                if !app.loupe.active || !sampler_view::can_sample(app) {
                    return;
                }
                let Some(pos) = app.loupe.hover.or(app.loupe.pin) else {
                    return;
                };
                let Some((sx, sy)) = sampler_view::photo_to_screen(app, pos) else {
                    return;
                };
                let cx_w = sx as f32;
                let cy_w = sy as f32;
                let r = reticle_radius_dips(app, app.loupe.zoom);
                let accent = app.theme.accent;
                let dark = gpui::black().opacity(0.62);
                let clip = print::bounds(app.canvas.print_band());

                window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                    let segs = 32;
                    for (stroke_w, col) in [(3.0f32, dark), (1.4f32, accent)] {
                        let mut ring = PathBuilder::stroke(px(stroke_w));
                        for i in 0..=segs {
                            let a = (i as f32 / segs as f32) * std::f32::consts::TAU;
                            let pt = point(px(cx_w + a.cos() * r), px(cy_w + a.sin() * r));
                            if i == 0 {
                                ring.move_to(pt);
                            } else {
                                ring.line_to(pt);
                            }
                        }
                        if let Ok(path) = ring.build() {
                            window.paint_path(path, col);
                        }
                    }

                    let tick_out = r + 5.0;
                    let tick_in = (r - 3.0).max(2.0);
                    for (stroke_w, col) in [(2.6f32, dark), (1.1f32, accent)] {
                        let mut ticks = PathBuilder::stroke(px(stroke_w));
                        for (dx, dy) in [(1.0f32, 0.0f32), (-1.0, 0.0), (0.0, 1.0), (0.0, -1.0)] {
                            ticks.move_to(point(px(cx_w + dx * tick_in), px(cy_w + dy * tick_in)));
                            ticks.line_to(point(px(cx_w + dx * tick_out), px(cy_w + dy * tick_out)));
                        }
                        if let Ok(path) = ticks.build() {
                            window.paint_path(path, col);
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

fn ensure_image(app: &mut NegsApp) -> Option<(Arc<RenderImage>, LoupeOutput)> {
    let pos = app.loupe.hover.or(app.loupe.pin).unwrap_or([0.5, 0.5]);
    let src = sampler_view::loupe_source(app)?;
    let (ow, oh) = oriented_cropped_dimensions(
        src.picture.width,
        src.picture.height,
        src.orientation,
        &src.crop,
    );
    let qx = (pos[0] * ow.max(1) as f64).round() as i32;
    let qy = (pos[1] * oh.max(1) as f64).round() as i32;
    let key = CacheKey {
        picture_id: src.picture.id,
        zoom: app.loupe.zoom,
        mode: app.loupe.mode,
        qx,
        qy,
    };

    if app.loupe.cached_key.as_ref() != Some(&key) {
        let patch_side = grain_loupe::required_patch_side(VIEW_PX, app.loupe.zoom);
        let patch = sampler::sample_loupe_patch(
            &src.picture,
            src.orientation,
            &src.crop,
            &src.vignette,
            pos,
            patch_side,
        )?;
        let fmt_mm = negs_app::json::get(&app.model.state.params, "camera.film_format_mm")
            .as_f64()
            .unwrap_or(36.0);
        let long_px = src.picture.width.max(src.picture.height).max(1) as f64;
        let pixel_pitch_um = (fmt_mm * 1000.0 / long_px) as f32;
        let out = grain_loupe::render_loupe(&patch, app.loupe.zoom, app.loupe.mode, VIEW_PX, pixel_pitch_um);
        let render_img = bgra_to_render_image(out.bgra.clone(), out.width, out.height);
        app.loupe.cached_key = Some(key);
        app.loupe.cached_image = Some(render_img);
        app.loupe.cached_stats = Some(out);
    }

    Some((app.loupe.cached_image.clone()?, app.loupe.cached_stats.clone()?))
}

/// Floating darkroom Grain Loupe card anchored above the status bar.
pub fn render_card(app: &mut NegsApp, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if !app.loupe.active || !sampler_view::can_sample(app) {
        return None;
    }
    let (render_img, out) = ensure_image(app)?;
    let theme = app.theme.clone();
    let ui_font = theme.ui_font(FontWeight::NORMAL);
    let ui_semi = theme.ui_font(FontWeight::SEMIBOLD);
    let zoom = app.loupe.zoom;
    let mode = app.loupe.mode;

    let zoom_row = LoupeZoom::ALL.into_iter().fold(
        div().flex().items_center().gap(px(4.0)),
        |row, z| {
            let active = z == zoom;
            let bg = if active { theme.accent } else { theme.subtle_active };
            let fg = if active { theme.on_fill } else { theme.dim };
            row.child(
                div()
                    .flex_1()
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .bg(bg)
                    .text_color(fg)
                    .text_size(px(11.0))
                    .font(ui_semi.clone())
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _w, cx| {
                            this.loupe.zoom = z;
                            this.loupe.cached_key = None;
                            cx.notify();
                        }),
                    )
                    .child(z.label()),
            )
        },
    );

    let mode_row = LoupeMode::ALL.into_iter().fold(
        div().flex().items_center().gap(px(4.0)),
        |row, m| {
            let active = m == mode;
            let bg = if active { theme.accent } else { theme.subtle_active };
            let fg = if active { theme.on_fill } else { theme.dim };
            row.child(
                div()
                    .flex_1()
                    .h(px(22.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.0))
                    .bg(bg)
                    .text_color(fg)
                    .text_size(px(11.0))
                    .font(ui_semi.clone())
                    .cursor_pointer()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _w, cx| {
                            this.loupe.mode = m;
                            this.loupe.cached_key = None;
                            cx.notify();
                        }),
                    )
                    .child(m.label()),
            )
        },
    );

    let stats_line = format!(
        "RMS {:.2}% · C {:.2}% · r₁ {:+.2} · RG {:+.2} · {:.1} µm/px",
        out.luma_rms_pct,
        out.chroma_rms_pct,
        out.lag1_acf,
        out.rg_corr,
        out.pixel_pitch_um,
    );

    Some(
        div()
            .id("grain-loupe-card")
            .absolute()
            .left(px(12.0))
            .bottom(px(STATUS_HEIGHT + 10.0))
            .w(px(240.0))
            .p(px(10.0))
            .rounded(px(10.0))
            .bg(theme.panel.opacity(0.95))
            .border_1()
            .border_color(theme.line)
            .flex()
            .flex_col()
            .gap(px(8.0))
            .on_mouse_down(MouseButton::Left, |_, _w, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(12.0))
                            .font(ui_semi.clone())
                            .text_color(theme.paper)
                            .child("Grain Loupe"),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .text_color(theme.dim)
                            .cursor_pointer()
                            .px(px(4.0))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _, _w, cx| {
                                    this.loupe.deactivate();
                                    cx.notify();
                                }),
                            )
                            .child("×"),
                    ),
            )
            .child(
                div()
                    .relative()
                    .w(px(VIEW_PX as f32))
                    .h(px(VIEW_PX as f32))
                    .rounded(px(6.0))
                    .overflow_hidden()
                    .border_1()
                    .border_color(theme.line)
                    .child(img(render_img).size_full()),
            )
            .child(zoom_row)
            .child(mode_row)
            .child(
                div()
                    .text_size(px(10.0))
                    .font(ui_font)
                    .text_color(theme.dim)
                    .child(stats_line),
            )
            .into_any_element(),
    )
}
