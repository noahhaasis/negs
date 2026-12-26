//! The first-run welcome card (ticket 56, canvas R32 artboard A): theme,
//! sheet, whether new photographs start with a film (round 42, option B)
//! and the two optional film families, shown once to everyone, new
//! users and people updating alike (`Preferences::welcome_seen`). Each
//! control applies at once through the setters Settings uses, so the window
//! behind the card is the preview and closing has nothing left to commit.
//! Closing it any way (Start developing, Return, Esc, quitting) marks it seen.
//!
//! It lies over the window below the title band, which dims, 620 wide; on a
//! short window its four sections scroll between the fixed header and
//! footer. Alerts asked meanwhile wait until it closes.
//!
//! "See all N ›" under each film family opens the film list (artboard A2):
//! a drawer at the card's right with a tab per family, its films by kind,
//! those the card's choices hide struck through. A window too narrow for
//! both shows the list in the card's place until it closes.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Bounds, Context, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, ease_out_quint, prelude::FluentBuilder, px,
};
use negs_app::state::{FilmFamily, FotufilmFilms, family_groups, welcome_counts};
use negs_app::theme::ThemeName;

use crate::NegsApp;
use crate::focus::{Ring, Stop};
use crate::sheet::ViewerSheet;
use crate::theme_gpui::GpuiTheme;

/// The card's keyboard stops, in Tab order (the film list's after the
/// card's, while it shows).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Group {
    /// The six themes: one stop, ← → move within it.
    Themes,
    /// The eight sheets: one stop, ← →.
    Sheets,
    /// New photographs on a film or without: one stop, ← →.
    NewPhotos,
    NegsBuilt,
    /// "See all N ›" under the Negs-built films.
    NegsList,
    /// All / From datasheets / None: one stop, ← →.
    Fotufilm,
    FotufilmList,
    Start,
    /// The film list's two tabs: one stop, ← →.
    ListTabs,
    ListClose,
    /// The list itself: ↑ ↓ scroll it.
    ListBody,
}

impl Group {
    const ALL: [Group; 11] = [
        Group::Themes,
        Group::Sheets,
        Group::NewPhotos,
        Group::NegsBuilt,
        Group::NegsList,
        Group::Fotufilm,
        Group::FotufilmList,
        Group::Start,
        Group::ListTabs,
        Group::ListClose,
        Group::ListBody,
    ];

    /// The link that opens `family`'s list.
    fn link(family: FilmFamily) -> Group {
        match family {
            FilmFamily::NegsBuilt => Group::NegsList,
            FilmFamily::Fotufilm => Group::FotufilmList,
        }
    }

    fn in_list(self) -> bool {
        matches!(self, Group::ListTabs | Group::ListClose | Group::ListBody)
    }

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
    /// The film list, open on this family's tab.
    list: Option<FilmFamily>,
    list_scroll: ScrollHandle,
}

const WIDTH: f32 = 620.0;
/// The film list beside the card.
const LIST_WIDTH: f32 = 330.0;
/// The film list's sides.
const LIST_SIDE: f32 = 20.0;
/// What ↑ ↓ scroll the film list by: two names.
const LIST_STEP: f32 = 40.0;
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
    app.welcome = Some(Welcome {
        ring: Ring::default(),
        focus: cx.focus_handle(),
        focus_pending: true,
        scroll: ScrollHandle::new(),
        list: None,
        list_scroll: ScrollHandle::new(),
    });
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
    window.focus(&app.focus_handle, cx);
    cx.notify();
}

/// Opens the film list on `family`'s tab (from the top when the tab
/// changes); from the keyboard, the keys go to its tabs.
fn open_list(app: &mut NegsApp, family: FilmFamily, keyboard: bool, window: &mut Window, cx: &mut Context<NegsApp>) {
    let Some(w) = app.welcome.as_mut() else { return };
    if w.list != Some(family) {
        w.list_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
    }
    w.list = Some(family);
    if keyboard {
        w.ring.keyboard_to(Group::ListTabs.stop(), window, cx);
    }
    cx.notify();
}

