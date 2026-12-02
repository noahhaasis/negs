//! Keyboard focus in the inspector, as the Mac's `InkKeyLoop` and
//! `FocusAnchorView` have it: Tab from outside goes to the first control
//! (⇧Tab the last); inside, Tab ⇧Tab ↑ ↓ step through the controls in the
//! order they're drawn and wrap at both ends; Space or Return runs the
//! control; a slider's ← → nudge it (⇧ ten steps) and Return types a value;
//! in a row of choices ← → step within the row. The box round the focused
//! control shows only when the keyboard put focus there.
//!
//! GPUI's own tab stops walk the whole window, text fields included, and
//! don't wrap within a column, so the inspector keeps its own ring: each
//! control registers its stop while it's drawn, in drawing order, which is
//! reading order.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Div, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Pixels, Styled, Window, canvas, div, point, prelude::FluentBuilder, px,
};
use negs_app::edits::Tab;
use negs_app::inspector_view::{Kind, RowAction, RowId};
use negs_app::model::Pane;

use crate::NegsApp;
use crate::inspector::{self, OpenChoice};

/// The key context on a focused control: the window's ← → and Compare's
/// keys stand aside for it.
pub const CONTEXT: &str = "InspectorControl";

/// Something in the inspector that can hold the keys.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Stop {
    /// Adjustments (0) or Presets (1).
    Pane(u8),
    /// The header's word buttons: Reset, or New and Import….
    Header(u8),
    /// Histogram (0) or Waveform (1).
    Scope(u8),
    /// Prep, Lab, Output.
    Tab(u8),
    /// A row that is one control: a slider, a tick box, a choice, a module's
    /// header, a "more" line, a colour, Balance Print.
    Row(RowId),
    /// One of a row's buttons (`RowAction::Press(n)`): a negative's
    /// buttons, Choose… and Off, a border style, a tone curve channel.
    Part(RowId, u8),
    /// A preset's tile, by its place in the list.
    Preset(usize),
    /// Export Photograph….
    Export,
    /// Open in Lightroom (by its place among the installed ones).
    Lightroom(u8),
}

/// The inspector's stops this frame and their focus handles.
#[derive(Default)]
pub struct Ring {
    handles: RefCell<HashMap<Stop, FocusHandle>>,
    /// This frame's stops in drawing order, each with its row of choices
    /// (← → step within one), if it's in one.
    order: RefCell<Vec<(Stop, Option<RowId>)>>,
    /// Where each stop was drawn last, in window coordinates.
    bounds: Rc<RefCell<HashMap<Stop, Bounds<Pixels>>>>,
    /// The last input was the keyboard's: the box shows. Any mouse press
    /// clears it, Tab or an arrow sets it (§4.13).
    pub keyboard: bool,
}

/// How a stop is drawn this frame.
#[derive(Clone)]
pub struct Look {
    stop: Stop,
    handle: FocusHandle,
    /// Draw the box.
    pub boxed: bool,
    ink: Hsla,
    bounds: Rc<RefCell<HashMap<Stop, Bounds<Pixels>>>>,
}

/// The box: 1.5 px `paper`, radius 3, just outside the control (the Mac's
/// `FocusAnchorView`: 1 pt to the sides, 2 above and below).
pub const BOX_LINE: f32 = 1.5;
pub const BOX_RADIUS: f32 = 3.0;

/// The focus box as an overlay `dx` and `dy` outside its parent, which must
/// be `relative`.
pub fn focus_box(ink: Hsla, dx: f32, dy: f32) -> Div {
    div()
        .absolute()
        .top(px(-dy))
        .bottom(px(-dy))
        .left(px(-dx))
        .right(px(-dx))
        .border(px(BOX_LINE))
        .border_color(ink)
        .rounded(px(BOX_RADIUS))
}

impl Look {
    /// `el` as a stop: it takes focus, says where it is, and wears the box
    /// when focused by the keyboard.
    pub fn wrap(&self, el: impl IntoElement) -> AnyElement {
        self.wrap_with(el, true)
    }

    /// As `wrap`, as wide as its parent (the Export button).
    pub fn wrap_wide(&self, el: impl IntoElement) -> AnyElement {
        self.wrapper(el, true).w_full().into_any_element()
    }

