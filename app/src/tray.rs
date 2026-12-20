//! The film and paper lists (the GPUI app): what the tray under the
//! photograph was, opened from the inspector's cards (`stock_cards.rs`)
//! and laid beside them, over the canvas.
//!
//! Driven by `negs_app::tray_rules` (groups, tiles, stepping, the visit)
//! and `negs_app::stock_list` (two compact columns down a scrolling list,
//! with Search above a single-row category bar at its top, and the foot):
//! - film inks (`Theme.Film`), compact 186 × 104 tiles and their stars
//! - only the tiles in view drawn; their pictures through `TileImageCache`,
//!   released when the list closes
//! - a click on a group in the top bar glides there in 250 ms
//! - ← → step through the stocks, ↑ ↓ down the columns, Return keeps,
//!   Esc goes back; a click outside keeps.

use std::time::Instant;

use gpui::{
    AnyElement, App, Bounds, ClipboardItem, ContentMask, Context, Corners, FocusHandle, FontWeight, Hsla,
    KeyDownEvent, MouseButton, MouseDownEvent, PathBuilder, Pixels, ScrollDelta, ScrollEvent,
    SharedString, Window, canvas, div, fill, point, prelude::*, px,
};
use negs_app::model::Model;
use negs_app::previews::Target;
use negs_app::stock_list as list;
use negs_app::tray_rules::{self as rules, Key, Section, TrayKey};

use crate::NegsApp;
use crate::print;
use crate::stock_cards::Place;
use crate::theme_gpui::{GpuiTheme, hex};
use crate::tile_cache::{TileImageCache, cover_bounds};

/// Maps a GPUI keystroke key name to `negs_app::tray_rules::Key`.
pub fn map_key_name(key: &str) -> Key {
    match key {
        "escape" => Key::Escape,
        "enter" => Key::Return,
        "left" => Key::Left,
        "right" => Key::Right,
        _ => Key::Other,
    }
}

/// Resolves a key press while the list is open using `tray_rules::tray_key`.
pub fn resolve_tray_key(key: &str, command: bool, typing: bool) -> TrayKey {
    rules::tray_key(map_key_name(key), command, typing)
}

/// ↑ ↓ while the list is open and nothing is typed: down the columns.
pub fn row_key(key: &str, command: bool, typing: bool) -> Option<bool> {
    if command || typing {
        return None;
    }
    match key {
        "up" => Some(false),
        "down" => Some(true),
        _ => None,
    }
}

/// The scroll offset after a wheel or touchpad turn (`dy` positive when
/// the content is pulled down, as GPUI gives it).
pub fn wheel_scroll_offset(offset: f64, dy: f64, visible: f64, content: f64) -> f64 {
    list::scrolled(offset, -dy, visible, content)
}

#[derive(Clone, Copy, Debug)]
struct Glide {
    from: f64,
    to: f64,
    started: Instant,
}

/// The open list's state.
pub struct TrayState {
    pub tile_cache: TileImageCache,
    /// How far down the list is scrolled.
    scroll: f64,
    /// The scrolling column's height on screen, and the list's.
    viewport: f64,
    height: f64,
    /// The room the canvas column has for it.
    room: f64,
    glide: Option<Glide>,
    /// The group the rail last jumped to, and the offset the jump rests at.
    jumped: Option<(usize, f64)>,
    /// Last synced list (`Some(paper)` when open, `None` when closed).
    was_open: Option<bool>,
    last_current: String,
    last_in_favourites: bool,
    last_query: String,
    shown_scan: bool,
    search_focus: FocusHandle,
    search_cursor: usize,
    search_select_all: bool,
    hovered_tile: Option<(usize, usize)>,
    /// The rail's group under the pointer, and whether the lock's is.
    hovered_index: Option<usize>,
    hovered_keep: bool,
    /// Where the film (0) and paper (1) cards were drawn, and the canvas column.
    pub card_places: [Place; 2],
    pub column_place: Place,
}

impl TrayState {
    pub fn new(cx: &mut Context<NegsApp>) -> Self {
        Self {
            tile_cache: TileImageCache::new(),
            scroll: 0.0,
            viewport: list::MIN_HEIGHT - list::HEADER - list::FOOT,
            height: list::MIN_HEIGHT,
            room: 800.0,
            glide: None,
            jumped: None,
            was_open: None,
            last_current: String::new(),
            last_in_favourites: true,
            last_query: String::new(),
            shown_scan: false,
            search_focus: cx.focus_handle(),
            search_cursor: 0,
            search_select_all: false,
            hovered_tile: None,
            hovered_index: None,
            hovered_keep: false,
            card_places: Default::default(),
            column_place: Default::default(),
        }
    }

    pub fn scroll_offset(&self) -> f64 {
        self.scroll
    }

    pub fn is_search_focused(&self, window: &Window) -> bool {
        self.search_focus.is_focused(window)
    }

    pub fn clear_cache(&mut self, window: &mut Window) {
        self.tile_cache.clear(window);
    }

    /// Steps an active glide. Returns `true` if still animating.
    pub fn step_glide(&mut self, now: Instant) -> bool {
        let Some(glide) = self.glide else {
            return false;
        };
        let elapsed_ms = now.saturating_duration_since(glide.started).as_secs_f64() * 1000.0;
        self.scroll = rules::glide(glide.from, glide.to, elapsed_ms);
        if elapsed_ms >= rules::GLIDE_MS {
            self.scroll = glide.to;
            self.glide = None;
            false
        } else {
            true
        }
    }

