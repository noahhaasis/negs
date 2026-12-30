//! The lens list (Prep › Lens): beside its row as the film list is beside
//! its card, over the canvas. `negs_app::lens_list` has its groups and
//! places, `negs_app::model::lens` the visit.
//!
//! Search has the keys from the start: ↑ ↓ try the lenses, Return keeps the
//! one tried, Esc goes back; a click on a lens tries it, one outside keeps.

use gpui::{
    AnyElement, App, Bounds, Context, FontWeight, KeyDownEvent, MouseButton, MouseDownEvent, PathBuilder, Pixels, ScrollDelta,
    ScrollEvent, SharedString, Window, canvas, div, point, prelude::*, px,
};
use negs_app::inspector_view::{Kind, schema};
use negs_app::lens_list::{self as list, Category, Row};
use negs_app::model::Model;
use negs_app::stock_list::{GAP, MARGIN, PAD_X, TIP};
use negs_app::tray_rules::WHEEL_NOTCH;

use crate::NegsApp;
use crate::focus::Stop;
use crate::theme_gpui::{GpuiTheme, hex, one_line};
use crate::tray::pencil_under;
use crate::widgets::text_input::{InlineTextState, TextInputOutcome, TextPlace, edited_text, text_pointer};

pub struct LensView {
    pub search: InlineTextState,
    scroll: f64,
    viewport: f64,
    open: bool,
    /// The row last brought into view, and the query and category it was in.
    shown: (Option<usize>, String, Category, bool),
}

/// What a key does to the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LensKey {
    Step(bool),
    Keep,
    GoBack,
}

pub fn lens_key(key: &str, command: bool) -> Option<LensKey> {
    match key {
        _ if command => None,
        "up" => Some(LensKey::Step(false)),
        "down" => Some(LensKey::Step(true)),
        "enter" => Some(LensKey::Keep),
        "escape" => Some(LensKey::GoBack),
        _ => None,
    }
}

impl LensView {
    pub fn new(cx: &mut Context<NegsApp>) -> Self {
        Self {
            search: InlineTextState::new(cx.focus_handle(), ""),
            scroll: 0.0,
            viewport: 400.0,
            open: false,
            shown: Default::default(),
        }
    }

    pub fn is_search_focused(&self, window: &Window) -> bool {
        self.search.is_focused(window)
    }

    /// Follows the model: Search takes the keys as the list opens, and the
    /// lens tried stays in view.
    fn sync(&mut self, model: &Model, window: &mut Window, cx: &mut App) {
        let Some(visit) = model.lens_list() else {
            if std::mem::take(&mut self.open) && self.search.is_focused(window) {
                window.blur(cx);
            }
            return;
        };
        if !std::mem::replace(&mut self.open, true) {
            self.scroll = 0.0;
            self.shown = Default::default();
            self.search.begin(String::new(), false);
            let handle = self.search.focus_handle.clone();
            window.focus(&handle, cx);
        }
        if self.search.text() != visit.query {
            self.search.sync_external(visit.query.clone());
        }
        let now = (visit.at, visit.query.clone(), visit.category, visit.lenses.is_some());
        let groups = model.lens_groups();
        let (_, rows, content) = list::layout(&groups);
        if now != self.shown {
            // A new list starts at its top, unless the lens in use is in it.
            if (&now.1, now.2, now.3) != (&self.shown.1, self.shown.2, self.shown.3) {
                self.scroll = 0.0;
            }
            if let Some(&(y, _)) = visit.at.and_then(|at| rows.get(at)) {
                self.scroll = list::reveal(self.scroll, y, self.viewport, content);
            }
            self.shown = now;
        }
        self.scroll = self.scroll.clamp(0.0, (content - self.viewport).max(0.0));
    }

    /// How much of the canvas column's right side the open list covers.
    pub fn cover_width(&self, model: &Model, canvas_width: f64) -> Option<f64> {
        model.lens_list()?;
        (canvas_width > 1.0).then(|| GAP + width(canvas_width))
    }

    /// The list's keys, typed in Search or not. True if it took one.
    pub fn handle_key_down(&mut self, event: &KeyDownEvent, model: &mut Model, window: &mut Window, cx: &mut Context<NegsApp>) -> bool {
        if model.lens_list().is_none() {
            return false;
        }
        let m = event.keystroke.modifiers;
        let Some(key) = lens_key(&event.keystroke.key, m.control || m.platform || m.alt) else { return false };
        match key {
            LensKey::Step(down) => model.step_lens(down),
            LensKey::Keep => model.end_lens_list(true),
            LensKey::GoBack => model.end_lens_list(false),
        }
        self.sync(model, window, cx);
        cx.notify();
        true
    }
}

