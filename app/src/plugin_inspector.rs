//! Declarative Inspector UI for external developer plugins (`Develop` tab).
//!
//! Renders `PluginSection` / `PluginControl` (`Slider`, `Choice`, `Toggle`)
//! using Negs' editorial darkroom visual language (`InkSlider`, serif values,
//! grease-pencil edit dots, gutter resets, and choice popovers).

use std::collections::HashMap;

use gpui::{
    AnyElement, Bounds, Context, Corners, Edges, FontWeight, MouseButton, MouseDownEvent,
    MouseMoveEvent, Pixels, SharedString, Window, canvas, div, fill, point, prelude::*, px, quad,
    size,
};
use negs_app::edits::{self, Tab};
use negs_app::inspector_view::InspectorView;
use negs_app::json;
use negs_app::plugin::{PluginCatalog, PluginControl};
use serde_json::Value;

use crate::NegsApp;
use crate::inspector::{TAB_ROW_HEIGHT, render_tab_word};
use crate::theme_gpui::{GpuiTheme, scale};
use crate::widgets::controls::{
    GUTTER, ROW_HEIGHT, SECTION_HEAD_HEIGHT, render_edit_dot, render_gutter_reset,
    render_row_value, tracked_section_title,
};
use crate::widgets::slider::{SLIDER_LABEL_WIDTH, SLIDER_VALUE_WIDTH, TrackDrag};

#[derive(Clone, Debug)]
pub struct PluginSliderDrag {
    pub key: String,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub track: TrackDrag,
    pub last_value: Option<f64>,
}

#[derive(Clone, Debug)]
pub struct OpenPluginChoice {
    pub key: String,
    pub anchor_y: f32,
}

#[derive(Default)]
pub struct PluginInspectorState {
    pub active_drag: Option<PluginSliderDrag>,
    pub hovered_slider: Option<String>,
    pub slider_bounds: HashMap<String, Bounds<Pixels>>,
    pub open_choice: Option<OpenPluginChoice>,
}

impl PluginInspectorState {
    pub fn close_popovers(&mut self) {
        self.open_choice = None;
    }

    pub fn has_active_drag(&self) -> bool {
        self.active_drag.is_some()
    }

    pub fn set_track_bounds(&mut self, key: String, bounds: Bounds<Pixels>) {
        if let Some(drag) = self.active_drag.as_mut()
            && drag.key == key
        {
            drag.track.set_track(f32::from(bounds.origin.x), f32::from(bounds.size.width));
        }
        self.slider_bounds.insert(key, bounds);
    }
}

fn snap_value(fraction: f32, min: f64, max: f64, step: f64) -> f64 {
    let raw = min + (fraction.clamp(0.0, 1.0) as f64) * (max - min);
    let snapped = if step > 0.0 {
        ((raw - min) / step).round() * step + min
    } else {
        raw
    };
    let clamped = snapped.clamp(min, max);
    // Clean up floating-point noise like `-0.0` or `0.30000000000000004`.
    let rounded = (clamped * 10_000.0).round() / 10_000.0;
    if rounded == 0.0 { 0.0 } else { rounded }
}

fn format_slider_value(value: f64, min: f64, step: f64, unit: &str) -> String {
    let decimals = if step >= 1.0 {
        0
    } else if step >= 0.1 {
        1
    } else {
        2
    };
    let mut text = format!("{value:.decimals$}");
    if decimals > 0 {
        text = text.trim_end_matches('0').trim_end_matches('.').to_string();
    }
    if text == "-0" {
        text = "0".into();
    }
    if min < 0.0 && value > 0.0 && text != "0" {
        text = format!("+{text}");
    }
    if unit.is_empty() {
        text
    } else {
        format!("{text}{unit}")
    }
}

pub fn handle_mouse_move(
    app: &mut NegsApp,
    event: &MouseMoveEvent,
    cx: &mut Context<NegsApp>,
) -> bool {
    let Some(drag) = app.inspector.plugin.active_drag.as_mut() else {
        return false;
    };
    if let Some((just_started, frac)) = drag.track.move_to(f32::from(event.position.x)) {
        let val = snap_value(frac, drag.min, drag.max, drag.step);
        if drag.last_value != Some(val) {
            drag.last_value = Some(val);
            let key = drag.key.clone();
            if just_started {
                app.model.begin_interaction();
            }
            app.model.set_developer_param(&key, json::num(val));
            app.after_model_update(cx);
            cx.notify();
        }
    }
    true
}

