//! The New Preset sheet: a name, then which groups and which changed
//! settings the preset saves (`negs_app::preset_sheet` holds the choices).
//! It drops from under the title bar like the alert sheet. Its own keys:
//! Tab ⇧Tab ↑ ↓ step through it, Space ticks, ← → close and open a group,
//! Return saves (or presses a focused button or ▸), Esc cancels.

use gpui::{
    AnyElement, Context, InteractiveElement, IntoElement, KeyDownEvent, ParentElement, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, point, prelude::FluentBuilder, px,
};
use negs_app::preset_sheet::{Group, Part, PresetSheet, Tick};
use negs_app::theme::DISABLED_OPACITY;

use crate::NegsApp;
use crate::focus::focus_box;
use crate::theme_gpui::GpuiTheme;
use crate::widgets::controls::{render_mixed_box, render_outlined_button, render_tick_box, render_word_button};
use crate::widgets::text_input::{InlineTextState, TextInputOutcome, TextInputStyle, render_text_input, text_pointer};

/// The list's height, less in a short window.
const LIST_HEIGHT: f32 = 318.0;
const LIST_PAD: f32 = 5.0;
const GROUP_ROW: f32 = 29.0;
const SUB_ROW: f32 = 25.0;
/// Where a group's own rows start: its tick's words.
const INDENT: f32 = 45.0;

/// The top and height of `part`'s row in the list, if it has one.
fn row_of(sheet: &PresetSheet, part: Part) -> Option<(f32, f32)> {
    let (groups, subs, sub) = sheet.row_of(part)?;
    let top = LIST_PAD + groups as f32 * GROUP_ROW + subs as f32 * SUB_ROW;
    Some((top, if sub { SUB_ROW } else { GROUP_ROW }))
}

struct View {
    name: InlineTextState,
    focus: Part,
    /// The keys put the focus there: show the box.
    boxed: bool,
    scroll: ScrollHandle,
}

/// The sheet on screen, while the model has one.
#[derive(Default)]
pub struct PresetSheetUi {
    view: Option<View>,
    /// Counts the sheets shown, so each slides in once.
    serial: usize,
}

/// Follows the model: a sheet it opened gets its field, a closed one gives
/// the keys back.
pub fn sync(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) {
    match (&app.model.preset_sheet, &app.preset_sheet.view) {
        (Some(sheet), None) => {
            let mut name = InlineTextState::new(cx.focus_handle(), "");
            name.buffer.begin(sheet.suggested.clone(), true);
            window.focus(&name.focus_handle);
            app.preset_sheet.serial += 1;
            app.preset_sheet.view = Some(View { name, focus: Part::Name, boxed: false, scroll: ScrollHandle::new() });
        }
        (None, Some(_)) => {
            app.preset_sheet.view = None;
            window.focus(&app.focus_handle);
        }
        _ => {}
    }
}

/// The name field, for the Edit menu's Cut, Copy and Paste.
pub fn name_field<'a>(app: &'a mut NegsApp, window: &Window) -> Option<&'a mut InlineTextState> {
    app.preset_sheet.view.as_mut().map(|v| &mut v.name).filter(|n| n.is_focused(window))
}

fn focus(app: &mut NegsApp, part: Part, boxed: bool, window: &mut Window) {
    let root = app.focus_handle.clone();
    let Some(view) = app.preset_sheet.view.as_mut() else { return };
    view.focus = part;
    view.boxed = boxed;
    window.focus(if part == Part::Name { &view.name.focus_handle } else { &root });
    // The list follows the keys.
    let Some((top, height)) = app.model.preset_sheet.as_ref().and_then(|s| row_of(s, part)).filter(|_| boxed) else { return };
    let offset = view.scroll.offset();
    let shown = f32::from(view.scroll.bounds().size.height);
    let mut y = f32::from(offset.y);
    if top + y < 0.0 {
        y = -top + LIST_PAD;
    } else if top + height + y > shown {
        y = shown - top - height - LIST_PAD;
    }
    view.scroll.set_offset(point(offset.x, px(y.min(0.0))));
}

fn save(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    let Some(view) = app.preset_sheet.view.as_ref() else { return };
    let name = view.name.text().to_string();
    app.model.save_preset(&name);
    app.after_model_update(cx);
}

fn cancel(app: &mut NegsApp, cx: &mut Context<NegsApp>) {
    app.model.cancel_preset_sheet();
    app.after_model_update(cx);
}

