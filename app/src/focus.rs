//! Keyboard focus in the inspector, the crop panel and Settings, as the
//! Mac's `InkKeyLoop` and `FocusAnchorView` have it: Tab from outside goes
//! to the first control (⇧Tab the last); inside, Tab ⇧Tab ↑ ↓ step through
//! the controls in the order they're drawn and wrap at both ends; Space or
//! Return runs the control; a slider's ← → nudge it (⇧ ten steps) and
//! Return types a value; in a row of choices ← → step within the row. The
//! box round the focused control shows only when the keyboard put focus
//! there.
//!
//! GPUI's own tab stops walk the whole window, text fields included, and
//! don't wrap within a column, so each panel keeps its own ring: each
//! control registers its stop while it's drawn, in drawing order, which is
//! reading order.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    AnyElement, App, Bounds, Context, Div, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, ScrollHandle, Styled, Window, canvas, div, point, prelude::FluentBuilder, px,
};
use negs_app::edits::Tab;
use negs_app::inspector_view::{Kind, RowAction, RowId};
use negs_app::model::Pane;

use crate::NegsApp;
use crate::inspector::{self, OpenChoice};

/// The key context on a focused control: the window's ← → and Compare's
/// keys stand aside for it.
pub const CONTEXT: &str = "InspectorControl";

/// Something that can hold the keys.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Stop {
    /// The rail's tabs: Adjustments (0), Presets (1) or Retouch (2).
    Pane(u8),
    /// The header's word buttons: Reset, or New, Import… and Paste link.
    Header(u8),
    /// Histogram (0) or Waveform (1).
    Scope(u8),
    /// Prep, Lab, Scan, Output.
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
    /// One of the border colour popover's swatches.
    Swatch(u8),
    /// Crop: Reset Crop.
    CropReset,
    /// Crop: an aspect ratio, by its place in `CropAspect::ALL`.
    CropAspect(u8),
    /// Crop: Custom's width (0) or height (1).
    CropRatio(u8),
    /// Crop: the saved ratios' row, which opens their list.
    CropSaved,
    /// Crop: Save Ratio….
    CropSaveRatio,
    /// Crop: the saved ratio being written: its name (0), width (1), height
    /// (2), Cancel (3) and Save (4).
    CropEdit(u8),
    /// Crop: Landscape (0) or Portrait (1).
    CropOrient(u8),
    /// Crop: the Angle slider.
    CropAngle,
    /// Crop: Straighten by line.
    CropRuler,
    /// Crop: Flip left to right.
    CropFlip,
    /// Retouch: one of its controls (`retouch_view::SIZE`, …).
    Retouch(u8),
    /// Settings: a page's word.
    SettingsTab(u8),
    /// Settings: the page's row `.0`, its part `.1` (a theme's place).
    Setting(usize, u8),
    /// The welcome card's stops, in Tab order (`welcome::Group`).
    Welcome(u8),
}

/// A panel's stops this frame and their focus handles.
#[derive(Default)]
pub struct Ring {
    handles: RefCell<HashMap<Stop, FocusHandle>>,
    /// This frame's stops in drawing order, each with its row of choices
    /// (← → step within one), if it's in one.
    order: RefCell<Vec<(Stop, Option<usize>)>>,
    /// Where each stop was drawn last, in window coordinates.
    bounds: Rc<RefCell<HashMap<Stop, Bounds<Pixels>>>>,
    /// The last input was the keyboard's: the box shows. Any mouse press
    /// clears it, Tab or an arrow sets it (§4.13).
    keyboard: Cell<bool>,
    /// The window's root focus handle (recorded by `settle` / `mouse_down`) so
    /// mouse clicks on buttons, tabs and tick boxes don't let GPUI's
    /// `track_focus` leave keyboard focus stranded on them.
    root: Rc<RefCell<Option<FocusHandle>>>,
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
    root: Rc<RefCell<Option<FocusHandle>>>,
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

/// A slider's box round its track and the knob's reach, 18 px tall in a
/// `row` px row, 2 px outside (`InkSliderView`'s focus layer). The track's
/// element must be `relative` and already inset for the knob.
pub fn slider_box(ink: Hsla, row: f32) -> Div {
    focus_box(ink, 2.0, 2.0 - (row - 18.0) / 2.0)
}

/// Wraps a widget's `n`th part as a stop (or leaves it be).
pub type WrapPart<'a> = &'a dyn Fn(usize, AnyElement) -> AnyElement;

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

