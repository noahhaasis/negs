# Handoff: Prep Highlights follow-ups (positive Highlights, luminance norm, known limits)

Prepared 2026-12-09 when merging `highlight-recovery` onto `main`. Updated 2026-12-09 after resolving both open decisions below.

Both negative and positive Highlights (`highlights != 0`) now run Negs' bilateral-grid operator in linear light (`crates/spektrafilm-core/src/prep/highlights.rs`, spec and ablation in `docs/prep.md`), reading brightness with darktable's Rec. 709 RGB power norm. Zero remains bit-identical to before.

This handoff records the bugs fixed on merge, how both open design decisions were settled, and the concrete numbers measured on the current code.

## Fixed before merge

- **Extreme HDR `CEILING` clamp (`highlights.rs`, `add_row`).** `CEILING` is `+24.0` stops and `bin(r)` clamped indices to `[FLOOR, CEILING]`, but `add_row` previously accumulated the unclamped reading `r` into `cells[i][0]`. Any finite pixel above `+24` stops (e.g. EXR speculars) pushed bin 144's shoulder output far below `node_reading(144)`, causing PAVA (`rising`) to pool downward into lower highlight bins. Finite readings are now clamped to `[FLOOR, CEILING]` in `add_row` while preserving non-finite error detection. Covered by `readings_over_ceiling_do_not_corrupt_lower_highlights`.
- **Tiled Prep negative-only coverage (`prep.rs`).** `tiled_prep_is_bit_identical_to_whole_frame_prepare` now covers both negative Highlights alone (`recovered: None`) and combined Prep controls (`recovered: Some`).

## Decision 1 (Resolved): Positive Highlights (`highlights > 0`)

**Resolution:** Adopted **Option A** — positive Highlights now runs on the bilateral grid (`highlights.rs`, `Shoulder::Lift`) and `prep::recovered` passes `highlights: 0.0` to Resolve's tone table.

- **Curve:** C¹-smooth bounded lift above mid grey (`KNEE = 0.0`, `SOFTNESS = 1.0`, `MAX_LIFT = 1.5` stops at `+100`):
  `S(g) = +b · (1 − (1 + u/s) · e^(−u/s))` for `u > 0`, `0` for `u ≤ 0`, where `b = 1.5 · min(1, H / 100)`.
  - `S(0) = S'(0) = 0`: no midtone/shadow shift and no corner at mid grey.
  - Slope `1 + b·(u/s²)·e^(−u/s)` stays in `[1, 1 + b/(e·s)]` (`[1, 1.552]` at `+100`) and returns to `1` for bright speculars — never darkens HDR highlights above `+4.5` stops and never explodes extreme speculars.
  - Matches Resolve's `+2.0`-stop lift (`+0.36` vs `+0.39` at `+40`; `+0.89` vs `+0.91` at `+100`) without midtone shift or `+4.5`-stop turnover:
    `−2→−2.00`, `0→0.00`, `+1→+1.40`, `+2→+2.89`, `+3→+4.20`, `+4→+5.36`, `+5→+6.44`, `+6→+7.47`, `+8→+9.50` at `+100`.
- **Ablation & `highlights_eval` at `+100`:** `0.000` hard-edge halo (`0` px > 0.05), `0.065` 1–2-stop step shading, `0.000` thin lines, `0.029` soft-edge band (down from `0.222` without share blend), `0.0000` soft-edge / sky-gradient turn-back, `102–109 %` texture kept (vs `111–112 %` per-pixel), `+0.61` least slope at a place (`RISE_FLOOR * 1.0 = 0.50` proven floor), `0.002` worst preview-vs-export difference.
- **Zero seam removed:** Highlights alone (`H < 0` or `H > 0`) now stays entirely in linear light with hue-preserving uniform RGB gain, skipping the Rec. 709 encode / guided-filter / decode round-trip.

Previously, leaving `H > 0` on Resolve's recovered `tone_lut` had two problems:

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

## Decision 2 (Resolved): Luminance reading on vivid blue skies (Rec. 709 `Y` vs. power norm)

