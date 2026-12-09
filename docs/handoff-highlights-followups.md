# Handoff: Prep Highlights follow-ups (positive Highlights, luminance norm, known limits)

Prepared 2026-12-09 when merging `highlight-recovery` onto `main`.

Negative Highlights (`highlights < 0`) now runs Negs' bilateral-grid shoulder in linear light (`crates/spektrafilm-core/src/prep/highlights.rs`, spec and ablation in `docs/prep.md`). Zero is bit-identical to before, and positive Highlights (`highlights > 0`) was deliberately left on Resolve's recovered tone table so existing sidecars stay unchanged.

This handoff records the bugs fixed on merge, the open design decisions still to settle, and the concrete numbers measured on the current code.

## Fixed before merge

- **Extreme HDR `CEILING` clamp (`highlights.rs`, `add_row`).** `CEILING` is `+24.0` stops and `bin(r)` clamped indices to `[FLOOR, CEILING]`, but `add_row` previously accumulated the unclamped reading `r` into `cells[i][0]`. Any finite pixel above `+24` stops (e.g. EXR speculars) pushed bin 144's shoulder output far below `node_reading(144)`, causing PAVA (`rising`) to pool downward into lower highlight bins. Finite readings are now clamped to `[FLOOR, CEILING]` in `add_row` while preserving non-finite error detection. Covered by `readings_over_ceiling_do_not_corrupt_lower_highlights`.
- **Tiled Prep negative-only coverage (`prep.rs`).** `tiled_prep_is_bit_identical_to_whole_frame_prepare` now covers both negative Highlights alone (`recovered: None`) and combined Prep controls (`recovered: Some`).

## Open bug / decision 1: Positive Highlights (`highlights > 0`)

Positive Highlights still runs Resolve's recovered `tone_lut` + Rec. 709 guided filter (`crates/spektrafilm-core/src/prep.rs`, `tone_lut` / `tone_sample` / `core`). Leaving it there has two problems:

1. **Bug: Positive Highlights *darkens* bright HDR highlights above `+4.5` stops.**
   `tone_lut` pins `lut[1023] = 1.0` (Rec. 709 `2.0` ≈ linear `4.21` ≈ `+4.5` stops over mid grey `0.184`) and `tone_sample` extrapolates past `x = 1.0` at the flat slope `(lut[1.0] - lut[0.875]) / 0.125` (`0.422` at `+40`, `0.144` at `+100`). Pushing the slider right therefore compresses bright skies and speculars:

   | Input (stops over mid grey) | `H = +40` out (delta) | `H = +100` out (delta) |
   |---|---|---|
   | `−2.0` | `−1.92` (`+0.08`) | `−1.73` (`+0.27`) |
   | `−1.0` | `−0.86` (`+0.14`) | `−0.56` (`+0.44`) |
   | `0.0` (mid grey) | `+0.22` (`+0.22`) | `+0.64` (`+0.64`) |
   | `+2.0` | `+2.39` (`+0.39`) | `+2.91` (`+0.91`) |
   | `+4.5` | `+4.51` (`+0.01`) | `+4.51` (`+0.01`) |
   | `+5.0` | `+4.73` (**`−0.27`**) | `+4.59` (**`−0.41`**) |
   | `+6.0` | `+5.23` (**`−0.77`**) | `+4.78` (**`−1.22`**) |
   | `+8.0` | `+6.45` (**`−1.55`**) | `+5.31` (**`−2.69`**) |

2. **Asymmetry / engine seam across `0`.**
   - **`H < 0`:** linear-light bilateral grid, strictly `0` change at and below mid grey, hue-preserving uniform RGB gain, zero hard-edge halos, no Rec. 709 OETF round-trip.
   - **`H > 0`:** Rec. 709 guided filter, lifts midtones and shadows (`+0.64` stops at mid grey at `+100`), scales chroma by `ratio = mapped / base` (Rec. 709 saturation boost), and introduces guided-filter halos.

### Options to decide