/// What a click, Space or Return on `part` does.
fn press(app: &mut NegsApp, part: Part, cx: &mut Context<NegsApp>) {
    match part {
        Part::Cancel => return cancel(app, cx),
        Part::Save => return save(app, cx),
        _ => {}
    }
    let Some(sheet) = app.model.preset_sheet.as_mut() else { return };
    let section = |sheet: &PresetSheet, g: usize| sheet.groups.get(g).map(|group| group.section);
    match part {
        Part::All => sheet.set_all(true),
        Part::NoneAll => sheet.set_all(false),
        Part::Disclosure(g) => {
            if let Some(open) = sheet.groups.get(g).map(|group| group.open) {
                let section = sheet.groups[g].section;
                sheet.set_open(section, !open);
            }
        }
        Part::Group(g) => section(sheet, g).into_iter().for_each(|s| sheet.toggle(s)),
        Part::Row(g, r) => section(sheet, g).into_iter().for_each(|s| sheet.toggle_row(s, r)),
        Part::Rest(g) => section(sheet, g).into_iter().for_each(|s| sheet.toggle_rest(s)),
        Part::Name | Part::Cancel | Part::Save => {}
    }
    cx.notify();
}

/// Every key while the sheet shows; true if it does.
pub fn key(app: &mut NegsApp, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) -> bool {
    if app.model.preset_sheet.is_none() || crate::welcome::showing(app) {
        return false;
    }
    let Some(view) = app.preset_sheet.view.as_mut() else { return true };
    let (at, keystroke) = (view.focus, &event.keystroke);
    let (key, shift) = (keystroke.key.as_str(), keystroke.modifiers.shift);
    let command = keystroke.modifiers.platform || keystroke.modifiers.control;
    match key {
        "escape" => cancel(app, cx),
        "enter" => match at {
            Part::All | Part::NoneAll | Part::Disclosure(_) | Part::Cancel | Part::Save => press(app, at, cx),
            _ => save(app, cx),
        },
        "tab" | "up" | "down" if key == "tab" || at != Part::Name => {
            if let Some(sheet) = &app.model.preset_sheet {
                let to = sheet.step(at, if key == "tab" { !shift } else { key == "down" });
                focus(app, to, true, window);
            }
            cx.notify();
        }
        "space" if at != Part::Name => press(app, at, cx),
        "left" | "right" if at != Part::Name => {
            let open = key == "right";
            let Some(sheet) = app.model.preset_sheet.as_mut() else { return true };
            let (g, to) = match at {
                Part::Disclosure(g) | Part::Group(g) => (g, at),
                Part::Row(g, _) | Part::Rest(g) if !open => (g, Part::Group(g)),
                _ => return true,
            };
            if let Some(section) = sheet.groups.get(g).map(|group| group.section) {
                sheet.set_open(section, open);
            }
            focus(app, to, true, window);
            cx.notify();
        }
        _ if at == Part::Name => {
            if command && key == "q" {
                return false;
            }
            // The message was about the name as it was.
            if view.name.handle_key_event(event, cx) == TextInputOutcome::Changed
                && let Some(sheet) = app.model.preset_sheet.as_mut()
            {
                sheet.error = None;
            }
            cx.notify();
        }
        _ => {}
    }
    true
}

