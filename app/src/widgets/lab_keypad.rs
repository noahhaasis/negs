//! SP-3000-inspired minilab operator keypad (`−C/−M/−Y`, `+C/+M/+Y`,
//! `−3D/−D/N/+D/+3D`, `COLOR KEY CANCEL`) and Soft ↔ Hard tone steppers,
//! styled natively from Negs' `GpuiTheme` tokens.

use gpui::{
    AnyElement, ClickEvent, Context, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use negs_app::inspector_view::RowView;
use negs_app::theme::{DISABLED_OPACITY, mix};

use crate::theme_gpui::{GpuiTheme, hex, scale};
use crate::widgets::controls::{GUTTER, ROW_HEIGHT, render_gutter_reset, render_row_value};
use crate::widgets::slider::{SLIDER_LABEL_WIDTH, SLIDER_VALUE_WIDTH};

/// Side padding of a readout channel or its Reset, for the hover fill. The
/// readout reaches out by it, so the letters themselves sit on the gutter.
const READOUT_PAD: f32 = 4.0;
/// A readout channel's width: room for `M +10`, so the others stay put.
const READOUT_CHANNEL: f32 = 46.0;

/// Live values of the four lab operator keys in clicks.
#[derive(Clone, Copy, Debug, Default)]
pub struct LabKeyValues {
    pub c: f64,
    pub m: f64,
    pub y: f64,
    pub d: f64,
}

impl LabKeyValues {
    pub fn any_color(&self) -> bool {
        self.c.abs() > 1e-4 || self.m.abs() > 1e-4 || self.y.abs() > 1e-4
    }
    pub fn any_nonzero(&self) -> bool {
        self.any_color() || self.d.abs() > 1e-4
    }
}

fn format_clicks(v: f64) -> String {
    if v.abs() < 1e-4 {
        "0".into()
    } else if (v - v.round()).abs() < 0.05 {
        format!("{:+.0}", v.round())
    } else {
        format!("{:+.1}", v)
    }
}

/// Renders the theme-matched minilab operator keypad (`Kind::LabKeypad`).
///
/// Button press indices match `negs_app::inspector_view::command::dispatch`:
/// - `0..=2`: `−C`, `−M`, `−Y` (`12..=14` for Shift-click ±3)
/// - `3..=5`: `+C`, `+M`, `+Y` (`15..=17` for Shift-click ±3)
/// - `6..=10`: `−3D`, `−D`, `N`, `+D`, `+3D`
/// - `11`: `COLOR KEY CANCEL`
#[allow(clippy::too_many_arguments)]
pub fn render_lab_keypad<V: 'static>(
    row_id: usize,
    row: &RowView,
    values: LabKeyValues,
    theme: &GpuiTheme,
    cx: &Context<V>,
    on_press: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + Clone + 'static,
    on_reset_key: impl Fn(&mut V, &'static str, &mut Window, &mut Context<V>) + Clone + 'static,
    on_reset_all: impl Fn(&mut V, &mut Window, &mut Context<V>) + Clone + 'static,
) -> AnyElement {
    let h = theme.tokens.hex;
    let dark = theme.tokens.dark;
    let cap_bg = hex(mix(h.panel, h.paper, if dark { 0.09 } else { 0.03 }));
    let cap_hover = hex(mix(h.panel, h.paper, if dark { 0.15 } else { 0.07 }));
    let cap_active = hex(mix(h.panel, h.paper, if dark { 0.21 } else { 0.12 }));
    let cap_border = hex(mix(h.panel, h.paper, if dark { 0.20 } else { 0.22 }));
    let cap_skirt = hex(mix(h.panel, if dark { 0x000000 } else { h.paper }, if dark { 0.55 } else { 0.28 }));
    let tray_bg = hex(mix(h.panel, if dark { 0x000000 } else { h.paper }, if dark { 0.25 } else { 0.05 }));

    // Classic SP-3000 legend badge colours (muted slightly so they sit gracefully in darkroom).
    let chip_red = hex(0xd94436);
    let chip_green = hex(0x2ca073);
    let chip_blue = hex(0x4684d6);
    let chip_cyan = hex(0x2fa8c7);
    let chip_magenta = hex(0xd13874);
    let chip_yellow = hex(0xe0b322);
    let light_ink = hex(0xfaf8f5);
    let dark_ink = hex(0x1b1917);

    let enabled = row.enabled;
    let ui_font = theme.ui_font(gpui::FontWeight::MEDIUM);
    let mono_font = theme.ui_font(gpui::FontWeight::MEDIUM);

    // Top live readout bar (double-click any channel to reset).
    let channels: [(&str, &'static str, f64, &str); 4] = [
        ("C", "lab_scan.keys.c", values.c, negs_app::i18n::tr_static("Cyan / Red balance (double-click to reset)")),
        ("M", "lab_scan.keys.m", values.m, negs_app::i18n::tr_static("Magenta / Green balance (double-click to reset)")),
        ("Y", "lab_scan.keys.y", values.y, negs_app::i18n::tr_static("Yellow / Blue balance (double-click to reset)")),
        ("D", "lab_scan.keys.d", values.d, negs_app::i18n::tr_static("Density / Brightness (double-click to reset)")),
    ];

    let mut readout = div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(ROW_HEIGHT))
        .mx(px(-READOUT_PAD));

    let mut readout_left = div().flex().items_center().gap(px(4.0));
    for (ci, &(letter, path, val, tip)) in channels.iter().enumerate() {
        let nonzero = val.abs() > 1e-4;
        let on_reset = on_reset_key.clone();
        readout_left = readout_left.child(
            div()
                .id(SharedString::from(format!("lab-readout-{row_id}-{ci}")))
                .flex()
                .items_center()
                .gap(px(3.0))
                .min_w(px(READOUT_CHANNEL))
                .px(px(READOUT_PAD))
                .py(px(1.5))
                .rounded(px(3.0))
                .font(mono_font.clone())
                .text_size(px(11.5))
                .when(enabled, |el| {
                    el.cursor_pointer()
                        .hover(move |s| s.bg(cap_hover))
                        .tooltip(crate::tooltip::tip(tip, theme))
                        .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                            if ev.click_count() >= 2 {
                                on_reset(this, path, window, cx);
                            }
                        }))
                })
                .child(div().text_color(theme.dim).child(letter))
                .child(
                    div()
                        .text_color(if nonzero { theme.accent } else { theme.dim })
                        .child(format_clicks(val)),
                ),
        );
    }

    readout = readout.child(readout_left);
    if values.any_nonzero() && enabled {
        let on_reset = on_reset_all.clone();
        let hover_paper = theme.paper;
        readout = readout.child(
            div()
                .id(SharedString::from(format!("lab-keys-reset-{row_id}")))
                .px(px(READOUT_PAD))
                .py(px(1.0))
                .rounded(px(3.0))
                .cursor_pointer()
                .text_size(px(11.0))
                .text_color(theme.dim)
                .hover(move |s| s.text_color(hover_paper).bg(cap_hover))
                .tooltip(crate::tooltip::tip(negs_app::i18n::tr_static("Reset C, M, Y and D keys to 0"), theme))
                .on_click(cx.listener(move |this, _, window, cx| {
                    on_reset(this, window, cx);
                }))
                .child(negs_app::i18n::tr_static("Reset")),
        );
    }

    // Helper for a colour keycap with an SP-3000 coloured legend pill.
    let make_color_key = |id: usize,
                          shift_id: usize,
                          label: &'static str,
                          chip_bg: gpui::Hsla,
                          chip_fg: gpui::Hsla,
                          tip: &'static str| {
        let on_press = on_press.clone();
        let key_font = ui_font.clone();
        div()
            .id(SharedString::from(format!("lab-key-{row_id}-{id}")))
            .flex_1()
            .h(px(30.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .bg(cap_bg)
            .border_1()
            .border_b_2()
            .border_color(cap_border)
            .when(enabled, |el| {
                el.cursor_pointer()
                    .tooltip(crate::tooltip::tip(tip, theme))
                    .hover(move |s| s.bg(cap_hover))
                    .active(move |s| s.bg(cap_active).border_b_1().pt(px(1.0)))
                    .on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                        let target = if ev.modifiers().shift { shift_id } else { id };
                        on_press(this, target, window, cx);
                    }))
            })
            .when(!enabled, |el| el.opacity(0.45))
            .child(
                div()
                    .w(px(32.0))
                    .flex()
                    .justify_center()
                    .py(px(1.5))
                    .rounded(px(3.0))
                    .bg(chip_bg)
                    .font(key_font)
                    .text_size(px(11.5))
                    .line_height(px(14.0))
                    .text_color(chip_fg)
                    .child(label),
            )
    };

    // Helper for a density or action keycap.
    let make_plain_key = |id: usize,
                          label: &'static str,
                          tip: &'static str,
                          accent_text: bool,
                          tall: bool| {
        let on_press = on_press.clone();
        let key_font = theme.ui_font(gpui::FontWeight::MEDIUM);
        let fg = if accent_text { theme.accent } else { theme.paper };
        div()
            .id(SharedString::from(format!("lab-key-{row_id}-{id}")))
            .flex_1()
            .h(px(if tall { 28.0 } else { 30.0 }))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .bg(cap_bg)
            .border_1()
            .border_b_2()
            .border_color(cap_border)
            .font(key_font)
            .text_size(px(if tall { 10.5 } else { 12.0 }))
            .text_color(fg)
            .when(enabled, |el| {
                el.cursor_pointer()
                    .tooltip(crate::tooltip::tip(tip, theme))
                    .hover(move |s| s.bg(cap_hover))
                    .active(move |s| s.bg(cap_active).border_b_1().pt(px(1.0)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        on_press(this, id, window, cx);
                    }))
            })
            .when(!enabled, |el| el.opacity(0.45))
            .child(label)
    };

    let row_minus = div()
        .flex()
        .gap(px(5.0))
        .w_full()
        .child(make_color_key(0, 12, "−C", chip_red, light_ink, negs_app::i18n::tr_static("Less cyan (more red). Shift-click for −3.")))
        .child(make_color_key(1, 13, "−M", chip_green, light_ink, negs_app::i18n::tr_static("Less magenta (more green). Shift-click for −3.")))
        .child(make_color_key(2, 14, "−Y", chip_blue, light_ink, negs_app::i18n::tr_static("Less yellow (more blue). Shift-click for −3.")));

    let row_plus = div()
        .flex()
        .gap(px(5.0))
        .w_full()
        .child(make_color_key(3, 15, "+C", chip_cyan, dark_ink, negs_app::i18n::tr_static("More cyan. Shift-click for +3.")))
        .child(make_color_key(4, 16, "+M", chip_magenta, light_ink, negs_app::i18n::tr_static("More magenta. Shift-click for +3.")))
        .child(make_color_key(5, 17, "+Y", chip_yellow, dark_ink, negs_app::i18n::tr_static("More yellow. Shift-click for +3.")));

    let row_density = div()
        .flex()
        .gap(px(5.0))
        .w_full()
        .child(make_plain_key(6, "−3D", negs_app::i18n::tr_static("Three clicks lighter (−½ stop)"), false, false))
        .child(make_plain_key(7, "−D", negs_app::i18n::tr_static("One click lighter (−⅙ stop)"), false, false))
        .child(make_plain_key(8, "N", negs_app::i18n::tr_static("Normal: reset density key to 0"), values.d.abs() > 1e-4, false))
        .child(make_plain_key(9, "+D", negs_app::i18n::tr_static("One click darker (+⅙ stop)"), false, false))
        .child(make_plain_key(10, "+3D", negs_app::i18n::tr_static("Three clicks darker (+½ stop)"), false, false));

    let row_cancel = div()
        .flex()
        .w_full()
        .child(make_plain_key(
            11,
            negs_app::i18n::tr_static("COLOR KEY CANCEL"),
            negs_app::i18n::tr_static("Reset C, M and Y colour keys to 0 (keeps density)"),
            values.any_color(),
            true,
        ));

    div()
        .flex()
        .flex_col()
        .w_full()
        .px(px(GUTTER))
        .pb(px(6.0))
        .child(readout)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(5.0))
                .p(px(6.0))
                .rounded(px(7.0))
                .bg(tray_bg)
                .border_1()
                .border_color(cap_skirt)
                .child(row_minus)
                .child(row_plus)
                .child(row_density)
                .child(row_cancel),
        )
        .into_any_element()
}

