//! The alert sheet (L40, `AlertSheet.swift`, Win32's `ui/alert.rs`): what
//! isn't about the photograph on screen. It drops from under the title bar
//! in the inspector's colours, 440 wide, and the window below the title
//! band dims. The heading is Newsreader 20 600, the detail italic 16
//! `label`, tick boxes if any, the buttons outlined at the right, the
//! default (Return) rightmost with ↩; Esc is the Cancel one, or the only
//! one. Alerts wait their turn, shown one at a time in the order asked.
//! It replaces the system's alert, whose default button takes the system
//! blue.

use std::collections::VecDeque;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, ElementId, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, Window, div, ease_out_quint, prelude::FluentBuilder, px,
};

use crate::NegsApp;
use crate::theme_gpui::GpuiTheme;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    Plain,
    Cancel,
    Destructive,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Button {
    pub title: String,
    pub role: Role,
}

impl Button {
    pub fn new(title: &str) -> Self {
        Button { title: title.into(), role: Role::Plain }
    }

    pub fn cancel(title: &str) -> Self {
        Button { title: title.into(), role: Role::Cancel }
    }

    pub fn destructive(title: &str) -> Self {
        Button { title: title.into(), role: Role::Destructive }
    }
}

/// What an alert says and offers.
#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub title: String,
    pub detail: Option<String>,
    /// As `NSAlert` takes them: the first is the default (Return) and sits
    /// at the right, the rest follow it leftwards.
    pub buttons: Vec<Button>,
    /// Tick boxes between the words and the buttons: title and start.
    pub choices: Vec<(String, bool)>,
}

impl Alert {
    pub fn new(title: impl Into<String>, detail: Option<&str>, buttons: Vec<Button>) -> Self {
        Alert { title: title.into(), detail: detail.map(str::to_string).filter(|d| !d.is_empty()), buttons, choices: vec![] }
    }

    /// Something to say, with OK.
    pub fn note(title: impl Into<String>, detail: Option<&str>) -> Self {
        Alert::new(title, detail, vec![Button::new("OK")])
    }

    /// One of the app's error messages: its first sentence the heading, the
    /// rest the detail; an exporter's log, its last lines, below.
    pub fn error(message: &str) -> Self {
        let (title, content, log) = crate::win::split_error(message);
        let mut detail = content;
        if let Some(log) = log {
            let tail: Vec<&str> = log.lines().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect();
            detail = format!("{detail}\n\n{}", tail.join("\n")).trim().to_string();
        }
        Alert::note(title, Some(&detail))
    }

    /// Return's button.
    pub fn default_index(&self) -> usize {
        0
    }

    /// Esc's button: the Cancel one, or the only one there is. A question
    /// with neither stays until it's answered.
    pub fn cancel_index(&self) -> Option<usize> {
        self.buttons.iter().position(|b| b.role == Role::Cancel).or((self.buttons.len() == 1).then_some(0))
    }
}

/// How an alert was answered: the button, and the tick boxes as left.
#[derive(Clone, Debug, PartialEq)]
pub struct Answer {
    pub button: usize,
    pub choices: Vec<bool>,
}

struct Request {
    alert: Alert,
    choices: Vec<bool>,
    reply: async_channel::Sender<Answer>,
    /// Counts the alerts shown, so each slides in once.
    serial: u64,
}

/// The alerts waiting, shown one at a time in the order asked.
#[derive(Default)]
pub struct Alerts {
    shown: Option<Request>,
    waiting: VecDeque<Request>,
    serial: u64,
}

impl Alerts {
    pub fn showing(&self) -> bool {
        self.shown.is_some()
    }

    fn ask(&mut self, alert: Alert) -> async_channel::Receiver<Answer> {
        let (reply, answer) = async_channel::bounded(1);
        self.serial += 1;
        let choices = alert.choices.iter().map(|(_, on)| *on).collect();
        let request = Request { alert, choices, reply, serial: self.serial };
        if self.shown.is_none() { self.shown = Some(request) } else { self.waiting.push_back(request) }
        answer
    }

    /// Answers the alert shown with one of its buttons, and shows the next.
    fn answer(&mut self, button: usize) -> bool {
        let Some(request) = self.shown.take_if(|r| button < r.alert.buttons.len()) else { return false };
        self.shown = self.waiting.pop_front();
        let _ = request.reply.try_send(Answer { button, choices: request.choices });
        true
    }
}

impl NegsApp {
    /// Asks in the alert sheet, after any alert already waiting. The
    /// answer comes when a button is clicked, or Return or Esc pressed.
    pub fn ask(&mut self, alert: Alert, cx: &mut Context<Self>) -> async_channel::Receiver<Answer> {
        // Over a menu: the menu goes.
        self.close_menu();
        crate::menu_bar::close(self);
        let answer = self.alerts.ask(alert);
        cx.notify();
        answer
    }

