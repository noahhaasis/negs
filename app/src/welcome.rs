//! The first-run welcome card (ticket 56, canvas R32 artboard A): theme,
//! sheet and the two optional film families, shown once to everyone, new
//! users and people updating alike (`Preferences::welcome_seen`). Each
//! control applies at once through the setters Settings uses, so the window
//! behind the card is the preview and closing has nothing left to commit.
//! Closing it any way (Start developing, Return, Esc, quitting) marks it seen.
//!
//! It lies over the window below the title band, which dims, 620 wide; on a
//! short window its three sections scroll between the fixed header and
//! footer. Alerts asked meanwhile wait until it closes.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, Context, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, ease_out_quint, prelude::FluentBuilder, px,
};
use negs_app::state::{FotufilmFilms, welcome_counts};
use negs_app::theme::ThemeName;

use crate::NegsApp;
use crate::focus::{Ring, Stop};
use crate::sheet::ViewerSheet;
use crate::theme_gpui::GpuiTheme;

/// The card's keyboard stops, in Tab order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    /// The six themes: one stop, ← → move within it.
    Themes,
    /// The eight sheets: one stop, ← →.
    Sheets,
    NegsBuilt,
    /// All / From datasheets / None: one stop, ← →.
    Fotufilm,
    Start,
}

impl Group {
    const ALL: [Group; 5] = [Group::Themes, Group::Sheets, Group::NegsBuilt, Group::Fotufilm, Group::Start];

    fn stop(self) -> Stop {
        Stop::Welcome(self as u8)
    }

    fn of(stop: Stop) -> Option<Group> {
        match stop {
            Stop::Welcome(i) => Group::ALL.get(usize::from(i)).copied(),
            _ => None,
        }
    }
}

/// The card while it shows.
pub struct Welcome {
    /// The card's own: Tab goes round its stops only.
    ring: Ring,
    focus: FocusHandle,
    /// The keys go to the card at its first frame (the window gives them to
    /// the app's root after building it).
    focus_pending: bool,
    scroll: ScrollHandle,
}

const WIDTH: f32 = 620.0;
/// Between the title band and the card, and the least below it.
const MARGIN: f32 = 28.0;
const SIDE: f32 = 28.0;
/// The window under the card: black at 42 % (the mock's).
const DIMMING: f32 = 0.42;

/// Opens the card at launch when it hasn't been closed before (never under
/// `NEGS_PROFILE_DIR` unless `NEGS_WELCOME=1`, never while the frame bench
/// drives the app). Both film families come on, as the card shows them.
pub fn open_at_launch(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    if app.bench.is_some() || !app.model.prefs.welcome_wanted() {
        return;
    }
    app.model.welcome_opened();
    app.welcome = Some(Welcome { ring: Ring::default(), focus: cx.focus_handle(), focus_pending: true, scroll: ScrollHandle::new() });
}

pub fn showing(app: &NegsApp) -> bool {
    app.welcome.is_some()
}

/// Closes the card, any way: seen, and saved at once. The keys go back to
/// the window, and an alert that waited shows.
pub fn close(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    if app.welcome.take().is_none() {
        return;
    }
    app.model.welcome_closed();
    window.focus(&app.focus_handle);
    cx.notify();
}

/// Quitting or the window closing with the card open: seen too.
pub fn close_on_quit(app: &mut NegsApp) {
    if app.welcome.take().is_some() {
        app.model.welcome_closed();
    }
}

/// Any press: the focus box goes, and a control that had the keys gives
/// them back to the card.
pub fn mouse_down(app: &NegsApp, window: &mut Window) {
    if let Some(w) = &app.welcome {
        w.ring.mouse_down(&w.focus, window);
    }
}

/// Every plain key while the card shows: Return presses Start developing,
/// Esc closes, Tab and ⇧Tab go round the stops, ← → move within a row of
/// choices, Space runs the focused control. Keys with ⌘ or Ctrl go on to
/// the menus (Quit, Settings). True if the card took the key.
pub fn key(app: &mut NegsApp, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) -> bool {
    let Some(w) = app.welcome.as_ref() else { return false };
    let Some((k, shift)) = crate::focus::plain_key(event) else { return false };
    let focused = w.ring.focused(window).and_then(Group::of);
    match k {
        "enter" | "escape" => {
            close(app, window, cx);
            return true;
        }
        "tab" | "up" | "down" => {
            if (focused.is_some() || k == "tab")
                && let Some(to) = w.ring.navigate(focused.map(Group::stop), k, shift, window, cx)
                && let Some(b) = w.ring.bounds_of(to)
            {
                crate::focus::reveal(&w.scroll, b);
            }
        }
        "left" | "right" => {
            w.ring.mark_keyboard();
            if let Some(group) = focused {
                step(app, group, if k == "right" { 1 } else { -1 }, cx);
            }
        }
        "space" => match focused {
            Some(Group::NegsBuilt) => {
                let on = app.model.prefs.show_negs_built_films;
                set_negs_built(app, !on, cx);
            }
            Some(Group::Start) => {
                close(app, window, cx);
                return true;
            }
            _ => {}
        },
        _ => {}
    }
    cx.notify();
    // The app under the card waits.
    true
}

