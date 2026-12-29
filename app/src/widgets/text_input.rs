//! Reusable single-line text input widget for GPUI (`TextInput` key context).
//!
//! Designed for inline slider numeric editing, Image Size `LongestSide`, border
//! hex color editing, and Phase 3b's Presets rename & Stock Tray search.

use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    App, Bounds, ClipboardItem, Context, DispatchPhase, Font, FocusHandle, HitboxBehavior, Hsla, IntoElement, KeyDownEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, SharedString, TextAlign, TextRun, Window, canvas, div, fill, point, prelude::*, px,
    size,
};

use crate::theme_gpui::GpuiTheme;

/// Pure editing buffer for a single-line text field (UTF-8 safe, zero GPUI dependency).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TextBuffer {
    pub text: String,
    pub original: String,
    /// Byte index in `text` (always on a valid UTF-8 char boundary).
    pub cursor: usize,
    /// Selection anchor byte index, when a selection is active.
    pub anchor: Option<usize>,
}

/// Logical outcome of processing a key event on a `TextBuffer`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextInputAction {
    None,
    Changed,
    Commit(String),
    Cancel,
    Copy(String),
    Cut(String),
}

/// Outcome returned to views after `InlineTextState::handle_key_event` processes
/// a `KeyDownEvent` (including clipboard interactions).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextInputOutcome {
    Ignored,
    Handled,
    Changed,
    Commit(String),
    Cancel,
}

impl TextBuffer {
    pub fn new(initial: impl Into<String>) -> Self {
        let text = initial.into();
        let len = text.len();
        Self {
            original: text.clone(),
            text,
            cursor: len,
            anchor: None,
        }
    }

    /// Replaces the text and remembers it as the Escape restore baseline.
    pub fn begin(&mut self, value: impl Into<String>, select_all: bool) {
        let text = value.into();
        let len = text.len();
        self.original = text.clone();
        self.text = text;
        self.cursor = len;
        self.anchor = if select_all && len > 0 { Some(0) } else { None };
    }

    /// Updates displayed text externally without treating it as a user edit.
    pub fn sync_external(&mut self, value: impl Into<String>) {
        let text = value.into();
        let len = text.len();
        self.original = text.clone();
        self.text = text;
        self.cursor = self.cursor.min(len);
        self.cursor = floor_char_boundary(&self.text, self.cursor);
        self.anchor = None;
    }

    /// Active non-empty byte range selection, if any.
    pub fn selection(&self) -> Option<Range<usize>> {
        let anchor = self.anchor?;
        if anchor == self.cursor {
            None
        } else {
            Some(anchor.min(self.cursor)..anchor.max(self.cursor))
        }
    }

    pub fn selected_text(&self) -> Option<&str> {
        self.selection().map(|r| &self.text[r])
    }

    pub fn select_all(&mut self) {
        if self.text.is_empty() {
            self.cursor = 0;
            self.anchor = None;
        } else {
            self.anchor = Some(0);
            self.cursor = self.text.len();
        }
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
    }

    /// Deletes the active selection and places the cursor at its start.
    pub fn delete_selection(&mut self) -> bool {
        let Some(range) = self.selection() else {
            self.anchor = None;
            return false;
        };
        self.text.replace_range(range.clone(), "");
        self.cursor = range.start;
        self.anchor = None;
        true
    }

    /// Inserts a string at the cursor (replacing any active selection).
    /// Newlines and control characters are stripped for single-line safety.
    pub fn insert_str(&mut self, s: &str) -> bool {
        let cleaned: String = s.chars().filter(|c| !c.is_control()).collect();
        if cleaned.is_empty() {
            return false;
        }
        self.delete_selection();
        self.text.insert_str(self.cursor, &cleaned);
        self.cursor += cleaned.len();
        self.anchor = None;
        true
    }

    pub fn backspace(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        if self.cursor == 0 {
            return false;
        }
        let prev = prev_char_boundary(&self.text, self.cursor);
        self.text.replace_range(prev..self.cursor, "");
        self.cursor = prev;
        true
    }

    pub fn delete_forward(&mut self) -> bool {
        if self.delete_selection() {
            return true;
        }
        if self.cursor >= self.text.len() {
            return false;
        }
        let next = next_char_boundary(&self.text, self.cursor);
        self.text.replace_range(self.cursor..next, "");
        true
    }