    /// The stop's element, to style further (a share of a flex row).
    pub fn wrapper(&self, el: impl IntoElement, own_box: bool) -> gpui::Stateful<Div> {
        let bounds = self.bounds.clone();
        let stop = self.stop;
        let handle = self.handle.clone();
        let root = self.root.clone();
        div()
            .id(("focus-stop", stop_id(stop)))
            .relative()
            .track_focus(&self.handle)
            .key_context(CONTEXT)
            // GPUI's `track_focus` focuses `self.handle` on any mouse-down that
            // bubbles to it. Sliders and text fields stop propagation and focus
            // themselves; clicks on buttons, tabs and tick boxes hand the keys
            // back to the window so Space (pan) and Esc/Return stay theirs.
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                if handle.is_focused(window)
                    && let Some(root) = root.borrow().as_ref()
                {
                    window.focus(root, cx);
                }
            })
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
        Stop::Swatch(i) => (9, 0, usize::from(i)),
        Stop::CropReset => (10, 0, 0),
        Stop::CropAspect(i) => (11, 0, usize::from(i)),
        Stop::CropRatio(i) => (12, 0, usize::from(i)),
        Stop::CropOrient(i) => (13, 0, usize::from(i)),
        Stop::CropAngle => (14, 0, 0),
        Stop::CropFlip => (15, 0, 0),
        Stop::SettingsTab(i) => (16, 0, usize::from(i)),
        Stop::Setting(r, i) => (17, r, usize::from(i)),
        Stop::Welcome(i) => (18, 0, usize::from(i)),
        Stop::Retouch(i) => (19, 0, usize::from(i)),
        Stop::CropSaved => (20, 0, 0),
        Stop::CropSaveRatio => (21, 0, 0),
        Stop::CropEdit(i) => (22, 0, usize::from(i)),
        Stop::CropRuler => (23, 0, 0),
    };
    (a << 16) | (b << 5) | kind
}

impl Ring {
    /// Starts a frame: stops register again as they're drawn.
    pub fn begin_frame(&self) {
        self.order.borrow_mut().clear();
    }

    /// Registers `stop` (in a row of choices `row`) and says how to draw it.
    pub fn look(&self, stop: Stop, row: Option<usize>, ink: Hsla, window: &Window, cx: &App) -> Look {
        let handle = self.handles.borrow_mut().entry(stop).or_insert_with(|| cx.focus_handle()).clone();
        self.order.borrow_mut().push((stop, row));
        Look {
            stop,
            boxed: self.keyboard.get() && handle.is_focused(window),
            handle,
            ink,
            bounds: self.bounds.clone(),
            root: self.root.clone(),
        }
    }

    /// The stop holding the keys, if one does.
    pub fn focused(&self, window: &Window) -> Option<Stop> {
        self.handles.borrow().iter().find(|(_, h)| h.is_focused(window)).map(|(s, _)| *s)
    }

    /// After a frame: a focused control that wasn't drawn (the grid opened,
    /// its module folded, the pane changed) hands the keys back to the
    /// window, and handles of stops gone are dropped.
    pub fn settle(&self, root: &FocusHandle, window: &mut Window, cx: &mut App) {
        *self.root.borrow_mut() = Some(root.clone());
        let order = self.order.borrow();
        let mut handles = self.handles.borrow_mut();
        let lost = handles.iter().any(|(s, h)| h.is_focused(window) && !order.iter().any(|(o, _)| o == s));
        if lost {
            window.focus(root, cx);
        }
        handles.retain(|s, _| order.iter().any(|(o, _)| o == s));
        self.bounds.borrow_mut().retain(|s, _| order.iter().any(|(o, _)| o == s));
    }