    /// Asks from another window (Settings): the editing window comes
    /// forward and takes the keys, so Return and Esc answer it.
    pub fn ask_front(&mut self, alert: Alert, cx: &mut Context<Self>) -> async_channel::Receiver<Answer> {
        let window = self.main_window;
        cx.defer(move |cx| {
            let _ = window.update(cx, |_, window, _| window.activate_window());
        });
        self.ask(alert, cx)
    }

    /// Says something in the alert sheet; there's nothing to choose.
    pub fn tell(&mut self, alert: Alert, cx: &mut Context<Self>) {
        let _ = self.ask(alert, cx);
    }

    fn answer_alert(&mut self, button: usize, cx: &mut Context<Self>) {
        if self.alerts.answer(button) {
            cx.notify();
        }
    }
}

/// Return answers with the default button, Esc with the Cancel one; every
/// other key waits while an alert shows. True if an alert shows.
pub fn key(app: &mut NegsApp, key: &str, cx: &mut Context<NegsApp>) -> bool {
    // Under the welcome card, alerts wait until it closes.
    if crate::welcome::showing(app) {
        return false;
    }
    let Some(shown) = app.alerts.shown.as_ref() else { return false };
    match key {
        "enter" => {
            let i = shown.alert.default_index();
            app.answer_alert(i, cx);
        }
        "escape" => {
            if let Some(i) = shown.alert.cancel_index() {
                app.answer_alert(i, cx);
            }
        }
        _ => {}
    }
    true
}

/// The width of the sheet.
pub const WIDTH: f32 = 440.0;
/// Between the title bar and the card, so the bar doesn't look to cut it off.
const GAP: f32 = 12.0;

/// The alert shown, over the window below the title band.
pub fn render(app: &NegsApp, _window: &mut Window, cx: &mut Context<NegsApp>) -> Option<AnyElement> {
    if crate::welcome::showing(app) {
        return None;
    }
    let request = app.alerts.shown.as_ref()?;
    let theme = &app.theme;
    let alert = &request.alert;
    let (title_font, title_size) = theme.serif_spec(20.0, 600.0, false);
    let (detail_font, detail_size) = theme.serif_spec(16.0, 400.0, true);
    let mut card = sheet_card(theme, ("alert-card", request.serial as usize))
        .child(div().font(title_font).text_size(px(title_size)).line_height(px(title_size + 5.0)).text_color(theme.paper).child(SharedString::from(alert.title.clone())))
        .when_some(alert.detail.clone(), |d, detail| {
            d.child(div().pt(px(8.0)).font(detail_font).text_size(px(detail_size)).line_height(px(detail_size + 6.0)).text_color(theme.label).child(detail))
        });
    if !alert.choices.is_empty() {
        let mut list = div().pt(px(16.0)).flex().flex_col().gap(px(9.0));
        for (i, (title, _)) in alert.choices.iter().enumerate() {
            let on = request.choices.get(i).copied().unwrap_or(false);
            let toggle = cx.listener(move |this: &mut NegsApp, _, _w, cx| {
                if let Some(shown) = this.alerts.shown.as_mut()
                    && let Some(c) = shown.choices.get_mut(i)
                {
                    *c = !*c;
                    cx.notify();
                }
            });
            list = list.child(
                div()
                    .id(("alert-choice", i))
                    .flex()
                    .items_center()
                    .gap(px(9.0))
                    .cursor_pointer()
                    .on_click(toggle)
                    .child(crate::widgets::controls::render_tick_box(SharedString::from(format!("alert-tick-{i}")), on, true, theme, cx, move |this: &mut NegsApp, _, _w, cx| {
                        if let Some(shown) = this.alerts.shown.as_mut()
                            && let Some(c) = shown.choices.get_mut(i)
                        {
                            *c = !*c;
                            cx.notify();
                        }
                    }))
                    .child(div().font(theme.ui_font(gpui::FontWeight::NORMAL)).text_size(px(13.0)).text_color(theme.label).child(SharedString::from(title.clone()))),
            );
        }
        card = card.child(list);
    }
    // The buttons right to left: the default rightmost.
    let mut buttons = div().flex().justify_end().gap(px(10.0)).pt(px(20.0));
    for i in (0..alert.buttons.len()).rev() {
        let title = alert.buttons[i].title.clone();
        buttons = buttons.child(if i == alert.default_index() {
            default_button(app, i, &title, cx)
        } else {
            crate::widgets::controls::render_outlined_button(SharedString::from(format!("alert-button-{i}")), title, true, None, theme, cx, move |this: &mut NegsApp, _w, cx| {
                this.answer_alert(i, cx)
            })
        });
    }
    card = card.child(buttons);
    let card = slide_in(card, ("alert-in", request.serial as usize));
    Some(sheet_cover(theme, "alert-cover").child(card).into_any_element())
}