pub fn handle_mouse_up(app: &mut NegsApp, cx: &mut Context<NegsApp>) -> bool {
    let Some(drag) = app.inspector.plugin.active_drag.take() else {
        return false;
    };
    if drag.last_value.is_some() {
        app.model.end_interaction("Adjust Setting");
        app.after_model_update(cx);
        cx.notify();
    }
    true
}

/// Renders the `Develop | Output` tab bar for an active external developer plugin.
pub fn render_external_tab_bar(
    app: &NegsApp,
    view: &InspectorView,
    theme: &GpuiTheme,
    window: &Window,
    cx: &mut Context<NegsApp>,
) -> AnyElement {
    let is_output = view.tab == Tab::Output;
    let count_font = theme.ui_font(FontWeight::SEMIBOLD);
    let place = app.inspector.tab_bar_place.clone();
    let dev_count = app
        .model
        .active_developer()
        .zip(app.model.active_plugin_catalog())
        .map(|(dev, cat)| cat.modified_count(&dev.params))
        .unwrap_or(0);
    let output_count = edits::count(Tab::Output, &app.model.inspector_facts());

    let tab_item = |id: &'static str, title: &'static str, tab: Tab, active: bool, count: usize| {
        div()
            .flex()
            .items_start()
            .child(
                div()
                    .id(id)
                    .cursor_pointer()
                    .active(|s| s.opacity(0.62))
                    .on_click(cx.listener(move |this, _, _window, cx| {
                        this.inspector.close_popovers();
                        this.model.prefs.inspector_tab = tab.title().into();
                        this.model.prefs.save();
                        cx.notify();
                    }))
                    .child(render_tab_word(title, active, theme, window)),
            )
            .when(count > 0, |el| {
                el.child(
                    div()
                        .flex()
                        .items_center()
                        .pt(px(1.0))
                        .child(div().pl(px(5.0)).pr(px(3.0)).child(render_edit_dot(theme)))
                        .child(
                            div()
                                .font(count_font.clone())
                                .text_size(px(scale::TAB_COUNT))
                                .text_color(theme.label)
                                .child(count.to_string()),
                        ),
                )
            })
    };

    div()
        .relative()
        .child(canvas(move |b, _, _| place.set(Some(b)), |_, _, _, _| {}).absolute().inset_0())
        .flex()
        .items_start()
        .justify_between()
        .w_full()
        .h(px(TAB_ROW_HEIGHT))
        .px(px(GUTTER))
        .pt(px(12.0))
        .border_t_1()
        .border_b_1()
        .border_color(theme.line)
        .child(
            div()
                .flex()
                .items_start()
                .gap(px(20.0))
                .child(tab_item("insp-ext-tab-develop", "Develop", Tab::Prep, !is_output, dev_count))
                .child(tab_item("insp-ext-tab-output", "Output", Tab::Output, is_output, output_count)),
        )
        .when(dev_count > 0 && !is_output, |d| {
            d.child(
                div()
                    .id("insp-ext-reset-all")
                    .pt(px(2.0))
                    .font(theme.ui_font(FontWeight::NORMAL))
                    .text_size(px(11.5))
                    .text_color(theme.dim)
                    .cursor_pointer()
                    .hover(|s| s.text_color(theme.paper))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _event: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            this.model.reset_developer_params();
                            this.after_model_update(cx);
                            cx.notify();
                        }),
                    )
                    .child("Reset"),
            )
        })
        .into_any_element()
}