pub fn render(app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if crate::welcome::showing(app) {
        return None;
    }
    let sheet = app.model.preset_sheet.as_ref()?;
    let view = app.preset_sheet.view.as_ref()?;
    let serial = app.preset_sheet.serial;
    let theme = app.theme.clone();
    let boxed = |part: Part| view.boxed && view.focus == part;
    let (title_font, title_size) = theme.serif_spec(20.0, 600.0, false);
    let (italic, italic_size) = theme.serif_spec(13.0, 400.0, true);
    let (note_font, note_size) = theme.serif_spec(12.5, 400.0, true);

    let style = TextInputStyle {
        width: crate::alert::WIDTH - 2.0 * 26.0 - 2.0,
        height: 30.0,
        font_size: 17.0,
        serif: true,
        quiet: true,
        ..Default::default()
    };
    let name = render_text_input(
        "preset-sheet-name",
        &view.name,
        style,
        &theme,
        window,
        cx,
        |_, _, _, _| {},
        |this: &mut NegsApp, window, cx| {
            focus(this, Part::Name, false, window);
            cx.notify();
        },
    )
    .into_any_element();
    // Inside the field's border and padding.
    let (name_font, name_size) = theme.serif_spec(17.0, 400.0, false);
    let pointer = text_pointer(&view.name, 7.0, name_font, name_size, cx, |this: &mut NegsApp| this.preset_sheet.view.as_mut().map(|v| &mut v.name));
    let message = sheet.error.clone().or_else(|| (!sheet.can_save()).then(|| "Tick at least one.".to_string()));

    let word = |id: &'static str, label: &'static str, part: Part, cx: &mut Context<NegsApp>| {
        div()
            .relative()
            .child(render_word_button(id, label, 14.0, true, None, &theme, cx, move |this: &mut NegsApp, _w, cx| press(this, part, cx)))
            .when(boxed(part), |d| d.child(focus_box(theme.paper, 3.0, 1.0)))
    };
    let lead = div()
        .flex_shrink_0()
        .flex()
        .justify_between()
        .items_center()
        .py(px(6.0))
        .mb(px(4.0))
        .child(div().font(theme.ui_font(gpui::FontWeight::MEDIUM)).text_size(px(12.0)).text_color(theme.paper).child("Save"))
        .child(div().flex().gap(px(14.0)).child(word("preset-sheet-all", "All", Part::All, cx)).child(word("preset-sheet-none", "None", Part::NoneAll, cx)));

    let mut rows: Vec<AnyElement> = vec![];
    for (g, group) in sheet.groups.iter().enumerate() {
        rows.push(group_row(g, group, &theme, &boxed, cx));
        if !group.open {
            continue;
        }
        for (r, row) in group.rows.iter().enumerate() {
            let part = Part::Row(g, r);
            rows.push(sub_row(part, &row.title, &row.value, row.ticked, false, &theme, boxed(part), cx));
        }
        if group.section.has_rest() {
            let part = Part::Rest(g);
            rows.push(sub_row(part, "Everything else, at its default", "", group.rest, true, &theme, boxed(part), cx));
        }
    }
    let list = div()
        .id("preset-sheet-list")
        .h(px(LIST_HEIGHT))
        .min_h(px(GROUP_ROW * 2.0))
        .flex_shrink()
        .overflow_y_scroll()
        .track_scroll(&view.scroll)
        .mt(px(4.0))
        .border_1()
        .border_color(theme.line)
        .rounded(px(6.0))
        .bg(theme.canvas)
        .py(px(LIST_PAD))
        .pl(px(2.0))
        .pr(px(8.0))
        .flex()
        .flex_col()
        .children(rows);

    let can_save = sheet.can_save();
    let cancel_button = div()
        .relative()
        .child(render_outlined_button("preset-sheet-cancel", "Cancel", true, None, &theme, cx, |this: &mut NegsApp, _w, cx| cancel(this, cx)))
        .when(boxed(Part::Cancel), |d| d.child(focus_box(theme.paper, 2.0, 2.0)));
    let save_button = div()
        .relative()
        .child(
            crate::alert::default_look(&theme, "preset-sheet-save", "Save")
                .when(!can_save, |d| d.opacity(DISABLED_OPACITY as f32).cursor_default())
                .when(can_save, |d| d.on_click(cx.listener(|this, _, _w, cx| save(this, cx)))),
        )
        .when(boxed(Part::Save), |d| d.child(focus_box(theme.paper, 2.0, 2.0)));

    let card = crate::alert::sheet_card(&theme, ("preset-sheet-card", serial))
        .max_h_full()
        .min_h_0()
        // A press anywhere leaves the keys with the name, as a click on a
        // Mac's checkbox does.
        .capture_any_mouse_down(cx.listener(|this, _, window, cx| {
            focus(this, Part::Name, false, window);
            cx.notify();
        }))
        .child(
            div()
                .flex_shrink_0()
                .mb(px(14.0))
                .font(title_font)
                .text_size(px(title_size))
                .line_height(px(title_size + 5.0))
                .text_color(theme.paper)
                .child("New Preset"),
        )
        .child(div().relative().flex_shrink_0().child(name).child(pointer))
        .child(
            div()
                .flex_shrink_0()
                .h(px(18.0))
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .font(note_font)
                .text_size(px(note_size))
                .line_height(px(18.0))
                .text_color(theme.warn)
                .children(message),
        )
        .child(lead)
        .child(list)
        .child(
            div()
                .flex_shrink_0()
                .pt(px(10.0))
                .font(italic)
                .text_size(px(italic_size))
                .line_height(px(17.0))
                .text_color(theme.dim)
                .child("Crop, image size and retouching always stay with each photo."),
        )
        .child(div().flex_shrink_0().flex().justify_end().gap(px(10.0)).pt(px(18.0)).child(cancel_button).child(save_button));
    let card = crate::alert::slide_in(card, ("preset-sheet-in", serial));
    Some(crate::alert::sheet_cover(&theme, "preset-sheet-cover").pb(px(12.0)).child(card).into_any_element())
}