    /// Starts a 250 ms glide to `target` (clamped).
    pub fn start_glide_to(&mut self, target: f64, sections: &[Section]) {
        let clamped = list::clamp(target, self.viewport, list::content_height(sections));
        if (clamped - self.scroll).abs() < 0.5 {
            self.scroll = clamped;
            self.glide = None;
            return;
        }
        self.glide = Some(Glide { from: self.scroll, to: clamped, started: Instant::now() });
    }

    /// Glides to group `section_idx`, its title at the column's top.
    pub fn jump_to_section(&mut self, section_idx: usize, sections: &[Section]) {
        if let Some(&top) = list::tops(sections).get(section_idx) {
            let content = list::content_height(sections);
            let target = list::jump(top, self.viewport, content);
            self.start_glide_to(target, sections);
            self.jumped = Some((section_idx, list::clamp(target, self.viewport, content)));
        }
    }

    /// A wheel or touchpad turn, cancelling a glide.
    pub fn scroll_by_wheel(&mut self, dy: f64, sections: &[Section]) {
        self.glide = None;
        self.jumped = None;
        self.scroll = wheel_scroll_offset(self.scroll, dy, self.viewport, list::content_height(sections));
    }

    /// Follows `Model`: on opening, the list's height and the current tile
    /// in the middle; then the tile tried kept in view. Releases the
    /// pictures as the list closes.
    pub fn sync_from_model(&mut self, model: &Model, window: &mut Window, cx: &mut App) {
        let Some(paper) = model.tray_shown() else {
            if self.was_open.take().is_some() {
                self.tile_cache.clear(window);
                self.glide = None;
                self.jumped = None;
                self.hovered_tile = None;
                self.last_query.clear();
                self.search_cursor = 0;
                self.search_select_all = false;
                if self.search_focus.is_focused(window) {
                    window.blur(cx);
                }
            }
            return;
        };
        let Some(visit) = model.tray() else {
            return;
        };

        let opened = self.was_open.replace(paper) != Some(paper);
        let sections = model.tray_sections();
        let current = model.tray_current(paper, visit.read_as);
        if opened {
            self.height = list::height(&sections, self.room);
        }
        self.height = self.height.min(self.room.max(list::HEADER + list::FOOT + 60.0));
        self.viewport = (self.height - list::HEADER - list::FOOT).max(1.0);
        let content = list::content_height(&sections);

        if opened || self.last_query != visit.query || self.last_current != current {
            self.jumped = None;
        }
        if opened {
            self.glide = None;
            self.hovered_tile = None;
            self.search_cursor = visit.query.chars().count();
            self.search_select_all = false;
            self.shown_scan = visit.opens_on_scan;
            self.scroll = if visit.opens_on_scan {
                0.0
            } else {
                list::reveal(0.0, &current, visit.in_favourites, true, &sections, self.viewport)
            };
        } else if visit.opens_on_scan && !self.shown_scan && current == visit.before_id && visit.query.is_empty() {
            self.shown_scan = true;
            self.start_glide_to(0.0, &sections);
        } else if self.last_query != visit.query {
            self.glide = None;
            self.scroll = if visit.query.is_empty() {
                list::reveal(self.scroll, &current, visit.in_favourites, true, &sections, self.viewport)
            } else {
                0.0
            };
        } else if self.last_current != current || self.last_in_favourites != visit.in_favourites {
            self.glide = None;
            self.scroll = list::reveal(self.scroll, &current, visit.in_favourites, false, &sections, self.viewport);
        }

        if self.glide.is_none() {
            self.scroll = list::clamp(self.scroll, self.viewport, content);
        }
        self.last_current = current;
        self.last_in_favourites = visit.in_favourites;
        self.last_query = visit.query.clone();
        self.search_cursor = self.search_cursor.min(self.last_query.chars().count());
    }

    /// How many DIPs from the canvas column's right edge the open list covers
    /// (`GAP` + the list's width), or `None` while it's closed.
    pub fn cover_width(&self, model: &Model, canvas_width: f64) -> Option<f64> {
        model.tray_shown()?;
        let col_w = self
            .column_place
            .get()
            .map_or(canvas_width, |c| f32::from(c.size.width) as f64);
        if col_w <= 1.0 {
            return None;
        }
        Some(list::GAP + list_width(col_w))
    }

    /// The list's keys while it's open and nothing is typed: ← → ↑ ↓,
    /// Return and Esc. Returns `true` if handled.
    pub fn handle_key_down(
        &mut self,
        event: &KeyDownEvent,
        model: &mut Model,
        window: &mut Window,
        cx: &mut Context<NegsApp>,
    ) -> bool {
        if model.tray_shown().is_none() {
            return false;
        }
        let typing = self.is_search_focused(window);
        let command = event.keystroke.modifiers.control
            || event.keystroke.modifiers.platform
            || event.keystroke.modifiers.alt;
        let key = event.keystroke.key.as_str();
        if let Some(down) = row_key(key, command, typing) {
            model.step_tray_row(down);
            self.sync_from_model(model, window, cx);
            let _ = model.pump_previews();
            cx.notify();
            return true;
        }

        match resolve_tray_key(key, command, typing) {
            TrayKey::GoBack => {
                model.end_tray(false);
                self.sync_from_model(model, window, cx);
                cx.notify();
                true
            }
            TrayKey::Keep => {
                model.end_tray(true);
                self.sync_from_model(model, window, cx);
                cx.notify();
                true
            }
            TrayKey::Step(offset) => {
                model.step_tray(offset);
                self.sync_from_model(model, window, cx);
                let _ = model.pump_previews();
                cx.notify();
                true
            }
            TrayKey::Pass => false,
        }
    }