/// Renders all declarative controls from the active plugin's catalog.
pub fn render_external_develop_rows(
    app: &NegsApp,
    theme: &GpuiTheme,
    window: &Window,
    cx: &mut Context<NegsApp>,
) -> Vec<AnyElement> {
    let Some(dev) = app.model.active_developer() else {
        return Vec::new();
    };
    let Some(catalog) = app.model.active_plugin_catalog() else {
        let (font, size) = theme.serif_spec(14.0, 400.0, true);
        let msg = app
            .model
            .plugins
            .catalog_error(&dev.plugin)
            .map(|e| format!("Could not load plugin: {e}"))
            .unwrap_or_else(|| "Loading developer controls…".into());
        return vec![
            div()
                .w_full()
                .px(px(GUTTER))
                .pt(px(16.0))
                .font(font)
                .text_size(px(size))
                .line_height(px(20.0))
                .text_color(theme.dim)
                .child(msg)
                .into_any_element(),
        ];
    };

    let mut out = Vec::new();
    for (si, section) in catalog.controls.iter().enumerate() {
        let visible_controls: Vec<&PluginControl> = section
            .controls
            .iter()
            .filter(|c| catalog.control_visible(c, &dev.params))
            .collect();
        if visible_controls.is_empty() {
            continue;
        }
        let prior_rule = (si > 0).then(|| {
            div()
                .w_full()
                .pt(px(9.0))
                .child(div().w_full().h(px(1.0)).bg(theme.line))
        });
        out.push(
            div()
                .w_full()
                .flex()
                .flex_col()
                .when_some(prior_rule, |el, r| el.child(r))
                .child(
                    div()
                        .w_full()
                        .h(px(SECTION_HEAD_HEIGHT))
                        .pt(px(8.0))
                        .px(px(GUTTER))
                        .flex()
                        .items_center()
                        .child(tracked_section_title(section.title.clone(), false, theme, window)),
                )
                .into_any_element(),
        );
        for control in visible_controls {
            out.push(render_control(app, catalog, control, &dev.params, theme, window, cx));
        }
    }
    if !out.is_empty() {
        out.push(
            div()
                .w_full()
                .pt(px(9.0))
                .child(div().w_full().h(px(1.0)).bg(theme.line))
                .into_any_element(),
        );
    }
    out
}

