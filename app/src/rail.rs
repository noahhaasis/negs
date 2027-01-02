//! The tabs down the inspector's outer edge (r33): Adjustments, Presets and
//! Retouch, their words turned a quarter clockwise. The open one is the
//! panel's own colour and runs into it, with the pencil's line at its edge.
//! Retouch puts its tool in the hand while it's open (`retouch_view.rs`).

use gpui::{AnyElement, Context, FontWeight, Hsla, IntoElement, MouseButton, Pixels, ShapedLine, SharedString, TextRun, Window, canvas, div, point, prelude::*, px};
use negs_app::model::Pane;

use crate::NegsApp;
use crate::focus::{Stop, focus_box};
use crate::inspector;
use crate::theme_gpui::GpuiTheme;

/// The rail's width; the inspector is this much wider than its controls.
pub const RAIL_WIDTH: f32 = 34.0;

const WORD: f32 = 12.5;
const COUNT: f32 = 10.5;
/// Above and below a word.
const PADDING: f32 = 15.0;
/// Between a word and its count.
const GAP: f32 = 6.0;

pub const PANES: [Pane; 3] = [Pane::Adjustments, Pane::Presets, Pane::Retouch];

fn shaped(text: &str, font: gpui::Font, size: f32, color: Hsla, window: &Window) -> ShapedLine {
    let text = SharedString::from(text.to_string());
    let run = TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
    window.text_system().shape_line(text, px(size), &[run], None)
}

/// Paints `line` reading downwards from `top`, its letters centred on
/// `centre` by the height of a capital: their feet point left.
fn paint_sideways(line: &ShapedLine, cap: f32, centre: f32, top: f32, color: Hsla, window: &mut Window) {
    let baseline = centre - cap / 2.0;
    for run in &line.runs {
        for glyph in &run.glyphs {
            let origin = point(px(baseline), px(top) + glyph.position.x);
            let _ = window.paint_glyph_sideways(origin, run.font_id, glyph.id, line.font_size, color);
        }
    }
}

fn tooltip(pane: Pane) -> &'static str {
    let mac = cfg!(target_os = "macos");
    match pane {
        Pane::Adjustments if mac => "Show the adjustments (F7 or ⌥⌘I)",
        Pane::Adjustments => "Show the adjustments (F7)",
        Pane::Presets if mac => "Show the presets (F8 or ⌥⌘P)",
        Pane::Presets => "Show the presets (F8)",
        Pane::Retouch => "Heal, dodge and burn (F9, or H and B)",
    }
}

/// The rail. While cropping or under the grid it stays, so nothing beside
/// it moves, but takes nothing.
pub fn render(app: &NegsApp, active: bool, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let theme = app.theme.clone();
    let open = app.model.pane();
    let retouch = app.model.can_heal() || !app.model.has_catalog();
    let tabs = PANES.into_iter().enumerate().filter(|(_, pane)| match pane {
        Pane::Adjustments => true,
        Pane::Presets => !app.model.uses_external_developer(),
        Pane::Retouch => retouch,
    }).map(|(i, pane)| {
        let count = if pane == Pane::Retouch { app.model.repairs().len() + app.model.adjustments().len() } else { 0 };
        // Retouching waits for a film.
        let waits = active && pane == Pane::Retouch && app.model.state.undeveloped;
        let tab = tab(pane, pane == open, count, active && !waits, &theme, window, cx);
        if waits {
            return div().flex_shrink_0().opacity(0.45).child(tab).into_any_element();
        }
        if !active {
            return tab;
        }
        // The box inside the tab: outside it would leave the window.
        let look = app.inspector.focus.look(Stop::Pane(i as u8), None, theme.paper, window, cx);
        let boxed = look.boxed;
        look.wrapper(tab, false).flex_shrink_0().when(boxed, |d| d.child(focus_box(theme.paper, -4.0, -4.0))).into_any_element()
    });
    let tabs: Vec<AnyElement> = tabs.collect();
    div()
        .id("inspector-rail")
        .w(px(RAIL_WIDTH))
        .h_full()
        .flex_shrink_0()
        .flex()
        .flex_col()
        .bg(theme.canvas)
        .border_t_1()
        .border_color(theme.line)
        .when(!active, |d| d.opacity(0.45))
        .children(tabs)
        // The panel's edge, down to the foot.
        .child(div().flex_1().border_l_1().border_color(theme.line))
        .into_any_element()
}

fn tab(pane: Pane, open: bool, count: usize, active: bool, theme: &GpuiTheme, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let font = theme.ui_font(FontWeight::MEDIUM);
    let (count_font, count_size) = theme.serif_spec(COUNT, 600.0, false);
    let text = cx.text_system();
    let cap = |font: &gpui::Font, size: f32| f32::from(text.cap_height(text.resolve_font(font), px(size)));
    let (word_cap, count_cap) = (cap(&font, WORD), cap(&count_font, count_size));
    let word = shaped(pane_title(pane), font, WORD, theme.dim, window);
    let number = (count > 0).then(|| shaped(&count.to_string(), count_font, count_size, theme.label, window));
    let long = f32::from(word.width) + number.as_ref().map_or(0.0, |n| GAP + f32::from(n.width));
    let (rest, lit, label) = (if open { theme.paper } else { theme.dim }, theme.paper, theme.label);
    let group = SharedString::from(format!("rail-{}", pane_title(pane)));
    let words = move |color: Hsla, word: ShapedLine, number: Option<ShapedLine>| {
        canvas(
            |_, _, _| {},
            move |bounds: gpui::Bounds<Pixels>, (), window, _| {
                let centre = f32::from(bounds.origin.x) + f32::from(bounds.size.width) / 2.0;
                let top = f32::from(bounds.origin.y) + PADDING;
                paint_sideways(&word, word_cap, centre, top, color, window);
                if let Some(number) = &number {
                    paint_sideways(number, count_cap, centre, top + f32::from(word.width) + GAP, label, window);
                }
            },
        )
        .size_full()
    };
    let accent = theme.accent;
    div()
        .id(group.clone())
        .group(group.clone())
        .relative()
        .w_full()
        .h(px((long + 2.0 * PADDING).round()))
        .flex_shrink_0()
        .border_b_1()
        .border_color(theme.line)
        // The open tab is part of the panel: no line between them.
        .when(open, |d| d.bg(theme.panel))
        .when(!open, |d| d.border_l_1())
        .child(div().absolute().inset_0().when(!open && active, |d| d.group_hover(group.clone(), |s| s.invisible())).child(words(rest, word.clone(), number.clone())))
        .when(!open && active, |d| d.child(div().absolute().inset_0().invisible().group_hover(group, |s| s.visible()).child(words(lit, word, number))))
        .when(open, |d| d.child(div().absolute().top_0().bottom_0().right_0().w(px(2.0)).bg(accent)))
        .when(active, |d| {
            d.tooltip(crate::tooltip::tip(tooltip(pane), theme))
                .cursor_pointer()
                // On the press, as a tab: the pointer may be on its way to the photograph.
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| inspector::show_pane(this, pane, cx)))
        })
        .into_any_element()
}

pub fn pane_title(pane: Pane) -> &'static str {
    match pane {
        Pane::Adjustments => "Adjustments",
        Pane::Presets => "Presets",
        Pane::Retouch => "Retouch",
    }
}