    fn handle_search_key(
        &mut self,
        event: &KeyDownEvent,
        model: &mut Model,
        window: &mut Window,
        cx: &mut Context<NegsApp>,
    ) {
        let key = event.keystroke.key.as_str();
        let cmd = if cfg!(target_os = "macos") {
            event.keystroke.modifiers.platform
        } else {
            event.keystroke.modifiers.control
        };

        if key == "enter" {
            model.tray_submit();
            self.sync_from_model(model, window, cx);
            let _ = model.pump_previews();
            cx.notify();
            return;
        }
        if key == "escape" {
            let was_empty = model.tray().is_none_or(|t| t.query.is_empty());
            model.tray_cancel_search();
            self.search_cursor = 0;
            self.search_select_all = false;
            if was_empty {
                window.blur(cx);
            }
            self.sync_from_model(model, window, cx);
            let _ = model.pump_previews();
            cx.notify();
            return;
        }

        let mut query = model.tray().map(|t| t.query.clone()).unwrap_or_default();
        let char_len = query.chars().count();
        self.search_cursor = self.search_cursor.min(char_len);

        let byte_idx = |s: &str, ci: usize| -> usize {
            s.char_indices().nth(ci).map_or(s.len(), |(b, _)| b)
        };

        if cmd {
            match key {
                "a" => {
                    self.search_select_all = true;
                    self.search_cursor = char_len;
                    cx.notify();
                }
                "c" => {
                    cx.write_to_clipboard(ClipboardItem::new_string(query));
                }
                "x" => {
                    cx.write_to_clipboard(ClipboardItem::new_string(query));
                    self.search_cursor = 0;
                    self.search_select_all = false;
                    model.set_tray_query("");
                    self.sync_from_model(model, window, cx);
                    let _ = model.pump_previews();
                    cx.notify();
                }
                "v" => {
                    if let Some(item) = cx.read_from_clipboard() {
                        if let Some(text) = item.text() {
                            let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                            if self.search_select_all {
                                query.clear();
                                self.search_cursor = 0;
                                self.search_select_all = false;
                            }
                            let b = byte_idx(&query, self.search_cursor);
                            query.insert_str(b, &clean);
                            self.search_cursor += clean.chars().count();
                            model.set_tray_query(&query);
                            self.sync_from_model(model, window, cx);
                            let _ = model.pump_previews();
                            cx.notify();
                        }
                    }
                }
                _ => {}
            }
            return;
        }

        let mut text_changed = false;
        match key {
            "backspace" => {
                if self.search_select_all {
                    query.clear();
                    self.search_cursor = 0;
                    self.search_select_all = false;
                    text_changed = true;
                } else if self.search_cursor > 0 {
                    let s = byte_idx(&query, self.search_cursor - 1);
                    let e = byte_idx(&query, self.search_cursor);
                    query.replace_range(s..e, "");
                    self.search_cursor -= 1;
                    text_changed = true;
                }
            }
            "delete" => {
                if self.search_select_all {
                    query.clear();
                    self.search_cursor = 0;
                    self.search_select_all = false;
                    text_changed = true;
                } else if self.search_cursor < char_len {
                    let s = byte_idx(&query, self.search_cursor);
                    let e = byte_idx(&query, self.search_cursor + 1);
                    query.replace_range(s..e, "");
                    text_changed = true;
                }
            }
            "left" => {
                if self.search_select_all {
                    self.search_cursor = 0;
                    self.search_select_all = false;
                } else {
                    self.search_cursor = self.search_cursor.saturating_sub(1);
                }
            }
            "right" => {
                if self.search_select_all {
                    self.search_cursor = char_len;
                    self.search_select_all = false;
                } else {
                    self.search_cursor = (self.search_cursor + 1).min(char_len);
                }
            }
            "home" => {
                self.search_cursor = 0;
                self.search_select_all = false;
            }
            "end" => {
                self.search_cursor = char_len;
                self.search_select_all = false;
            }
            _ => {
                if !event.keystroke.modifiers.control
                    && !event.keystroke.modifiers.platform
                    && !event.keystroke.modifiers.alt
                {
                    let inserted = event
                        .keystroke
                        .key_char
                        .as_deref()
                        .or_else(|| (key.len() == 1).then_some(key))
                        .or_else(|| (key == "space").then_some(" "));
                    if let Some(text) = inserted {
                        let clean: String = text.chars().filter(|c| !c.is_control()).collect();
                        if !clean.is_empty() {
                            if self.search_select_all {
                                query.clear();
                                self.search_cursor = 0;
                                self.search_select_all = false;
                            }
                            let b = byte_idx(&query, self.search_cursor);
                            query.insert_str(b, &clean);
                            self.search_cursor += clean.chars().count();
                            text_changed = true;
                        }
                    }
                }
            }
        }

        if text_changed {
            model.set_tray_query(&query);
            self.sync_from_model(model, window, cx);
            let _ = model.pump_previews();
        }
        cx.notify();
    }
}