    /// Gives `stop` the keys without the box (a click on a slider).
    pub fn focus(&self, stop: Stop, window: &mut Window, cx: &mut App) {
        if let Some(handle) = self.handle(stop) {
            window.focus(&handle, cx);
        }
    }

    /// Gives `stop` the keys as the keyboard does, with the box; one not
    /// drawn yet (a popover's, opening) gets its handle now.
    pub fn keyboard_to(&self, stop: Stop, window: &mut Window, cx: &mut App) {
        let handle = self.handles.borrow_mut().entry(stop).or_insert_with(|| cx.focus_handle()).clone();
        window.focus(&handle, cx);
        self.keyboard.set(true);
    }

    /// A key that shows the box without moving focus (a slider's nudge).
    pub fn mark_keyboard(&self) {
        self.keyboard.set(true);
    }

    /// A mouse press anywhere: the box goes, and a control that had the
    /// keys gives them back to the window (a click on a slider takes them
    /// again after this).
    pub fn mouse_down(&self, root: &FocusHandle, window: &mut Window, cx: &mut App) {
        *self.root.borrow_mut() = Some(root.clone());
        self.keyboard.set(false);
        if self.handles.borrow().values().any(|h| h.is_focused(window)) {
            window.focus(root, cx);
        }
    }

    /// Tab, ⇧Tab, ↑ ↓ (and ← → in a row of choices) from `from` (or from
    /// outside, for Tab): where the keys went, if anywhere.
    pub fn navigate(&self, from: Option<Stop>, key: &str, shift: bool, window: &mut Window, cx: &mut App) -> Option<Stop> {
        let order = self.order.borrow().clone();
        let plain: Vec<Stop> = order.iter().map(|(s, _)| *s).collect();
        let to = match (key, from) {
            ("tab", _) => next_stop(&plain, from, !shift),
            ("up" | "down", Some(_)) => next_stop(&plain, from, key == "down"),
            ("left" | "right", Some(f)) => step_in_row(&order, f, key == "right"),
            _ => None,
        }?;
        self.keyboard_to(to, window, cx);
        Some(to)
    }

    fn handle(&self, stop: Stop) -> Option<FocusHandle> {
        self.handles.borrow().get(&stop).cloned()
    }

    pub fn bounds_of(&self, stop: Stop) -> Option<Bounds<Pixels>> {
        self.bounds.borrow().get(&stop).copied()
    }
}

/// The stop after (or before) `from` in reading order, wrapping; from
/// outside, the first (or last).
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
pub fn step_in_row(order: &[(Stop, Option<usize>)], from: Stop, forward: bool) -> Option<Stop> {
    let i = order.iter().position(|(s, _)| *s == from)?;
    let row = order[i].1?;
    let j = if forward { i.checked_add(1)? } else { i.checked_sub(1)? };
    order.get(j).filter(|(_, r)| *r == Some(row)).map(|(s, _)| *s)
}

/// Scrolls `scroll` so `b` shows with 24 px to spare (`scrollToVisible`).
pub fn reveal(scroll: &ScrollHandle, b: Bounds<Pixels>) {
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
    let max = f32::from(scroll.max_offset().y);
    let y = (f32::from(offset.y) + shift).clamp(-max, 0.0);
    scroll.set_offset(point(offset.x, px(y)));
}