fn render_control(
    app: &NegsApp,
    catalog: &PluginCatalog,
    control: &PluginControl,
    params: &Value,
    theme: &GpuiTheme,
    window: &Window,
    cx: &mut Context<NegsApp>,
) -> AnyElement {
    let key = control.key().to_string();
    let modified = catalog.is_modified(params, &key);
    let current = catalog.value(params, &key);
    match control {
        PluginControl::Slider { title, min, max, step, default, unit, .. } => {
            render_plugin_slider(app, key, title, *min, *max, *step, *default, unit, json::number(&current), modified, theme, window, cx)
        }
        PluginControl::Choice { title, options, .. } => {
            let current_val = json::string(&current);
            let display = options
                .iter()
                .find(|o| o.value == current_val)
                .map(|o| o.title.clone())
                .unwrap_or_else(|| current_val.to_string());
            render_plugin_choice(key, title, display, modified, theme, window, cx)
        }
        PluginControl::Toggle { title, .. } => {
            let on = json::boolean(&current);
            render_plugin_toggle(key, title, on, modified, theme, window, cx)
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_plugin_slider(
    app: &NegsApp,
    key: String,
    title: &str,
    min: f64,
    max: f64,
    step: f64,
    default: f64,
    unit: &str,
    value: f64,
    modified: bool,
    theme: &GpuiTheme,
    window: &Window,
    cx: &mut Context<NegsApp>,
) -> AnyElement {
    let span = (max - min).max(1e-9);
    let frac = ((value - min) / span).clamp(0.0, 1.0) as f32;
    let default_frac = ((default - min) / span).clamp(0.0, 1.0) as f32;
    let dragging = app
        .inspector
        .plugin
        .active_drag
        .as_ref()
        .is_some_and(|d| d.key == key);
    let hovered = app.inspector.plugin.hovered_slider.as_deref() == Some(key.as_str());

    let label_color = if modified || hovered || dragging {
        theme.paper
    } else {
        theme.label
    };
    let (val_font, val_size) = theme.serif_spec(14.5, if modified { 700.0 } else { 400.0 }, false);
    let val_color = if modified || hovered || dragging {
        theme.paper
    } else {
        theme.dim
    };
    let formatted = format_slider_value(value, min, step, unit);

    let key_hover = key.clone();
    let key_reset = key.clone();
    let key_gutter = key.clone();
    let key_down = key.clone();
    let key_bounds = key.clone();

    let track_color = theme.track;
    let dim_color = theme.dim;
    let accent_color = theme.accent;
    let panel_color = theme.panel;
    let paper_color = theme.paper;
    let label_ink = theme.label;
    let plain = theme.tokens.plain;
    let inset: f32 = if plain { 7.5 } else { 5.0 };

    let track_el = div()
        .id(SharedString::from(format!("ext-slider-track-{key}")))
        .relative()
        .flex_1()
        .h(px(ROW_HEIGHT))
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                cx.stop_propagation();
                this.inspector.close_popovers();
                if event.click_count >= 2 {
                    this.model.reset_developer_param(&key_down);
                    this.after_model_update(cx);
                    cx.notify();
                    return;
                }
                let Some(bounds) = this.inspector.plugin.slider_bounds.get(&key_down).copied() else {
                    return;
                };
                let left = f32::from(bounds.origin.x) + inset;
                let width = (f32::from(bounds.size.width) - 2.0 * inset).max(1.0);
                let press_x = f32::from(event.position.x);
                let track = TrackDrag::press(left, width, frac, press_x);
                let mut drag = PluginSliderDrag {
                    key: key_down.clone(),
                    min,
                    max,
                    step,
                    track,
                    last_value: None,
                };
                if drag.track.moved {
                    let v = snap_value(drag.track.fraction_for_x(press_x), min, max, step);
                    drag.last_value = Some(v);
                    this.model.begin_interaction();
                    this.model.set_developer_param(&key_down, json::num(v));
                    this.after_model_update(cx);
                }
                this.inspector.plugin.active_drag = Some(drag);
                cx.notify();
            }),
        )
        .child(
            canvas(
                move |bounds, _window, cx| {
                    // Track bounds stored via handle? We update on paint below through entity.
                    let _ = (bounds, cx);
                },
                move |bounds: Bounds<Pixels>, (), window, _cx| {
                    let x0 = f32::from(bounds.origin.x) + inset;
                    let w = (f32::from(bounds.size.width) - 2.0 * inset).max(1.0);
                    let cy = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
                    let tick_x = x0 + default_frac * w;
                    let knob_x = x0 + frac * w;

                    // Base hairline track.
                    let th = if plain { 3.0 } else { 1.0 };
                    window.paint_quad(fill(
                        Bounds {
                            origin: point(px(x0), px(cy - th * 0.5)),
                            size: size(px(w), px(th)),
                        },
                        track_color,
                    ));
                    // Neutral tick.
                    if !plain {
                        window.paint_quad(fill(
                            Bounds {
                                origin: point(px(tick_x - 0.5), px(cy - 4.5)),
                                size: size(px(1.0), px(9.0)),
                            },
                            dim_color,
                        ));
                    }
                    // Accent fill when modified.
                    if modified {
                        let a = tick_x.min(knob_x);
                        let b = tick_x.max(knob_x);
                        let fh = if plain { 3.0 } else { 2.0 };
                        window.paint_quad(fill(
                            Bounds {
                                origin: point(px(a), px(cy - fh * 0.5)),
                                size: size(px((b - a).max(1.0)), px(fh)),
                            },
                            accent_color,
                        ));
                    }
                    // Knob.
                    let r = if plain {
                        7.0
                    } else if hovered || dragging {
                        5.4
                    } else {
                        4.5
                    };
                    let knob_bounds = Bounds {
                        origin: point(px(knob_x - r), px(cy - r)),
                        size: size(px(r * 2.0), px(r * 2.0)),
                    };
                    let (bg, border, bw) = if plain {
                        (if dragging { label_ink } else { paper_color }, track_color, 1.0)
                    } else if dragging {
                        (paper_color, paper_color, 0.0)
                    } else if modified {
                        (accent_color, accent_color, 0.0)
                    } else {
                        (panel_color, if hovered { paper_color } else { label_ink }, 1.5)
                    };
                    window.paint_quad(quad(
                        knob_bounds,
                        Corners::all(px(r)),
                        bg,
                        Edges::all(px(bw)),
                        border,
                        gpui::BorderStyle::Solid,
                    ));
                },
            )
            .w_full()
            .h_full(),
        );

    // Record track bounds on layout so mouse-down maps window X cleanly.
    let entity = cx.entity().clone();
    let bounds_tracker = canvas(
        move |bounds, _window, cx| {
            entity.update(cx, |this, _| {
                this.inspector.plugin.set_track_bounds(key_bounds.clone(), bounds);
            });
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0();

    div()
        .id(SharedString::from(format!("ext-slider-row-{key}")))
        .relative()
        .w_full()
        .h(px(ROW_HEIGHT))
        .px(px(GUTTER))
        .flex()
        .items_center()
        .gap(px(8.0))
        .on_hover(cx.listener(move |this, inside: &bool, _w, cx| {
            if *inside {
                this.inspector.plugin.hovered_slider = Some(key_hover.clone());
            } else if this.inspector.plugin.hovered_slider.as_deref() == Some(key_hover.as_str()) {
                this.inspector.plugin.hovered_slider = None;
            }
            cx.notify();
        }))
        .child(
            div()
                .id(SharedString::from(format!("ext-slider-label-{key}")))
                .w(px(SLIDER_LABEL_WIDTH))
                .flex_shrink_0()
                .font(theme.ui_font(FontWeight::NORMAL))
                .text_size(px(12.0))
                .text_color(label_color)
                .truncate()
                .when(modified, |d| d.cursor_pointer())
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                        if event.click_count >= 2 {
                            cx.stop_propagation();
                            this.model.reset_developer_param(&key_reset);
                            this.after_model_update(cx);
                            cx.notify();
                        }
                    }),
                )
                .child(title.to_string()),
        )
        .child(div().relative().flex_1().h_full().child(bounds_tracker).child(track_el))
        .child(
            div()
                .w(px(SLIDER_VALUE_WIDTH))
                .flex_shrink_0()
                .flex()
                .justify_end()
                .child(render_row_value(formatted, (val_font, val_size), val_color, modified, theme, window)),
        )
        .when(modified, |d| {
            d.child(render_gutter_reset(
                SharedString::from(format!("ext-slider-reset-{key}")),
                Some("Reset to default".into()),
                theme,
                cx,
                move |this, _window, cx| {
                    this.model.reset_developer_param(&key_gutter);
                    this.after_model_update(cx);
                    cx.notify();
                },
            ))
        })
        .into_any_element()
}