    /// As `wrap`, with the box left to the control (a slider draws its own
    /// round its track).
    pub fn wrap_with(&self, el: impl IntoElement, own_box: bool) -> AnyElement {
        self.wrapper(el, own_box).into_any_element()
    }

    fn wrapper(&self, el: impl IntoElement, own_box: bool) -> gpui::Stateful<Div> {
        let bounds = self.bounds.clone();
        let stop = self.stop;
        div()
            .id(("focus-stop", stop_id(stop)))
            .relative()
            .track_focus(&self.handle)
            .key_context(CONTEXT)
            .child(el)
            .child(
                canvas(
                    move |b, _, _| {
                        bounds.borrow_mut().insert(stop, b);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .when(own_box && self.boxed, |d| d.child(focus_box(self.ink, 1.0, 2.0)))
    }
}

/// A number for the stop's element id.
fn stop_id(stop: Stop) -> usize {
    let (kind, a, b) = match stop {
        Stop::Pane(i) => (0, 0, usize::from(i)),
        Stop::Header(i) => (1, 0, usize::from(i)),
        Stop::Scope(i) => (2, 0, usize::from(i)),
        Stop::Tab(i) => (3, 0, usize::from(i)),
        Stop::Row(r) => (4, r, 0),
        Stop::Part(r, i) => (5, r, usize::from(i)),
        Stop::Preset(i) => (6, i, 0),
        Stop::Export => (7, 0, 0),
        Stop::Lightroom(i) => (8, 0, usize::from(i)),
    };
    (a << 12) | (b << 4) | kind
}

impl Ring {
    /// Starts a frame: stops register again as they're drawn.
    pub fn begin_frame(&self) {
        self.order.borrow_mut().clear();
    }

    /// Registers `stop` (in a row of choices `row`) and says how to draw it.
    pub fn look(&self, stop: Stop, row: Option<RowId>, ink: Hsla, window: &Window, cx: &App) -> Look {
        let handle = self.handles.borrow_mut().entry(stop).or_insert_with(|| cx.focus_handle()).clone();
        self.order.borrow_mut().push((stop, row));
        Look { stop, boxed: self.keyboard && handle.is_focused(window), handle, ink, bounds: self.bounds.clone() }
    }

    /// The stop holding the keys, if one does.
    pub fn focused(&self, window: &Window) -> Option<Stop> {
        let handles = self.handles.borrow();
        self.order.borrow().iter().map(|(s, _)| *s).find(|s| handles.get(s).is_some_and(|h| h.is_focused(window)))
    }

    /// After a frame: a focused control that wasn't drawn (the grid opened,
    /// its module folded, the pane changed) hands the keys back to the
    /// window, and handles of stops gone are dropped.
    pub fn settle(&self, root: &FocusHandle, window: &mut Window) {
        let order = self.order.borrow();
        let mut handles = self.handles.borrow_mut();
        let lost = handles.iter().any(|(s, h)| h.is_focused(window) && !order.iter().any(|(o, _)| o == s));
        if lost {
            window.focus(root);
        }
        handles.retain(|s, _| order.iter().any(|(o, _)| o == s));
        self.bounds.borrow_mut().retain(|s, _| order.iter().any(|(o, _)| o == s));
    }

    /// Gives `stop` the keys without the box (a click on a slider).
    pub fn focus(&self, stop: Stop, window: &mut Window) {
        if let Some(handle) = self.handle(stop) {
            window.focus(&handle);
        }
    }

    /// A mouse press anywhere: the box goes, and a control that had the
    /// keys gives them back to the window (a click on a slider takes them
    /// again after this).
    pub fn mouse_down(&mut self, root: &FocusHandle, window: &mut Window) {
        self.keyboard = false;
        if self.handles.borrow().values().any(|h| h.is_focused(window)) {
            window.focus(root);
        }
    }

    fn handle(&self, stop: Stop) -> Option<FocusHandle> {
        self.handles.borrow().get(&stop).cloned()
    }

    fn stops(&self) -> Vec<(Stop, Option<RowId>)> {
        self.order.borrow().clone()
    }

    fn bounds_of(&self, stop: Stop) -> Option<Bounds<Pixels>> {
        self.bounds.borrow().get(&stop).copied()
    }
}

/// The stop after (or before) `from` in reading order, wrapping; from
/// outside the inspector, the first (or last).
pub fn next_stop(order: &[Stop], from: Option<Stop>, forward: bool) -> Option<Stop> {
    if order.is_empty() {
        return None;
    }
    let n = order.len();
    Some(match from.and_then(|f| order.iter().position(|s| *s == f)) {
        Some(i) => order[if forward { (i + 1) % n } else { (i + n - 1) % n }],
        None => order[if forward { 0 } else { n - 1 }],
    })
}

/// The neighbour of `from` within its row of choices, if there is one that way.
pub fn step_in_row(order: &[(Stop, Option<RowId>)], from: Stop, forward: bool) -> Option<Stop> {
    let i = order.iter().position(|(s, _)| *s == from)?;
    let row = order[i].1?;
    let j = if forward { i.checked_add(1)? } else { i.checked_sub(1)? };
    order.get(j).filter(|(_, r)| *r == Some(row)).map(|(s, _)| *s)
}

/// Gives `stop` the keys, as the keyboard does, and scrolls it into view
/// with 24 px to spare (`scrollToVisible`).
fn move_to(app: &mut NegsApp, stop: Stop, window: &mut Window) {
    let Some(handle) = app.inspector.focus.handle(stop) else { return };
    window.focus(&handle);
    app.inspector.focus.keyboard = true;
    reveal(app, stop);
}

fn reveal(app: &mut NegsApp, stop: Stop) {
    if !matches!(stop, Stop::Row(_) | Stop::Part(..)) {
        return;
    }
    let Some(b) = app.inspector.focus.bounds_of(stop) else { return };
    let scroll = &app.inspector.scroll_handle;
    let view = scroll.bounds();
    let (top, bottom) = (f32::from(b.origin.y) - 24.0, f32::from(b.origin.y + b.size.height) + 24.0);
    let (v_top, v_bottom) = (f32::from(view.origin.y), f32::from(view.origin.y + view.size.height));
    let shift = if top < v_top {
        v_top - top
    } else if bottom > v_bottom {
        v_bottom - bottom
    } else {
        return;
    };
    let offset = scroll.offset();
    let max = f32::from(scroll.max_offset().height);
    let y = (f32::from(offset.y) + shift).clamp(-max, 0.0);
    scroll.set_offset(point(offset.x, px(y)));
}

/// Tab and ⇧Tab from outside the inspector (nothing focused, the canvas,
/// the strip): into its first or last control. Text fields keep Tab.
fn enter(app: &mut NegsApp, forward: bool, window: &mut Window) -> bool {
    let order: Vec<Stop> = app.inspector.focus.stops().into_iter().map(|(s, _)| s).collect();
    match next_stop(&order, None, forward) {
        Some(stop) => {
            move_to(app, stop, window);
            true
        }
        None => false,
    }
}

/// A key while the window has the keys or a control does. True when it's
/// taken. Runs before the tray's, the presets' and the window's own keys.
pub fn key(app: &mut NegsApp, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) -> bool {
    if window.context_stack().iter().any(|c| c.contains("TextInput"))
        || app.export_card.is_some()
        || app.alerts.showing()
        || app.menu.is_some()
        || app.menu_bar.is_some()
    {
        return false;
    }
    let k = event.keystroke.key.as_str();
    let m = &event.keystroke.modifiers;
    if m.platform || m.control || m.alt || m.function && !matches!(k, "left" | "right" | "up" | "down") {
        return false;
    }
    let Some(stop) = app.inspector.focus.focused(window) else {
        return k == "tab" && enter(app, !m.shift, window);
    };
    if let Some(taken) = choice_popover_key(app, stop, k, window, cx) {
        return taken;
    }
    let order = app.inspector.focus.stops();
    let plain: Vec<Stop> = order.iter().map(|(s, _)| *s).collect();
    let slider = slider_of(app, stop);
    match k {
        "tab" | "down" | "up" => {
            let forward = if k == "tab" { !m.shift } else { k == "down" };
            if let Some(next) = next_stop(&plain, Some(stop), forward) {
                move_to(app, next, window);
            }
            cx.notify();
        }
        "left" | "right" => {
            let forward = k == "right";
            if let Some((row_id, position, high)) = slider {
                let steps = if m.shift { 10 } else { 1 };
                let to = (position + if forward { steps } else { -steps }).clamp(0, high);
                app.inspector.focus.keyboard = true;
                if to != position {
                    inspector::dispatch_row(app, row_id, RowAction::Track(to, negs_app::inspector_view::Track::Step), window, cx);
                }
            } else if let Some(next) = step_in_row(&order, stop, forward) {
                move_to(app, next, window);
            } else {
                app.inspector.focus.keyboard = true;
            }
            cx.notify();
        }
        "space" | "enter" => {
            if let Some((row_id, ..)) = slider {
                if k == "enter" {
                    inspector::type_slider(app, row_id, window, cx);
                }
            } else {
                activate(app, stop, window, cx);
            }
        }
        "backspace" | "delete" => {
            let Stop::Preset(index) = stop else { return false };
            let Some(file) = app.model.presets.get(index).cloned() else { return false };
            if app.model.can_change_presets() {
                app.ask_delete_preset(file, window, cx);
            }
        }
        "escape" => {
            let root = app.focus_handle.clone();
            window.focus(&root);
            cx.notify();
        }
        _ => return false,
    }
    true
}

/// The keys of a choice's menu opened from the keyboard: ↑ ↓ light an
/// option, Space or Return chooses it, Esc or Tab closes the menu.
fn choice_popover_key(app: &mut NegsApp, stop: Stop, k: &str, window: &mut Window, cx: &mut Context<NegsApp>) -> Option<bool> {
    let Stop::Row(row_id) = stop else { return None };
    let open = app.inspector.open_choice.as_mut().filter(|c| c.row_id == row_id)?;
    let count = inspector::choice_count(&app.model, row_id);
    match k {
        "up" | "down" => {
            if count > 0 {
                let lit = open.lit.map_or(0, |l| l as isize + if k == "down" { 1 } else { -1 });
                open.lit = Some(lit.clamp(0, count as isize - 1) as usize);
            }
            app.inspector.focus.keyboard = true;
        }
        "space" | "enter" => {
            let lit = open.lit;
            app.inspector.open_choice = None;
            if let Some(i) = lit {
                inspector::dispatch_row(app, row_id, RowAction::Select(i as isize), window, cx);
            }
        }
        "escape" => app.inspector.open_choice = None,
        // Closes the menu, then moves on as ever.
        "tab" => {
            app.inspector.open_choice = None;
            return None;
        }
        "left" | "right" => {}
        _ => return Some(false),
    }
    cx.notify();
    Some(true)
}

/// A focused slider: its row, position and last position.
fn slider_of(app: &NegsApp, stop: Stop) -> Option<(RowId, i32, i32)> {
    let Stop::Row(row_id) = stop else { return None };
    let view = inspector::build_inspector_view(&app.model);
    let row = view.rows.get(row_id)?;
    if !matches!(row.kind, Some(Kind::Slider(_) | Kind::BorderSlider(..) | Kind::ExposureOffset)) {
        return None;
    }
    let s = row.slider?;
    let high = crate::widgets::slider::fraction_to_position(1.0, s.low, s.high, s.step);
    Some((row_id, s.position as i32, high))
}

/// Space or Return on a control: what a click on it does.
fn activate(app: &mut NegsApp, stop: Stop, window: &mut Window, cx: &mut Context<NegsApp>) {
    match stop {
        Stop::Pane(i) => inspector::show_pane(app, if i == 0 { Pane::Adjustments } else { Pane::Presets }, cx),
        Stop::Header(i) => match (app.model.pane(), i) {
            (Pane::Presets, 0) => {
                app.model.new_preset();
                app.after_model_update(cx);
            }
            (Pane::Presets, _) => crate::presets::PresetsState::prompt_import_presets(window, cx),
            _ => {
                app.inspector.close_popovers();
                app.model.reset();
                app.after_model_update(cx);
            }
        },
        Stop::Scope(i) => inspector::set_scope_mode(app, if i == 0 { "Histogram" } else { "Waveform" }, cx),
        Stop::Tab(i) => {
            if let Some(&tab) = Tab::ALL.get(usize::from(i)) {
                inspector::choose_tab(app, tab, cx);
            }
        }
        Stop::Row(row_id) => activate_row(app, row_id, window, cx),
        Stop::Part(row_id, n) => inspector::dispatch_row(app, row_id, RowAction::Press(usize::from(n)), window, cx),
        Stop::Preset(index) => {
            if let Some(file) = app.model.presets.get(index).cloned() {
                app.presets.selected_index = Some(index);
                app.model.apply_preset(&file);
            }
        }
        Stop::Export => crate::export_card::open(app, true, cx),
        Stop::Lightroom(i) => {
            if let Some(&kind) = app.model.lightroom_kinds().get(usize::from(i)) {
                app.model.open_in_lightroom(kind);
                app.after_model_update(cx);
            }
        }
    }
    cx.notify();
}

fn activate_row(app: &mut NegsApp, row_id: RowId, window: &mut Window, cx: &mut Context<NegsApp>) {
    let view = inspector::build_inspector_view(&app.model);
    let Some(row) = view.rows.get(row_id) else { return };
    let Some(kind) = row.kind else { return };
    let action = match kind {
        Kind::Group { .. } if row.skipped => return,
        Kind::Toggle(..) | Kind::MatchBrightness | Kind::BorderToggle(..) => RowAction::Check(!row.checked),
        Kind::Choice(..) | Kind::FilmFormat | Kind::PreviewSpace | Kind::SizeMode | Kind::FilterLink(_) | Kind::DevTime(_) => {
            let already = app.inspector.open_choice.as_ref().is_some_and(|c| c.row_id == row_id);
            app.inspector.close_popovers();
            if !already {
                let anchor_y = app.inspector.focus.bounds_of(Stop::Row(row_id)).map_or(0.0, |b| f32::from(b.origin.y + b.size.height / 2.0));
                app.inspector.open_choice = Some(OpenChoice { row_id, anchor_y, lit: row.selected.or(Some(0)) });
            }
            return;
        }
        _ => RowAction::Press(0),
    };
    inspector::dispatch_row(app, row_id, action, window, cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tab_wraps_and_enters_at_either_end() {
        let order = [Stop::Pane(0), Stop::Tab(0), Stop::Row(3), Stop::Row(5)];
        assert_eq!(next_stop(&order, None, true), Some(Stop::Pane(0)));
        assert_eq!(next_stop(&order, None, false), Some(Stop::Row(5)));
        assert_eq!(next_stop(&order, Some(Stop::Row(3)), true), Some(Stop::Row(5)));
        assert_eq!(next_stop(&order, Some(Stop::Row(5)), true), Some(Stop::Pane(0)));
        assert_eq!(next_stop(&order, Some(Stop::Pane(0)), false), Some(Stop::Row(5)));
        // Focus on something no longer drawn: as from outside.
        assert_eq!(next_stop(&order, Some(Stop::Row(9)), true), Some(Stop::Pane(0)));
        assert_eq!(next_stop(&[], None, true), None);
    }

    #[test]
    fn arrows_stay_within_a_row_of_choices() {
        let order = [
            (Stop::Row(1), None),
            (Stop::Part(2, 0), Some(2)),
            (Stop::Part(2, 1), Some(2)),
            (Stop::Part(2, 2), Some(2)),
            (Stop::Row(3), None),
        ];
        assert_eq!(step_in_row(&order, Stop::Part(2, 0), true), Some(Stop::Part(2, 1)));
        assert_eq!(step_in_row(&order, Stop::Part(2, 2), true), None);
        assert_eq!(step_in_row(&order, Stop::Part(2, 0), false), None);
        assert_eq!(step_in_row(&order, Stop::Row(1), true), None);
    }
}

/// Wraps a widget's `n`th part as a stop (or leaves it be).
pub type WrapPart<'a> = &'a dyn Fn(usize, AnyElement) -> AnyElement;
