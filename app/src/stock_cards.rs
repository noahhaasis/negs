//! The film and output cards over the inspector's tabs (after the
//! ctruett fork): the film, and the paper or scanner route it goes
//! through, each a card that opens its list beside the inspector
//! (`tray.rs`). While the film is scanned (a lab scanner, Raw, or a
//! slide) the second card swaps to the active scan route and omits the
//! unused paper; choosing a paper prints it again.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, Context, FontWeight, MouseButton, MouseDownEvent, Pixels, SharedString,
    Window, canvas, div, prelude::*, px,
};
use negs_app::model::Model;

use crate::NegsApp;
use crate::theme_gpui::GpuiTheme;
use crate::widgets::controls::{GUTTER, tracked_section_title};

/// Where a card was drawn last (window coordinates), for the list to sit
/// level with it.
pub type Place = Rc<Cell<Option<Bounds<Pixels>>>>;

/// What the cards say.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct CardWords {
    pub film: String,
    /// A negative: the film it's read as.
    pub read_as: Option<String>,
    /// Heading for the second card (`"Paper"`, `"Lab Scanner"`, or `"Film Scan"`).
    pub output_title: &'static str,
    /// Active paper or scan route shown on the second card.
    pub output: String,
    /// True when the film is scanned rather than printed on paper.
    pub scanned: bool,
    /// The photograph has no film yet: the first card asks for one, and the
    /// paper waits for it.
    pub no_film: bool,
}

pub fn card_words(model: &Model) -> CardWords {
    if model.state.undeveloped {
        return CardWords { film: "Choose a film".into(), output_title: "Paper", output: "Comes with the film".into(), no_film: true, ..CardWords::default() };
    }
    let negative = model.is_negative();
    let (output_title, output, scanned) = if model.lab_scan_active() {
        ("Lab Scanner", model.lab_scanner_label(), true)
    } else if negs_app::json::boolean(model.value("io.scan_film")) {
        let route = if model.film_is_positive() { "Direct slide scan" } else { "Raw negative" };
        ("Film Scan", route.into(), true)
    } else {
        ("Paper", model.paper_name(), false)
    };
    CardWords {
        film: if negative { negs_app::negative::NAME.into() } else { model.film_name() },
        read_as: negative.then(|| model.film_name()),
        output_title,
        output,
        scanned,
        no_film: false,
    }
}

/// A card clicked: its list (a second click keeps the stock and closes
/// it), or with the tiles off, the stock menu under the pointer.
fn open(this: &mut NegsApp, paper: bool, read_as: bool, at: gpui::Point<Pixels>, cx: &mut Context<NegsApp>) {
    this.inspector.close_popovers();
    let model = &mut this.model;
    if model.can_open_tray(paper) {
        if read_as { model.toggle_read_as_tray() } else { model.toggle_tray(paper) }
    } else if model.source.is_some() && !model.cropping() {
        return this.open_stock_menu(paper, read_as, at, cx);
    }
    this.after_model_update(cx);
    cx.notify();
}