/// ← → in a row of choices: the next choice, applied at once.
fn step(app: &mut NegsApp, group: Group, by: isize, cx: &mut Context<NegsApp>) {
    let next = |at: usize, n: usize| (at as isize + by).clamp(0, n as isize - 1) as usize;
    match group {
        Group::Themes => {
            let at = ThemeName::ALL.iter().position(|t| *t == app.theme.name).unwrap_or(0);
            let to = ThemeName::ALL[next(at, ThemeName::ALL.len())];
            if to != app.theme.name {
                app.set_theme(to, cx);
            }
        }
        Group::Sheets => {
            let current = crate::sheet::from_prefs(&app.model.prefs);
            let at = ViewerSheet::ALL.iter().position(|s| *s == current).unwrap_or(0);
            let to = ViewerSheet::ALL[next(at, ViewerSheet::ALL.len())];
            if to != current {
                app.choose_sheet(to, cx);
            }
        }
        Group::Fotufilm => {
            let current = app.model.fotufilm_films();
            let at = FotufilmFilms::ALL.iter().position(|f| *f == current).unwrap_or(0);
            set_fotufilm(app, FotufilmFilms::ALL[next(at, FotufilmFilms::ALL.len())], cx);
        }
        Group::NegsBuilt | Group::Start => {}
    }
}

fn set_negs_built(app: &mut NegsApp, on: bool, cx: &mut Context<NegsApp>) {
    app.model.set_show_negs_built_films(on);
    app.after_model_update(cx);
    cx.notify();
}

fn set_fotufilm(app: &mut NegsApp, films: FotufilmFilms, cx: &mut Context<NegsApp>) {
    app.model.set_fotufilm_films(films);
    app.after_model_update(cx);
    cx.notify();
}

/// The first sentence of `text`, with its full stop.
fn first_sentence(text: &str) -> &str {
    text.find(". ").map_or(text, |i| &text[..=i])
}

/// The card and the dimmed window under it, while it shows.
pub fn render(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    let w = app.welcome.as_mut()?;
    if std::mem::take(&mut w.focus_pending) {
        window.focus(&w.focus);
    }
    let w = app.welcome.as_ref()?;
    w.ring.begin_frame();
    let theme = &app.theme;

    // The header: the title and one line under it.
    let (title_font, title_size) = theme.serif_spec(28.0, 600.0, false);
    let (sub_font, sub_size) = theme.serif_spec(15.0, 400.0, true);
    let header = div()
        .flex_none()
        .pt(px(26.0))
        .px(px(SIDE))
        .pb(px(18.0))
        .border_b_1()
        .border_color(theme.line)
        .child(div().font(title_font).text_size(px(title_size)).line_height(px(title_size * 1.15)).text_color(theme.paper).child("Welcome to Negs"))
        .child(
            div()
                .pt(px(4.0))
                .font(sub_font)
                .text_size(px(sub_size))
                .line_height(px(sub_size * 1.35))
                .text_color(theme.dim)
                .child("Three choices before you start. Each one lives in Settings afterwards."),
        );

    let middle = div()
        .id("welcome-middle")
        .min_h_0()
        .overflow_y_scroll()
        .track_scroll(&w.scroll)
        .pb(px(18.0))
        .flex()
        .flex_col()
        .child(themes_section(app, &w.ring, window, cx))
        .child(sheets_section(app, &w.ring, window, cx))
        .child(films_section(app, &w.ring, window, cx));

    let footer = footer(app, &w.ring, window, cx);

    let card = div()
        .id("welcome-card")
        .track_focus(&w.focus)
        .w(px(WIDTH))
        .max_w_full()
        .max_h_full()
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(theme.panel)
        .border(px(1.5))
        .border_color(theme.line)
        .rounded(px(12.0))
        .shadow(vec![
            gpui::BoxShadow { color: gpui::hsla(0.0, 0.0, 0.0, 0.7 * theme.tokens.shadow_strength()), offset: gpui::point(px(0.0), px(18.0)), blur_radius: px(50.0), spread_radius: px(0.0) },
            gpui::BoxShadow { color: gpui::hsla(0.0, 0.0, 0.0, 0.5 * theme.tokens.shadow_strength()), offset: gpui::point(px(0.0), px(3.0)), blur_radius: px(10.0), spread_radius: px(0.0) },
        ])
        .text_color(theme.label)
        .font_family(theme.ui_family.clone())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(middle)
        .child(footer);
    let card = card.with_animation("welcome-in", Animation::new(Duration::from_millis(if crate::motion::reduced() { 1 } else { 240 })).with_easing(ease_out_quint()), |card, k| {
        card.mt(px(-24.0 * (1.0 - k))).opacity(k)
    });

    // A focused control not drawn now gives the keys back to the card.
    w.ring.settle(&w.focus, window);
    Some(
        div()
            .id("welcome-cover")
            .absolute()
            .top(px(crate::titlebar::TITLEBAR_HEIGHT))
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .flex_col()
            .items_center()
            .pt(px(MARGIN))
            .pb(px(MARGIN))
            .px(px(16.0))
            .bg(gpui::hsla(0.0, 0.0, 0.0, DIMMING))
            .occlude()
            // It takes the clicks meant for what's under it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
            .on_scroll_wheel(|_, _, cx| cx.stop_propagation())
            .child(card)
            .into_any_element(),
    )
}