fn reveal_in_app(app: &NegsApp, stop: Stop) {
    let Some(b) = app.inspector.focus.bounds_of(stop) else { return };
    match stop {
        Stop::Row(_) | Stop::Part(..) | Stop::Retouch(_) => reveal(&app.inspector.scroll_handle, b),
        Stop::Preset(_) => reveal(&app.presets.scroll, b),
        Stop::CropAspect(_) | Stop::CropRatio(_) | Stop::CropSaved | Stop::CropSaveRatio | Stop::CropEdit(_) | Stop::CropOrient(_) | Stop::CropAngle | Stop::CropRuler | Stop::CropFlip => {
            reveal(&app.crop_panel.scroll, b)
        }
        _ => {}
    }
}

/// The whole key, as the window's other handlers see it: plain or with ⇧.
pub fn plain_key(event: &KeyDownEvent) -> Option<(&str, bool)> {
    let k = event.keystroke.key.as_str();
    let m = &event.keystroke.modifiers;
    let arrow = matches!(k, "left" | "right" | "up" | "down");
    (!(m.platform || m.control || m.alt || m.function && !arrow)).then_some((k, m.shift))
}

/// A key while the main window has the keys or a control does. True when
/// it's taken. Runs before the tray's, the presets' and the window's own
/// keys.
pub fn key(app: &mut NegsApp, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<NegsApp>) -> bool {
    if window.context_stack().iter().any(|c| c.contains("TextInput"))
        || app.export_card.is_some()
        || app.alerts.showing()
        || app.menu.is_some()
        || app.menu_bar.is_some()
    {
        return false;
    }
    let Some((k, shift)) = plain_key(event) else { return false };
    let Some(stop) = app.inspector.focus.focused(window) else {
        if k != "tab" {
            return false;
        }
        let moved = app.inspector.focus.navigate(None, k, shift, window, cx);
        if let Some(to) = moved {
            reveal_in_app(app, to);
            cx.notify();
        }
        return moved.is_some();
    };
    if let Some(taken) = choice_popover_key(app, stop, k, window, cx) {
        return taken;
    }
    if let Stop::Swatch(i) = stop {
        swatch_key(app, i, k, shift, window, cx);
        return true;
    }
    let slider = slider_of(app, stop);
    match k {
        "tab" | "down" | "up" => {
            if let Some(to) = app.inspector.focus.navigate(Some(stop), k, shift, window, cx) {
                reveal_in_app(app, to);
            }
        }
        "left" | "right" => {
            let forward = k == "right";
            let steps = if shift { 10 } else { 1 };
            app.inspector.focus.mark_keyboard();
            if let Some((row_id, position, high)) = slider {
                let to = (position + if forward { steps } else { -steps }).clamp(0, high);
                if to != position {
                    inspector::dispatch_row(app, row_id, RowAction::Track(to, negs_app::inspector_view::Track::Step), window, cx);
                }
            } else if stop == Stop::Retouch(crate::retouch_view::SIZE) {
                crate::retouch_view::nudge_size(app, if forward { steps } else { -steps }, cx);
            } else if let Stop::Retouch(part) = stop
                && crate::dodge_burn_view::nudge(app, part, if forward { steps } else { -steps }, cx)
            {
            } else if stop == Stop::CropAngle {
                crate::crop_view::nudge_angle(app, f64::from(if forward { steps } else { -steps }) * 0.1);
            } else if let Some(to) = app.inspector.focus.navigate(Some(stop), k, shift, window, cx) {
                reveal_in_app(app, to);
            }
        }
        "space" | "enter" => {
            if let Some((row_id, ..)) = slider {
                if k == "enter" {
                    inspector::type_slider(app, row_id, window, cx);
                } else {
                    // Space on a slider has no action; let it reach the canvas (Space + drag pan).
                    return false;
                }
            } else if stop == Stop::CropAngle || (k == "space" && is_retouch_slider(stop)) {
                return false;
            } else {
                activate(app, stop, window, cx);
            }
        }
        "f2" => {
            let Some(index) = crate::crop_view::ratio_in_use(app).filter(|_| stop == Stop::CropSaved) else { return false };
            crate::crop_view::edit_ratio(app, Some(index), window, cx);
        }
        "backspace" | "delete" => {
            if stop == Stop::CropSaved {
                let Some(index) = crate::crop_view::ratio_in_use(app) else { return false };
                app.ask_delete_ratio(index, cx);
                return true;
            }
            let Stop::Preset(index) = stop else { return false };
            let Some(file) = app.model.presets.get(index).cloned() else { return false };
            if app.model.can_change_presets() {
                app.ask_delete_preset(file, window, cx);
            }
        }
        "escape" => {
            let root = app.focus_handle.clone();
            window.focus(&root, cx);
            // Cropping, Esc also cancels, as it would have reached the window.
            if app.model.cropping() {
                cx.notify();
                return false;
            }
        }
        _ => return false,
    }
    cx.notify();
    true
}