/// Closes the film list; keys that were in it go back to its link.
fn close_list(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    let Some(w) = app.welcome.as_mut() else { return };
    let Some(family) = w.list.take() else { return };
    if w.ring.focused(window).and_then(Group::of).is_some_and(Group::in_list) {
        w.ring.keyboard_to(Group::link(family).stop(), window, cx);
    }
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
pub fn mouse_down(app: &NegsApp, window: &mut Window, cx: &mut gpui::App) {
    if let Some(w) = &app.welcome {
        w.ring.mouse_down(&w.focus, window, cx);
    }
}

/// Every plain key while the card shows: Return presses the focused link
/// or the list's close button, otherwise Start developing; Esc closes the
/// film list if it's open, otherwise the card; Tab and ⇧Tab go round the
/// stops, ← → move within a row of choices (or the list's tabs), ↑ ↓
/// scroll the list when it has the keys, Space runs the focused control.
/// Keys with ⌘ or Ctrl go on to the menus (Quit, Settings). True if the
/// card took the key.
pub fn key(app: &mut NegsApp, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) -> bool {
    let Some(w) = app.welcome.as_ref() else { return false };
    let Some((k, shift)) = crate::focus::plain_key(event) else { return false };
    let focused = w.ring.focused(window).and_then(Group::of);
    match (k, focused) {
        ("enter" | "space", Some(Group::NegsList)) => open_list(app, FilmFamily::NegsBuilt, true, window, cx),
        ("enter" | "space", Some(Group::FotufilmList)) => open_list(app, FilmFamily::Fotufilm, true, window, cx),
        ("enter" | "space", Some(Group::ListClose)) => close_list(app, window, cx),
        ("escape", _) if w.list.is_some() => close_list(app, window, cx),
        ("enter" | "escape", _) => {
            close(app, window, cx);
            return true;
        }
        ("up" | "down", Some(Group::ListBody)) => {
            w.ring.mark_keyboard();
            let offset = w.list_scroll.offset();
            let max = f32::from(w.list_scroll.max_offset().y);
            let y = (f32::from(offset.y) + if k == "down" { -LIST_STEP } else { LIST_STEP }).clamp(-max, 0.0);
            w.list_scroll.set_offset(gpui::point(offset.x, px(y)));
        }
        ("tab" | "up" | "down", _) => {
            if (focused.is_some() || k == "tab")
                && let Some(to) = w.ring.navigate(focused.map(Group::stop), k, shift, window, cx)
                && Group::of(to).is_some_and(|g| !g.in_list())
                && let Some(b) = w.ring.bounds_of(to)
            {
                crate::focus::reveal(&w.scroll, b);
            }
        }
        ("left" | "right", _) => {
            w.ring.mark_keyboard();
            if let Some(group) = focused {
                step(app, group, if k == "right" { 1 } else { -1 }, window, cx);
            }
        }
        ("space", Some(Group::NegsBuilt)) => {
            let on = app.model.prefs.show_negs_built_films;
            set_negs_built(app, !on, cx);
        }
        ("space", Some(Group::Start)) => {
            close(app, window, cx);
            return true;
        }
        _ => {}
    }
    cx.notify();
    // The app under the card waits.
    true
}

/// ← → in a row of choices: the next choice, applied at once.
fn step(app: &mut NegsApp, group: Group, by: isize, window: &mut Window, cx: &mut Context<NegsApp>) {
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
        Group::NewPhotos => set_without_film(app, by > 0, cx),
        Group::Fotufilm => {
            let current = app.model.fotufilm_films();
            let at = FotufilmFilms::ALL.iter().position(|f| *f == current).unwrap_or(0);
            set_fotufilm(app, FotufilmFilms::ALL[next(at, FotufilmFilms::ALL.len())], cx);
        }
        Group::ListTabs => {
            let current = app.welcome.as_ref().and_then(|w| w.list).unwrap_or(FilmFamily::NegsBuilt);
            let at = FilmFamily::ALL.iter().position(|f| *f == current).unwrap_or(0);
            let to = FilmFamily::ALL[next(at, FilmFamily::ALL.len())];
            if to != current {
                open_list(app, to, false, window, cx);
            }
        }
        Group::NegsBuilt | Group::NegsList | Group::FotufilmList | Group::Start | Group::ListClose | Group::ListBody => {}
    }
}

fn set_negs_built(app: &mut NegsApp, on: bool, cx: &mut Context<NegsApp>) {
    app.model.set_show_negs_built_films(on);
    app.after_model_update(cx);
    cx.notify();
}