/// Renders a stepped Soft ↔ Hard tone control (`Kind::LabStepper`) on the
/// slider row's grid: the label, `Soft − + Hard` where the track would be,
/// and the signed clicks in the value column.
pub fn render_lab_stepper<V: 'static>(
    row_id: usize,
    row: &RowView,
    theme: &GpuiTheme,
    window: &Window,
    cx: &Context<V>,
    on_press: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + Clone + 'static,
    on_reset: impl Fn(&mut V, &mut Window, &mut Context<V>) + Clone + 'static,
) -> AnyElement {
    let h = theme.tokens.hex;
    let dark = theme.tokens.dark;
    let btn_bg = hex(mix(h.panel, h.paper, if dark { 0.08 } else { 0.04 }));
    let btn_hover = hex(mix(h.panel, h.paper, if dark { 0.16 } else { 0.09 }));
    let btn_border = hex(mix(h.panel, h.paper, if dark { 0.18 } else { 0.20 }));
    let (enabled, changed) = (row.enabled, row.changed);
    let resets = enabled && changed;
    let medium = theme.ui_font(gpui::FontWeight::MEDIUM);

    let step_button = |idx: usize, symbol: &'static str| {
        let active = row.buttons.get(idx).copied().unwrap_or(enabled);
        let on_press = on_press.clone();
        div()
            .id(SharedString::from(format!("lab-step-{row_id}-{idx}")))
            .flex_1()
            .h(px(22.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.0))
            .bg(btn_bg)
            .border_1()
            .border_color(btn_border)
            .font(medium.clone())
            .text_size(px(13.0))
            .text_color(theme.paper)
            .when(active, |el| {
                el.cursor_pointer()
                    .hover(move |s| s.bg(btn_hover))
                    .on_click(cx.listener(move |this, _, window, cx| on_press(this, idx, window, cx)))
            })
            // The whole row fades when it's disabled; alone, an end of the range.
            .when(!active && enabled, |el| el.opacity(0.4))
            .child(symbol)
    };
    let end_word = |word: &'static str| {
        div()
            .flex_shrink_0()
            .font(theme.ui_font(gpui::FontWeight::NORMAL))
            .text_size(px(10.5))
            .text_color(theme.dim)
            .child(word)
    };

    let on_double_click = on_reset.clone();
    let label = div()
        .id(SharedString::from(format!("lab-step-label-{row_id}")))
        .w(px(SLIDER_LABEL_WIDTH))
        .flex_shrink_0()
        .pr(px(4.0))
        .font(theme.ui_font(gpui::FontWeight::NORMAL))
        .text_size(px(scale::ROW_LABEL))
        .text_color(if changed { theme.paper } else { theme.label })
        .truncate()
        .when(resets, |el| {
            el.cursor_pointer().on_click(cx.listener(move |this, ev: &ClickEvent, window, cx| {
                if ev.click_count() >= 2 {
                    on_double_click(this, window, cx);
                }
            }))
        })
        .child(row.title.to_string());

    let val_font = theme.serif_spec(scale::VALUE, if changed { 700.0 } else { 400.0 }, false);
    let value = div()
        .w(px(SLIDER_VALUE_WIDTH))
        .h(px(ROW_HEIGHT))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_end()
        .child(render_row_value(row.value.clone(), val_font, if changed { theme.paper } else { theme.dim }, changed, theme, window));

    div()
        .relative()
        .flex()
        .items_center()
        .w_full()
        .h(px(ROW_HEIGHT))
        .px(px(GUTTER))
        .when(!enabled, |el| el.opacity(DISABLED_OPACITY as f32))
        .child(label)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(5.0))
                // The slider track's own inset, so both end at the same x.
                .px(px(5.0))
                .child(end_word(negs_app::i18n::tr_static("Soft")))
                .child(step_button(0, "−"))
                .child(step_button(1, "+"))
                .child(end_word(negs_app::i18n::tr_static("Hard"))),
        )
        .child(value)
        .when(resets, |el| {
            el.child(render_gutter_reset(
                SharedString::from(format!("lab-step-reset-{row_id}")),
                Some(negs_app::i18n::tr("Reset to 0").into_owned().into()),
                theme,
                cx,
                on_reset,
            ))
        })
        .into_any_element()
}