/// A section's label in tracked capitals, its hint after it on the same
/// baseline, wrapping if it must.
fn section_head(title: &str, hint: &str, theme: &GpuiTheme, window: &Window) -> AnyElement {
    let (hint_font, hint_size) = theme.serif_spec(13.0, 400.0, true);
    div()
        .flex()
        .items_start()
        .gap(px(12.0))
        // The label's capitals sit on the hint's first baseline.
        .child(div().flex_none().pt(px(1.5)).child(crate::widgets::controls::tracked_section_title(title.to_string(), false, theme, window)))
        .child(div().flex_1().min_w_0().font(hint_font).text_size(px(hint_size)).line_height(px(17.0)).text_color(theme.dim).child(SharedString::from(hint.to_string())))
        .into_any_element()
}

fn section(head: AnyElement, body: impl IntoElement) -> gpui::Div {
    div().pt(px(16.0)).px(px(SIDE)).flex().flex_col().child(head).child(body)
}

/// The pencil ring round the chosen tile or swatch (a plain box in the
/// Plain themes), as Settings › Look marks its theme.
fn ring_over(theme: &GpuiTheme, dx: f32, dy: f32) -> AnyElement {
    let (plain, accent) = (theme.tokens.plain, theme.accent);
    gpui::canvas(|_b, _w, _cx| {}, move |b: Bounds<gpui::Pixels>, (), window, _cx| {
        crate::marks_gpui::paint_ring(window, b, negs_marks::Radii::BOX, -1.0, plain, accent);
    })
    .absolute()
    .left(px(-dx))
    .right(px(-dx))
    .top(px(-dy))
    .bottom(px(-dy))
    .into_any_element()
}

/// A choice's name under its picture: the chosen one in `paper` 600.
fn choice_name(name: &'static str, on: bool, size: f32, group: SharedString, theme: &GpuiTheme) -> gpui::Div {
    let label = theme.label;
    div()
        .w_full()
        .flex()
        .justify_center()
        .text_center()
        .font(theme.ui_font(if on { gpui::FontWeight::SEMIBOLD } else { gpui::FontWeight::NORMAL }))
        .text_size(px(size))
        .line_height(px((size * 1.2).round()))
        .text_color(if on { theme.paper } else { theme.dim })
        .when(!on, |d| d.group_hover(group, move |s| s.text_color(label)))
        .child(name)
}

/// The chosen choice of a one-stop row carries the stop (its focus box).
fn as_stop(look: Option<&crate::focus::Look>, el: gpui::Stateful<gpui::Div>) -> AnyElement {
    match look {
        Some(look) => look.wrapper(el, true).flex_1().min_w_0().into_any_element(),
        None => el.flex_1().min_w_0().into_any_element(),
    }
}

