# GPUI Look-Parity Cases (`docs/gpui-look-cases.md`)

Live inventory of every visible difference between **Win32** (`windows/src/ui/`), **SwiftUI** (`macos/Sources/NegsApp/`), and **GPUI** (`app/src/`), settled case by case by Noah.

**Baselines (same photo `DSC_0262.NEF`, 1280×840 DIPs, all six themes):**
- PC Win32 & GPUI: `~/.negs/gpui-look/baseline-phase6/<theme>-{win32,gpui}.png` (1584×1042 @ 125%)
- Mac SwiftUI & GPUI: `~/.negs/gpui-look/2026-11-26-photo/<theme>-{swiftui,gpui-mac}.png` (2560×1720 / 2560×1680 @ 2×)

---

## Batch 1 — Area 1 (Themes & Typography) + Area 2 (Platform Chrome & Title Bar)

> **Already identical (no case needed):** All 14 base sRGB colour tokens (`bg`, `panel`, `film`, `grid`, `line`, `track`, `dim`, `label`, `paper`, `accent`, `fill`, `on_fill`, `warn`, `blank`), the 3 theme flags (`dark`, `highlighter`, `plain`), Contact Sheet's dark-film ink override (`accent: 0xe2492f`), and the shared opacity/dimming constants are 100% hex-identical across `crates/negs-app/src/theme.rs`, `macos/Sources/NegsApp/AppTheme.swift`, `windows/src/ui/theme.rs`, and `app/src/theme_gpui.rs`.