fn set_without_film(app: &mut NegsApp, without: bool, cx: &mut Context<NegsApp>) {
    if app.model.new_photos_without_film() != without {
        app.model.set_new_photos_without_film(without);
        app.after_model_update(cx);
        cx.notify();
    }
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
        window.focus(&w.focus, cx);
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
        .child(div().font(title_font).text_size(px(title_size)).line_height(px(title_size * 1.15)).text_color(theme.paper).child(negs_app::i18n::tr_static("Welcome to Negs")))
        .child(
            div()
                .pt(px(4.0))
                .font(sub_font)
                .text_size(px(sub_size))
                .line_height(px(sub_size * 1.35))
                .text_color(theme.dim)
                .child(negs_app::i18n::tr_static("Four choices before you start. Each one lives in Settings afterwards.")),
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
        .child(new_photos_section(app, &w.ring, window, cx))
        .child(films_section(app, &w.ring, window, cx));

    // The list beside the card when both fit, else in its place.
    let list = w.list;
    let alone = list.is_some() && f32::from(window.viewport_size().width) < WIDTH + LIST_WIDTH + 2.0 * 16.0;
    let corner = px(12.0);
    let card = (!alone).then(|| {
        div()
            .id("welcome-card")
            .w(px(WIDTH))
            .max_w_full()
            .flex_shrink_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(theme.panel)
            .border(px(1.5))
            .border_color(theme.line)
            .rounded_tl(corner)
            .rounded_bl(corner)
            .when(list.is_none(), |d| d.rounded_tr(corner).rounded_br(corner))
            .child(header)
            .child(middle)
            .child(footer(app, &w.ring, window, cx))
    });
    let drawer = list.map(|family| list_drawer(app, w, family, alone, window, cx));

    let pair = div()
        .id("welcome-pair")
        .track_focus(&w.focus)
        .min_h_0()
        .max_h_full()
        .max_w_full()
        // Stretched (the default): the list takes the card's height.
        .flex()
        .rounded(corner)
        .shadow(vec![
            gpui::BoxShadow { color: gpui::hsla(0.0, 0.0, 0.0, 0.7 * theme.tokens.shadow_strength()), offset: gpui::point(px(0.0), px(18.0)), blur_radius: px(50.0), spread_radius: px(0.0), inset: false },
            gpui::BoxShadow { color: gpui::hsla(0.0, 0.0, 0.0, 0.5 * theme.tokens.shadow_strength()), offset: gpui::point(px(0.0), px(3.0)), blur_radius: px(10.0), spread_radius: px(0.0), inset: false },
        ])
        .text_color(theme.label)
        .font_family(theme.ui_family.clone())
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .children(card)
        .children(drawer);
    let pair = pair.with_animation("welcome-in", Animation::new(Duration::from_millis(if crate::motion::reduced() { 1 } else { 240 })).with_easing(ease_out_quint()), |pair, k| {
        pair.mt(px(-24.0 * (1.0 - k))).opacity(k)
    });

    // A focused control not drawn now gives the keys back to the card.
    w.ring.settle(&w.focus, window, cx);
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
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(pair)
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

/// One of a segmented control's choices.
fn segment(id: SharedString, title: impl Into<SharedString>, on: bool, theme: &GpuiTheme) -> gpui::Stateful<gpui::Div> {
    let hover = theme.subtle_hover;
    div()
        .id(id)
        .px(px(10.0))
        .py(px(5.0))
        .font(theme.ui_font(gpui::FontWeight::NORMAL))
        .text_size(px(12.0))
        .line_height(px(15.0))
        .whitespace_nowrap()
        .cursor_pointer()
        .when(on, |d| d.bg(theme.fill).text_color(theme.on_fill))
        .when(!on, |d| d.text_color(theme.label).hover(move |s| s.bg(hover)))
        .child(title.into())
}

fn segments(theme: &GpuiTheme) -> gpui::Div {
    div().flex().rounded(px(6.0)).border_1().border_color(theme.track).overflow_hidden()
}

/// What the choice for new photographs means, in a line or two.
fn new_photos_text(without: bool) -> &'static str {
    if without {
        "The camera’s own picture. Folders are ready at once; crop and sliders wait for a film."
    } else {
        "A print straight away. A big folder develops in the background for a few minutes."
    }
}

/// On the new-photograph film, or without one until it's chosen.
fn new_photos_section(app: &NegsApp, ring: &Ring, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let theme = &app.theme;
    let without = app.model.new_photos_without_film();
    let film = app.model.new_photo_stocks().0;
    // Before the catalog arrives the film has no name yet.
    let on_film = app.model.stocks.iter().find(|s| !s.paper && s.id == film).map_or_else(|| "On a film".to_string(), |s| format!("On {}", s.name));
    let control = segments(theme)
        .child(segment("welcome-new-on-film".into(), on_film, !without, theme).on_click(cx.listener(|app, _, _w, cx| set_without_film(app, false, cx))))
        .child(segment("welcome-new-without".into(), "Without a film", without, theme).on_click(cx.listener(|app, _, _w, cx| set_without_film(app, true, cx))));
    let control = ring.look(Group::NewPhotos.stop(), None, theme.paper, window, cx).wrap(control);
    let row = div().pt(px(12.0)).child(film_row("Open them", new_photos_text(without).into(), None, control, theme));
    section(section_head("New photographs", "You can change the film and paper later in Settings.", theme, window), row).into_any_element()
}

/// A film family's row: its title, description and the link to its list,
/// the control at the right.
fn film_row(title: &'static str, text: String, link: Option<AnyElement>, control: AnyElement, theme: &GpuiTheme) -> gpui::Div {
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
                .child(div().font(text_font).text_size(px(text_size)).line_height(px(text_size * 1.35)).text_color(theme.dim).child(text))
                .children(link.map(|l| div().pt(px(3.0)).flex().child(l))),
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
    // Stops go in the order they're drawn: each link after its family's control.
    let negs_link = list_link(app, ring, FilmFamily::NegsBuilt, window, cx);
    let chosen = app.model.fotufilm_films();
    let mut segments = segments(theme);
    for films in FotufilmFilms::ALL {
        segments = segments.child(
            segment(format!("welcome-fotufilm-{}", films.key()).into(), films.title(), films == chosen, theme)
                .on_click(cx.listener(move |app, _, _w, cx| set_fotufilm(app, films, cx))),
        );
    }
    let segments = ring.look(Group::Fotufilm.stop(), None, theme.paper, window, cx).wrap(segments);
    let fotufilm_link = list_link(app, ring, FilmFamily::Fotufilm, window, cx);
    let rows = div()
        .pt(px(12.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        .child(film_row("Negs-built films", counts.negs_built_text(), negs_link, switch, theme))
        .child(film_row("Fotufilm films", counts.fotufilm_text(), fotufilm_link, segments, theme));
    section(section_head("Films", "The core films are always there. Two more families can join them.", theme, window), rows).into_any_element()
}

/// "See all N ›": opens the family's film list (none before the catalog
/// arrives).
fn list_link(app: &NegsApp, ring: &Ring, family: FilmFamily, window: &Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    let n = family.count(&welcome_counts(&app.model.stocks));
    if n == 0 {
        return None;
    }
    let theme = &app.theme;
    let link = div()
        .id(SharedString::from(format!("welcome-see-all-{family:?}")))
        .font(theme.ui_font(gpui::FontWeight::SEMIBOLD))
        .text_size(px(12.0))
        .line_height(px(16.0))
        .text_color(theme.accent)
        .cursor_pointer()
        .hover(|s| s.opacity(0.8))
        .child(format!("See all {n} ›"))
        .on_click(cx.listener(move |app, _, window, cx| open_list(app, family, false, window, cx)));
    Some(ring.look(Group::link(family).stop(), None, theme.paper, window, cx).wrap(link))
}

/// The film list (artboard A2): a tab per family, its films by kind, and a
/// note at the foot. Beside the card it has the card's height and its
/// right-hand corners; `alone` (a narrow window), it's card-sized itself.
fn list_drawer(app: &NegsApp, w: &Welcome, family: FilmFamily, alone: bool, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let theme = &app.theme;
    let ring = &w.ring;
    let corner = px(12.0);
    let counts = welcome_counts(&app.model.stocks);

    let tabs_look = ring.look(Group::ListTabs.stop(), None, theme.paper, window, cx);
    let mut tabs = div().flex().items_end().gap(px(20.0));
    for f in FilmFamily::ALL {
        let on = f == family;
        let (font, size) = theme.serif_spec(17.0, if on { 700.0 } else { 500.0 }, false);
        let tab = div()
            .id(SharedString::from(format!("welcome-list-tab-{f:?}")))
            .flex()
            .items_baseline()
            .gap(px(5.0))
            .pt(px(3.0))
            .pb(px(8.0))
            .mb(px(-1.0))
            .border_b_2()
            .border_color(if on { theme.accent } else { gpui::transparent_black() })
            .cursor_pointer()
            .child(div().font(font).text_size(px(size)).line_height(px(size * 1.25)).text_color(if on { theme.paper } else { theme.dim }).child(f.title()))
            .child(div().font(theme.ui_font(gpui::FontWeight::NORMAL)).text_size(px(12.0)).text_color(theme.dim).child(f.count(&counts).to_string()))
            .on_click(cx.listener(move |app, _, window, cx| open_list(app, f, false, window, cx)));
        // The box clears the title on every side.
        let boxed = on && tabs_look.boxed;
        tabs = tabs.child(if on {
            tabs_look.wrapper(tab, false).when(boxed, |d| d.child(crate::focus::focus_box(theme.paper, 5.0, 0.0))).into_any_element()
        } else {
            tab.into_any_element()
        });
    }

    let dim = theme.dim;
    let label = theme.label;
    let close_button = div()
        .id("welcome-list-close")
        .size(px(24.0))
        .mb(px(6.0))
        .rounded(px(4.0))
        .cursor_pointer()
        .hover(|s| s.bg(theme.subtle_hover))
        .child(
            gpui::canvas(|_b, _w, _cx| {}, move |b: Bounds<gpui::Pixels>, (), window, _cx| {
                let (cx0, cy0) = (f32::from(b.origin.x + b.size.width / 2.0), f32::from(b.origin.y + b.size.height / 2.0));
                for (dx, dy) in [(1.0, 1.0), (1.0, -1.0)] {
                    let mut p = gpui::PathBuilder::stroke(px(1.5));
                    p.move_to(gpui::point(px(cx0 - 4.0 * dx), px(cy0 - 4.0 * dy)));
                    p.line_to(gpui::point(px(cx0 + 4.0 * dx), px(cy0 + 4.0 * dy)));
                    if let Ok(path) = p.build() {
                        window.paint_path(path, dim);
                    }
                }
            })
            .size_full(),
        )
        .on_click(cx.listener(|app, _, window, cx| close_list(app, window, cx)));
    let close_button = ring.look(Group::ListClose.stop(), None, theme.paper, window, cx).wrap(close_button);

    let header = div()
        .flex_none()
        .flex()
        .items_end()
        .pt(px(17.0))
        .px(px(LIST_SIDE))
        .border_b_1()
        .border_color(theme.line)
        .child(tabs)
        .child(div().flex_1())
        .child(close_button);

    // The films, struck through where the card's choices hide them.
    let shown = |s: &negs_app::state::Stock| match family {
        FilmFamily::NegsBuilt => app.model.prefs.show_negs_built_films,
        FilmFamily::Fotufilm => app.model.fotufilm_films().lists(s),
    };
    let mut body = div()
        .id("welcome-list-body")
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&w.list_scroll)
        .pt(px(14.0))
        .px(px(LIST_SIDE))
        .pb(px(6.0))
        .flex()
        .flex_col();
    for g in family_groups(&app.model.stocks, family) {
        let mut kind = div()
            .pb(px(10.0))
            .flex()
            .flex_col()
            .child(div().pb(px(3.0)).child(crate::widgets::controls::tracked_caps(format!("{} · {}", g.title, g.stocks.len()), 10.0, dim, false, theme, window)));
        for stock in g.stocks {
            let hidden = !shown(stock);
            kind = kind.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(5.0))
                    .font(theme.ui_font(gpui::FontWeight::NORMAL))
                    .text_size(px(13.0))
                    .line_height(px((13.0f32 * 1.55).round()))
                    .text_color(if hidden { theme.track } else { label })
                    .when(hidden, |d| d.line_through())
                    .child(stock.name.clone())
                    .when(negs_app::state::sampled(stock), |d| d.child(sampled_mark(theme))),
            );
        }
        body = body.child(kind);
    }
    let body_look = ring.look(Group::ListBody.stop(), None, theme.paper, window, cx);
    let body_boxed = body_look.boxed;
    let body = body_look
        .wrapper(body, false)
        // Beside the card, no height of its own: the card sets the list's,
        // and this takes what's left. Alone, as tall as the window lets it.
        .when(!alone, |d| d.h(px(0.0)))
        .flex_grow(1.0)
        .min_h_0()
        .when(body_boxed, |d| d.child(crate::focus::focus_box(theme.paper, -4.0, -4.0)));

    let (note_font, note_size) = theme.serif_spec(12.0, 400.0, true);
    let note = match family {
        FilmFamily::NegsBuilt if alone => "Struck through: hidden by your choice in the card.",
        FilmFamily::NegsBuilt => "Struck through: hidden by your choice on the left.",
        FilmFamily::Fotufilm => "modelled from sample photographs; From datasheets hides these",
    };
    let foot = div()
        .flex_none()
        .flex()
        .items_start()
        .gap(px(6.0))
        .pt(px(10.0))
        .px(px(LIST_SIDE))
        .pb(px(14.0))
        .border_t_1()
        .border_color(theme.line)
        .font(note_font)
        .text_size(px(note_size))
        .text_color(dim)
        .line_height(px(16.0))
        .when(family == FilmFamily::Fotufilm, |d| d.child(div().pt(px(5.0)).child(sampled_mark(theme))))
        .child(div().flex_1().min_w_0().child(note));

    let drawer = div()
        .id("welcome-list")
        .flex()
        .flex_col()
        .min_h_0()
        .overflow_hidden()
        .bg(theme.canvas)
        .border(px(1.5))
        .border_color(theme.line)
        .when(alone, |d| d.w(px(WIDTH)).max_w_full().rounded(corner))
        .when(!alone, |d| d.w(px(LIST_WIDTH)).flex_shrink_0().ml(px(-1.5)).rounded_tr(corner).rounded_br(corner))
        .child(header)
        .child(body)
        .child(foot);
    drawer
        .with_animation(
            "welcome-list-in",
            Animation::new(Duration::from_millis(if crate::motion::reduced() { 1 } else { 160 })).with_easing(ease_out_quint()),
            |d, k| d.opacity(k),
        )
        .into_any_element()
}