    pub fn move_left(&mut self, extend: bool) {
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
            self.cursor = prev_char_boundary(&self.text, self.cursor);
        } else if let Some(range) = self.selection() {
            self.cursor = range.start;
            self.anchor = None;
        } else {
            self.cursor = prev_char_boundary(&self.text, self.cursor);
            self.anchor = None;
        }
    }

    pub fn move_right(&mut self, extend: bool) {
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
            self.cursor = next_char_boundary(&self.text, self.cursor);
        } else if let Some(range) = self.selection() {
            self.cursor = range.end;
            self.anchor = None;
        } else {
            self.cursor = next_char_boundary(&self.text, self.cursor);
            self.anchor = None;
        }
    }

    pub fn move_home(&mut self, extend: bool) {
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = 0;
    }

    pub fn move_end(&mut self, extend: bool) {
        if extend {
            if self.anchor.is_none() {
                self.anchor = Some(self.cursor);
            }
        } else {
            self.anchor = None;
        }
        self.cursor = self.text.len();
    }

    /// A press at `at`: the cursor goes there, and a selection ends. With
    /// `extend` (⇧) it runs to there instead. A second click selects the
    /// word, a third everything.
    pub fn press(&mut self, at: usize, clicks: usize, extend: bool) {
        let at = floor_char_boundary(&self.text, at);
        match clicks {
            0 | 1 => {
                self.anchor = Some(if extend { self.anchor.unwrap_or(self.cursor) } else { at });
                self.cursor = at;
            }
            2 => {
                let word = word_at(&self.text, at);
                self.anchor = Some(word.start);
                self.cursor = word.end;
            }
            _ => self.select_all(),
        }
    }

    /// The pointer, still down, is at `at`: selects from the press to there.
    pub fn drag_to(&mut self, at: usize) {
        self.anchor.get_or_insert(self.cursor);
        self.cursor = floor_char_boundary(&self.text, at);
    }

    /// The start of the word before the cursor, as Ctrl+← (⌥← on the Mac).
    fn word_left(&self) -> usize {
        let mut before = self.text[..floor_char_boundary(&self.text, self.cursor)].char_indices().rev().peekable();
        while before.next_if(|(_, c)| c.is_whitespace()).is_some() {}
        let Some((mut start, c)) = before.next() else { return 0 };
        while let Some((i, _)) = before.next_if(|(_, b)| char_kind(*b) == char_kind(c)) {
            start = i;
        }
        start
    }

    /// The start of the next word, as Ctrl+→ on Windows and Linux, or with
    /// `to_end` the end of this one, as ⌥→ on the Mac.
    fn word_right(&self, to_end: bool) -> usize {
        let at = floor_char_boundary(&self.text, self.cursor);
        let mut after = self.text[at..].char_indices().peekable();
        let skip_spaces = |after: &mut std::iter::Peekable<std::str::CharIndices>| while after.next_if(|(_, c)| c.is_whitespace()).is_some() {};
        if to_end {
            skip_spaces(&mut after);
        }
        if let Some(&(_, c)) = after.peek() {
            while after.next_if(|(_, b)| char_kind(*b) == char_kind(c)).is_some() {}
        }
        if !to_end {
            skip_spaces(&mut after);
        }
        after.peek().map_or(self.text.len(), |(i, _)| at + i)
    }

    /// The keys that go by words, or ⌘'s to either end of the text (`line`).
    /// `None` for any other key.
    pub fn handle_word_key(&mut self, key: &str, shift: bool, line: bool, mac: bool) -> Option<TextInputAction> {
        let to = match key {
            "left" | "backspace" if line => 0,
            "right" | "delete" if line => self.text.len(),
            "left" | "backspace" => self.word_left(),
            "right" | "delete" => self.word_right(mac),
            _ => return None,
        };
        if matches!(key, "left" | "right") {
            self.anchor = if shift { Some(self.anchor.unwrap_or(self.cursor)) } else { None };
            self.cursor = to;
            return Some(TextInputAction::None);
        }
        if self.selection().is_none() {
            self.anchor = Some(to);
        }
        Some(if self.delete_selection() { TextInputAction::Changed } else { TextInputAction::None })
    }

    /// Cancels editing and restores the original baseline text.
    pub fn cancel(&mut self) -> String {
        self.text = self.original.clone();
        self.cursor = self.text.len();
        self.anchor = None;
        self.text.clone()
    }

    /// Processes a normalized keystroke against the buffer.
    pub fn handle_key(
        &mut self,
        key: &str,
        key_char: Option<&str>,
        shift: bool,
        cmd_or_ctrl: bool,
        clipboard_text: Option<&str>,
    ) -> TextInputAction {
        let lower = key.to_ascii_lowercase();
        if cmd_or_ctrl {
            match lower.as_str() {
                "a" => {
                    self.select_all();
                    return TextInputAction::None;
                }
                "c" => {
                    let copied = self
                        .selected_text()
                        .unwrap_or(self.text.as_str())
                        .to_string();
                    return TextInputAction::Copy(copied);
                }
                "x" => {
                    let cut = if let Some(sel) = self.selected_text() {
                        let s = sel.to_string();
                        self.delete_selection();
                        s
                    } else {
                        let s = std::mem::take(&mut self.text);
                        self.cursor = 0;
                        self.anchor = None;
                        s
                    };
                    return TextInputAction::Cut(cut);
                }
                "v" => {
                    if let Some(clip) = clipboard_text {
                        if self.insert_str(clip) {
                            return TextInputAction::Changed;
                        }
                    }
                    return TextInputAction::None;
                }
                _ => return TextInputAction::None,
            }
        }

        match lower.as_str() {
            "enter" | "return" => TextInputAction::Commit(self.text.clone()),
            "escape" => {
                self.cancel();
                TextInputAction::Cancel
            }
            "backspace" => {
                if self.backspace() {
                    TextInputAction::Changed
                } else {
                    TextInputAction::None
                }
            }
            "delete" => {
                if self.delete_forward() {
                    TextInputAction::Changed
                } else {
                    TextInputAction::None
                }
            }
            "left" => {
                self.move_left(shift);
                TextInputAction::None
            }
            "right" => {
                self.move_right(shift);
                TextInputAction::None
            }
            "home" => {
                self.move_home(shift);
                TextInputAction::None
            }
            "end" => {
                self.move_end(shift);
                TextInputAction::None
            }
            _ => {
                if let Some(ch) = key_char {
                    if self.insert_str(ch) {
                        return TextInputAction::Changed;
                    }
                }
                TextInputAction::None
            }
        }
    }
}

