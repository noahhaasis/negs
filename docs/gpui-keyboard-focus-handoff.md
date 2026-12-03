# Keyboard focus order in the GPUI app (done; was a handoff)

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

## What the GPUI app has (done 2026-12-03, branch `gpui-focus`)

`app/src/focus.rs` keeps the inspector's own ring of stops, as `InkKeyLoop`
does. GPUI's tab stops weren't used: they walk the whole window, text fields
included, and don't wrap within a column.

- **Stops** (`focus::Stop`) register while they're drawn, so the order is
  drawing order, which is reading order: Adjustments, Presets, Reset (or
  New, Import…), Histogram, Waveform, Prep, Lab, Output, then every enabled
  row (slider, tick box, choice, module header, more line, colour, Balance
  Print), the buttons of a negative's Actions, Flat field's Choose… and Off,
  the border styles (a row: ← → stay in it), the tone curve's channels,
  Export Photograph… and Open in Lightroom. In Presets: the tiles, ⌫ / ⌦
  asks to delete. The Mac's set; disabled controls are skipped, as
  `takesKeyboardFocus` does.
- **Handles** live in `InspectorState.focus` (a `Ring`) keyed by stop.
  `Ring::settle` runs after each frame: a focused stop that wasn't drawn
  (grid, crop, image only, folded module, other pane) gives the keys back to
  the root, and handles of stops gone are dropped.
- **Keys** (`focus::key`, first in the root's `on_key_down`, after bindings):
  Tab from the root enters at the first stop, ⇧Tab at the last; inside, Tab
  ⇧Tab ↑ ↓ move and wrap; Space / Return run what a click runs; a slider's
  ← → step `RowAction::Track(pos, Track::Step)` (⇧ ten), one undo step each
  as on Windows; Return types its value; Esc gives the keys back. A choice
  opened from the keyboard lights its option with ↑ ↓ and takes it with
  Space / Return. Bindings run before key listeners, so ratings, flags,
  `[ ]` and every shortcut keep working while a control has focus.
- **Stand-asides**: a focused control takes all four arrows, so the strip's
  ← →, the tray's and Compare's arrows never see them; Compare's S also waits
  (`InspectorControl` key context).
- **Box**: shown only when `Ring.keyboard` is set (Tab, an arrow); any mouse
  press clears it (root `capture_any_mouse_down`), and also hands a focused
  control's keys back to the root. A click on a slider's track then focuses
  that slider without the box, as on the Mac. The box is 1.5 px `paper`,
  radius 3, 1 px outside to the sides and 2 above and below (the Mac's
  `FocusAnchorView` rect), and round the track for sliders (`InkSliderView`).
- **Scrolling**: a row moved to by the keyboard scrolls into view with 24 px
  to spare, from where it was drawn last frame.

Checked on the Mac 2026-12-03 with a test instance (System Events keys, CGEvent
clicks): Tab/⇧Tab enter and wrap; → ×3 and ⇧→ give 3 and 13, ⌘Z ×4 back to
0; Space opens a module; a choice's menu opens and ↑ ↓ light options; Esc;
a canvas click hides the box and Tab enters again; a slider click takes the
keys with no box, → nudges and shows it; Space on Presets switches panes.

### Also done (second pass, 2026-12-03)

- **Crop panel** (`crop_view::render_panel`): Reset Crop, the aspect rows,
  Custom's width and height (Space or Return types them), Landscape and
  Portrait (when the ratio turns), Angle (← → a tenth of a degree, ⇧ one,
  box round its track; a click focuses it) and Flip. Esc on a focused
  control hands the keys back and also cancels the crop, as Esc reached the
  window on the Mac. The rows scroll to follow focus.
- **Settings window** (`settings_window.rs`): its own `Ring`; Tab enters at
  the page words, then every tick, list and button of the page, and the
  themes (each line of three a row: ← → stay in it). Space on a list opens
  it with the chosen option lit; ↑ ↓ light (scrolled into view), Return
  takes, Esc closes the list, then the window.
- **Border colour popover**: Space on Color opens it with the swatch in use
  focused; ← → ↑ ↓ Tab go round the four swatches, Return takes one, Esc
  closes; both give the keys back to the Color row. The hex field is still
  mouse-only.
- **Presets grid** scrolls to a focused tile (`PresetsState.scroll`).
- **Nothing focused**: the main window gives the keys back to its root when
  nothing has focus. A preset's rename blurred the window as it ended, and
  until a click no key (ratings, shortcuts, Tab) reached the app; that was
  there before this work.

Checked on the Mac 2026-12-03, as above: crop Tab/Space/angle nudges and Esc;
Settings Tab, a list's ↑ ↓ with scrolling, theme rows stopping at the line's
end; the colour popover's swatches and Return; a preset's ⌫ asking to delete.

- **Choice menus** open under their row, or above it when there isn't room
  (their top was clamped at 460 px, so Read as's opened by Lift and Gain),
  and Esc closes one opened by mouse instead of going to the grid (91e15f84).

## Left

- **Windows**: build and try it on the PC (nothing platform-specific in the
  change).
- Not stops, as on the Mac: the colour filter's discs, the Lab keypad and
  stepper, the longest-side field (a text field keeps Tab), Crop's Cancel
  and Done (Esc and Return).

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
