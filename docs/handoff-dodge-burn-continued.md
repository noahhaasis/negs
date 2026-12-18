# Handoff: dodge & burn, after step 3

Written 18 December 2026. Step 3 of r33 (dodge & burn, engine and GPUI app) is built on branch **`dodge-burn`**
(worktree `.claude/worktrees/dodge-burn`), branched from local main `fe2361a4`. **Not merged, not pushed, not seen
on screen.** Noah hasn't reviewed it yet.

Read first: `docs/dodge-burn.md` (what it is and how it works, on this branch), then `docs/handoff-heal-dodge-burn-build.md`
and `docs/handoff-dodge-burn-step3.md` (untracked, in the main checkout's `docs/`: Noah's decisions and the plan).

| Commit | What |
|---|---|
| `4df32434` | Engine: masks on the print's exposure, or a scan's light; helper, CLI, library sidecar |
| `a990b63d` | Engine test fixes |
| `ed55333f` | GPUI app: Retouch › Dodge & Burn, bench tour, docs |

## Waiting on Noah

1. **Print or scene.** Noah said burning acts on the print, "maybe we'll change that if it doesn't work out". The
   early look is a private page: <https://claude.ai/artifact/LfL1eGVAPDx8VMb8CGGuks> (the sensor-dust sunset, Portra 400
   on Portra Endura and HP5+ on Multigrade grade 2, burned on the print, with a mock-up of burning the scene instead). Ask him for a
   verdict. If it changes to the scene, only `Pipeline::light_mask` and the stages it feeds change; old sidecars say
   `"acts": "print"` and must keep printing as they did.