/// Whether AltGr typed this key's character. Windows reports it as Ctrl and
/// Alt, so `{` on a Swedish keyboard would otherwise look like a shortcut.
pub fn altgr(event: &KeyDownEvent) -> bool {
    let k = &event.keystroke;
    event.prefer_character_input && k.modifiers.control && k.modifiers.alt && k.key_char.is_some()
}

/// Stateful GPUI text input combining a `TextBuffer` with a GPUI `FocusHandle`.
#[derive(Clone)]
pub struct InlineTextState {
    pub buffer: TextBuffer,
    pub focus_handle: FocusHandle,
    /// The pointer went down in the text and selects as it moves
    /// ([`text_pointer`]).
    selecting: Rc<Cell<bool>>,
    /// How far text longer than its field is moved left, to show the cursor.
    scroll: Rc<Cell<f32>>,
}

/// Menu-driven text edit operations (Edit › Cut / Copy / Paste / Delete / Select All).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextEditOp {
    Cut,
    Copy,
    Paste,
    Delete,
    SelectAll,
}

impl InlineTextState {
    pub fn new(focus_handle: FocusHandle, initial: impl Into<String>) -> Self {
        Self {
            buffer: TextBuffer::new(initial),
            focus_handle,
            selecting: Rc::default(),
            scroll: Rc::default(),
        }
    }

    /// Applies an Edit menu operation to this text input. Returns true if the
    /// buffer text changed.
    pub fn handle_edit_op(&mut self, op: TextEditOp, cx: &mut App) -> bool {
        let action = match op {
            TextEditOp::Cut => self.buffer.handle_key("x", None, false, true, None),
            TextEditOp::Copy => self.buffer.handle_key("c", None, false, true, None),
            TextEditOp::Paste => {
                let text = cx.read_from_clipboard().and_then(|item| item.text());
                self.buffer.handle_key("v", None, false, true, text.as_deref())
            }
            TextEditOp::Delete => self.buffer.handle_key("delete", None, false, false, None),
            TextEditOp::SelectAll => self.buffer.handle_key("a", None, false, true, None),
        };
        match action {
            TextInputAction::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                false
            }
            TextInputAction::Cut(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            TextInputAction::Changed => true,
            _ => false,
        }
    }

    pub fn text(&self) -> &str {
        &self.buffer.text
    }

    pub fn begin(&mut self, value: impl Into<String>, select_all: bool) {
        self.buffer.begin(value, select_all);
    }

    pub fn sync_external(&mut self, value: impl Into<String>) {
        self.buffer.sync_external(value);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus_handle.is_focused(window)
    }