fn themes_section(app: &NegsApp, ring: &Ring, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let theme = &app.theme;
    let look = ring.look(Group::Themes.stop(), None, theme.paper, window, cx);
    let mut row = div().pt(px(10.0)).flex().items_start().gap(px(10.0));
    for name in ThemeName::ALL {
        let on = name == theme.name;
        let t = GpuiTheme::from_name(name);
        let group: SharedString = format!("welcome-theme-{}", name.key()).into();
        let tile = div()
            .id(group.clone())
            .group(group.clone())
            .flex()
            .flex_col()
            .gap(px(6.0))
            .cursor_pointer()
            .child(div().relative().child(crate::settings_window::theme_miniature(&t, 52.0)).when(on, |d| d.child(ring_over(theme, 6.0, 5.0))))
            .child(choice_name(name.title(), on, 12.0, group, theme))
            .on_click(cx.listener(move |app, _, _w, cx| {
                if app.theme.name != name {
                    app.set_theme(name, cx);
                }
            }));
        row = row.child(as_stop(on.then_some(&look), tile));
    }
    section(section_head("Theme", first_sentence(crate::settings_window::theme_hint(theme.name)), theme, window), row).into_any_element()
}

fn sheets_section(app: &NegsApp, ring: &Ring, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let theme = &app.theme;
    let look = ring.look(Group::Sheets.stop(), None, theme.paper, window, cx);
    let current = crate::sheet::from_prefs(&app.model.prefs);
    let picture = || gpui::linear_gradient(160.0, gpui::linear_color_stop(gpui::rgb(0xc9a46c), 0.0), gpui::linear_color_stop(gpui::rgb(0x5b6a73), 1.0));
    let mut row = div().pt(px(10.0)).flex().items_start().gap(px(8.0));
    for sheet in ViewerSheet::ALL {
        let on = sheet == current;
        let group: SharedString = format!("welcome-sheet-{}", sheet.key()).into();
        let swatch = div()
            .h(px(34.0))
            .w_full()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.0))
            .border_1()
            .border_color(theme.track)
            .bg(crate::theme_gpui::hex(sheet.hex_in(&theme.tokens)))
            .child(div().w(px(18.0)).h(px(12.0)).rounded(px(1.0)).bg(picture()));
        let tile = div()
            .id(group.clone())
            .group(group.clone())
            .flex()
            .flex_col()
            .gap(px(6.0))
            .cursor_pointer()
            .child(div().relative().child(swatch).when(on, |d| d.child(ring_over(theme, 5.0, 5.0))))
            .child(choice_name(sheet.title(), on, 11.0, group, theme))
            .on_click(cx.listener(move |app, _, _w, cx| {
                if crate::sheet::from_prefs(&app.model.prefs) != sheet {
                    app.choose_sheet(sheet, cx);
                }
            }));
        row = row.child(as_stop(on.then_some(&look), tile));
    }
    section(section_head("Sheet", "The colour behind your photograph. A grey is fairer for judging.", theme, window), row).into_any_element()
}

/// A film family's row: its title and description, the control at the right.
fn film_row(title: &'static str, text: String, control: AnyElement, theme: &GpuiTheme) -> gpui::Div {
    let (title_font, title_size) = theme.serif_spec(15.0, 400.0, false);
    let (text_font, text_size) = theme.serif_spec(13.0, 400.0, true);
    div()
        .flex()
        .items_start()
        .gap(px(16.0))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .child(div().font(title_font).text_size(px(title_size)).line_height(px(title_size * 1.3)).text_color(theme.paper).child(title))
                .child(div().font(text_font).text_size(px(text_size)).line_height(px(text_size * 1.35)).text_color(theme.dim).child(text)),
        )
        .child(div().flex_none().pt(px(2.0)).child(control))
}