/// The open list over the canvas column, beside the card it belongs to:
/// a clear layer that keeps the stock on a click outside, the list, and
/// its tip pointing at the card. `None` while it's closed.
pub fn render_stock_list(
    app: &mut NegsApp,
    window: &mut Window,
    cx: &mut Context<NegsApp>,
) -> Option<AnyElement> {
    // The canvas column's place, measured every frame (the list sits in it).
    let open = app.model.tray_shown().is_some();
    let column_tracker = {
        let place = app.tray.column_place.clone();
        canvas(
            move |b, window, _| {
                let prev = place.get();
                place.set(Some(b));
                if open && prev != Some(b) {
                    window.request_animation_frame();
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    };
    let column = app.tray.column_place.get();
    if let Some(c) = column {
        app.tray.room = f32::from(c.size.height) as f64 - list::GAP - list::MARGIN;
    }
    app.tray.sync_from_model(&app.model, window, cx);
    let Some(paper) = app.model.tray_shown() else {
        return Some(column_tracker.into_any_element());
    };
    let Some(visit) = app.model.tray().cloned() else {
        return Some(column_tracker.into_any_element());
    };

    // Pictures develop while the list is open.
    let _ = app.model.pump_previews();
    if app.tray.step_glide(Instant::now()) {
        window.request_animation_frame();
    }

    let sections = app.model.tray_sections();
    let tops = list::tops(&sections);
    let current = app.model.tray_current(paper, visit.read_as);
    let before_name = app.model.tray_before_name();
    let scroll = app.tray.scroll;
    let viewport = app.tray.viewport;
    let height = app.tray.height;
    let hovered = app.tray.hovered_tile;
    let keep_paper = app.model.prefs.keep_paper;
    let theme = app.theme.clone();

    // Where: from the inspector's top down, `GAP` from it on both sides.
    let (col_top, col_w) = column.map_or((0.0, 1200.0), |c| (f32::from(c.origin.y) as f64, f32::from(c.size.width) as f64));
    let card = app.tray.card_places[usize::from(paper)].get();
    let top = list::GAP;
    let width = list_width(col_w);
    let tip_y = card.map_or(top + 30.0, |b| f32::from(b.origin.y + b.size.height / 2.0) as f64 - col_top).clamp(top + 16.0, top + height - 16.0);

    // The list is film: the film's inks, dark on Contact Sheet's black as on the strip.
    let f = theme.tokens.film;
    let film_bg = theme.film;
    let film_blank = hex(f.blank);
    let film_paper = hex(f.paper);
    let film_label = hex(f.label);
    let film_dim = hex(f.dim);
    let film_line = hex(f.line);
    let film_accent = hex(f.accent);
    let plain = theme.tokens.plain;

    app.tray.tile_cache.begin_frame();
    let visible = list::visible_tiles(&sections, scroll, viewport);
    let mut tile_elements: Vec<AnyElement> = Vec::with_capacity(visible.len() + sections.len());
    let mut rings = vec![];

    let (name_font, name_size) = theme.serif_spec(14.0, 400.0, false);
    let (name_sel_font, _) = theme.serif_spec(14.0, 600.0, false);
    let (before_font, before_size) = theme.serif_spec(13.0, 400.0, true);
    let (words_font, words_size) = theme.serif_spec(15.0, 400.0, true);
    let (title_font, title_size) = theme.serif_spec(14.0, 400.0, true);

    // The groups' titles over their tiles.
    for (si, (section, &t)) in sections.iter().zip(&tops).enumerate() {
        let y = t - scroll;
        if y + list::HEAD < 0.0 || y > viewport {
            continue;
        }
        tile_elements.push(
            div()
                .id(SharedString::from(format!("list-title-{si}")))
                .absolute()
                .left(px(list::PAD_X as f32))
                .top(px(y as f32 + 8.0))
                .font(title_font.clone())
                .text_size(px(title_size))
                .text_color(film_dim)
                .child(section.title.clone())
                .into_any_element(),
        );
    }

    for (si, i, x, y) in visible {
        let section = &sections[si];
        let entry = &section.stocks[i];
        let is_your_negative = entry.id == rules::YOUR_NEGATIVE;
        let is_scanner = rules::is_scanner_tile(&entry.id);
        let is_selected = entry.id == current;
        let is_before = visit.shows_before(&entry.id, &current);
        let is_fav = !is_your_negative && !is_scanner && app.model.prefs.is_favorite(&entry.id, paper);
        let is_hot = hovered == Some((si, i));
        let in_favourites = section.favourites;
        if is_selected {
            rings.push((x as f32, y as f32));
        }

        let thumb_info = if is_your_negative {
            None
        } else {
            app.model
                .previews
                .thumb(&Target::Stock { id: entry.id.clone(), paper })
                .and_then(|thumb| {
                    thumb.image.as_ref().map(|bmp| {
                        let img = app.tray.tile_cache.get_or_insert(bmp);
                        (img, bmp.width, bmp.height, thumb.dimmed)
                    })
                })
        };

        let stock_id_click = entry.id.clone();
        let stock_id_star = entry.id.clone();
        let on_photo = theme.on_photo;

        // Square-cornered, borderless: the photograph developed with the
        // stock, or a blank until it is (an older edit's dimmed).
        let picture_box = div()
            .relative()
            .w(px(list::TILE as f32))
            .h(px(list::PICTURE as f32))
            .overflow_hidden()
            .bg(film_blank)
            .when(is_your_negative, |el| {
                el.flex()
                    .items_center()
                    .justify_center()
                    .px(px(list::PAD_X as f32))
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .font(words_font.clone())
                            .text_size(px(words_size))
                            .line_height(px(words_size))
                            .text_center()
                            .text_color(film_label)
                            .child(negs_app::negative::TILE_TEXT),
                    )
            })
            .when_some(thumb_info, |el, (render_img, img_w, img_h, dimmed)| {
                el.child(
                    canvas(
                        |_bounds, _window, _cx| {},
                        move |bounds: Bounds<Pixels>, (), window, _cx| {
                            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                                let draw_bounds = cover_bounds(bounds, img_w, img_h);
                                let _ = window.paint_image(draw_bounds, draw_bounds, Corners::default(), render_img.clone(), 0, false);
                                if dimmed {
                                    window.paint_quad(fill(bounds, film_blank.opacity(0.45)));
                                }
                            });
                        },
                    )
                    .size_full(),
                )
            })
            .when(!is_your_negative && !is_scanner && (is_fav || is_hot), |el| {
                el.child(render_star_button(si, i, is_fav, film_accent, on_photo, stock_id_star, paper, &theme, cx))
            });

        let name_color = if is_selected {
            film_paper
        } else if is_before || is_hot {
            film_label
        } else {
            film_dim
        };
        let name_row = div()
            .flex()
            .items_baseline()
            .gap(px(6.0))
            .w(px(list::TILE as f32))
            .h(px(rules::NAME_LINE as f32))
            .mt(px(rules::NAME_GAP as f32 - 3.5))
            .overflow_hidden()
            .child(
                div()
                    .min_w_0()
                    .font(if is_selected { name_sel_font.clone() } else { name_font.clone() })
                    .text_size(px(name_size))
                    .line_height(px(rules::NAME_LINE as f32))
                    .text_color(name_color)
                    .map(crate::theme_gpui::one_line)
                    .child(entry.name.clone()),
            )
            .when(is_before, |el| {
                el.child(div().font(before_font.clone()).text_size(px(before_size)).text_color(film_dim).flex_shrink_0().child("before"))
            });

        let tip = if is_your_negative { negs_app::negative::TILE_TEXT.to_string() } else { entry.name.clone() };
        tile_elements.push(
            div()
                .id(SharedString::from(format!("list-tile-{si}-{i}")))
                .absolute()
                .left(px(x as f32))
                .top(px(y as f32))
                .w(px(list::TILE as f32))
                .flex()
                .flex_col()
                .cursor_pointer()
                .tooltip(crate::tooltip::tip(tip, &theme))
                .on_hover(cx.listener(move |this, hovering: &bool, _window, cx| {
                    if *hovering {
                        this.tray.hovered_tile = Some((si, i));
                        cx.notify();
                    } else if this.tray.hovered_tile == Some((si, i)) {
                        this.tray.hovered_tile = None;
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, _event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.model.choose_tile(&stock_id_click, in_favourites);
                        this.tray.sync_from_model(&this.model, window, cx);
                        let _ = this.model.pump_previews();
                        this.after_model_update(cx);
                        cx.notify();
                    }),
                )
                .child(picture_box)
                .child(name_row)
                .into_any_element(),
        );
    }
    app.tray.tile_cache.retain_used(window);

    // The ring round the stock being tried: `PencilRing`, 7 out at the
    // sides, 6 above, 1 below, tilted −1°.
    let marks = canvas(
        |_bounds, _window, _cx| {},
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let o = bounds.origin;
            for &(x, y) in &rings {
                let r = Bounds {
                    origin: point(o.x + px(x - 7.0), o.y + px(y - 6.0)),
                    size: gpui::size(px(list::TILE as f32 + 14.0), px(list::PICTURE as f32 + 7.0)),
                };
                crate::marks_gpui::paint_ring(window, r, negs_marks::Radii::BOX, -1.0, plain, film_accent);
            }
        },
    )
    .absolute()
    .inset_0();

    let (none_font, none_size) = theme.serif_spec(16.0, 400.0, true);
    let tiles = div()
        .id("stock-list-tiles")
        .relative()
        .flex_1()
        .min_w_0()
        .h_full()
        .overflow_hidden()
        .on_scroll(cx.listener(|this, event: &ScrollEvent, _window, cx| {
            let dy = match event.delta {
                ScrollDelta::Pixels(p) => f32::from(p.y) as f64,
                ScrollDelta::Lines(l) => l.y as f64 * rules::WHEEL_NOTCH * 0.5,
            };
            let sections = this.model.tray_sections();
            this.tray.scroll_by_wheel(dy, &sections);
            cx.stop_propagation();
            cx.notify();
        }))
        .when(sections.is_empty(), |el| {
            el.child(
                div()
                    .absolute()
                    .left(px(list::PAD_X as f32))
                    .top(px(40.0))
                    .font(none_font)
                    .text_size(px(none_size))
                    .text_color(film_dim)
                    .child(rules::no_match(&visit.query, paper)),
            )
        })
        .when(!sections.is_empty(), |el| el.children(tile_elements).child(marks));

    let header = render_header(app, paper, visit.read_as, &visit.query, &sections, list::marked(scroll, &tops, app.tray.jumped, app.tray.glide.is_some()), &theme, window, cx);
    let foot = render_foot(app, paper, visit.read_as, before_name.as_deref(), keep_paper, &theme, cx);

    let popup = div()
        .id("stock-list")
        .occlude()
        .absolute()
        .right(px(list::GAP as f32))
        .top(px(top as f32))
        .w(px(width as f32))
        .h(px(height as f32))
        .flex()
        .flex_col()
        .overflow_hidden()
        .bg(film_bg)
        .border_1()
        .border_color(film_line)
        .rounded(px(10.0))
        .shadow_lg()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .child(header)
        .child(tiles)
        .child(foot);

    // The tip: a notch out of the list's right edge, at the card's middle.
    let tip_x = col_w - list::GAP - 1.0;
    let tip = canvas(
        |_b, _w, _cx| {},
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            let o = bounds.origin;
            let mut path = PathBuilder::fill();
            path.move_to(point(o.x, o.y));
            path.line_to(point(o.x + px(list::TIP as f32), o.y + px(list::TIP as f32)));
            path.line_to(point(o.x, o.y + px(2.0 * list::TIP as f32)));
            path.close();
            if let Ok(p) = path.build() {
                window.paint_path(p, film_bg);
            }
            let mut edge = PathBuilder::stroke(px(1.0));
            edge.move_to(point(o.x, o.y));
            edge.line_to(point(o.x + px(list::TIP as f32), o.y + px(list::TIP as f32)));
            edge.line_to(point(o.x, o.y + px(2.0 * list::TIP as f32)));
            if let Ok(p) = edge.build() {
                window.paint_path(p, film_line);
            }
        },
    )
    .absolute()
    .left(px(tip_x as f32))
    .top(px((tip_y - list::TIP) as f32))
    .w(px(list::TIP as f32 + 1.0))
    .h(px(2.0 * list::TIP as f32));

    // A click anywhere else over the canvas column keeps the stock.
    let scrim = div()
        .id("stock-list-scrim")
        .absolute()
        .inset_0()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.model.end_tray(true);
                this.tray.sync_from_model(&this.model, window, cx);
                this.after_model_update(cx);
                cx.notify();
            }),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, _event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.model.end_tray(true);
                this.tray.sync_from_model(&this.model, window, cx);
                this.after_model_update(cx);
                cx.notify();
            }),
        );

    Some(
        div()
            .absolute()
            .inset_0()
            .child(column_tracker)
            .child(scrim)
            .child(popup)
            .child(tip)
            .into_any_element(),
    )
}