fn width(column: f64) -> f64 {
    list::WIDTH.min(column - GAP - MARGIN).max(200.0)
}

fn close(this: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    cx.stop_propagation();
    this.model.end_lens_list(true);
    this.lens_view.sync(&this.model, window, cx);
    this.after_model_update(cx);
    cx.notify();
}

/// The open list over the canvas column, with a clear layer under it that
/// keeps the lens on a click outside. None while it's closed.
pub fn render_lens_list(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    app.lens_view.sync(&app.model, window, cx);
    let visit = app.model.lens_list()?.clone();
    let theme = app.theme.clone();
    let film = theme.tokens.film;
    let (film_paper, film_label, film_dim, film_line, accent) = (hex(film.paper), hex(film.label), hex(film.dim), hex(film.line), hex(film.accent));
    let ground = theme.film;

    let column = app.tray.column_place.get();
    let (col_top, col_w, col_h) = column.map_or((0.0, 1200.0, 800.0), |c| (f32::from(c.origin.y) as f64, f32::from(c.size.width) as f64, f32::from(c.size.height) as f64));
    let groups = app.model.lens_groups();
    let (titles, rows, content) = list::layout(&groups);
    let room = (col_h - GAP - MARGIN).max(200.0);
    // As tall as it can be: groups and Search change what's in it.
    let height = room.min(640.0);
    let viewport = (height - list::HEADER - list::FOOT - 2.0).max(1.0);
    if (viewport - app.lens_view.viewport).abs() > 0.5 {
        app.lens_view.viewport = viewport;
        app.lens_view.shown = Default::default();
        app.lens_view.sync(&app.model, window, cx);
    }
    let scroll = app.lens_view.scroll;

    // Beside the Lens row, where that is on screen.
    let row_id = schema::rows().iter().position(|r| r.kind == Kind::Lens)?;
    let row = app.inspector.focus.bounds_of(Stop::Row(row_id)).map_or(col_top + 60.0, |b| f32::from(b.origin.y + b.size.height / 2.0) as f64) - col_top;
    let top = (row - height / 2.0).clamp(GAP, (col_h - MARGIN - height).max(GAP));
    let tip_y = row.clamp(top + 16.0, top + height - 16.0);

    let (title_font, title_size) = theme.serif_spec(14.0, 400.0, true);
    let (name_font, name_size) = theme.serif_spec(15.0, 400.0, false);
    let (tried_font, _) = theme.serif_spec(15.0, 600.0, false);
    let (words_font, words_size) = theme.serif_spec(13.0, 400.0, true);
    let (none_font, none_size) = theme.serif_spec(15.0, 400.0, true);
    let hot = film_paper.opacity(0.06);
    let decimal = negs_app::host::decimal_separator();

    let mut children: Vec<AnyElement> = vec![];
    let in_view = |y: f64, h: f64| y + h > scroll && y < scroll + viewport;
    for (y, title) in titles.iter().filter(|(y, _)| in_view(*y, list::HEAD)) {
        children.push(
            div()
                .absolute()
                .left(px(PAD_X as f32))
                .top(px((y - scroll) as f32 + 8.0))
                .font(title_font.clone())
                .text_size(px(title_size))
                .text_color(film_dim)
                .child(title.to_string())
                .into_any_element(),
        );
    }
    if let Some(lenses) = &visit.lenses {
        for (at, &(y, row)) in rows.iter().enumerate().filter(|(_, (y, _))| in_view(*y, list::ROW)) {
            let (name, words) = match row {
                Row::Own => {
                    let (name, words) = list::own_words(lenses);
                    (name, words.to_string())
                }
                Row::Lens(i) => (lenses.all[i].name.clone(), list::words(&lenses.all[i], lenses, decimal)),
            };
            let tried = visit.at == Some(at);
            children.push(
                div()
                    .id(SharedString::from(format!("lens-{at}")))
                    .absolute()
                    .left_0()
                    .right_0()
                    .top(px((y - scroll) as f32))
                    .h(px(list::ROW as f32))
                    .px(px(PAD_X as f32))
                    .flex()
                    .flex_col()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(hot))
                    .when(tried, |el| el.bg(film_paper.opacity(0.10)))
                    .tooltip(crate::tooltip::tip(name.clone(), &theme))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.model.try_lens(at, row);
                            this.lens_view.sync(&this.model, window, cx);
                            this.after_model_update(cx);
                            cx.notify();
                        }),
                    )
                    .when(tried, |el| el.child(div().absolute().left_0().top(px(7.0)).bottom(px(7.0)).w(px(2.0)).bg(accent)))
                    .child(
                        div()
                            .w_full()
                            .font(if tried { tried_font.clone() } else { name_font.clone() })
                            .text_size(px(name_size))
                            .line_height(px(19.0))
                            .text_color(if tried { film_paper } else { film_label })
                            .map(one_line)
                            .child(name),
                    )
                    .child(div().w_full().font(words_font.clone()).text_size(px(words_size)).line_height(px(16.0)).text_color(film_dim).map(one_line).child(words))
                    .into_any_element(),
            );
        }
    }
    let empty = match &visit.lenses {
        None => Some("Reading the lenses\u{2026}"),
        Some(lenses) if rows.iter().all(|(_, row)| *row == Row::Own) => Some(list::no_match(lenses)),
        _ => None,
    };
    let body = div()
        .id("lens-list-rows")
        .relative()
        .flex_1()
        .w_full()
        .overflow_hidden()
        .on_scroll(cx.listener(move |this, event: &ScrollEvent, _window, cx| {
            let dy = match event.delta {
                ScrollDelta::Pixels(p) => f32::from(p.y) as f64,
                ScrollDelta::Lines(l) => l.y as f64 * WHEEL_NOTCH * 0.5,
            };
            let view = &mut this.lens_view;
            view.scroll = (view.scroll - dy).clamp(0.0, (content - view.viewport).max(0.0));
            cx.stop_propagation();
            cx.notify();
        }))
        .when_some(empty, |el, words| {
            el.child(
                div()
                    .absolute()
                    .left(px(PAD_X as f32))
                    .right(px(PAD_X as f32))
                    .top(px(content as f32 + 18.0))
                    .font(none_font)
                    .text_size(px(none_size))
                    .line_height(px(20.0))
                    .text_color(film_dim)
                    .child(words),
            )
        })
        .children(children);

    let popup = div()
        .id("lens-list")
        .occlude()
        .absolute()
        .right(px(GAP as f32))
        .top(px(top as f32))
        .w(px(width(col_w) as f32))
        .h(px(height as f32))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(ground)
        .border_1()
        .border_color(film_line)
        .rounded(px(10.0))
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(render_header(app, &visit, &theme, window, cx))
        .child(body)
        .child(render_foot(&theme, cx));

    // A notch out of the list's right edge, at the row.
    let tip = canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, (), window, _| {
            let o = bounds.origin;
            let tip = TIP as f32;
            let outline = |mut path: PathBuilder, closed: bool| {
                path.move_to(o);
                path.line_to(point(o.x + px(tip), o.y + px(tip)));
                path.line_to(point(o.x, o.y + px(2.0 * tip)));
                if closed {
                    path.close();
                }
                path.build()
            };
            if let Ok(path) = outline(PathBuilder::fill(), true) {
                window.paint_path(path, ground);
            }
            if let Ok(path) = outline(PathBuilder::stroke(px(1.0)), false) {
                window.paint_path(path, film_line);
            }
        },
    )
    .absolute()
    .left(px((col_w - GAP - 1.0) as f32))
    .top(px((tip_y - TIP) as f32))
    .w(px(TIP as f32 + 1.0))
    .h(px(2.0 * TIP as f32));

    let scrim = div()
        .id("lens-list-scrim")
        .absolute()
        .inset_0()
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, window, cx| close(this, window, cx)))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, _: &MouseDownEvent, window, cx| close(this, window, cx)));

    Some(div().absolute().inset_0().child(scrim).child(popup).child(tip).into_any_element())
}