fn render_plugin_choice(
    key: String,
    title: &str,
    display: String,
    modified: bool,
    theme: &GpuiTheme,
    window: &Window,
    cx: &mut Context<NegsApp>,
) -> AnyElement {
    let (val_font, val_size) = theme.serif_spec(14.5, if modified { 700.0 } else { 400.0 }, false);
    let key_open = key.clone();
    let key_reset = key.clone();
    let dim = theme.dim;

    div()
        .id(SharedString::from(format!("ext-choice-row-{key}")))
        .relative()
        .w_full()
        .h(px(ROW_HEIGHT))
        .px(px(GUTTER))
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .child(
            div()
                .font(theme.ui_font(FontWeight::NORMAL))
                .text_size(px(12.0))
                .text_color(if modified { theme.paper } else { theme.label })
                .child(title.to_string()),
        )
        .child(
            div()
                .id(SharedString::from(format!("ext-choice-btn-{key}")))
                .flex()
                .items_center()
                .gap(px(6.0))
                .cursor_pointer()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                        let same = this
                            .inspector
                            .plugin
                            .open_choice
                            .as_ref()
                            .is_some_and(|c| c.key == key_open);
                        this.inspector.close_popovers();
                        if !same {
                            this.inspector.plugin.open_choice = Some(OpenPluginChoice {
                                key: key_open.clone(),
                                anchor_y: f32::from(event.position.y),
                            });
                        }
                        cx.notify();
                    }),
                )
                .child(render_row_value(
                    display,
                    (val_font, val_size),
                    if modified { theme.paper } else { theme.label },
                    modified,
                    theme,
                    window,
                ))
                .child(
                    div()
                        .font(theme.ui_font(FontWeight::NORMAL))
                        .text_size(px(10.0))
                        .text_color(dim)
                        .child("▾"),
                ),
        )
        .when(modified, |d| {
            d.child(render_gutter_reset(
                SharedString::from(format!("ext-choice-reset-{key}")),
                Some("Reset to default".into()),
                theme,
                cx,
                move |this, _window, cx| {
                    this.model.reset_developer_param(&key_reset);
                    this.after_model_update(cx);
                    cx.notify();
                },
            ))
        })
        .into_any_element()
}

