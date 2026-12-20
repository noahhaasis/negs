//! The drawn menus' dress (L44): the context menus, and off the Mac the
//! menu bar's menus, set as the Mac's own menus are (SwiftUI's and Win32's
//! context menus are the system's): 13 pt words in 24 pt rows, 5 pt above
//! and below, rules 11 pt tall, rounded 10, the hovered row lit in a rounded
//! band inset 5 from the sides. Drawn in the theme's colours, with no blur.

use gpui::{
    BoxShadow, Div, Font, FontStyle, FontWeight, InteractiveElement, ParentElement, Pixels, SharedString, Styled, TextRun, Window, div,
    hsla, point, prelude::FluentBuilder, px,
};

use crate::theme_gpui::GpuiTheme;

/// Above the first row and below the last.
pub const PAD: f32 = 5.0;
pub const ROW: f32 = 24.0;
pub const RULE: f32 = 11.0;
pub const RADIUS: f32 = 10.0;
pub const TEXT: f32 = 13.0;
/// The lit band's inset from the menu's sides.
pub const BAND: f32 = 5.0;
/// The words from the menu's side, with no ticks in the menu.
pub const INSET: f32 = 14.0;
/// With ticks: the tick at `BAND + 6`, the words here.
pub const TICKED: f32 = 26.0;
/// Between the words and the shortcut or ›.
pub const GAP: f32 = 24.0;
pub const MIN_WIDTH: f32 = 150.0;
/// A submenu laps over its row's menu by this much.
pub const OVERLAP: f32 = 4.0;

/// The menu's panel: rows go in it.
pub fn panel(theme: &GpuiTheme) -> Div {
    div()
        .flex()
        .flex_col()
        .py(px(PAD))
        .bg(theme.panel)
        .border_1()
        .border_color(theme.line)
        .rounded(px(RADIUS))
        .shadow(vec![
            BoxShadow { color: hsla(0.0, 0.0, 0.0, 0.40), offset: point(px(0.0), px(10.0)), blur_radius: px(28.0), spread_radius: px(0.0), inset: false },
            BoxShadow { color: hsla(0.0, 0.0, 0.0, 0.25), offset: point(px(0.0), px(1.0)), blur_radius: px(3.0), spread_radius: px(0.0), inset: false },
        ])
        .font_family(theme.ui_family.clone())
        .text_size(px(TEXT))
        .occlude()
}

/// A rule between groups.
pub fn rule(theme: &GpuiTheme) -> Div {
    div().flex_none().h(px(RULE)).px(px(INSET)).flex().items_center().child(div().w_full().h(px(1.0)).bg(theme.line))
}

/// What a row shows; the caller gives it an id and its handlers.
pub struct Row<'a> {
    pub label: &'a str,
    pub hint: Option<&'a str>,
    pub enabled: bool,
    pub checked: bool,
    /// Opens a submenu: › at the right.
    pub sub: bool,
    /// Hovered, or the keyboard is on it.
    pub lit: bool,
    /// The menu has ticks: the words make room for them.
    pub ticked: bool,
}

pub fn row(theme: &GpuiTheme, r: Row) -> Div {
    let ink = if r.enabled { theme.paper } else { theme.dim.opacity(0.55) };
    let inset = if r.ticked { TICKED } else { INSET };
    div().flex_none().h(px(ROW)).px(px(BAND)).child(
        div()
            .size_full()
            .flex()
            .items_center()
            .pl(px(inset - BAND))
            .pr(px(INSET - BAND))
            .rounded(px(6.0))
            .text_color(ink)
            .when(r.lit && r.enabled, |d| d.bg(theme.subtle_hover))
            .when(r.ticked, |d| {
                d.child(div().absolute().left(px(6.0)).text_size(px(12.0)).font_weight(FontWeight::SEMIBOLD).when(r.checked, |d| d.child("✓")))
            })
            .relative()
            .child(div().flex_1().whitespace_nowrap().child(SharedString::from(r.label.to_string())))
            .when_some(r.hint, |d, h| d.child(div().pl(px(GAP)).text_color(theme.dim).whitespace_nowrap().child(SharedString::from(h.to_string()))))
            .when(r.sub, |d| d.child(div().pl(px(GAP)).text_size(px(15.0)).text_color(if r.enabled { theme.label } else { ink }).child("›"))),
    )
}