/// Search over the categories, as the film list's.
fn render_header(app: &NegsApp, visit: &negs_app::model::lens::LensVisit, theme: &GpuiTheme, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let film = theme.tokens.film;
    let (film_paper, film_label, film_dim, film_line) = (hex(film.paper), hex(film.label), hex(film.dim), hex(film.line));
    let (font, size) = theme.serif_spec(15.0, 400.0, true);
    let (tab_font, tab_size) = theme.serif_spec(14.0, 400.0, true);
    let search = &app.lens_view.search;
    let focused = search.is_focused(window);
    let typed = edited_text(&search.buffer, film_paper.opacity(0.22), px(0.0), film_paper, 1.0, size + 1.0);
    let pointer = text_pointer(search, TextPlace::default(), font.clone(), size, cx, |this: &mut NegsApp| Some(&mut this.lens_view.search));
    let placeholder = visit.lenses.as_ref().map_or_else(|| "Search lenses".to_string(), |l| format!("Search {} lenses", l.all.len()));
    let query = visit.query.clone();

    let field = div()
        .id("lens-search-box")
        .track_focus(&search.focus_handle)
        .key_context("TextInput")
        .relative()
        .flex()
        .items_center()
        .w_full()
        .h(px(24.0))
        .pb(px(2.0))
        .font(font)
        .text_size(px(size))
        .cursor_text()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            cx.stop_propagation();
            if this.lens_view.handle_key_down(event, &mut this.model, window, cx) {
                return this.after_model_update(cx);
            }
            if let TextInputOutcome::Changed = this.lens_view.search.handle_key_event(event, cx) {
                search_changed(this, window, cx);
            }
            cx.notify();
        }))
        .child(
            div()
                .flex()
                .items_center()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_color(film_paper)
                .child(if focused { typed } else { div().child(query.clone()) })
                .when(query.is_empty(), |el| el.child(div().text_color(film_dim).child(placeholder))),
        )
        .child(pointer)
        .when(focused, |el| el.child(pencil_under(theme, 5.0, 3.0)))
        .when(!focused, |el| el.child(div().absolute().left_0().right_0().bottom_0().h(px(1.0)).bg(film_line)));

    let searching = !query.trim().is_empty();
    let focal = visit.lenses.as_ref().is_none_or(|l| l.focal.is_some());
    let tabs = Category::shown(focal).iter().map(|&category| {
        let active = category == visit.category && !searching;
        div()
            .id(category.title())
            .relative()
            .flex_shrink_0()
            .pb(px(4.0))
            .cursor_pointer()
            .font(tab_font.clone())
            .text_size(px(tab_size))
            .line_height(px((tab_size * 1.25).round()))
            .text_color(if active { film_paper } else { film_label })
            .hover(move |s| s.text_color(film_paper))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.model.set_lens_query("");
                    this.model.set_lens_category(category);
                    this.lens_view.sync(&this.model, window, cx);
                    cx.notify();
                }),
            )
            .when(active, |el| el.child(pencil_under(theme, 5.0, 0.0)))
            .child(category.title())
    });

    div()
        .w_full()
        .h(px(list::HEADER as f32))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .justify_between()
        .pt(px(12.0))
        .pb(px(8.0))
        .px(px(PAD_X as f32))
        .border_b_1()
        .border_color(film_line)
        .child(field)
        .child(div().w_full().h(px(26.0)).flex().items_center().gap(px(15.0)).children(tabs))
        .into_any_element()
}