/// The ring after a film modelled from sample photographs: 7 px, hollow,
/// in `accent`.
fn sampled_mark(theme: &GpuiTheme) -> gpui::Div {
    div().flex_none().size(px(7.0)).rounded_full().border(px(1.3)).border_color(theme.accent)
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
                .shadow(vec![gpui::BoxShadow { color: gpui::hsla(0.0, 0.0, 0.0, 0.35), offset: gpui::point(px(0.0), px(1.0)), blur_radius: px(2.0), spread_radius: px(0.0), inset: false }]),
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
        .child(negs_app::i18n::tr_static("Start developing"))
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
        .child(div().flex_1().min_w_0().font(note_font).text_size(px(note_size)).text_color(theme.dim).child(negs_app::i18n::tr_static("Photos you’ve already edited keep their films.")))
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
        // The card alone: each film link after its family's control.
        let card: Vec<Stop> = Group::ALL.iter().filter(|g| !g.in_list()).map(|g| g.stop()).collect();
        assert_eq!(crate::focus::next_stop(&card, None, true), Some(Group::Themes.stop()));
        assert_eq!(crate::focus::next_stop(&card, Some(Group::NegsBuilt.stop()), true), Some(Group::NegsList.stop()));
        assert_eq!(crate::focus::next_stop(&card, Some(Group::FotufilmList.stop()), true), Some(Group::Start.stop()));
        assert_eq!(crate::focus::next_stop(&card, Some(Group::Start.stop()), true), Some(Group::Themes.stop()), "wraps");
        // With the film list open, its stops follow the card's.
        assert_eq!(crate::focus::next_stop(&order, Some(Group::Start.stop()), true), Some(Group::ListTabs.stop()));
        assert_eq!(crate::focus::next_stop(&order, Some(Group::ListBody.stop()), true), Some(Group::Themes.stop()));
        assert_eq!(Group::link(FilmFamily::Fotufilm), Group::FotufilmList);
        assert_eq!(Group::of(Stop::Setting(0, 0)), None);
    }
}