/// The film and paper cards, `GUTTER` in, ruled above.
pub fn render(app: &NegsApp, theme: &GpuiTheme, window: &Window, cx: &mut Context<NegsApp>) -> AnyElement {
    let words = card_words(&app.model);
    let open_list = app.model.tray_shown();
    let read_as_open = app.model.tray().is_some_and(|t| t.read_as);
    let film_open = open_list == Some(false) && !read_as_open;
    let paper_open = open_list == Some(true);
    let enabled = app.model.source.is_some() && !app.model.cropping();
    let available_plugins = app.model.available_plugins();
    let active_dev = app.model.active_developer();
    let show_switcher = !available_plugins.is_empty();

    let switcher = show_switcher.then(|| {
        let is_film = active_dev.is_none();
        let active_plugin_id = active_dev.map(|d| d.plugin.as_str());
        let pill = |id: SharedString, label: String, selected: bool, target_plugin: Option<String>| {
            let font = theme.ui_font(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL });
            div()
                .id(id)
                .flex_1()
                .py(px(4.5))
                .px(px(8.0))
                .rounded(px(6.0))
                .flex()
                .items_center()
                .justify_center()
                .font(font)
                .text_size(px(12.0))
                .text_color(if selected { theme.paper } else { theme.dim })
                .when(selected, |d| d.bg(theme.canvas).border_1().border_color(theme.accent))
                .when(!selected && enabled, |d| d.cursor_pointer().hover(|s| s.text_color(theme.paper)))
                .when(enabled, |d| {
                    d.on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _event: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            this.inspector.close_popovers();
                            this.model.select_developer_plugin(target_plugin.as_deref());
                            this.after_model_update(cx);
                            cx.notify();
                        }),
                    )
                })
                .child(label)
        };
        let mut bar = div()
            .id("developer-mode-switcher")
            .w_full()
            .p(px(2.5))
            .rounded(px(8.0))
            .bg(theme.panel)
            .border_1()
            .border_color(theme.track)
            .flex()
            .items_center()
            .gap(px(3.0))
            .child(pill("dev-mode-film".into(), "Film".into(), is_film, None));
        for plugin in &available_plugins {
            let pid = plugin.id().to_string();
            let selected = active_plugin_id == Some(pid.as_str());
            let pending = app.model.pending_developer() == Some(pid.as_str());
            bar = bar.child(pill(
                SharedString::from(format!("dev-mode-{pid}")),
                if pending { format!("{}…", plugin.name()) } else { plugin.name().to_owned() },
                selected,
                Some(pid),
            ));
        }
        bar
    });

    let (sub_font, sub_size) = theme.serif_spec(14.0, 400.0, true);
    let caret = |color: gpui::Hsla| {
        canvas(|_, _, _| {}, move |b: Bounds<Pixels>, (), window, _| {
            let o = b.origin;
            let mut path = gpui::PathBuilder::stroke(px(1.4));
            path.move_to(gpui::point(o.x + px(1.0), o.y + px(1.5)));
            path.line_to(gpui::point(o.x + px(5.0), o.y + px(5.5)));
            path.line_to(gpui::point(o.x + px(9.0), o.y + px(1.5)));
            if let Ok(path) = path.build() {
                window.paint_path(path, color);
            }
        })
        .w(px(10.0))
        .h(px(7.0))
        .flex_shrink_0()
    };
    let name = |text: &str, size: f32, color: gpui::Hsla| {
        let (font, size) = theme.serif_spec(size, 500.0, false);
        div()
            .flex()
            .items_center()
            .gap(px(7.0))
            .max_w_full()
            .min_w_0()
            .child(div().min_w_0().font(font).text_size(px(size)).line_height(px((size * 1.22).round())).text_color(color).map(crate::theme_gpui::one_line).child(text.to_string()))
            .child(caret(theme.dim))
    };
    let tracker = |place: Place| {
        canvas(move |b, _, _| place.set(Some(b)), |_, _, _, _| {}).absolute().inset_0()
    };
    // As much over the capitals as under the last line's baseline, which
    // Newsreader has higher in its line box than the system font.
    let top_pad = if theme.tokens.plain { 8.5 } else { 10.0 };
    let card = |id: &'static str, open: bool, enabled: bool| {
        div()
            .id(id)
            .relative()
            .w_full()
            .flex()
            .flex_col()
            .items_start()
            .gap(px(1.0))
            .px(px(12.0))
            .pt(px(top_pad))
            .pb(px(17.0 - top_pad))
            .rounded(px(8.0))
            .bg(theme.canvas)
            .border_1()
            .border_color(if open { theme.accent } else { theme.track })
            .when(enabled, |d| d.cursor_pointer().hover(|s| s.border_color(if open { theme.accent } else { theme.dim })))
    };

    // Without a film, what the cards say in the serif's italic.
    let waiting = |text: &str, size: f32, color: gpui::Hsla| {
        let (font, size) = theme.serif_spec(size, 400.0, true);
        div().flex().items_center().gap(px(7.0)).max_w_full().min_w_0().child(
            div().font(font).text_size(px(size)).line_height(px((size * 1.22).round())).text_color(color).whitespace_nowrap().child(text.to_string()),
        )
    };

    // The film, and for a negative the film it's read as, which opens the colour negatives.
    let film = card("stock-card-film", film_open, enabled)
        .tooltip(crate::tooltip::tip("Choose the film", theme))
        .child(tracker(app.tray.card_places[0].clone()))
        .child(tracked_section_title("Film".into(), false, theme, window))
        .child(if words.no_film { waiting(&words.film, 22.0, theme.paper).child(caret(theme.dim)) } else { name(&words.film, 22.0, theme.paper) })
        .when_some(words.read_as.clone(), |d, film| {
            d.child(
                div()
                    .id("stock-card-read-as")
                    .flex()
                    .items_center()
                    .gap(px(6.0))
                    .max_w_full()
                    .font(sub_font.clone())
                    .text_size(px(sub_size))
                    .text_color(theme.dim)
                    .child("read as")
                    .child(
                        div()
                            .min_w_0()
                            .text_color(if read_as_open { theme.paper } else { theme.label })
                            .when(read_as_open, |d| d.underline().text_decoration_color(theme.accent))
                            .map(crate::theme_gpui::one_line)
                            .child(film),
                    )
                    .child(caret(theme.dim))
                    .when(enabled, |d| d.cursor_pointer())
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                            cx.stop_propagation();
                            open(this, false, true, event.position, cx);
                        }),
                    ),
            )
        })
        .when(enabled, |d| {
            d.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    open(this, false, false, event.position, cx);
                }),
            )
        });

    // The paper, or the active scanner / film-scan route when not printing.
    let prints = enabled && !words.no_film;
    let paper = card("stock-card-paper", paper_open, prints)
        .tooltip(crate::tooltip::tip(
            if words.no_film { "Choose a film first; its paper comes with it" } else if words.scanned { "Choose a paper to print the film, or another scanner" } else { "Choose the paper, or a scanner to scan the film instead" },
            theme,
        ))
        .child(tracker(app.tray.card_places[1].clone()))
        .child(tracked_section_title(words.output_title.into(), false, theme, window))
        .child(if words.no_film { waiting(&words.output, 16.0, theme.dim) } else { name(&words.output, 19.0, theme.paper) })
        .when(words.no_film, |d| d.opacity(0.5))
        .when(prints, |d| {
            d.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                    cx.stop_propagation();
                    open(this, true, false, event.position, cx);
                }),
            )
        });

    let container = div()
        .id("stock-cards")
        .w_full()
        .flex()
        .flex_col()
        .flex_shrink_0()
        .gap(px(8.0))
        .px(px(GUTTER - 6.0))
        .pt(px(12.0))
        .pb(px(12.0))
        .border_t_1()
        .border_color(theme.line)
        .when(!enabled, |d| d.opacity(0.5))
        .when_some(switcher, |d, bar| d.child(bar));

    if let Some(reason) = app.model.unavailable_developer() {
        return container
            .child(div().px(px(6.0)).text_size(px(13.0)).text_color(theme.dim)
                .child(format!("{reason} Saved edits are preserved.")))
            .child(div().id("developer-use-film").px(px(6.0)).text_size(px(13.0)).text_color(theme.paper)
                .cursor_pointer().child("Switch to Film")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.inspector.close_popovers();
                    this.model.select_developer_plugin(None);
                    this.after_model_update(cx);
                    cx.notify();
                })))
            .into_any_element();
    }

    if let Some(dev) = active_dev {
        let plugin_title = app
            .model
            .active_plugin()
            .map(|p| p.name().to_string())
            .unwrap_or_else(|| dev.plugin.clone());
        let profile_name = app.model.active_developer_profile_name();
        let can_pick = enabled && app.model.active_plugin_catalog().is_some();
        let plugin_id_reload = dev.plugin.clone();
        let profile_card = card("stock-card-external-profile", film_open, can_pick)
            .tooltip(crate::tooltip::tip("Choose Picture Control or custom profile", theme))
            .child(tracker(app.tray.card_places[0].clone()))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(tracked_section_title(format!("{plugin_title} Profile"), false, theme, window))
                    .when(enabled && app.model.active_plugin().is_some(), |d| {
                        d.child(
                            div()
                                .id("stock-card-external-reload")
                                .tooltip(crate::tooltip::tip("Reload custom profiles from disk", theme))
                                .px(px(4.0))
                                .font(theme.ui_font(FontWeight::NORMAL))
                                .text_size(px(12.0))
                                .text_color(theme.dim)
                                .cursor_pointer()
                                .hover(|s| s.text_color(theme.paper))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(move |this, _event: &MouseDownEvent, _window, cx| {
                                        cx.stop_propagation();
                                        this.model.reload_plugin_catalog(&plugin_id_reload);
                                        this.after_model_update(cx);
                                        cx.notify();
                                    }),
                                )
                                .child("↻"),
                        )
                    }),
            )
            .child(name(&profile_name, 22.0, theme.paper))
            .when(can_pick, |d| {
                d.on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event: &MouseDownEvent, _window, cx| {
                        cx.stop_propagation();
                        open(this, false, false, event.position, cx);
                    }),
                )
            });
        return container.child(profile_card).into_any_element();
    }

    container.child(film).child(paper).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use negs_app::session::Preferences;
    use serde_json::json;

    fn stock(id: &str, name: &str, paper: bool, positive: bool) -> negs_app::state::Stock {
        negs_app::state::Stock {
            id: id.into(),
            name: name.into(),
            paper,
            positive,
            bw: false,
            target: if paper { String::new() } else { "endura".into() },
            times: vec![1.0, 2.0],
            grain: serde_json::Value::Null,
            fotufilm: false,
            manufacturer_data: false,
            negs_built: false,
            cine_print: false,
        }
    }

    fn model() -> Model {
        let mut model = Model::new(Preferences::default());
        model.stocks = vec![stock("portra", "Kodak Portra 400", false, false), stock("velvia", "Fuji Velvia 50", false, true), stock("endura", "Kodak Endura", true, false)];
        model.state.film = "portra".into();
        model.state.paper = "endura".into();
        model
    }

    #[test]
    fn the_output_card_swaps_to_the_active_scan_route() {
        let mut model = model();
        let words = card_words(&model);
        assert_eq!(
            (words.film.as_str(), words.output_title, words.output.as_str(), words.scanned, words.read_as.clone()),
            ("Kodak Portra 400", "Paper", "Kodak Endura", false, None)
        );

        // Without a film the placeholders aren't named.
        model.state.undeveloped = true;
        let words = card_words(&model);
        assert_eq!((words.film.as_str(), words.output_title, words.output.as_str(), words.no_film), ("Choose a film", "Paper", "Comes with the film", true));
        model.state.undeveloped = false;

        negs_app::json::set(&mut model.state.params, "lab_scan.active", json!(true));
        negs_app::json::set(&mut model.state.params, "lab_scan.scanner", json!("noritsu"));
        let words = card_words(&model);
        assert_eq!((words.output_title, words.output.as_str(), words.scanned), ("Lab Scanner", "Noritsu", true));

        negs_app::json::set(&mut model.state.params, "lab_scan.active", json!(false));
        negs_app::json::set(&mut model.state.params, "io.scan_film", json!(true));
        let words = card_words(&model);
        assert_eq!((words.output_title, words.output.as_str(), words.scanned), ("Film Scan", "Raw negative", true));

        model.state.film = "velvia".into();
        let words = card_words(&model);
        assert_eq!((words.output_title, words.output.as_str(), words.scanned), ("Film Scan", "Direct slide scan", true));
    }
}