fn render_plugin_toggle(
    key: String,
    title: &str,
    on: bool,
    modified: bool,
    theme: &GpuiTheme,
    window: &Window,
    cx: &mut Context<NegsApp>,
) -> AnyElement {
    let key_click = key.clone();
    let accent = theme.accent;
    let dim = theme.dim;
    let (val_font, val_size) = theme.serif_spec(14.5, if modified { 700.0 } else { 400.0 }, false);

    div()
        .id(SharedString::from(format!("ext-toggle-row-{key}")))
        .w_full()
        .h(px(ROW_HEIGHT))
        .px(px(GUTTER))
        .flex()
        .items_center()
        .justify_between()
        .cursor_pointer()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _event: &MouseDownEvent, _window, cx| {
                cx.stop_propagation();
                this.inspector.close_popovers();
                this.model.set_developer_param(&key_click, Value::Bool(!on));
                this.after_model_update(cx);
                cx.notify();
            }),
        )
        .child(
            div()
                .font(theme.ui_font(FontWeight::NORMAL))
                .text_size(px(12.0))
                .text_color(if modified { theme.paper } else { theme.label })
                .child(title.to_string()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(render_row_value(
                    if on { "On" } else { "Off" },
                    (val_font, val_size),
                    if on || modified { theme.paper } else { theme.dim },
                    modified,
                    theme,
                    window,
                ))
                .child(
                    div()
                        .w(px(10.0))
                        .h(px(10.0))
                        .rounded_full()
                        .when(on, |d| d.bg(accent))
                        .when(!on, |d| d.border_1().border_color(dim)),
                ),
        )
        .into_any_element()
}

/// Renders the dropdown popover for an open external developer choice control.
pub fn render_external_choice_popover(
    app: &NegsApp,
    open: &OpenPluginChoice,
    theme: &GpuiTheme,
    cx: &mut Context<NegsApp>,
) -> Option<AnyElement> {
    let dev = app.model.active_developer()?;
    let catalog = app.model.active_plugin_catalog()?;
    let PluginControl::Choice { options, .. } = catalog.control(&open.key)? else {
        return None;
    };
    let current = catalog.value(&dev.params, &open.key);
    let current_val = json::string(&current).to_string();
    let key = open.key.clone();
    let top = (open.anchor_y - 24.0).clamp(60.0, 520.0);

    Some(
        div()
            .id("ext-choice-popover")
            .absolute()
            .right(px(GUTTER))
            .top(px(top))
            .min_w(px(180.0))
            .max_h(px(280.0))
            .overflow_y_scroll()
            .py(px(5.0))
            .rounded(px(8.0))
            .bg(theme.canvas)
            .border_1()
            .border_color(theme.track)
            .shadow_md()
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(options.iter().enumerate().map(|(i, opt)| {
                let selected = opt.value == current_val;
                let k = key.clone();
                let v = opt.value.clone();
                div()
                    .id(SharedString::from(format!("ext-choice-opt-{i}")))
                    .px(px(12.0))
                    .py(px(6.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .cursor_pointer()
                    .font(theme.ui_font(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL }))
                    .text_size(px(12.5))
                    .text_color(if selected { theme.paper } else { theme.label })
                    .hover(|s| s.bg(theme.panel).text_color(theme.paper))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _event: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            this.inspector.plugin.open_choice = None;
                            this.model.set_developer_param(&k, Value::String(v.clone()));
                            this.after_model_update(cx);
                            cx.notify();
                        }),
                    )
                    .child(opt.title.clone())
                    .when(selected, |d| d.child(render_edit_dot(theme)))
            }))
            .into_any_element(),
    )
}