/// A menu's width: its widest row, at least `MIN_WIDTH`.
pub fn width<'a>(window: &mut Window, theme: &GpuiTheme, rows: impl Iterator<Item = (&'a str, Option<&'a str>, bool)>, ticked: bool) -> f32 {
    let font = Font { family: theme.ui_family.clone(), features: Default::default(), fallbacks: None, weight: FontWeight::NORMAL, style: FontStyle::Normal };
    let measure = |text: &str| -> f32 {
        if text.is_empty() {
            return 0.0;
        }
        let run = TextRun { len: text.len(), font: font.clone(), color: theme.paper, background_color: None, underline: None, strikethrough: None };
        f32::from(window.text_system().shape_line(SharedString::from(text.to_string()), px(TEXT), &[run], None).width)
    };
    let mut widest: f32 = 0.0;
    for (label, hint, sub) in rows {
        let extra = match (hint, sub) {
            (Some(h), _) => GAP + measure(h),
            (None, true) => GAP + 8.0,
            _ => 0.0,
        };
        widest = widest.max(measure(label) + extra);
    }
    let inset = if ticked { TICKED } else { INSET };
    // The 2 is the border.
    (widest + inset + INSET + 2.0).ceil().max(MIN_WIDTH)
}

/// A menu's height for `rows` (true: a rule).
pub fn height(rules: impl Iterator<Item = bool>) -> f32 {
    rules.map(|rule| if rule { RULE } else { ROW }).sum::<f32>() + 2.0 * PAD + 2.0
}

/// Where a menu of `size` opens at `at` in a `viewport`: below and right of
/// the pointer, moved in to stay 8 from the window's edges.
pub fn place(at: (f32, f32), size: (f32, f32), viewport: (f32, f32)) -> (f32, f32) {
    let x = at.0.min(viewport.0 - size.0 - 8.0).max(8.0);
    let y = at.1.min(viewport.1 - size.1 - 8.0).max(8.0);
    (x, y)
}

/// Where a submenu of `size` opens beside its menu (`menu_x`, `menu_w`) at
/// the row whose top is `row_y`: right of it, else left, its first row
/// level with the row.
pub fn place_sub(menu_x: f32, menu_w: f32, row_y: f32, size: (f32, f32), viewport: (f32, f32)) -> (f32, f32) {
    let right = menu_x + menu_w - OVERLAP;
    let x = if right + size.0 <= viewport.0 - 8.0 { right } else { (menu_x - size.0 + OVERLAP).max(8.0) };
    let y = (row_y - PAD - 1.0).min(viewport.1 - size.1 - 8.0).max(8.0);
    (x, y)
}

/// Pixels to f32, for the callers' sums.
pub fn f(p: Pixels) -> f32 {
    f32::from(p)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_menu_stays_in_the_window_and_a_submenu_flips_left_at_the_edge() {
        assert_eq!(place((100.0, 100.0), (200.0, 300.0), (1000.0, 800.0)), (100.0, 100.0));
        // Near the bottom right: moved up and left, as the Mac's.
        assert_eq!(place((950.0, 700.0), (200.0, 300.0), (1000.0, 800.0)), (792.0, 492.0));
        assert_eq!(place_sub(100.0, 200.0, 150.0, (160.0, 100.0), (1000.0, 800.0)), (296.0, 144.0));
        assert_eq!(place_sub(700.0, 200.0, 150.0, (160.0, 100.0), (1000.0, 800.0)), (544.0, 144.0));
    }
}