    /// Handles a GPUI `KeyDownEvent`, integrating clipboard Copy/Cut/Paste.
    pub fn handle_key_event(&mut self, event: &KeyDownEvent, cx: &mut App) -> TextInputOutcome {
        let ks = &event.keystroke;
        let cmd_or_ctrl = (ks.modifiers.secondary(cx) || ks.modifiers.control) && !altgr(event);
        let paste_text = if cmd_or_ctrl && ks.key.eq_ignore_ascii_case("v") {
            cx.read_from_clipboard().and_then(|item| item.text())
        } else {
            None
        };

        let mac = cfg!(target_os = "macos");
        let m = &ks.modifiers;
        let line = mac && m.platform && !m.alt && !m.control;
        let word = if mac { m.alt && !m.platform && !m.control } else { m.control && !m.alt && !m.platform };
        let by_word = if line || word { self.buffer.handle_word_key(&ks.key, m.shift, line, mac) } else { None };
        let action = by_word.unwrap_or_else(|| {
            self.buffer.handle_key(&ks.key, ks.key_char.as_deref(), m.shift, cmd_or_ctrl, paste_text.as_deref())
        });

        match action {
            TextInputAction::None => {
                if matches!(
                    ks.key.to_ascii_lowercase().as_str(),
                    "left" | "right" | "home" | "end" | "backspace" | "delete"
                ) || (cmd_or_ctrl && matches!(ks.key.to_ascii_lowercase().as_str(), "a" | "v"))
                {
                    TextInputOutcome::Handled
                } else {
                    TextInputOutcome::Ignored
                }
            }
            TextInputAction::Changed => TextInputOutcome::Changed,
            TextInputAction::Commit(text) => TextInputOutcome::Commit(text),
            TextInputAction::Cancel => TextInputOutcome::Cancel,
            TextInputAction::Copy(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                TextInputOutcome::Handled
            }
            TextInputAction::Cut(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                TextInputOutcome::Changed
            }
        }
    }
}

/// Visual options for rendering an `InlineTextState`.
#[derive(Clone, Debug)]
pub struct TextInputStyle {
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub placeholder: SharedString,
    pub align_right: bool,
    pub error: bool,
    pub disabled: bool,
    /// Borderless editorial input sitting on a `1 px` bottom rule (`track`,
    /// `paper` while focused, `warn` on error) with a `paper` caret (`L18`, `L23`).
    pub ruled: bool,
    /// Render text in the editorial serif (`theme.serif_spec`) instead of UI sans.
    pub serif: bool,
    /// Focused, the field is ringed in `dim` rather than the accent.
    pub quiet: bool,
}

impl Default for TextInputStyle {
    fn default() -> Self {
        Self {
            width: 120.0,
            height: 24.0,
            font_size: 12.0,
            placeholder: SharedString::default(),
            align_right: false,
            error: false,
            disabled: false,
            ruled: false,
            serif: false,
            quiet: false,
        }
    }
}

/// Renders a single-line GPUI text input with `.key_context("TextInput")`,
/// selection highlight, crisp caret, and Enter/Esc/clipboard handling. A press
/// focuses it and places the cursor ([`text_pointer`]), `field` finding the
/// state again.
pub fn render_text_input<V: 'static>(
    id: impl Into<SharedString>,
    state: &InlineTextState,
    style: TextInputStyle,
    theme: &GpuiTheme,
    window: &Window,
    cx: &mut Context<V>,
    on_key: impl Fn(&mut V, &KeyDownEvent, &mut Window, &mut Context<V>) + 'static,
    field: impl Fn(&mut V) -> Option<&mut InlineTextState> + 'static,
) -> impl IntoElement {
    let focused = state.is_focused(window);
    let border_color = if style.error {
        theme.warn
    } else if focused {
        if style.ruled {
            theme.paper
        } else if style.quiet {
            theme.dim
        } else {
            theme.accent
        }
    } else {
        theme.track
    };

    let bg = if style.disabled {
        theme.panel
    } else {
        theme.canvas
    };

    let text_color = if style.disabled {
        theme.dim.opacity(0.55)
    } else {
        theme.paper
    };

    let caret_color = if style.ruled { theme.paper } else { theme.accent };
    let (font, eff_size) = if style.serif {
        theme.serif_spec(style.font_size, 400.0, false)
    } else {
        (theme.ui_font(gpui::FontWeight::NORMAL), style.font_size)
    };

    // A ruled serif field stands in for a row's value: on its baseline too,
    // past the half pixel the rule takes.
    let nudge = if style.serif && style.ruled {
        crate::widgets::baseline::row_nudge(window, theme, crate::widgets::controls::ROW_HEIGHT, &font, eff_size) + 0.5
    } else {
        0.0
    };
    let text = &state.buffer.text;

    let content = if text.is_empty() && !focused {
        div()
            .flex()
            .items_center()
            .text_color(theme.dim)
            .child(style.placeholder.clone())
    } else if !focused {
        div()
            .flex_shrink_0()
            .whitespace_nowrap()
            .text_color(text_color)
            .child(text.clone())
    } else {
        edited_text(state, style.align_right, theme.accent.opacity(0.32), px(2.0), caret_color, 1.5, eff_size + 1.0)
            .text_color(text_color)
    };

    let place = TextPlace { pad: if style.ruled { 0.0 } else { FIELD_PAD }, right: style.align_right };
    let pointer = (!style.disabled).then(|| text_pointer(state, place, font.clone(), eff_size, cx, field));

    div()
        .id(id.into())
        .relative()
        .track_focus(&state.focus_handle)
        .key_context("TextInput")
        .flex()
        .items_center()
        .when(style.align_right, |el| el.justify_end())
        .w(px(style.width))
        .h(px(style.height))
        .when(style.ruled, |el| {
            el.border_b_1().border_color(border_color)
        })
        .when(!style.ruled, |el| {
            el.px(px(FIELD_PAD))
                .rounded(px(4.0))
                .bg(bg)
                .border_1()
                .border_color(border_color)
        })
        .overflow_hidden()
        .font(font)
        .text_size(px(eff_size))
        .cursor_text()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, window, cx| {
            on_key(this, event, window, cx);
            // They end the typing and nothing else: the window has the keys
            // again by now, and would act on them too.
            if matches!(event.keystroke.key.as_str(), "enter" | "escape") {
                cx.stop_propagation();
            }
        }))
        .child(content.relative().top(px(nudge)))
        .children(pointer)
}