fn films_section(app: &NegsApp, ring: &Ring, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let theme = &app.theme;
    let counts = welcome_counts(&app.model.stocks);
    let negs_on = app.model.prefs.show_negs_built_films;
    let switch = ring.look(Group::NegsBuilt.stop(), None, theme.paper, window, cx).wrap(
        render_switch(negs_on, theme).id("welcome-negs-built").cursor_pointer().on_click(cx.listener(move |app, _, _w, cx| {
            let on = app.model.prefs.show_negs_built_films;
            set_negs_built(app, !on, cx);
        })),
    );
    let chosen = app.model.fotufilm_films();
    let mut segments = div().flex().rounded(px(6.0)).border_1().border_color(theme.track).overflow_hidden();
    for films in FotufilmFilms::ALL {
        let on = films == chosen;
        let hover = theme.subtle_hover;
        segments = segments.child(
            div()
                .id(SharedString::from(format!("welcome-fotufilm-{}", films.key())))
                .px(px(10.0))
                .py(px(5.0))
                .font(theme.ui_font(gpui::FontWeight::NORMAL))
                .text_size(px(12.0))
                .line_height(px(15.0))
                .whitespace_nowrap()
                .cursor_pointer()
                .when(on, |d| d.bg(theme.fill).text_color(theme.on_fill))
                .when(!on, |d| d.text_color(theme.label).hover(move |s| s.bg(hover)))
                .child(films.title())
                .on_click(cx.listener(move |app, _, _w, cx| set_fotufilm(app, films, cx))),
        );
    }
    let segments = ring.look(Group::Fotufilm.stop(), None, theme.paper, window, cx).wrap(segments);
    let rows = div()
        .pt(px(12.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(film_row("Negs-built films", counts.negs_built_text(), switch, theme))
        .child(film_row("Fotufilm films", counts.fotufilm_text(), segments, theme));
    section(section_head("Films", "The core films are always there. Two more families can join them.", theme, window), rows).into_any_element()
}

/// An on/off switch, 38 × 22: `fill` with the knob at the right when on,
/// `track` with it at the left when off.
fn render_switch(on: bool, theme: &GpuiTheme) -> gpui::Div {
    let knob: Hsla = gpui::white();
    div()
        .relative()
        .w(px(38.0))
        .h(px(22.0))
        .rounded(px(11.0))
        .bg(if on { theme.fill } else { theme.track })
        .child(
            div()
                .absolute()
                .top(px(2.0))
                .left(px(if on { 18.0 } else { 2.0 }))
                .w(px(18.0))
                .h(px(18.0))
                .rounded_full()
                .bg(knob)
                .shadow(vec![gpui::BoxShadow { color: gpui::hsla(0.0, 0.0, 0.0, 0.35), offset: gpui::point(px(0.0), px(1.0)), blur_radius: px(2.0), spread_radius: px(0.0) }]),
        )
}

fn footer(app: &NegsApp, ring: &Ring, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let theme = &app.theme;
    let (note_font, note_size) = theme.serif_spec(13.0, 400.0, true);
    let button = div()
        .id("welcome-start")
        .h(px(34.0))
        .px(px(18.0))
        .flex()
        .items_center()
        .rounded(px(7.0))
        .bg(theme.fill)
        .text_color(theme.on_fill)
        .font(theme.ui_font(gpui::FontWeight::SEMIBOLD))
        .text_size(px(14.0))
        .whitespace_nowrap()
        .cursor_pointer()
        .hover(|s| s.opacity(0.94))
        .active(|s| s.opacity(0.84))
        .child("Start developing")
        .on_click(cx.listener(|app, _, window, cx| close(app, window, cx)));
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(16.0))
        .pt(px(14.0))
        .px(px(SIDE))
        .pb(px(18.0))
        .border_t_1()
        .border_color(theme.line)
        .child(div().flex_1().min_w_0().font(note_font).text_size(px(note_size)).text_color(theme.dim).child("Photos you’ve already edited keep their films."))
        .child(ring.look(Group::Start.stop(), None, theme.paper, window, cx).wrap(button))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_hint_is_its_first_sentence() {
        assert_eq!(first_sentence("Warm black, cream ink and the yellow pencil. The default."), "Warm black, cream ink and the yellow pencil.");
        assert_eq!(first_sentence("Plain in macOS’s dark greys: light words in the system font, blue marks."), "Plain in macOS’s dark greys: light words in the system font, blue marks.");
        for name in ThemeName::ALL {
            let hint = first_sentence(crate::settings_window::theme_hint(name));
            assert!(hint.ends_with('.') && !hint.contains(". "), "{hint}");
        }
    }

    #[test]
    fn the_stops_go_in_the_tickets_order() {
        let order: Vec<Stop> = Group::ALL.iter().map(|g| g.stop()).collect();
        assert_eq!(order.iter().filter_map(|s| Group::of(*s)).collect::<Vec<_>>(), Group::ALL);
        assert_eq!(crate::focus::next_stop(&order, None, true), Some(Group::Themes.stop()));
        assert_eq!(crate::focus::next_stop(&order, Some(Group::Fotufilm.stop()), true), Some(Group::Start.stop()));
        assert_eq!(crate::focus::next_stop(&order, Some(Group::Start.stop()), true), Some(Group::Themes.stop()), "wraps");
        assert_eq!(Group::of(Stop::Setting(0, 0)), None);
    }
}