/// The list's width in a canvas column `col_w` wide.
fn list_width(col_w: f64) -> f64 {
    list::WIDTH.min(col_w - list::GAP - list::MARGIN).max(200.0)
}

/// The top bar: Search on a rule above a compact single horizontal row of
/// category tabs (the group in view underlined with the pencil), or while
/// searching, the match count.
#[allow(clippy::too_many_arguments)]
fn render_header(
    app: &NegsApp,
    paper: bool,
    read_as: bool,
    query: &str,
    sections: &[Section],
    active: usize,
    theme: &GpuiTheme,
    window: &Window,
    cx: &mut Context<NegsApp>,
) -> AnyElement {
    let f = theme.tokens.film;
    let (film_paper, film_label, film_dim, film_line) = (hex(f.paper), hex(f.label), hex(f.dim), hex(f.line));
    let (words_font, words_size) = theme.serif_spec(14.0, 400.0, true);
    let (hint_font, hint_size) = theme.serif_spec(13.0, 400.0, true);
    let searching = rules::searching(query);

    let tabs = sections.iter().enumerate().map(|(i, sec)| {
        let is_active = i == active && !searching;
        let hot = app.tray.hovered_index == Some(i);
        let color = if is_active || hot { film_paper } else { film_label };
        let short = list::tab_label(&sec.title).to_string();
        let tip = format!("{} ({})", sec.title, sec.stocks.len());
        div()
            .id(SharedString::from(format!("list-group-{i}")))
            .relative()
            .flex_shrink_0()
            .pb(px(4.0))
            .cursor_pointer()
            .tooltip(crate::tooltip::tip(tip, theme))
            .on_hover(cx.listener(move |this, inside: &bool, _w, cx| {
                let now = if *inside { Some(i) } else if this.tray.hovered_index == Some(i) { None } else { this.tray.hovered_index };
                if now != this.tray.hovered_index {
                    this.tray.hovered_index = now;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    let sections = this.model.tray_sections();
                    this.tray.jump_to_section(i, &sections);
                    cx.notify();
                }),
            )
            .font(words_font.clone())
            .text_size(px(words_size))
            .line_height(px((words_size * 1.25).round()))
            .text_color(color)
            .when(is_active, |el| el.child(pencil_under(theme, 5.0, 0.0)))
            .child(short)
    }).collect::<Vec<_>>();

    let count: usize = sections.iter().map(|s| s.stocks.len()).sum();
    let second_row = if searching {
        div()
            .w_full()
            .h(px(26.0))
            .flex()
            .items_center()
            .when(count > 0, |el| {
                el.child(div().font(hint_font).text_size(px(hint_size)).text_color(film_dim).child(rules::matches(count)))
            })
    } else {
        div()
            .w_full()
            .h(px(26.0))
            .flex()
            .items_center()
            .gap(px(13.0))
            .overflow_hidden()
            .children(tabs)
    };

    div()
        .w_full()
        .h(px(list::HEADER as f32))
        .flex_shrink_0()
        .flex()
        .flex_col()
        .justify_between()
        .pt(px(12.0))
        .pb(px(8.0))
        .px(px(list::PAD_X as f32))
        .border_b_1()
        .border_color(film_line)
        .child(render_search_box(app, query, paper, read_as, theme, window, cx))
        .child(second_row)
        .into_any_element()
}

/// The foot: the hint, the paper lock's switch (papers), and Done.
#[allow(clippy::too_many_arguments)]
fn render_foot(
    app: &NegsApp,
    paper: bool,
    read_as: bool,
    before_name: Option<&str>,
    keep_paper: bool,
    theme: &GpuiTheme,
    cx: &mut Context<NegsApp>,
) -> AnyElement {
    let f = theme.tokens.film;
    let (film_paper, film_label, film_dim, film_accent, film_line) = (hex(f.paper), hex(f.label), hex(f.dim), hex(f.accent), hex(f.line));
    let (words_font, words_size) = theme.serif_spec(13.5, 400.0, true);
    let (done_font, done_size) = theme.serif_spec(15.0, 600.0, false);
    const SPACING: f32 = 12.0;

    // The hint; the arrows in the UI face (the Newsreader subset lacks them).
    let hint_text = rules::hint(before_name).replace("← →", "← → ↑ ↓");
    let (arrow_font, arrow_size) = (theme.ui_font(FontWeight::NORMAL), words_size * 0.9);
    let mut hint = div().flex().items_baseline().min_w_0().overflow_hidden().font(words_font.clone()).text_size(px(words_size)).text_color(film_dim);
    let mut rest = hint_text.as_str();
    while let Some(at) = rest.find(['←', '→', '↑', '↓']) {
        let ch = rest[at..].chars().next().unwrap_or('←');
        if at > 0 {
            hint = hint.child(rest[..at].to_string());
        }
        hint = hint.child(div().font(arrow_font.clone()).text_size(px(arrow_size)).child(ch.to_string()));
        rest = &rest[at + ch.len_utf8()..];
    }
    if !rest.is_empty() {
        hint = hint.child(rest.to_string());
    }

    let keep = (paper && !read_as).then(|| {
        let hot = app.tray.hovered_keep;
        let keep_words = rules::keep_paper_words(keep_paper);
        let (lock_ink, word_ink) = if keep_paper { (film_accent, film_paper) } else if hot { (film_label, film_label) } else { (film_dim, film_dim) };
        let help = if keep_paper { negs_app::help::PAPER_KEPT } else { negs_app::help::PAPER_LOCK };
        div()
            .id("list-keep-paper")
            .ml(px(SPACING))
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(6.0))
            .cursor_pointer()
            .tooltip(crate::tooltip::tip(help, theme))
            .on_hover(cx.listener(|this, inside: &bool, _w, cx| {
                this.tray.hovered_keep = *inside;
                cx.notify();
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    let next = !this.model.prefs.keep_paper;
                    this.model.set_keep_paper(next);
                    let _ = this.model.pump_previews();
                    cx.notify();
                }),
            )
            .child(
                canvas(|_b, _w, _cx| {}, move |bounds: Bounds<Pixels>, (), window, _cx| {
                    let o = bounds.origin;
                    print::paint_lock(window, keep_paper, f32::from(o.x) as f64, f32::from(o.y) as f64, lock_ink);
                })
                .w(px(print::LOCK.0 as f32))
                .h(px(print::LOCK.1 as f32))
                .mb(px(2.0)),
            )
            .child(div().font(words_font.clone()).text_size(px(words_size)).text_color(word_ink).child(keep_words))
    });

    div()
        .flex()
        .items_center()
        .w_full()
        .h(px(list::FOOT as f32))
        .flex_shrink_0()
        .px(px(list::PAD_X as f32))
        .border_t_1()
        .border_color(film_line)
        .child(hint)
        .child(div().flex_1().min_w(px(SPACING)))
        .when_some(keep, |el, keep| el.child(keep))
        .child(
            div()
                .id("list-done")
                .ml(px(SPACING + 4.0))
                .flex_shrink_0()
                .cursor_pointer()
                .font(done_font)
                .text_size(px(done_size))
                .text_color(film_paper)
                .tooltip(crate::tooltip::tip(rules::done_help(paper), theme))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.model.end_tray(true);
                        this.tray.sync_from_model(&this.model, window, cx);
                        this.after_model_update(cx);
                        cx.notify();
                    }),
                )
                .child("Done"),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_star_button(
    si: usize,
    i: usize,
    favourite: bool,
    accent: Hsla,
    on_photo: Hsla,
    stock_id: String,
    paper: bool,
    theme: &GpuiTheme,
    cx: &mut Context<NegsApp>,
) -> impl IntoElement {
    let star_canvas = canvas(
        |_bounds, _window, _cx| {},
        move |bounds: Bounds<Pixels>, (), window, _cx| {
            paint_favourite_star(window, bounds, favourite, accent, on_photo);
        },
    )
    .size_full();

    div()
        .id(SharedString::from(format!("tray-star-{si}-{i}")))
        .absolute()
        .top(px(rules::STAR_INSET as f32))
        .right(px(rules::STAR_INSET as f32))
        .w(px(rules::STAR as f32))
        .h(px(rules::STAR as f32))
        .tooltip(crate::tooltip::tip(rules::star_help(favourite), theme))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |this, _event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.model.toggle_favorite(&stock_id, paper);
                this.tray.sync_from_model(&this.model, window, cx);
                cx.notify();
            }),
        )
        .child(star_canvas)
}