/// The text of a focused field, as wide as it can be: its selection on
/// `ground`, or a caret. The text is one line drawn whole, so neither moves
/// it, and is `right`-aligned or scrolled to where the cursor is.
pub fn edited_text(state: &InlineTextState, right: bool, ground: Hsla, radius: gpui::Pixels, caret: Hsla, caret_width: f32, caret_height: f32) -> gpui::Div {
    let buffer = &state.buffer;
    // A placeholder may follow.
    if buffer.text.is_empty() {
        return div().w(px(caret_width)).h(px(caret_height)).bg(caret);
    }
    let text = SharedString::from(buffer.text.clone());
    let cursor = floor_char_boundary(&text, buffer.cursor);
    let selection = buffer.selection();
    let scroll = state.scroll.clone();
    let line = canvas(
        move |_, window, _cx| {
            let style = window.text_style();
            let size = style.font_size.to_pixels(window.rem_size());
            window.text_system().shape_line(text.clone(), size, &[style.to_run(text.len())], None)
        },
        move |bounds, line, window, cx| {
            let x = |i: usize| f32::from(line.x_for_index(i));
            let (width, room) = (f32::from(line.width()), f32::from(bounds.size.width));
            scroll.set(scrolled(scroll.get(), x(cursor), width, room, caret_width));
            let left = text_left(bounds.left(), bounds.right(), line.width(), right) - px(scroll.get());
            let line_height = window.line_height();
            let top = bounds.center().y - line_height / 2.0;
            if let Some(range) = &selection {
                let part = Bounds::from_corners(point(left + px(x(range.start)), top), point(left + px(x(range.end)), top + line_height));
                window.paint_quad(fill(part, ground).corner_radii(radius));
            }
            let _ = line.paint(point(left, top), line_height, TextAlign::Left, None, window, cx);
            if selection.is_none() {
                // At the end of a right-aligned field it stays inside.
                let at = (left + px(x(cursor))).min(window.content_mask().bounds.right() - px(caret_width));
                let place = point(at, bounds.center().y - px(caret_height / 2.0));
                window.paint_quad(fill(Bounds::new(place, size(px(caret_width), px(caret_height))), caret));
            }
        },
    );
    // The space gives it a line's height, as the text has when it isn't edited.
    div().relative().flex_1().min_w_0().child(" ").child(line.absolute().inset_0())
}

/// Where text `width` wide begins between `start` and `end`. Text too long
/// for its field begins at the left whichever side it's on.
fn text_left(start: gpui::Pixels, end: gpui::Pixels, width: gpui::Pixels, right: bool) -> gpui::Pixels {
    // Whole pixels, as text that isn't edited is measured.
    if right { (end - width.ceil()).max(start) } else { start }
}

/// `scroll` changed no more than it takes to show a cursor at `x`, in text
/// `width` wide with `room` for it.
fn scrolled(scroll: f32, x: f32, width: f32, room: f32, caret: f32) -> f32 {
    if width <= room {
        return 0.0;
    }
    let most = (width + caret - room).ceil();
    scroll.max((x + caret - room).ceil()).min(x.floor()).clamp(0.0, most)
}

/// The space beside a boxed field's text.
const FIELD_PAD: f32 = 6.0;

/// Where a field's text is: `pad` from its left edge, or its right.
#[derive(Clone, Copy, Default)]
pub struct TextPlace {
    pub pad: f32,
    pub right: bool,
}