/// The keys of a choice's menu opened from the keyboard: ↑ ↓ light an
/// option, Space or Return chooses it, Esc closes the menu, Tab closes it
/// and moves on.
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
            app.inspector.focus.mark_keyboard();
        }
        "space" | "enter" => {
            let lit = open.lit;
            app.inspector.open_choice = None;
            if let Some(i) = lit {
                inspector::dispatch_row(app, row_id, RowAction::Select(i as isize), window, cx);
            }
        }
        "escape" => app.inspector.open_choice = None,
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

/// The border colour popover's swatches: ← → Tab ↑ ↓ go round them (the
/// popover keeps the keys while open), Space or Return takes one, Esc
/// closes it; both give the keys back to the colour's row.
fn swatch_key(app: &mut NegsApp, i: u8, k: &str, shift: bool, window: &mut Window, cx: &mut Context<NegsApp>) {
    let n = crate::widgets::controls::BORDER_COLOR_PRESETS.len() as u8;
    let line = app.inspector.open_color_picker.as_ref().is_some_and(|p| p.line);
    let back_to_row = |app: &mut NegsApp, window: &mut Window, cx: &mut Context<NegsApp>| {
        app.inspector.open_color_picker = None;
        if let Some(row) = inspector::color_row(&app.model, line) {
            app.inspector.focus.keyboard_to(Stop::Row(row), window, cx);
        }
    };
    match k {
        "left" | "right" | "up" | "down" | "tab" => {
            let back = k == "left" || k == "up" || (k == "tab" && shift);
            let j = if back { (i + n - 1) % n } else { (i + 1) % n };
            app.inspector.focus.keyboard_to(Stop::Swatch(j), window, cx);
        }
        "space" | "enter" => {
            let color = crate::widgets::controls::BORDER_COLOR_PRESETS[usize::from(i)].1;
            app.model.set_border_color(line, color);
            back_to_row(app, window, cx);
            app.after_model_update(cx);
        }
        "escape" => back_to_row(app, window, cx),
        _ => {}
    }
    cx.notify();
}