/// A tick box with its words; a click on either presses `part`.
fn tick(part: Part, tick: Tick, label: SharedString, theme: &GpuiTheme, boxed: bool, enabled: bool, cx: &mut Context<NegsApp>) -> gpui::Stateful<gpui::Div> {
    let id = SharedString::from(format!("preset-sheet-{part:?}"));
    div()
        .id(id.clone())
        .relative()
        .h_full()
        .flex()
        .items_center()
        .gap(px(9.0))
        .max_w(gpui::relative(0.78))
        .min_w_0()
        .flex_shrink_0()
        .when(enabled, |d| {
            d.cursor_pointer()
                .hover(|s| s.text_color(theme.paper))
                .on_click(cx.listener(move |this, _, _w, cx| press(this, part, cx)))
        })
        .child(match tick {
            Tick::Mixed => render_mixed_box(theme).into_any_element(),
            _ => render_tick_box(format!("{id}-box").into(), tick == Tick::On, false, theme, cx, |_: &mut NegsApp, _, _, _| {}).into_any_element(),
        })
        .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().child(label))
        .when(boxed, |d| d.child(focus_box(theme.paper, 3.0, -3.0)))
}

/// The line at the right of a row `height` high, cut with an ellipsis. GPUI
/// measures a flex item's text without a limit first and keeps that, so the
/// line gets a box whose width is known from the start.
fn value(text: impl Into<SharedString>, height: f32) -> gpui::Div {
    div().relative().flex_1().min_w_0().h(px(height)).child(
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(px(10.0))
            .right_0()
            .overflow_hidden()
            .whitespace_nowrap()
            .text_ellipsis()
            .text_right()
            .line_height(px(height))
            .child(text.into()),
    )
}

fn group_row(g: usize, group: &Group, theme: &GpuiTheme, boxed: &dyn Fn(Part) -> bool, cx: &mut Context<NegsApp>) -> AnyElement {
    let enabled = group.dimmed.is_none();
    let disclosure = Part::Disclosure(g);
    let can_open = group.can_open();
    // What's in it, for the line that says how much.
    let listed = group
        .dimmed
        .map(str::to_string)
        .unwrap_or_else(|| group.rows.iter().map(|r| format!("{}: {}", r.title, r.value)).collect::<Vec<_>>().join("\n"));
    let arrow = div()
        .id(("preset-sheet-arrow", g))
        .relative()
        .w(px(22.0))
        .h_full()
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(17.0))
        .text_color(theme.dim)
        .when(can_open, |d| {
            d.cursor_pointer()
                .hover(|s| s.text_color(theme.paper))
                .on_click(cx.listener(move |this, _, _w, cx| press(this, disclosure, cx)))
                .child(if group.open { "▾" } else { "▸" })
        })
        .when(boxed(disclosure), |d| d.child(focus_box(theme.paper, -1.0, -3.0)));
    let line = value(group.value(), GROUP_ROW);
    div()
        .flex_shrink_0()
        .h(px(GROUP_ROW))
        .flex()
        .items_center()
        .font(theme.ui_font(gpui::FontWeight::NORMAL))
        .text_size(px(13.0))
        .text_color(theme.label)
        .when(!enabled, |d| d.opacity(DISABLED_OPACITY as f32))
        .child(arrow)
        .child(tick(Part::Group(g), group.tick(), group.section.title().into(), theme, boxed(Part::Group(g)), enabled, cx))
        .child(
            div()
                .id(("preset-sheet-value", g))
                .flex_1()
                .min_w_0()
                .flex()
                .text_size(px(12.0))
                .text_color(theme.dim)
                .when(!listed.is_empty() && enabled, |d| d.tooltip(crate::tooltip::tip(listed, theme)))
                .when(can_open, |d| {
                    d.cursor_pointer()
                        .hover(|s| s.text_color(theme.paper))
                        .on_click(cx.listener(move |this, _, _w, cx| press(this, disclosure, cx)))
                })
                .child(line),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn sub_row(part: Part, title: &str, text: &str, ticked: bool, rest: bool, theme: &GpuiTheme, boxed: bool, cx: &mut Context<NegsApp>) -> AnyElement {
    let (italic, italic_size) = theme.serif_spec(13.5, 400.0, true);
    let state = if ticked { Tick::On } else { Tick::Off };
    let words = tick(part, state, SharedString::from(title.to_string()), theme, boxed, true, cx);
    div()
        .flex_shrink_0()
        .h(px(SUB_ROW))
        .flex()
        .items_center()
        .pl(px(INDENT - 2.0))
        .font(theme.ui_font(gpui::FontWeight::NORMAL))
        .text_size(px(12.5))
        .text_color(theme.label)
        .when(rest, |d| d.font(italic).text_size(px(italic_size)).text_color(theme.dim))
        .child(words)
        .child(value(SharedString::from(text.to_string()), SUB_ROW).text_size(px(12.0)).text_color(theme.dim))
        .into_any_element()
}