/// A sheet's card, 440 wide in the inspector's colours.
pub(crate) fn sheet_card(theme: &GpuiTheme, id: impl Into<ElementId>) -> Stateful<Div> {
    div()
        .id(id)
        .w(px(WIDTH))
        .max_w_full()
        .flex()
        .flex_col()
        .bg(theme.panel)
        .border_1()
        .border_color(theme.line)
        .rounded(px(10.0))
        .shadow(vec![
            gpui::BoxShadow { color: gpui::hsla(0.0, 0.0, 0.0, 0.7 * theme.tokens.shadow_strength()), offset: gpui::point(px(0.0), px(18.0)), blur_radius: px(50.0), spread_radius: px(0.0), inset: false },
            gpui::BoxShadow { color: gpui::hsla(0.0, 0.0, 0.0, 0.5 * theme.tokens.shadow_strength()), offset: gpui::point(px(0.0), px(3.0)), blur_radius: px(10.0), spread_radius: px(0.0), inset: false },
        ])
        .pt(px(22.0))
        .pb(px(20.0))
        .px(px(26.0))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// The card dropping from under the title bar as it appears.
pub(crate) fn slide_in(card: Stateful<Div>, id: impl Into<ElementId>) -> AnyElement {
    if crate::motion::reduced() {
        card.into_any_element()
    } else {
        card.with_animation(id, Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()), |card, k| card.mt(px(-40.0 * (1.0 - k))).opacity(k))
            .into_any_element()
    }
}

/// What a sheet lies on: the window below the title band, dimmed.
pub(crate) fn sheet_cover(theme: &GpuiTheme, id: &'static str) -> Stateful<Div> {
    let (dim_hex, dim_alpha) = theme.tokens.dimming();
    div()
        .id(id)
        .absolute()
        .top(px(crate::titlebar::TITLEBAR_HEIGHT))
        .left_0()
        .right_0()
        .bottom_0()
        .overflow_hidden()
        .flex()
        .flex_col()
        .items_center()
        .pt(px(GAP))
        .px(px(16.0))
        .bg(crate::theme_gpui::hex_alpha(dim_hex, dim_alpha))
        .occlude()
        // It takes the clicks meant for what's under it.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
}

fn default_button(app: &NegsApp, i: usize, title: &str, cx: &mut Context<NegsApp>) -> AnyElement {
    default_look(&app.theme, ("alert-button", i), title)
        .on_click(cx.listener(move |this, _, _w, cx| this.answer_alert(i, cx)))
        .into_any_element()
}

/// The default button's look: outlined in `dim`, its words in 650, and ↩.
pub(crate) fn default_look(theme: &GpuiTheme, id: impl Into<ElementId>, title: &str) -> Stateful<Div> {
    let (font, size) = theme.serif_spec(13.5, 650.0, false);
    let (hover_bg, press_bg) = (theme.paper.opacity(0.04), theme.paper.opacity(0.09));
    div()
        .id(id)
        .h(px(23.0))
        .min_w(px(52.0))
        .px(px(12.0))
        .pt(px(1.5))
        .rounded_full()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.0))
        .border_1()
        .border_color(theme.dim)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(move |s| s.bg(press_bg))
        .whitespace_nowrap()
        .child(div().font(font).text_size(px(size)).text_color(theme.paper).child(SharedString::from(title.to_string())))
        .child(div().font(theme.ui_font(gpui::FontWeight::NORMAL)).text_size(px(10.5)).text_color(theme.dim).child("↩"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alerts_wait_their_turn_and_answer_with_their_tick_boxes() {
        let mut alerts = Alerts::default();
        let mut first = Alert::new("Copy Edits", Some("Choose the edits Paste Edits applies."), vec![Button::new("Copy"), Button::cancel("Cancel")]);
        first.choices = vec![("Crop".into(), true), ("Film".into(), false)];
        let a = alerts.ask(first);
        let b = alerts.ask(Alert::note("Done", None));
        assert_eq!(alerts.shown.as_ref().map(|r| r.alert.title.as_str()), Some("Copy Edits"));
        alerts.shown.as_mut().unwrap().choices[1] = true;
        assert!(!alerts.answer(5), "no such button");
        assert!(alerts.answer(0));
        assert_eq!(a.try_recv(), Ok(Answer { button: 0, choices: vec![true, true] }));
        assert_eq!(alerts.shown.as_ref().map(|r| r.alert.title.as_str()), Some("Done"));
        assert!(alerts.answer(0));
        assert!(b.try_recv().is_ok());
        assert!(!alerts.showing());
    }

    #[test]
    fn esc_takes_cancel_or_the_only_button() {
        let q = Alert::new("Delete?", None, vec![Button::destructive("Delete"), Button::cancel("Cancel")]);
        assert_eq!((q.default_index(), q.cancel_index()), (0, Some(1)));
        assert_eq!(Alert::note("Hi", None).cancel_index(), Some(0));
        assert_eq!(Alert::new("Resume?", None, vec![Button::new("Resume"), Button::new("Discard")]).cancel_index(), None);
        let e = Alert::error("Could not save the editing session. Negs stayed open.");
        assert_eq!((e.title.as_str(), e.detail.as_deref()), ("Could not save the editing session", Some("Negs stayed open.")));
    }
}