/// A focused slider: its row, position and last position.
fn slider_of(app: &NegsApp, stop: Stop) -> Option<(RowId, i32, i32)> {
    let Stop::Row(row_id) = stop else { return None };
    let view = inspector::build_inspector_view(&app.model);
    let mut row = view.rows.get(row_id)?.clone();
    if !row.visible {
        row = inspector::build_inspector_row(&app.model, row_id);
    }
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
        Stop::Pane(i) => {
            if let Some(&pane) = crate::rail::PANES.get(usize::from(i)) {
                inspector::show_pane(app, pane, cx);
            }
        }
        Stop::Header(i) => match (app.model.pane(), i) {
            (Pane::Presets, 0) => {
                app.model.new_preset();
                app.after_model_update(cx);
            }
            (Pane::Presets, 1) => crate::presets::PresetsState::prompt_import_presets(window, cx),
            (Pane::Presets, _) => crate::presets::PresetsState::paste_link(app, cx),
            (Pane::Retouch, _) => {
                app.model.remove_all_retouching();
                app.after_model_update(cx);
            }
            _ => {
                app.inspector.close_popovers();
                app.model.reset();
                app.after_model_update(cx);
            }
        },
        Stop::Scope(i) => inspector::set_scope_mode(app, if i == 0 { "Histogram" } else { "Waveform" }, cx),
        Stop::Tab(i) => {
            if let Some(&tab) = Tab::WITH_SCAN.get(usize::from(i)) {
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
        Stop::Swatch(_) => {}
        Stop::CropReset
        | Stop::CropAspect(_)
        | Stop::CropRatio(_)
        | Stop::CropSaved
        | Stop::CropSaveRatio
        | Stop::CropEdit(_)
        | Stop::CropOrient(_)
        | Stop::CropAngle
        | Stop::CropRuler
        | Stop::CropFlip => crate::crop_view::activate(app, stop, window, cx),
        Stop::Retouch(part) => crate::retouch_view::activate(app, part, window, cx),
        Stop::SettingsTab(_) | Stop::Setting(..) | Stop::Welcome(_) => {}
    }
    cx.notify();
}

fn activate_row(app: &mut NegsApp, row_id: RowId, window: &mut Window, cx: &mut Context<NegsApp>) {
    let view = inspector::build_inspector_view(&app.model);
    let Some(mut row) = view.rows.get(row_id).cloned() else { return };
    if !row.visible {
        row = inspector::build_inspector_row(&app.model, row_id);
    }
    let row = &row;
    let Some(kind) = row.kind else { return };
    let action = match kind {
        Kind::Group { .. } if row.skipped => return,
        Kind::Toggle(..) | Kind::MatchBrightness | Kind::BorderToggle(..) => RowAction::Check(!row.checked),
        Kind::Choice(..) | Kind::FilmFormat | Kind::PreviewSpace | Kind::SizeMode | Kind::FilterLink(_) | Kind::DevTime(_) | Kind::LensAperture | Kind::LensFocal => {
            let already = app.inspector.open_choice.as_ref().is_some_and(|c| c.row_id == row_id);
            app.inspector.close_popovers();
            if !already {
                let anchor_y = app.inspector.focus.bounds_of(Stop::Row(row_id)).map_or(0.0, |b| f32::from(b.origin.y + b.size.height / 2.0));
                app.inspector.open_choice = Some(OpenChoice { row_id, anchor_y, lit: row.selected.or(Some(0)) });
            }
            return;
        }
        Kind::Color(_) => {
            inspector::dispatch_row(app, row_id, RowAction::Press(0), window, cx);
            // The popover opened: its keys go to the swatch in use, or the first.
            if let Some(picker) = &app.inspector.open_color_picker {
                let current = picker.current;
                let i = crate::widgets::controls::BORDER_COLOR_PRESETS.iter().position(|(_, c)| *c == current).unwrap_or(0);
                app.inspector.focus.keyboard_to(Stop::Swatch(i as u8), window, cx);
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

    #[test]
    fn stop_ids_differ() {
        let stops = [
            Stop::Pane(1),
            Stop::Header(1),
            Stop::Row(1),
            Stop::Part(1, 0),
            Stop::Part(0, 1),
            Stop::Setting(1, 0),
            Stop::Setting(0, 1),
            Stop::CropAspect(1),
            Stop::CropSaved,
            Stop::CropEdit(1),
            Stop::CropAngle,
            Stop::CropRuler,
            Stop::CropFlip,
            Stop::Swatch(1),
        ];
        let ids: std::collections::HashSet<usize> = stops.iter().map(|s| stop_id(*s)).collect();
        assert_eq!(ids.len(), stops.len());
    }
}

/// One of Retouch's sliders: Space doesn't type into it, Return does.
fn is_retouch_slider(stop: Stop) -> bool {
    matches!(stop, Stop::Retouch(part) if part == crate::retouch_view::SIZE || crate::dodge_burn_view::is_slider(part))
}
