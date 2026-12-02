# Handoff: keyboard focus order in the GPUI app

Prepared 2026-12-03, after the `gpui-shortcuts` merge (each platform's old
keys, ⌘C/⌘V for edits, `\` following Original ⌄). Tab into the inspector is
the last keyboard gap between the GPUI app (`app/`) and the native apps.

## What the native apps do

### Mac (`macos/Sources/NegsApp/InkControls.swift`, `InkSlider.swift`)

- **Tab from outside the inspector** (nothing focused, the canvas, the strip)
  moves to the inspector's first control; **⇧Tab** to its last
  (`EditorWindowController.enterInspector`). The Settings window does the same
  for its page (`Settings.swift`, `sendEvent`). Text fields keep Tab.
- **Inside the inspector**, `InkKeyLoop` steps through every control that can
  take focus (`InkFocusTarget.takesKeyboardFocus`), in **reading order**: by
  on-screen position, top to bottom, then left to right on a row (within
  4 pt counts as the same row). It wraps at both ends. It skips hidden and
  transparent views. The focused control is scrolled into view with 24 pt to
  spare (`scrollToVisible`).
- **Per control:**
  - **Ink slider:** ← → nudge one step, ⇧ for ten. ↑ ↓ move to the previous
    or next control. Return types a value (`onType`). Tab and ⇧Tab move on.
  - **Everything else** (`FocusAnchorView`, attached with `.inkFocus(activate:delete:row:)`):
    - Space or Return runs the action.
    - ⌫ or ⌦ deletes (presets).
    - ↑ ↓ and Tab move on.
    - In a `row` of choices (theme swatches, border styles), ← → step within
      the row and never leave it.
  - Users of `.inkFocus`: `Inspector.swift`, `PresetInspector.swift`,
    `Crop.swift`, `ThemePicker.swift`, `InkControls.swift`.
- **Focus box:** 1.5 pt `paper`, 5 pt outside the control, radius 3. It shows
  **only when the keyboard moved focus** (`InputMode.shared.keyboard`): a
  click hides it, Tab or an arrow shows it (§4.13). Never after a click, and
  not when a window hands its first control the keys as it opens.
- While a control in the inspector has focus, the window's ← → (photograph
  stepping) and Compare's keys stand aside (`InkKeyLoop.root(of:)` checks in
  `arrowsToStep` and `compareKeys`).

### Windows (`windows/src/ui/inspector.rs`, `ink.rs`)

- Native tab stops: inspector controls are `WS_TABSTOP` children, and
  `IsDialogMessageW` runs Tab and ⇧Tab at the end of the main loop's key
  handling (`ui/mod.rs`). The order is creation order, which is top to bottom.
- Sliders are trackbars (`TRACKBAR_CLASSW`, line size 1): arrows step,
  Page Up/Down page, Home/End go to the ends.
- The focus box is `ink::focus_box`, drawn in custom draw when
  `draw::focus_cues` says so (`WM_QUERYUISTATE` without `UISF_HIDEFOCUS`).
  That is Windows' own "only after keyboard use" rule.
- ← → step photographs only when the focus is free: nothing, the main
  window, the strip, or the canvas (`strip::arrows_to_step`).

## What the GPUI app has

- One root `FocusHandle` on `NegsApp` (`main.rs`, `track_focus`). Its key
  context is `NegsApp`, or `NegsApp Modal` or `NegsApp MenuBar`.
- Focus handles only for text fields (`InlineTextState`, with key context
  `TextInput`): inspector value fields, hex colour, longest side, export
  card, tray search, preset rename. Nothing else in the inspector can be
  focused. Sliders, tick boxes, choice rows, word buttons and the tone graph
  respond to the mouse only.
- All window keys go through `root_key_down`, which stands aside only for
  `TextInput`.
- GPUI 0.2.2 already has tab stops:
  - `FocusHandle::tab_index(isize)` and `tab_stop(bool)`;
  - `div().tab_index()` / `tab_group()` (`elements/div.rs`);
  - `Window::focus_next()` / `focus_prev()`, which walk
    `rendered_frame.tab_stops` in tab-index order, then paint order.

## Suggested approach

1. **Stable handles.** Give each focusable inspector control a `FocusHandle`
   kept in `InspectorState`, keyed by the row's id (the `RowView` path or
   id). The inspector is rebuilt every frame, so handles can't be created in
   render. Drop handles for rows that are gone.
2. **Order.** Prefer GPUI's own tab stops (`tab_index` on the handle, paint
   order otherwise) over re-implementing `InkKeyLoop`. The inspector paints
   top to bottom, which matches reading order, except rows of choices: put
   those in a `tab_group` and handle ← → yourself. Check that collapsed
   groups and hidden rows aren't in the stops. Check where Tab ends up after
   the last control: the Mac wraps within the inspector.
3. **Keys.**
   - Bind `tab` / `shift-tab` in the `NegsApp` context (not `TextInput`) to
     an action that calls `focus_next` / `focus_prev`. From the root handle,
     go into the inspector's first or last stop. Not while Modal or MenuBar.
   - Give each widget an `on_key_down` with the Mac's per-control keys
     above. Slider steps must go through the same path a drag uses, so undo
     and coalescing behave (see `inspector.rs`'s slider editing,
     `editing_slider`).
4. **Stand-asides.**
   - Add a context, e.g. `InspectorControl`, on focused controls.
   - `root_key_down`'s ← → (photograph stepping), Compare's ← → / S, and the
     tray's arrows must yield to it, as they yield to `TextInput` now.
   - Rating keys (0–5, P, X, U) and `[` `]` should keep working while a
     non-text control has focus, as on both native apps. Only text takes
     them.
5. **Focus box.**
   - Track "last input was keyboard" on the app: set it on Tab or an arrow,
     clear it on any mouse down (a capture-phase listener on the root).
   - Draw the box only when the control is focused and that flag is set.
   - Look: 1.5 px `paper`, outset 5, radius 3. Windows uses the same look
     via `ink::focus_box`.
6. **Leaving.** Esc from a focused control returns focus to the root, as
   clicking the canvas does today (`window.focus(&app.focus_handle)` in
   several places). Opening the grid, crop or an alert must not leave focus
   on a control that's no longer drawn.

## Checks

- Tab from the canvas goes to the first inspector control; ⇧Tab to the last.
  Tab wraps; scrolling follows focus.
- ← → on a focused slider change it by one step (⇧: ten) and don't step the
  photograph. Undo takes the nudges back.
- Click a slider: no box. Then press Tab: box.
- Rating keys still rate while a slider has focus. Typing in a field still
  never rates.
- Windows: the same, with Windows' focus-cue rule. Test on the PC
  (`C:\Users\Noah\Projects\negs`, `.negs\wt.cmd <name> <branch> build`).
- A test instance needs `NEGS_PROFILE_DIR` and `NEGS_ALLOW_MULTIPLE=1`, or it
  writes over Noah's settings.
- Synthetic keys: System Events `key code` reaches the app; plain
  `CGEventPost` keys were unreliable on 2026-12-03.