### L1 — First-launch default theme
- **Area / State:** Area 1 (Themes) · First launch with clean profile.
- **Win32:** Matches Windows `AppsUseLightTheme` (`Plain` or `Plain dark`).
- **SwiftUI:** Always `Darkroom`.
- **GPUI:** Always `Darkroom` on all platforms.
- **Original bug:** None (intentional platform split between Win32 and SwiftUI).
- **Options:**
  - **A (Recommended):** Always `Darkroom` on all platforms (matches SwiftUI and current GPUI; keeps Negs' signature look everywhere).
  - **B:** Match OS light/dark (`Plain` / `Plain dark`) on Windows, `Darkroom` on Mac (preserves Win32's Windows behaviour).
  - **C:** Match OS light/dark (`Plain` / `Plain dark`) on all platforms.
- **Decision:** **A** (Noah, 2026-11-26).

### L2 — `Plain` and `Plain dark` typography & mark substitution
- **Area / State:** Area 1 (Themes & Type) · `Plain` and `Plain dark` themes, whole window.
- **Win32 & SwiftUI:** Agree 100% (`Theme.swift:191-195`, `d2d.rs:407-413`): replace Newsreader with system UI sans at **`0.95×` size**, **force upright** (drop all italics on filename, view switch, caption, hints, `"printed on"`), remap weights (`≥650→600`, `≥500→500`, `<500→400`), and draw straight blue marks instead of hand-drawn pencil strokes.
- **GPUI:** Only swaps `serif_family = ui_family` at `1.0×`; **leaves italics italic** (caption, `"printed on"`, hints stay italic sans) and does not remap weights.
- **Original bug:** None.
- **Options:**
  - **A (Recommended):** Match Win32 & SwiftUI (`0.95×` scale, forced upright, remapped weights, straight blue marks).
  - **B:** Keep GPUI (`1.0×` scale, keep italics).
- **Decision:** **A** (Noah, 2026-11-26).

### L3 — Light Table highlighter mark (`#ffd23f @ 0.85`)
- **Area / State:** Area 1 (Themes & Marks) · `Light table` theme — View Switch, Inspector Tabs, changed slider/choice values, Print Label, Film Strip.
- **Win32 & SwiftUI:** Agree (`Theme.swift:332-341`, `d2d.rs:1098-1106`): every active word underline renders as an **`8.5 pt` yellow highlighter swipe** (`#ffd23f @ 0.85`, multiply blend, lifted `5 pt` behind the lower half of the word).
- **GPUI:** Partially implemented only on the canvas Print Label (missing `reach = 4.25 pt` horizontal/vertical outset and multiply blend); everywhere else uses a thin flat bar or no mark.
- **Original bug:** Win32 film strip accidentally lifts Light Table highlighter by `-5` (`d2d.rs:1100`), whereas SwiftUI uses `lift: 0` under the strip thumbnail.
- **Options:**
  - **A (Recommended):** Match Win32 & SwiftUI (full highlighter swipe everywhere `PencilStroke` underlines a word, fixing GPUI's `print.rs` outset and using `lift: 0` on the film strip as SwiftUI does).
  - **B:** Thin `accent` (`#ad7b00`) underline on Light Table instead of highlighter.
- **Decision:** **A** (Noah, 2026-11-26).

### L4 — Editorial Newsreader type scale
- **Area / State:** Area 1 (Type Scale) · Main window chrome & inspector, all non-Plain themes (and `0.95×` sans in Plain if L2=A).
- **Win32 & SwiftUI:** Agree 1:1 (`Theme.swift`, `ink.rs:49-72`):
  - Inspector Tabs (`Prep · Lab · Output`): Newsreader **`21 pt`** (`700` active / `500` inactive, width-matched tracking)
  - Export / Done button: Newsreader **`18 pt`** `700`
  - View Switch (`Grid · Photo · Compare`): Newsreader **`17 pt`** italic `400`
  - Module title (Lab groups): Newsreader **`16 pt`** (`600` on / `400` off)
  - Title bar filename: Newsreader **`15 pt`** `600`
  - Slider / Choice / Readout values: Newsreader **`14.5 pt`** (`400` default / `700` changed)
  - Edit count / `Reset` / `WordButton` / Export summary: Newsreader **`14 pt`** italic
  - Outlined pill buttons: Newsreader **`13.5 pt`** `500`
  - Hints / Notes / `More` lines: Newsreader **`13 pt`** italic
  - Section headers (`BRIGHTNESS`, `TONE`, …): Newsreader **`11 pt`** `700` uppercase, **`0.13 em` tracking**
  - Row labels & Pane header (`Adjustments`, `Presets`): UI sans **`12 pt`** (`400` / `500`)
  - Scopes & Status line: UI sans **`11 pt`** (`500` / `400`)
- **GPUI:** Uses much smaller sans-heavy sizes (13 px sans filename, 12 px sans view switch, 12 px sans tabs, 11.5 px sans values/hints, 10.5 px dim untracked sans headers, 12.5 px sans Export).
- **Original bug:** Win32 `ink::tab_width` has a minor off-by-one tracking multiplier (`n` instead of `n - 1` at `ink.rs:94-95`); GPUI should use exact `(n - 1)` tracking math.
- **Options:**
  - **A (Recommended):** Match Win32 & SwiftUI's editorial Newsreader type scale (with exact `(n - 1)` tab tracking math).
  - **B:** Keep GPUI's smaller UI-sans scale.
- **Decision:** **A** (Noah, 2026-11-26).

### L5 — Font features (`tnum` + `lnum`), optical size, and Windows UI font
- **Area / State:** Area 1 (Typography) · All numeric readouts, EXIF captions, and Windows UI text.
- **Win32 & SwiftUI:** Enable OpenType **`tnum` + `lnum`** (tabular lining figures so numbers never jitter horizontally while dragging sliders) and variable `opsz = clamp(size, 6, 72)`. Win32 uses **`Segoe UI Variable`** on Windows 11 (`d2d.rs:314`).
- **GPUI:** Sets neither `tnum` nor `lnum` (GPUI 0.2.2 `Font.features: FontFeatures` supports both!), hardcodes `"Segoe UI"` on Windows, and cannot vary `opsz` in GPUI 0.2.2 (uses the 16pt optical instance, which is visually close for 11–24 pt).
- **Original bug:** None.
- **Options:**
  - **A (Recommended):** Enable `tnum` + `lnum` via GPUI `FontFeatures` across Newsreader & UI fonts, and prefer `Segoe UI Variable` on Windows 11 (accepting GPUI 0.2.2's fixed 16pt `opsz`).
  - **B:** Leave GPUI font defaults unchanged.
- **Decision:** **A** (Noah, 2026-11-26).

### L6 — Platform chrome & cross-platform layout split
- **Area / State:** Area 2 (Platform Chrome) · macOS vs Windows/Linux window shell & inspector split.
- **Win32:** `38 DIP` title band with in-window menu bar (`x = 6`) on left and `46 × 38` caption buttons on right; resizable inspector split `340..440 DIP`; dynamic min width (`985` w/ inspector, `640` w/o) × **`520 DIP`** min height.
- **SwiftUI:** Native macOS menu bar, `38 pt` transparent title band with traffic lights centered on left; resizable inspector split `340..440 pt`; dynamic min width (`981` w/ inspector, `640` w/o) × **`560 pt`** min height.
- **GPUI:** Fixed **`340 px`** inspector (not resizable); static `800 × 560` min window; adds a macOS-only stock pill in the titlebar; macOS traffic lights sit at `(14, 13)` in a `42 px` band (2 px above center).
- **Originals' bugs:**
  1. SwiftUI never syncs `NSWindow.appearance` to the chosen Negs theme (`EditorWindowController.swift:144-147`), causing macOS system chrome/dialogs to clash when macOS dark/light disagrees with Negs.
  2. Win32 min height is `520` vs SwiftUI `560`.
- **Options:**
  - **A (Recommended):** **Unified layout + fix chrome**: Identical layout on macOS, Windows, and Linux apart from platform chrome (macOS: traffic lights vertically centered in the 38 pt band + native menu bar + theme-matched `NSAppearance`; Windows/Linux: in-window menu bar + `46 × 38` caption buttons). Add resizable `340..440` inspector drag splitter and dynamic min width (`981` w/ inspector, `640` w/o) × `560` min height.
  - **B:** Unified layout, but keep GPUI's fixed `340 px` inspector (no drag resize).
- **Decision:** **A** (Noah, 2026-11-26).

### L7 — Title bar height, surface colour, and bottom hairline
- **Area / State:** Area 2 (Title Bar) · All six themes (especially visible in Light Table, Contact Sheet, Daylight).
- **Win32 & SwiftUI:** Agree 100% — height **`38 pt/DIP`**, surface **`bg`** (matches photo canvas seamlessly!), and a **`1 pt` `line` bottom hairline ONLY above the inspector column** (no horizontal rule over the canvas).
- **GPUI:** Height **`42 px`**, surface **`panel`**, with a **full-width `1 px` `line` bottom border** creating a hard seam over the canvas.
- **Original bug:** None.
- **Options:**
  - **A (Recommended):** Match Win32 & SwiftUI (`38 px` height, `bg` surface, `1 px` `line` hairline only above the inspector column).
  - **B:** Keep GPUI (`42 px`, `panel`, full-width hairline).
- **Decision:** **A** (Noah, 2026-11-26).

### L8 — Title bar left side: filename vs `"Negs"` brand & stock badge
- **Area / State:** Area 2 (Title Bar) · Photo, Grid, Compare, and Empty states.
- **Win32:** Shows **only the filename** (`DSC_0262.NEF`, or Grid selection name, or Compare `"A and B"`, or `"Negs"` when empty) in Newsreader **`15 DIP` `600`**, **middle-truncated**, `14 DIP` after menu bar. Dims to `dim` when window is inactive. No `"Negs"` prefix, no `"/"`, no stock badge.
- **SwiftUI:** Identical content, font, weight, middle truncation, `14 pt` after traffic lights — **visual bug:** never dims to `dim` when the window resigns key (`TitleBar.swift:75-81`).
- **GPUI:** Always shows `"Negs"` (17 px serif) + `"/"` + end-truncated 13 px UI-sans filename (ignores Grid/Compare titles) + a macOS-only `film · paper` pill that clips at 1280 px (causing `DSC_0262.NEF` to clip to `DSC_0262.NEI` in Contact Sheet!).
- **Options:**
  - **A (Recommended):** **Match Win32 (fixing SwiftUI's inactive-dim bug):** Newsreader `15 pt` `600` middle-truncated title only (photo / Grid selection / Compare / `"Negs"` when empty), dimming to `dim` when window is inactive; remove permanent `"Negs"`, `"/"`, and macOS stock badge.
  - **B:** Match SwiftUI literally (same as A, but stays `paper` when inactive).
  - **C:** Keep GPUI (`Negs / filename` + stock badge).
- **Decision:** **A** (Noah, 2026-11-26).

### L9 — Title bar right toolbar buttons (Open, Save, Original, Split, Fit, Theme, Inspector)
- **Area / State:** Area 2 (Title Bar) · Main window.
- **Win32 & SwiftUI:** Agree 100% — **none of these 7 buttons exist in the title bar**; only `Grid · Photo · Compare` sits on the right. (`Original ⌄`, `Fit`, `100%` live in the status line; `Open`, `Save`, `Split`, `Theme`, `Inspector` live in menus, shortcuts, and Settings › Look.)
- **GPUI:** Displays 7 extra boxed pill buttons (`Open`, `Save`, `Original`, `Split`, `Fit (xx%)`, `{Theme} ▾`, `Inspector`) + 3 vertical dividers, crowding the band and mispositioning the Theme popover on Windows (`right: 96` ignores `138 px` of caption buttons). Also hardcodes `Ctrl+O` / `Ctrl+S` in macOS tooltips.
- **Original bug:** None (GPUI-only clutter & bugs).
- **Options:**
  - **A (Recommended):** Match Win32 & SwiftUI — remove all 7 extra buttons from the title bar (moving `Original ⌄` / `Fit` / `100%` back into the status line in Area 4).
  - **B:** Keep a reduced subset of title bar buttons (specify which).
  - **C:** Keep all GPUI title bar buttons (fixing Windows popover position & macOS tooltips).
- **Decision:** **A** (Noah, 2026-11-26).

### L10 — View Switch (`Grid · Photo · Compare`)
- **Area / State:** Area 2 (Title Bar) · Right side when a photograph is open.
- **Win32:** Bare words in **`Grid · Photo · Compare`** order, Newsreader **`17 DIP` italic**, `16 DIP` spacing, `18 DIP` trailing margin, hidden when empty. Active = `paper` + `5 DIP` grease-pencil underline (Light Table: yellow highlighter); hover = `label`; inactive = `dim`; pressed = `0.62` alpha; disabled = `0.36` alpha; keyboard focus = `1.5 DIP` `paper` focus box.
- **SwiftUI:** Identical order, font, size, spacing, underline, hidden when empty — **visual/interaction bugs:** no hover tint (stays `dim`), no `0.62` press feedback, no keyboard focus box, uses `0.38` instead of `0.36` disabled opacity (`CompareCanvas.swift:556-570`).
- **GPUI:** Swapped order (**`Photo · Grid · Compare`**), always visible, 12 px UI-sans boxed pills, no serif/italic, no grease-pencil underline or highlighter.
- **Options:**
  - **A (Recommended):** **Match Win32 (fixing SwiftUI's missing hover/press/focus/opacity):** Bare italic Newsreader `17 pt` `Grid · Photo · Compare`, hidden when empty, active `paper` + grease-pencil underline / Light Table highlighter, hover `label`, pressed `0.62`, disabled `0.36`, keyboard focus box.
  - **B:** Match SwiftUI literally (no hover/press/focus states).
  - **C:** Keep GPUI boxed pills (fixing order to `Grid · Photo · Compare`).
- **Decision:** **A** (Noah, 2026-11-26).

### L11 — Windows/Linux caption buttons (`— □ ×`) & in-window menu bar
- **Area / State:** Area 2 (Title Bar, off-Mac) · Top-left menu bar & top-right window controls.
- **Win32:**
  - Menu bar: at `x = 6 DIP` on `bg` (no `"Negs"` before it), Segoe UI Variable `~12 DIP`, `4 DIP` rounded pill on hover (`paper @ 0.08`) / open (`paper @ 0.14`), `paper` lit / `label` active / `dim` inactive.
  - Caption buttons: `46 × 38 DIP`, crisp 1px-snapped 10 DIP vector glyphs, `label` active / `dim` inactive, hover `paper @ 0.08` / pressed `paper @ 0.14` (Close: `#c42b1c` / `#c83c30` + white), hidden in full screen.
- **GPUI:**
  - Menu bar: sits after `"Negs"` on `panel`; dropdown opens at `top: 26 px` cutting across the bottom of the 42 px title bar (**bug**); dismissal scrim starts at `top: 42 px` so clicking empty titlebar doesn't close an open menu (**bug**); no inactive dimming.
  - Caption buttons: `46 × 42 px`, Segoe MDL2 font glyphs, no inactive dimming, no pressed state.
- **Original bug:** Win32 uses slightly inconsistent foreground/active checks between titlebar (`GetForegroundWindow || GetActiveWindow`) and menubar (`GetForegroundWindow` only); GPUI uses GPUI's unified `window.is_window_active()`.
- **Options:**
  - **A (Recommended):** **Match Win32 + fix GPUI bugs:** Menu bar directly at `x = 6` on `bg` with Win32 hover/open pills, inactive dimming, flush `top: 38` dropdown, and full-window scrim; `46 × 38` custom vector caption buttons with hover/pressed/inactive states (hidden in full screen).
  - **B:** Keep GPUI Segoe MDL2 glyphs and current pill style (only move to `x = 6` on `bg` and fix dropdown offset & scrim).
- **Decision:** **A** (Noah, 2026-11-26).

### L12 — Native macOS & Windows menu bar structure
- **Area / State:** Area 2 (Platform Chrome) · Top-level menus & `Edit` items.
- **SwiftUI (Mac):** `Negs` (About, Check for Updates, Settings, Services, Hide, Hide Others, Show All, Quit), `File`, `Edit` (Undo, Redo, Cut, Copy, Paste, Delete, Select All, Deselect All), **`View`, `Photo`**, `Window`, `Help`.
- **Win32 (PC):** `File`, `Edit` (Undo, Redo, Cut, Copy, Paste, Delete, Select All), **`Photo`, `View`**, `Help`.
- **GPUI:** Missing `Window` and `Help` on macOS; puts `Photo` before `View` on macOS; `Edit` only has `Undo` and `Redo` on all platforms. *(Note: GPUI 0.2.2 native macOS menus do not support dynamic checkmarks/disabled states; off-Mac menus already have full state via `menu_state.rs`.)*
- **Original bug:** None.
- **Options:**
  - **A (Recommended):** Match SwiftUI's menu structure on macOS (`Negs`, `File`, full `Edit`, `View`, `Photo`, `Window`, `Help`) and Win32's on Windows/Linux (adding the missing `Edit` items there too).
  - **B:** Keep `Photo` before `View` on both platforms (still adding missing `Edit`, `Window`, `Help`).
- **Decision:** **A** (Noah, 2026-11-26).

---

## Batch 2 — Area 3 (Inspector) + Area 4 (Film Strip, Status Line & Print Caption/Label)

### L13 — Inspector column gutter (`22 pt` vs `16 px`) & empty-window state
- **Win32 & SwiftUI:** `22 pt` gutter; empty window shows top rule + italic Newsreader sentence.
- **GPUI:** `16 px` gutter; shows full empty inspector chrome when empty.
- **Options:** A (Recommended: Match Win32 & SwiftUI) / B (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L14 — Pane header (`Adjustments` · `Presets`, Edit count, `Reset` / `New` / `Import…`)
- **SwiftUI & Win32:** `42 pt` tall, no bottom border, UI `12 pt` w500 `Adjustments`/`Presets`, Newsreader `14 pt` italic bold edit count + underlined `WordButton` `Reset`/`New`/`Import…`.
- **GPUI:** `40 px`, bottom border, Newsreader `14 px` `Adjustments`/`Presets`, `11.5 px` plain sans `Reset`.
- **Options:** A (Recommended: Match SwiftUI & Win32, hidden when empty) / B (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L15 — Film & Paper selector boxes inside the Inspector
- **Win32 & SwiftUI:** Not present in inspector (live on canvas `PrintLabel`).
- **GPUI:** Two boxed dropdowns (~`84 px`) pinned above Scopes.
- **Options:** A (Recommended: Remove from inspector) / B (Keep in inspector).
- **Decision:** **A** (Noah, 2026-11-26).

### L16 — Scopes (Histogram / Waveform)
- **SwiftUI & Win32:** UI `11 pt` w500 + right `RGB`, borderless `bg` well (`radius: 3`), additive RGB (no white luma stroke), 5 waveform labels (`100/75/50/25/0`), Newsreader italic empty text, `track`/`dim` grip.
- **GPUI:** Missing `RGB`, bordered well (`radius: 4`), extra white luma stroke, only 3 waveform labels, sans empty text, `accent` dragging grip.
- **Options:** A (Recommended: Match SwiftUI & Win32) / B (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L17 — `Prep · Lab · Output` tab bar & Tab Edits popover
- **SwiftUI & Win32:** `50 pt` tall, left-aligned `21 pt` Newsreader (`700`/`500`, matched tracking), `PencilStroke` / Light Table highlighter, bare `5 pt` yellow dot + `10.5 pt` count; SwiftUI anchored `300 pt` popover.
- **GPUI:** `34 px`, centered `12 px` sans, flat `2 px` bar, pill count badge, hardcoded `top: 120` popover overlapping tall scopes.
- **Options:** A (Recommended: Match SwiftUI + fix popover anchor) / B (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L18 — Slider row layout, track/knob geometry & value alignment
- **SwiftUI:** Single-line `29 pt` row, hollow→`accent`→`paper` knob, `2 pt` modified-only fill, Newsreader `14.5 pt` bold+pencil modified value, borderless bottom-rule editor, far-right `↺`. *(Originals' bugs: `0` sits `~10 pt` left of `☒`; `Negative exposure (EV)` clips at `132 pt`.)*
- **Win32:** Same layout, bug: missing `set_changed` on trackbar HWND (no yellow fill/knob).
- **GPUI:** Two-line `~46 px` stacked slider, permanent fill, always-solid dot, left `↺`, `11.5 px` sans value, boxed editor.
- **Options:** A (Recommended: Match SwiftUI + fix right-edge alignment & `144 px` label room) / B (Match SwiftUI literally) / C (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L19 — Section headers & Lab Group headers
- **SwiftUI & Win32:** `34 pt` Newsreader `11 pt` `700` uppercase `0.13 em` tracking + full-width bottom divider + `PencilStroke` strike `"— skipped"`; `37 pt` Lab group headers with top rule, chevron, Newsreader `16 pt` `600`/`400`, italic `14 pt` summary + `TickBox`.
- **GPUI:** `10.5 px` regular dim sans headers, inset rule above; `14 px` group titles, no rules, `11.5 px` sans summary, pill switch.
- **Options:** A (Recommended: Match SwiftUI & Win32) / B (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L20 — Switches (`TickBox`), Choices (borderless inline) & Notes (italic serif)
- **SwiftUI & Win32:** `13 × 13` square `TickBox` with diagonal `×`; borderless inline Newsreader `14.5 pt` choice + `⌄`; Newsreader `13 pt` italic notes. *(Win32 bug: missing label brightening on some modified controls.)*
- **GPUI:** Pill switches, boxed `11.5 px` sans dropdowns, `11 px` upright sans notes.
- **Options:** A (Recommended: Match SwiftUI & Win32 + fix Win32 label brightening) / B (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L21 — Revealed sub-controls indentation (`RevealedRows`)
- **SwiftUI:** `12 pt` left indent + `1 pt` vertical `track` rule.
- **Win32 & GPUI:** Flush, no indent or vertical rule.
- **Options:** A (Recommended: Match SwiftUI) / B (Match Win32 / GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L22 — Tone Graph (Print Curves)
- **SwiftUI:** Inline `RGB · R · G · B` words, `170 pt` `bg` well, dashed diagonal, 3 circular ink knobs, `shadows / midtones / highlights` italic labels.
- **Win32 & GPUI:** Boxed channel buttons, `#1a1a1a` well, square yellow center handle, no diagonal or axis captions.
- **Options:** A (Recommended: Match SwiftUI) / B (Keep Win32 / GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L23 — Color Filter picker, Border Style swatches & Color Well row
- **SwiftUI:** Tilted `PencilRing` on Color Filter & 4 visual `66×46` Border Style swatches; borderless circle-left-of-Newsreader-name Color Well.
- **Win32:** Matches Color Filter; plain rounded rect on Border Styles; name-left-of-circle Color Well.
- **GPUI:** Plain circle on Color Filter, text-only Border buttons, boxed square-swatch Color Well.
- **Options:** A (Recommended: Match SwiftUI) / B (Match Win32) / C (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L24 — Outlined action buttons & Output `ExportFoot`
- **SwiftUI & Win32:** Right-aligned capsule `OutlinedButton` (`h: 23`, Newsreader `13.5`); Output foot centered Newsreader `14` italic summary + `36 pt` `fill` `"Export Photograph…"` (`18 pt` bold) + centered italic Lightroom `WordButton`s.
- **GPUI:** Left-aligned rectangular sans buttons; left `11 px` summary, `12.5 px` `"Export…"`, no Lightroom links.
- **Options:** A (Recommended: Match SwiftUI & Win32) / B (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L25 — Film strip active underline (`4.0 pt`), `StripLeader` fold tab & centring bug
- **SwiftUI:** `4.0 pt` active underline (Light Table `lift: 0`), `92 × 24` `StripLeader` fold tab, centred on launch/resize.
- **Win32:** `StripLeader` & centring; bug: `2.1 pt` underline & Light Table `-5` lift.
- **GPUI:** `2.1 pt` underline, missing `StripLeader`, bug: clips open photo off left edge on launch (`visible_width == 0`).
- **Options:** A (Recommended: Match SwiftUI + fix centring) / B (Keep `2.1 pt` underline).
- **Decision:** **A** (Noah, 2026-11-26).

### L26 — Status line placement, surface & top border
- **SwiftUI & Win32:** Canvas column only, `28 pt`, `18 pt` padding, `bg`, no top border, hidden when empty.
- **GPUI:** Full window width, `12 px` padding, `panel`, top border, shown when empty.
- **Options:** A (Recommended: Match SwiftUI & Win32) / B (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L27 — Status line contents
- **SwiftUI & Win32:** Left: active status / `dims · time`; Right: interactive `Original ⌄ | Fit | 100%`.
- **GPUI:** Left: `{film} on {paper} · dims · time`; Right: non-interactive `ICC: ... | Fit · N%`.
- **Options:** A (Recommended: Match SwiftUI & Win32) / B (Match + ICC in tooltip/Settings) / C (Keep GPUI).
- **Decision:** **A** (Noah, 2026-11-26).

### L28 — Print caption EXIF fact-popping & `-0.01 em` film tracking
- **SwiftUI:** Never drops portrait EXIF facts (`40 mm`); `-0.01 em` film tracking.
- **Win32:** Pops trailing facts when wider than print; `-0.01 em` film tracking.
- **GPUI:** Pops trailing facts; no tracking.
- **Options:** A (Recommended: Match SwiftUI) / B (Keep Win32 fact-popping).
- **Decision:** **A** (Noah, 2026-11-26).

---

## Batches 3–5 (Areas 5–10), 2026-11-30

Policy (Noah, 2026-11-30): follow the authentic look, SwiftUI first and
Win32 where they agree, fixing the originals' visual bugs; no per-case
approval. Decisions below are under that policy. macOS was checked against
SwiftUI captures; Windows is best effort, for the PC pass.

### L29 — Tray tiles, rings and foot
- **SwiftUI & Win32:** turned section titles, sharp tiles, tilted pencil rings, film-coloured foot with the pencil index, paper lock, ruled Search, Done.
- **GPUI:** rounded tiles, flat accent borders, a plain foot.
- **Decision:** match SwiftUI. The tray hint shows only when it fits whole (SwiftUI clips it mid-word).

### L30 — Long names in the tray and Presets
- **SwiftUI & Win32:** one line ending in "…".
- **GPUI:** `truncate()` clipped without "…" (GPUI 0.2.2 caches the no-wrap measurement).
- **Decision:** `theme_gpui::one_line()` (`overflow_hidden + text_ellipsis + line_clamp(1)`) everywhere a name is cut.

### L31 — Presets pane
- **SwiftUI:** cards with the name, film and an italic-led paper line; the last applied ringed.
- **GPUI:** different spacing, paper line clipped, ring over the name in Light Table.
- **Decision:** match SwiftUI; the ring (Light Table's highlighter) is drawn under the caption. Rename keeps its live "a preset of that name exists" warning.

### L32 — Grid sentence and foot
- **SwiftUI:** "Showing all ⌄" at x 22, the filter word upright over a track rule (pencil when filtered); foot with Size slider 96 wide, knob 9.
- **GPUI:** different type and slider geometry.
- **Decision:** match SwiftUI.

### L33 — Compare
- **SwiftUI:** strip hidden while comparing; "Editing ① the left one" under the pane header, the number in a tilted pencil ring; the original's pane dimmed with "Edit N".
- **GPUI:** strip shown; note above the inspector.
- **Decision:** match SwiftUI.

### L34 — Crop inspector
- **SwiftUI:** `CropInspector` (aspect dots, ruled ratio fields, orientation words, angle slider, Flip TickRow, hints, Cancel ⅓ / Done ⅔ foot).
- **GPUI:** a plain panel.
- **Decision:** match SwiftUI. Its slider columns follow SwiftUI's 132/46; the adjustments inspector keeps its 144.

### L35 — Canvas states
- **SwiftUI & Win32:** DevelopTag with its RunningLine below the print's top; DevelopFailure between the bands with Try Again; the drop target outline; the empty state's heading, tagline and Recent.
- **GPUI:** an "Original" pill, a floating marks badge, a bottom-left error toast, no drop target, a first frame at 0 × 0.
- **Decision:** match SwiftUI; the GPUI-only pill and badge are removed. The failed photo's grey-out is approximated with a `sheet @ 0.88` overlay.

### L36 — Batch popover
- **SwiftUI:** BatchRule 2/1 square, a rule before the failures, all failures in a 160-high scroll view, reasons 3 lines, outlined Cancel/Retry left and Show right.
- **Win32:** the same, but failures capped at 6 + "and N more".
- **Decision:** SwiftUI's look with Win32's cap of 6 (no nested scroll view in a 300-wide popover).

### L37 — Accent is never a text colour
- **GPUI:** the context menu's ✓ and other spots used `accent` for words.
- **Decision:** `label` (the pencil only marks).

### L38 — Settings window
- **SwiftUI & Win32:** 440 wide, height fitted to the page; the 38 title band; tab words at 21 with the pencil; section heads and rules; TickBox at the right; ChoiceRows; serif hints (Classic's in warn); outlined capsules; theme miniatures ringed in the pencil.
- **GPUI:** 520 × 640 resizable, scrolling; sans type, filled check boxes, combo boxes, flat bars.
- **Decision:** match SwiftUI. Choices list under their row (GPUI has no native pop-up menu). Fixed on the way: "Recycle Bin" wording on Windows, Film disabled with no films, "Delete Copies…" for Classic, delete disabled during a batch. Upkeep's Thumbnails and App data sections stay macOS-only (as Win32).

### L39 — Export card
- **SwiftUI & Win32:** native save panels with accessory controls.
- **GPUI:** an in-window card (GPUI's panels take no accessories), fixed black scrim over the whole window, UI-font buttons.
- **Decision:** keep the card, in the alert sheet's dress (r 10, 22/26/20/26, title serif 20 600, pencil under chosen words, outlined Cancel, default button 650 with ↩), over the theme's dimming below the title band. Export LUT suggests `film_direct_scan.cube` when scanning film (Win32).

### L40 — Alerts
- **SwiftUI & Win32:** a custom AlertSheet card.
- **GPUI:** the OS's prompt.
- **Decision (revised 2026-11-30, Noah):** SwiftUI's card on both platforms (`app/src/alert.rs`): it drops from under the title bar, 440 wide, over the theme's dimming; Newsreader 20 600 heading, italic 16 detail, tick boxes, outlined buttons with the default rightmost and ↩. Return is the default, Esc the Cancel one (or the only one); alerts queue one at a time. Asked from Settings, the editing window comes forward. Every system prompt went: Delete, Remove App Data (and Retry), quit while exporting, Resume a batch, About, Lightroom's Delete Sent Copies, and on Windows the errors and notices (Windows' task dialog is gone). Lost: VoiceOver doesn't read it out (GPUI 0.2.2 can't announce); the keys still work.
- Fixed on the way: deleting a preset now asks, as SwiftUI's `deletePreset` does (GPUI deleted at once).

### L41 — Large serif words (optical size)
- **SwiftUI & Win32:** Newsreader's `opsz` follows the size, so the 21 pt tab words are set in a tighter cut.
- **GPUI:** one static 16 pt cut for every size (L5). At 21 pt the tabs came out ~7% wider than SwiftUI's (Settings' "Photographs" 122 pt against 113).
- **Decision:** three more static cuts at `opsz` 21 (`Newsreader-Negs-{500,600,700}-Display.ttf`, fontTools' instancer from `macos/Fonts/Newsreader-Negs.ttf`, families "Newsreader Negs N Display"), taken by upright 500–700 words from 19 pt up: the inspector's and Settings' tabs, the export card's title. Measured after: within 1–2 px of SwiftUI. Small words: see L45.

### L42 — Settings, checked against SwiftUI
- Section rules came out short (a percentage width inside the scroll view): the page is now 440 wide, and the rules run full width as in SwiftUI.
- ⌄ hung below the value: now the inspector's vector caret (`controls::render_caret`), centred on the value.
- Tab words sat 3 pt low (GPUI's taller line): the row's top inset is 5, not SwiftUI's 8.
- Theme names took GPUI's 1.618 line and pushed the second row 8 pt down: now 1.25 of the size.
- The theme hint is the Mac's on the Mac ("… The default." under Darkroom; Plain without the Windows default sentences).
- Upkeep lacked SwiftUI's Thumbnails and App data sections: added (L43).
- The export card's highlighter (Light Table) was painted over the chosen word: it now goes under it, as in Crop.

### L43 — Upkeep: Thumbnails and App data (Noah, 2026-11-30)
- **SwiftUI:** Thumbnails ("1,5 MB *of 1 GB*", Empty Thumbnail Cache) and App data (Remove All App Data and Quit…). **Win32:** neither.
- **GPUI, both platforms:** as SwiftUI. Emptying removes the developed thumbnails and kept develops; those on screen stay until each is developed again (`Thumbs::emptied`). Removal asks (native prompt), stops the helpers, updater and thumbnails without saving the session, window place or preferences, removes the settings and cache folders (`session::remove_app_data`; `%APPDATA%\Negs` and `%LOCALAPPDATA%\Negs` on Windows), offers Retry if something stays, and quits. It waits, with SwiftUI's reason in `label`, while a save, an export or a batch runs. WinSparkle's own registry state on Windows is left.
- Found on the way: switching to a shorter tab never shrank the window (the page took the scroll area's height), and a taller one fitted one event late. The page now keeps its own height and the window is resized as the page is laid out.

### L44 — Context menus (Noah, 2026-11-30)
- **SwiftUI & Win32:** the system's menus. SwiftUI's photograph menu (`LibraryContextMenu`): Edit Photograph (grid), the compare offer; Rating › and Flag › as submenus; the edits ("to 3 Photographs"); Export and Lightroom; Duplicate and Reset Edits; Move to Trash…; Show in Finder. No shortcuts shown. It acts on the photograph clicked, or the selection it's in, and leaves the selection alone (`contextTargets`).
- **GPUI:** a drawn popover: rounded 6, opaque, ratings and flags listed flat with their keys, twice as tall; Win32's Photo menu items (Delete Rejected, Advance After Rating). It selected the frame clicked, and in Photo view every command acted on the **open** photograph: right-click another frame › Move to Trash… asked to trash the open one.
- **Decision (Noah: drawn, matched, with the submenus):** drawn as the Mac's own (`widgets/menu.rs`): 13 pt words in 24 pt rows, 5 above and below, rules 11, rounded 10, the lit row a rounded band inset 5, ticks in a column only when the menu has one, › for submenus, which open beside their row (left at the window's edge). SwiftUI's items and targets on both platforms ("Recycle Bin", "Show in Explorer", and Win32's shortcuts at the right on Windows). Keys as the Mac's menus: ↑ ↓ (skipping rules and dimmed rows), → ← into and out of a submenu, Return or Space, Esc (a submenu first), and type to select: letters typed within a second light the first row they begin. A click outside closes it and goes no further; it closes when the window goes to the back or an alert comes. No tooltips or hovering under it. The stock, filter and preset menus use it too (the preset menu is SwiftUI's: Apply, Rename, Export…, Delete…), and off the Mac the menu bar's menus take the same dress.
- The model's commands take the menu's targets through `Model::set_acting_on` (`context_targets`); Export of another frame is a batch of it.

### L45 — Small words (optical size)
- **SwiftUI:** `opsz` = the size, so 13 pt hints are set in the 13 pt cut, ~8% wider than the 16 pt cut GPUI used for every size below 19. Measured: Output's "Resizes before film simulation, including halation" 549 px in SwiftUI, 507 in GPUI, so GPUI fitted "and" on the first line.
- **Decision:** regular and italic 400 cut at `opsz` 13 and 14.5 (`Newsreader-Negs-[Italic-]400-Small{13,14}.ttf`, families "Newsreader Negs Small 13/14"), taken by regular words under 15.25 pt, the nearer cut by size; every size from 12 to 15 is within ~1.5% of SwiftUI. Measured after: the same line 549 px, wrapping as SwiftUI's.

### Still to check
- Everything on Windows (the PC pass), the menus and alert card included; the Windows build wasn't compiled here (no Windows SDK on the Mac).