- **Option A — Move positive Highlights onto the bilateral grid (`highlights.rs`).**
  Use a bounded lift above mid grey, e.g. `S(g) = +b · (1 − e^(−u / s))` (or a smooth ramp that saturates at `+b` stops for large `u`), where `b` scales with `H / 100`:
  - Strictly `0` below mid grey (matches `H < 0`, no shadow/midtone shift).
  - Strictly monotonic with slope `>= 1` everywhere (never darkens HDR highlights above `+4.5` stops, and bounded lift prevents exploding `+8`-stop speculars).
  - Removes the zero seam, Rec. 709 round-trip, chroma distortion, and guided-filter halos.
  - Check PAVA's `RISE_FLOOR` / `least_slope` for `H > 0`: the shoulder's least slope is `1.0`, so `keep = 0.5 * 1.0 = 0.5` (or verify against the ablation suite in `prep/highlights/ablation.rs` that positive values don't pool smooth gradients or band soft edges).
  - **Trade-off:** changes rendered output for existing sidecars with `highlights > 0`.
- **Option B — Keep Resolve's table for `H > 0` permanently.**
  Preserves existing `+H` sidecars bit-for-bit, accepting the `+4.5`-stop darkening bug and the zero seam.

## Open decision 2: Luminance reading on vivid blue skies (Rec. 709 `Y` vs. power norm)

`highlights::reading` currently measures scene brightness with Rec. 709 luminance `Y = 0.2126 R + 0.7152 G + 0.0722 B` (`highlights.rs`, `luminance_weights` / `reading`). Because blue carries only 7 % weight in `Y`, a vivid blue sky has a much lower reading than white clouds beside it: pulling Highlights negative darkens the white clouds heavily while barely moving the blue sky, so clouds can drop dimmer and murkier than the sky behind them.

- **Candidate fix (prototyped during review):** darktable's power norm `(R³ + G³ + B³) / (R² + G² + B²)` (with `max(0)` per channel to stay safe on signed/out-of-gamut pixels, and `FLOOR` when the denominator is zero).
  - **Monotonicity proof still holds:** the power norm is homogeneous of degree 1 (`f(kR, kG, kB) = k · f(R, G, B)` for `k > 0`), so a uniform RGB gain `2^δ̂` still shifts the reading by exactly `δ̂`.
  - **Colour-space invariance requirement:** unlike linear `Y`, the power norm is non-linear in RGB, so it **must** be evaluated after `mat3_vec_f64(&to709, rgb)` (in Rec. 709 primaries) rather than via dot-product weights in the input space, otherwise `preparation_agrees_across_d50_d65_and_wide_gamut_inputs` (`tests/prep.rs`) will diverge across sRGB / ProPhoto / P3 / ACES / DWG.
  - **What to check before adopting:**
    1. Does `mat3_vec_f64` per pixel affect 24 MP timing (`examples/highlights_timing.rs`)? (`same_space` fast path skips the matrix for sRGB.)
    2. Re-check skin tones, sunsets, neon/red highlights, and vivid blue sky + white clouds through actual film stocks (e.g. Portra 400, Ektar 100, E100) — power norm pulls saturated red/blue highlights down more aggressively than `Y`, which is great for blue skies but should be checked on warm sunlit skin and golden-hour scenes.
    3. Update `docs/prep.md` ("Specification" step 1) if adopted.

## Known trade-offs & limits (already documented in `docs/prep.md`)

- **1–2-stop step shading (~0.11 stops over ~100 px):** inherent to treating brightness differences within the ~0.58-stop range width as local texture (e.g. a light cream building ~1.1 stops darker than an overcast sky). Decreasing `RANGE_PASSES` reduces it (`3` passes → `0.048` stops) at a slight cost to cloud texture (`44–85 %` vs `48–87 %`).
- **Single spatial scale:** compared against multi-scale Local Laplacian during review, the bilateral grid keeps slightly less large-scale cloud puff separation at extreme `-180`, while avoiding Local Laplacian's bright halos around dark poles/windows and costing ~10× less CPU and ~100× less RAM (~6.4 MB constant grid regardless of MP).
- **Sub-visible numerical turn-backs:** sky gradients can turn back by up to `0.0011` stops at `-180` (from the share blend), and soft edges by up to `0.0004` stops across pixels (at rounding level; `highlights_eval` prints `"must be > 0"` against them).
- **Clipped RAW highlights on Windows / Linux:** `rawler` fades clipped photosites to neutral without channel reconstruction, whereas Apple RAW reconstructs clipped highlights. Adding highlight reconstruction (e.g. inpaint-opposed or guided Laplacians) remains tracked in `docs/prep.md` (`Open`).
- **Highlights slider centring (`-180..100`):** `0` sits at 64 % of the track; left as-is for now (`docs/prep.md`, `Open`).