/// Lets the pointer focus a field, place its cursor and select in its text,
/// as a child over the field: the text is at `place`, in `font` at `size`,
/// and `field` finds the state again.
pub fn text_pointer<V: 'static>(
    state: &InlineTextState,
    place: TextPlace,
    font: Font,
    size: f32,
    cx: &Context<V>,
    field: impl Fn(&mut V) -> Option<&mut InlineTextState> + 'static,
) -> gpui::Canvas<gpui::Hitbox> {
    let text = SharedString::from(state.buffer.text.clone());
    let (selecting, scroll, focus_handle) = (state.selecting.clone(), state.scroll.clone(), state.focus_handle.clone());
    let view = cx.entity().downgrade();
    let field = Rc::new(field);
    canvas(
        |bounds, window, _cx| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |bounds, hitbox, window, _cx| {
            let run = TextRun { len: text.len(), font, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
            let line = window.text_system().shape_line(text.clone(), px(size), &[run], None);
            let (start, end) = (bounds.left() + px(place.pad), bounds.right() - px(place.pad));
            if !focus_handle.is_focused(window) {
                scroll.set(0.0);
            }
            let left = text_left(start, end, line.width(), place.right) - px(scroll.get());
            let at = Rc::new(move |x: gpui::Pixels| nearest_boundary(&text, f32::from(x - left), |i| f32::from(line.x_for_index(i))));
            window.on_mouse_event({
                let (at, view, field, selecting) = (at.clone(), view.clone(), field.clone(), selecting.clone());
                move |event: &MouseDownEvent, phase, window, cx| {
                    if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !hitbox.is_hovered(window) {
                        return;
                    }
                    selecting.set(event.click_count == 1);
                    let _ = view.update(cx, |view, cx| {
                        if let Some(state) = field(view) {
                            window.focus(&state.focus_handle, cx);
                            state.buffer.press(at(event.position.x), event.click_count, event.modifiers.shift);
                            cx.notify();
                        }
                    });
                }
            });
            window.on_mouse_event({
                let selecting = selecting.clone();
                move |event: &MouseMoveEvent, phase, _window, cx| {
                    if phase != DispatchPhase::Capture || !selecting.get() {
                        return;
                    }
                    if event.pressed_button != Some(MouseButton::Left) {
                        return selecting.set(false);
                    }
                    let _ = view.update(cx, |view, cx| {
                        if let Some(state) = field(view) {
                            state.buffer.drag_to(at(event.position.x));
                            cx.notify();
                        }
                    });
                }
            });
            window.on_mouse_event(move |_: &MouseUpEvent, phase, _window, _cx| {
                if phase == DispatchPhase::Capture {
                    selecting.set(false);
                }
            });
        },
    )
    .absolute()
    .inset_0()
}

/// Parses a typed decimal number, accepting both `.` and `,` decimal separators
/// and an optional trailing `%` (matching `windows/src/ui/inspector.rs::parse_number`).
pub fn parse_number(text: &str) -> Option<f64> {
    let cleaned = text.trim().trim_end_matches('%').trim().replace(',', ".");
    cleaned.parse::<f64>().ok().filter(|v| v.is_finite())
}

/// Parses a pixel dimension string, ignoring thousand separators (`,`, `.`, spaces, `'`).
pub fn parse_pixels(text: &str) -> u32 {
    let digits: String = text
        .chars()
        .filter(|c| !matches!(c, ',' | '.' | ' ' | '\u{a0}' | '\u{202f}' | '\''))
        .collect();
    digits.parse::<u32>().unwrap_or(0)
}

fn floor_char_boundary(s: &str, idx: usize) -> usize {
    let mut i = idx.min(s.len());
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The char boundary of `text` nearest to `x`, `x_at` giving each one's.
fn nearest_boundary(text: &str, x: f32, x_at: impl Fn(usize) -> f32) -> usize {
    let ends = text.char_indices().map(|(i, _)| i).chain([text.len()]);
    ends.min_by(|&a, &b| (x_at(a) - x).abs().total_cmp(&(x_at(b) - x).abs())).unwrap_or(0)
}

/// What a word is made of: letters and digits, spaces, or signs.
fn char_kind(c: char) -> u8 {
    if c.is_alphanumeric() || c == '_' { 0 } else if c.is_whitespace() { 1 } else { 2 }
}

/// The word round byte `at` (a number whole, with its sign and decimals), or
/// the run of spaces or signs there.
fn word_at(text: &str, at: usize) -> Range<usize> {
    if parse_number(text).is_some() {
        return 0..text.len();
    }
    let kind = char_kind;
    let Some(here) = text[at..].chars().next().or_else(|| text[..at].chars().next_back()).map(kind) else { return at..at };
    let start = text[..at].char_indices().rev().take_while(|(_, c)| kind(*c) == here).last().map_or(at, |(i, _)| i);
    let end = text[at..].char_indices().find(|(_, c)| kind(*c) != here).map_or(text.len(), |(i, _)| at + i);
    start..end
}

fn prev_char_boundary(s: &str, idx: usize) -> usize {
    let idx = floor_char_boundary(s, idx);
    s[..idx].char_indices().next_back().map_or(0, |(i, _)| i)
}

fn next_char_boundary(s: &str, idx: usize) -> usize {
    let idx = floor_char_boundary(s, idx);
    if idx >= s.len() {
        return s.len();
    }
    let mut iter = s[idx..].char_indices();
    iter.next();
    iter.next().map_or(s.len(), |(off, _)| idx + off)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn altgr_types_and_ctrl_doesnt() {
        let event = |key: &'static str, char: Option<&str>, prefer_character_input: bool| KeyDownEvent {
            keystroke: gpui::Keystroke { key_char: char.map(String::from), ..gpui::Keystroke::parse(key).unwrap() },
            is_held: false,
            prefer_character_input,
        };
        // AltGr+7 on a Swedish keyboard, AltGr+Q on a German one.
        assert!(altgr(&event("ctrl-alt-7", Some("{"), true)));
        assert!(altgr(&event("ctrl-alt-q", Some("@"), true)));
        assert!(!altgr(&event("ctrl-v", None, false)));
        assert!(!altgr(&event("ctrl-alt-o", None, false)), "a shortcut that types nothing");
        assert!(!altgr(&event("7", Some("7"), false)));
    }

    #[test]
    fn text_buffer_insert_backspace_delete_and_cursor_movement() {
        let mut buf = TextBuffer::new("12.5");
        assert_eq!(buf.cursor, 4);

        buf.move_left(false);
        assert_eq!(buf.cursor, 3);
        assert!(buf.insert_str("0"));
        assert_eq!(buf.text, "12.05");
        assert_eq!(buf.cursor, 4);

        assert!(buf.backspace());
        assert_eq!(buf.text, "12.5");
        assert_eq!(buf.cursor, 3);

        buf.move_home(false);
        assert_eq!(buf.cursor, 0);
        assert!(buf.delete_forward());
        assert_eq!(buf.text, "2.5");

        buf.move_end(false);
        assert_eq!(buf.cursor, 3);
        assert!(buf.insert_str("0"));
        assert_eq!(buf.text, "2.50");
    }

    #[test]
    fn text_buffer_selection_copy_cut_paste_and_cancel() {
        let mut buf = TextBuffer::default();
        buf.begin("Portra 400", true);
        assert_eq!(buf.selected_text(), Some("Portra 400"));

        // Typing replaces selection.
        assert_eq!(
            buf.handle_key("g", Some("Gold"), false, false, None),
            TextInputAction::Changed
        );
        assert_eq!(buf.text, "Gold");
        assert_eq!(buf.selection(), None);

        // Shift-left extends selection.
        buf.handle_key("left", None, true, false, None);
        buf.handle_key("left", None, true, false, None);
        assert_eq!(buf.selected_text(), Some("ld"));

        // Copy does not mutate.
        assert_eq!(
            buf.handle_key("c", None, false, true, None),
            TextInputAction::Copy("ld".to_string())
        );
        assert_eq!(buf.text, "Gold");

        // Cut removes selection.
        assert_eq!(
            buf.handle_key("x", None, false, true, None),
            TextInputAction::Cut("ld".to_string())
        );
        assert_eq!(buf.text, "Go");

        // Paste inserts at cursor (stripping newlines).
        assert_eq!(
            buf.handle_key("v", None, false, true, Some("ld\n200")),
            TextInputAction::Changed
        );
        assert_eq!(buf.text, "Gold200");

        // Select all + Enter commits.
        buf.handle_key("a", None, false, true, None);
        assert_eq!(buf.selected_text(), Some("Gold200"));
        assert_eq!(
            buf.handle_key("enter", None, false, false, None),
            TextInputAction::Commit("Gold200".to_string())
        );

        // Escape restores original baseline.
        assert_eq!(
            buf.handle_key("escape", None, false, false, None),
            TextInputAction::Cancel
        );
        assert_eq!(buf.text, "Portra 400");
    }

    #[test]
    fn a_press_places_the_cursor_and_a_drag_or_more_clicks_select() {
        let mut buf = TextBuffer::default();
        buf.begin("Portra 400 été", true);
        buf.press(3, 1, false);
        assert_eq!((buf.selection(), buf.cursor), (None, 3));
        buf.drag_to(8);
        assert_eq!(buf.selected_text(), Some("tra 4"));
        // Back past the press.
        buf.drag_to(1);
        assert_eq!(buf.selected_text(), Some("or"));
        buf.press(7, 1, true);
        assert_eq!(buf.selected_text(), Some("tra "));
        buf.press(8, 2, false);
        assert_eq!(buf.selected_text(), Some("400"));
        buf.press(buf.text.len(), 2, false);
        assert_eq!(buf.selected_text(), Some("été"));
        buf.press(3, 3, false);
        assert_eq!(buf.selected_text(), Some("Portra 400 été"));
        // Typing goes where the press was.
        buf.press(6, 1, false);
        buf.insert_str("!");
        assert_eq!(buf.text, "Portra! 400 été");
        let mut number = TextBuffer::new("-1.25");
        number.press(4, 2, false);
        assert_eq!(number.selected_text(), Some("-1.25"));
        let mut empty = TextBuffer::default();
        empty.press(4, 2, false);
        assert_eq!((empty.selection(), empty.cursor), (None, 0));
    }

    #[test]
    fn ctrl_or_option_goes_by_words() {
        let mut buf = TextBuffer::new("{date}--{hh} été 2024");
        let mut stops = |key: &str, mac: bool| {
            let mut stops = vec![];
            loop {
                let before = buf.cursor;
                assert_eq!(buf.handle_word_key(key, false, false, mac), Some(TextInputAction::None));
                if buf.cursor == before {
                    return stops;
                }
                stops.push(buf.cursor);
            }
        };
        let len = "{date}--{hh} été 2024".len();
        assert_eq!(stops("left", false), [19, 13, 11, 9, 5, 1, 0]);
        assert_eq!(stops("right", false), [1, 5, 9, 11, 13, 19, len]);
        stops("left", true);
        assert_eq!(stops("right", true), [1, 5, 9, 11, 12, 18, len]);

        // ⇧ selects, and Backspace and Delete take a word.
        let mut buf = TextBuffer::new("one two three");
        buf.handle_word_key("left", true, false, false);
        assert_eq!(buf.selected_text(), Some("three"));
        assert_eq!(buf.handle_word_key("backspace", false, false, false), Some(TextInputAction::Changed));
        assert_eq!(buf.text, "one two ");
        buf.handle_word_key("backspace", false, false, false);
        assert_eq!(buf.text, "one ");
        assert_eq!(buf.handle_word_key("delete", false, false, false), Some(TextInputAction::None));
        buf.handle_word_key("left", false, true, true);
        assert_eq!((buf.cursor, buf.selection()), (0, None), "⌘←");
        buf.handle_word_key("delete", false, false, false);
        assert_eq!(buf.text, "");
        assert_eq!(buf.handle_word_key("a", false, false, false), None);
    }

    #[test]
    fn long_text_scrolls_only_to_keep_the_cursor_in_view() {
        assert_eq!(scrolled(30.0, 40.0, 100.0, 120.0, 2.0), 0.0, "it fits");
        assert_eq!(scrolled(0.0, 200.0, 200.0, 100.0, 2.0), 102.0, "at the end");
        assert_eq!(scrolled(102.0, 150.0, 200.0, 100.0, 2.0), 102.0, "still in view");
        assert_eq!(scrolled(102.0, 60.0, 200.0, 100.0, 2.0), 60.0, "before it");
        assert_eq!(scrolled(60.0, 0.0, 200.0, 100.0, 2.0), 0.0);
        let (start, end) = (px(10.0), px(60.0));
        assert_eq!(text_left(start, end, px(19.5), true), px(40.0));
        assert_eq!(text_left(start, end, px(80.0), true), start);
        assert_eq!(text_left(start, end, px(19.5), false), start);
    }

    #[test]
    fn the_cursor_goes_to_the_nearest_gap_between_letters() {
        // Ten wide each; é is two bytes.
        let x_at = |i: usize| [0.0, 10.0, 0.0, 20.0, 30.0][i];
        for (x, at) in [(-5.0, 0), (4.0, 0), (6.0, 1), (14.0, 1), (16.0, 3), (26.0, 4), (900.0, 4)] {
            assert_eq!(nearest_boundary("aéb", x, x_at), at, "{x}");
        }
        assert_eq!(nearest_boundary("", 5.0, |_| 0.0), 0);
    }

    #[test]
    fn text_buffer_handles_utf8_characters_safely() {
        let mut buf = TextBuffer::new("50 µm");
        buf.move_left(false); // before 'm'
        buf.move_left(false); // before 'µ'
        assert!(buf.backspace()); // removes ' '
        assert_eq!(buf.text, "50µm");
        assert!(buf.delete_forward()); // removes 'µ'
        assert_eq!(buf.text, "50m");
    }

    #[test]
    fn numeric_parsing_accepts_dot_comma_and_percent_and_rejects_garbage() {
        assert_eq!(parse_number("1.25"), Some(1.25));
        assert_eq!(parse_number("1,25"), Some(1.25));
        assert_eq!(parse_number(" -0,50 "), Some(-0.5));
        assert_eq!(parse_number("3.5%"), Some(3.5));
        assert_eq!(parse_number("3,5 %"), Some(3.5));
        assert_eq!(parse_number("1x2"), None);
        assert_eq!(parse_number(""), None);
        assert_eq!(parse_number("NaN"), None);
        assert_eq!(parse_number("inf"), None);

        assert_eq!(parse_pixels("4,096"), 4096);
        assert_eq!(parse_pixels("4 096"), 4096);
        assert_eq!(parse_pixels("2048"), 2048);
        assert_eq!(parse_pixels("abc"), 0);
    }
}