**Resolution:** Adopted **darktable's Rec. 709 RGB power norm** `(r³ + g³ + b³) / (r² + g² + b²)` (`highlights::Reader`) evaluated in Rec. 709 primaries (with `max(0)` per channel, `same_space` fast path skipping `mat3_vec_f64` for sRGB, and exponent rescaling by `max(r, g, b)` for extreme `f64` values).

- **24 MP timing (`examples/highlights_timing.rs`):**
  Power norm alone adds ~8–9 ms to a single 24 MP reading pass (sRGB 31→39 ms, ProPhoto RGB 26→35 ms). By reusing the pass-1 `readings` slice in pass 2 of `prep::apply_linear` instead of dropping and recomputing it, total 24 MP runtime **improved** over the prior `Y` implementation:
  - `H = −150` (`sRGB`): **110–123 ms → 85 ms** median (83 ms best)
  - `H = −150` (`ProPhoto RGB`): **212 ms → 107 ms** median (89 ms best)
  - `H = +100` (`sRGB`): **96 ms** median (85 ms best)
- **Film-stock checks (`Portra 400 + Endura`, `Ektar 100 + Endura`, `Ektachrome E100`, `H = −150`):**
  - **Vivid blue sky `[0.18, 0.45, 1.35]` beside white cloud `[1.20, 1.20, 1.20]`:** Rec. 709 `Y` read the sky 1.44 stops dimmer than the cloud, dropping the printed cloud/sky luminance ratio to `1.33×` (Portra) / `1.26×` (Ektar) with sky blue brighter than the cloud. Power norm reads the sky alongside the cloud (`+2.76` vs `+2.71` stops), raising the ratio to `2.67×` (Portra) / `2.07×` (Ektar) / `2.82×` (E100) with `+0.3°` to `+2.4°` hue drift.
  - **Warm & bright sunlit skin:** only `−0.04` display luminance difference and `≤ 0.4°` hue shift across all three stocks.
  - **Golden-hour sunsets & red neon highlights:** recovers blown red channels cleanly instead of leaving them pale yellow/salmon.
  - **Trade-off noted:** mid-tone saturated primaries whose peak channel is ~2 stops above mid grey (`[0.70, 0.04, 0.04]` red or `[0.04, 0.12, 0.90]` blue) now move with Highlights because their dominant emulsion layer is ~2 stops above mid grey.
- **Invariants & docs:** `preparation_agrees_across_d50_d65_and_wide_gamut_inputs` passes for combined controls, `H = −150`, and `H = +100` across sRGB / ProPhoto RGB / Display P3 / ACES2065-1 / DaVinci Wide Gamut; `docs/prep.md` updated.

## Known trade-offs & limits (already documented in `docs/prep.md`)

- **1–2-stop step shading (~0.11 stops over ~100 px):** inherent to treating brightness differences within the ~0.58-stop range width as local texture (e.g. a light cream building ~1.1 stops darker than an overcast sky). Decreasing `RANGE_PASSES` reduces it (`3` passes → `0.048` stops) at a slight cost to cloud texture (`44–85 %` vs `48–87 %`).
- **Single spatial scale:** compared against multi-scale Local Laplacian during review, the bilateral grid keeps slightly less large-scale cloud puff separation at extreme `-180`, while avoiding Local Laplacian's bright halos around dark poles/windows and costing ~10× less CPU and ~100× less RAM (~6.4 MB constant grid regardless of MP).
- **Sub-visible numerical turn-backs:** sky gradients can turn back by up to `0.0011` stops at `-180` (from the share blend), and soft edges by up to `0.0004` stops across pixels (at rounding level; `highlights_eval` prints `"must be > 0"` against them).
- **Clipped RAW highlights on Windows / Linux:** `rawler` fades clipped photosites to neutral without channel reconstruction, whereas Apple RAW reconstructs clipped highlights. Adding highlight reconstruction (e.g. inpaint-opposed or guided Laplacians) remains tracked in `docs/prep.md` (`Open`).
- **Highlights slider centring (`-180..100`):** `0` sits at 64 % of the track; left as-is for now (`docs/prep.md`, `Open`).