2. **The on-screen check.** Nothing of the interface has been seen. Ask before starting the app: Stage Manager is on,
   and a window brought to the front takes Noah's typing. Then:

   ```sh
   cargo build --release --manifest-path app/Cargo.toml
   SPEKTRAFILM_ROOT=$PWD NEGS_BENCH_TOUR=burn app/tools/run_mac.sh app/target/release/Negs <folder of copies> <scratch dir> none <shots dir> 300
   ```

   The script gives the app its own profile (`<scratch dir>/profile`) and captures each named shot. **Set
   `SPEKTRAFILM_ROOT` to the worktree:** the script defaults to the main checkout, whose helper knows nothing of
   `dodge_burn` and would quietly render without it.

   The tour paints, adds a stroke, rubs out, dodges, shows the mask, draws a gradient and an oval, nudges, holds `\`,
   deletes, switches H/B, goes through every theme, and writes notes of the adjustments after each step. Use a copy of
   `~/Downloads/sensor-dust/sunset_DSC1595.ARW` (CC BY-SA, BrafMeToo). Look especially at:
   - the mask's tint (`dodge_burn_view::mask_picture`): straight alpha into `bgra_to_render_image`; if GPUI wants
     premultiplied it comes out wrong;
   - the labels on the photograph (non-chosen adjustments, at their first point; a click chooses);
   - the gradient's two lines, the oval's edge, inner fade line and knob, and the cursors over each grip;
   - the brush ring (outer = radius, dashed inner = where the fade starts; dashed outer while ⌥ is held);
   - the pane against the prototype (`design/proposals/r33-src/ui.js`: `handBody`, `SL`, `TIP`, `how`, `list`).
3. **Merging.** When Noah says so: merge into local main from this worktree (the main checkout may be on another
   session's branch), merge commit dated main's tip + 1 minute, nothing on main dated 08:00–16:00 Berlin except Fridays.
   Don't push without his word.

## Choices I made that Noah hasn't seen

Ask about these with the screenshots; each is small to change.

- An oval is dragged out **from its middle**. Drag inside moves it, its edge stretches that axis, the knob turns it.
- A gradient's solid line (full) and dashed line (nothing) each drag on their own; a dotted line joins their points.
- Show mask tints **burning in the theme's accent, dodging blue**, at most 60%: the chosen adjustment alone, or
  all of them when none is chosen.
- The strength slider is titled Burn, Dodge, or "Strength" at 0 (the prototype says "Exposure", which clashes with
  Prep's). Typing a plain number keeps the side; a minus dodges.
- The softness slider, with a brush adjustment chosen, sets the brush for the next strokes; strokes made keep theirs.
  With an oval chosen it is the oval's.
- Rubbing out needs a chosen brush adjustment; ⌥-painting with none does nothing.
- A first adjustment burns. Side, shape and next strength are remembered while the app runs; brush size and softness
  are saved (`burnRadius`, `burnSoftness` in settings). Heal or Dodge & Burn stays as last chosen until quit.
- No menu items for Dodge & Burn; B and the word at the top of the pane only.
- Copy Edits Choosing…'s tick box comes from `EditGroup::ALL`. It's off by default and also off for anyone whose saved
  choice predates it.

## Not tested

- Anything on screen, and the feel by hand.
- CUDA: a chain with a mask falls back to the per-stage path (`TODO(cuda)` in `cuda_backend.rs`); no NVIDIA GPU here.
- Windows and Linux builds. On many Linux desktops Alt-drag moves the window, so ⌥-painting and Alt-scroll may never
  reach the app: give another way to rub out there (a word in the pane, or a key held).
- German keyboard: keys go by the character typed (`<` `>` `,` `.`), reasoned through, not tried.
- A sidecar near 1 MB: strokes are thinned as Heal's are, and limits are 200 adjustments, 500 strokes each, 2000
  points a stroke, but nothing checks the file's size.
- Keyboard stops cover the first 71 rows of the list only (`Stop::Retouch` is a `u8`).
- Pen pressure isn't read (none in our GPUI).

## Step 4: keep to edges

Noah wants it as the next step. **Show no switch until it works.** Read "Keep to edges" in the build handoff first:
measurements, how darktable, ART, RawTherapee and vkdt do it, and the recommendation.

The recommendation, in this code's terms:

- **Per adjustment**, a key such as `"edges": true` beside `stops`. The app keeps unknown keys already
  (`Adjustment::other`); the engine's `UncheckedAdjustment` ignores them, so add it as a field there, with a default.
- **Guide:** the photograph before Prep, in stops (log), so changing film, paper or sliders never moves a mask.
- **Method:** first limit the stroke's cover to tones like those under its core (`r33-src/edge.js`), then a guided
  filter. Coefficients from one **fixed 1024 px map** of the guide, applied at any size with the full-size guide:
  sizes and tiles agree (99% of pixels within 0.001 at 600–2400 px against 4800 px, 0.47 s at 4800 px in JavaScript).
- **Where:** today the mask is pure geometry, `light_mask::Shape::coverage(&Grid)`, per pixel from full-photo
  coordinates. Edges need the image: compute the coefficients once per photograph and adjustment set (cache keyed on
  the source generation and the adjustments, as Heal's `PreparedKey` is), and hand them to `Pipeline::light_mask`, which
  stays the one place that decides. The GPU path takes the finished mask (`FilmChainParams::light_mask`), so it needs
  nothing new unless the filter moves to the GPU.
- **Test:** CPU vs GPU, sizes and tiles agree, and the hard cases the build handoff lists (fine branches, noisy skies,
  firm brushes). Golden must stay byte-identical with no adjustments.
- In the app: the tick box goes under the brush's sliders; the mask tint (M) is the way to see it works.

## Later

- **Step 5**, repairs that move with lens correction (Heal's; build handoff).
- **Web and Android** have no Dodge & Burn. The library keeps `dodgeBurn` in the sidecar, so their edits don't lose it
  only where they go through `negs-library`: check before saying so.
- **CUDA** support for the mask in the resident chain.

## Where things are

- Shapes and cover: `crates/spektrafilm-math/src/light_mask.rs`.
- Engine: `crates/spektrafilm-core/src/dodge_burn.rs`; `Pipeline::{with_dodge_burn, prints, light_mask}` in
  `pipeline.rs`; applied in `stages/printing.rs` (`expose_calibrated`, before preflash and diffusion),
  `stages/scanning.rs` (`multiply_light`), `lab_scan/mod.rs`; GPU in `print_spectral.wgsl` (binding 7) and
  `light_mask.wgsl`, `wgpu_backend.rs` (`has_light`, `build_scan_light_state`). The film-side cache lists it as
  print side (`film_side_signature`).
- Helper and CLI: `dodge_burn` in `render`, `thumbnail`, `export_tiled` (`spektrafilm-native`); `--dodge-burn FILE`.
- Library: `EditState.dodge_burn`, key `dodgeBurn`, `EditGroup::DodgeBurn` (`negs-library/src/edits.rs`); thumbnail digest.
- App model: `crates/negs-app/src/dodge_burn.rs` (the type, limits, `label`, `prints`), `model/dodge_burn.rs` (the
  tool), `model/retouch.rs` (`RetouchTab`, `remove_all_retouching`, `\`). Every render route goes through
  `EditState::add_retouching`.
- App view: `app/src/dodge_burn_view.rs`; `retouch_view.rs` routes to it and shares `Lie`, `outline`, `stroke`; the
  pane's Print exposure is Lab's own row (`inspector::print_exposure_row`); B is `BurnTool` in `main.rs`.
- Tests: `crates/spektrafilm-core/tests/dodge_burn.rs`, the helper's `dodging_and_burning_reach_every_render`,
  `dodging_and_burning_paints_one_step_at_a_time` (lifecycle), unit tests in each new file.

Last runs (18 December): golden 496 renders identical with no adjustments; engine workspace green; shared model 346
passed, 2 ignored (`SPEKTRAFILM_ROOT=<worktree>`); app 159.

## Traps

- A worktree's seeded `target/release/spektrafilm-native` can be older than Heal: lifecycle tests then wait forever
  (`can_heal` is false). `cargo build --release -p spektrafilm-native` first.
- In `app/src/bench.rs`, `Step::Down`/`Step::Up` (keys) and `Pointer::Down`/`Pointer::Up` share names: don't import
  the pointer's variants bare.
- B&W tests need a negative film: `kodak_trix` is a reversal stock and prints a negative. Use `ilford_hp5_plus`.
- The CLI needs `--data-dir <worktree>/data` outside the repository root.

## Rules

Worktree and branch from **local** main; never work in the main checkout. Any app you start needs its own
`NEGS_PROFILE_DIR`. Copies of photographs only; `~/Downloads/negative-scan-test` has an unknown licence, so never publish
it. Commit on the branch; don't merge or push without Noah's word. Show it, say what you didn't test, and stop before
the next step.