/// Paints the 10-point favourite star vector inside `bounds` (20×20 box),
/// matching `windows/src/ui/tray.rs`.
fn paint_favourite_star(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    favourite: bool,
    accent: Hsla,
    on_photo: Hsla,
) {
    const POINTS: [(f32, f32); 10] = [
        (10.0, 2.6),
        (12.2, 7.5),
        (17.4, 8.0),
        (13.5, 11.5),
        (14.6, 16.7),
        (10.0, 14.0),
        (5.4, 16.7),
        (6.5, 11.5),
        (2.6, 8.0),
        (7.8, 7.5),
    ];

    let build_star = |stroke_width: Option<f32>| {
        let mut builder = match stroke_width {
            Some(w) => PathBuilder::stroke(px(w)),
            None => PathBuilder::fill(),
        };
        for (idx, &(sx, sy)) in POINTS.iter().enumerate() {
            let p = point(bounds.origin.x + px(sx), bounds.origin.y + px(sy));
            if idx == 0 {
                builder.move_to(p);
            } else {
                builder.line_to(p);
            }
        }
        builder.close();
        builder.build().ok()
    };

    // Soft dark halo so the star stays legible over bright highlight skies.
    // (`StarShape` 15 pt with a 1.5 pt black shadow at 0.8: a thin dark
    // edge, not a rim.)
    if let Some(shadow) = build_star(Some(2.0)) {
        window.paint_path(shadow, Hsla::black().opacity(0.35));
    }
    if favourite {
        if let Some(filled) = build_star(None) {
            window.paint_path(filled, accent);
        }
        if let Some(outline) = build_star(Some(1.0)) {
            window.paint_path(outline, accent);
        }
    } else if let Some(outline) = build_star(Some(1.4)) {
        window.paint_path(outline, on_photo.opacity(0.92));
    }
}