/// The list follows what is typed.
pub fn search_changed(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    let query = app.lens_view.search.text().to_string();
    app.model.set_lens_query(&query);
    app.lens_view.sync(&app.model, window, cx);
}

fn render_foot(theme: &GpuiTheme, cx: &mut Context<NegsApp>) -> AnyElement {
    let film = theme.tokens.film;
    let (words_font, words_size) = theme.serif_spec(13.5, 400.0, true);
    let (done_font, done_size) = theme.serif_spec(15.0, 600.0, false);
    div()
        .flex()
        .items_center()
        .justify_between()
        .w_full()
        .h(px(list::FOOT as f32))
        .flex_shrink_0()
        .px(px(PAD_X as f32))
        .border_t_1()
        .border_color(hex(film.line))
        .child(
            div()
                .flex()
                .items_baseline()
                .gap(px(4.0))
                .font(words_font)
                .text_size(px(words_size))
                .text_color(hex(film.dim))
                // The Newsreader subset has no arrows.
                .child(div().font(theme.ui_font(FontWeight::NORMAL)).text_size(px(words_size * 0.9)).child("↑ ↓"))
                .child("to try · Return keeps · Esc goes back"),
        )
        .child(
            div()
                .id("lens-list-done")
                .cursor_pointer()
                .font(done_font)
                .text_size(px(done_size))
                .text_color(hex(film.paper))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, window, cx| close(this, window, cx)))
                .child("Done"),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_keys() {
        assert_eq!(lens_key("down", false), Some(LensKey::Step(true)));
        assert_eq!(lens_key("escape", false), Some(LensKey::GoBack));
        assert_eq!(lens_key("enter", false), Some(LensKey::Keep));
        assert_eq!(lens_key("a", false), None);
        assert_eq!(lens_key("up", true), None);
    }
}