/// The pencil under a word on the film (`PencilStroke().pencil(onFilm:)`):
/// Light Table's highlighter, else the film's accent; `rect` is the 5-DIP
/// band the stroke runs along.
fn film_pencil(theme: &GpuiTheme) -> impl Fn(Bounds<Pixels>, &mut Window) + 'static {
    let plain = theme.tokens.plain;
    let highlighter = theme.tokens.highlighter;
    let ink = theme.highlighter_ink;
    let accent = hex(theme.tokens.film.accent);
    move |r, window| {
        if highlighter {
            crate::marks_gpui::paint_highlighter(window, r, plain, 5.0, ink);
        } else {
            crate::marks_gpui::paint_pencil(window, r, plain, negs_marks::PENCIL_WIDTH as f32, accent);
        }
    }
}

/// A band along the foot of its parent, `height` tall, `drop` below it,
/// with the film's pencil in it.
fn pencil_under(theme: &GpuiTheme, height: f32, drop: f32) -> impl IntoElement {
    let paint = film_pencil(theme);
    canvas(|_b, _w, _cx| {}, move |bounds: Bounds<Pixels>, (), window, _cx| paint(bounds, window))
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(-drop))
        .h(px(height))
}

/// Search (`TraySearchField`): a word on a rule, serif 13.5 italic, no
/// bezel; a `paper` caret; the pencil under it while typing.
fn render_search_box(
    app: &NegsApp,
    query: &str,
    paper: bool,
    read_as: bool,
    theme: &GpuiTheme,
    window: &Window,
    cx: &mut Context<NegsApp>,
) -> impl IntoElement {
    let focused = app.tray.is_search_focused(window);
    let focus_handle = app.tray.search_focus.clone();
    let cursor = app.tray.search_cursor.min(query.chars().count());
    let split = query
        .char_indices()
        .nth(cursor)
        .map_or(query.len(), |(b, _)| b);
    let before = query[..split].to_string();
    let after = query[split..].to_string();
    let select_all = app.tray.search_select_all && !query.is_empty();
    let f = theme.tokens.film;
    let (film_paper, film_dim, film_line) = (hex(f.paper), hex(f.dim), hex(f.line));
    let (font, size) = theme.serif_spec(15.0, 400.0, true);
    let placeholder = if paper { "Search papers" } else if read_as { "Search negatives" } else { "Search films" };

    div()
        .id("tray-search-box")
        .track_focus(&focus_handle)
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
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _event: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                window.focus(&this.tray.search_focus, cx);
                cx.notify();
            }),
        )
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
            cx.stop_propagation();
            this.tray
                .handle_search_key(event, &mut this.model, window, cx);
        }))
        .child(if query.is_empty() && !focused {
            div()
                .flex_1()
                .text_color(film_dim)
                .child(placeholder)
                .into_any_element()
        } else {
            div()
                .flex()
                .items_center()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_color(film_paper)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .when(select_all, |el| el.bg(film_paper.opacity(0.22)))
                        .child(before)
                        .when(focused && !select_all, |el| {
                            el.child(div().w(px(1.0)).h(px(size + 1.0)).bg(film_paper))
                        })
                        .child(after),
                )
                .when(query.is_empty(), |el| el.child(div().text_color(film_dim).child(placeholder)))
                .into_any_element()
        })
        .when(!query.is_empty(), |el| {
            el.child(
                div()
                    .id("tray-search-clear")
                    .flex_shrink_0()
                    .pl(px(8.0))
                    .cursor_pointer()
                    .text_color(film_dim)
                    .hover(|s| s.text_color(film_paper))
                    .tooltip(crate::tooltip::tip("Clear search", theme))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _event: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            this.tray.search_cursor = 0;
                            this.tray.search_select_all = false;
                            this.model.set_tray_query("");
                            this.tray.sync_from_model(&this.model, window, cx);
                            let _ = this.model.pump_previews();
                            cx.notify();
                        }),
                    )
                    .child("×"),
            )
        })
        .when(focused, |el| el.child(pencil_under(theme, 5.0, 3.0)))
        .when(!focused, |el| {
            el.child(div().absolute().left_0().right_0().bottom_0().h(px(1.0)).bg(film_line))
        })
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_step_through_the_list() {
        assert_eq!(resolve_tray_key("left", false, false), TrayKey::Step(-1));
        assert_eq!(resolve_tray_key("right", false, false), TrayKey::Step(1));
        assert_eq!(resolve_tray_key("enter", false, false), TrayKey::Keep);
        assert_eq!(resolve_tray_key("escape", false, false), TrayKey::GoBack);
        assert_eq!(row_key("down", false, false), Some(true));
        assert_eq!(row_key("up", false, false), Some(false));
        // Typing, or a command, keeps them.
        assert_eq!(row_key("down", false, true), None);
        assert_eq!(row_key("up", true, false), None);
        assert_eq!(resolve_tray_key("left", false, true), TrayKey::Pass);
    }

    #[test]
    fn the_wheel_scrolls_down_the_list_and_stops_at_its_ends() {
        // GPUI's dy is negative as the fingers move up: the list moves on.
        assert_eq!(wheel_scroll_offset(0.0, -120.0, 400.0, 1000.0), 120.0);
        assert_eq!(wheel_scroll_offset(120.0, 60.0, 400.0, 1000.0), 60.0);
        assert_eq!(wheel_scroll_offset(0.0, 500.0, 400.0, 1000.0), 0.0);
        assert_eq!(wheel_scroll_offset(500.0, -500.0, 400.0, 1000.0), 600.0);
    }
}
