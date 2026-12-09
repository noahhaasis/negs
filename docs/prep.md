# Prep

The Prep tab, camera brightness matching, the scopes and the Apple RAW 9 → 8 →
rawler fallback come from yosoyelchris's fork of Negs (branch `prep-raw-scopes`,
commit `d2a144d`, based on `d3f06c7`). The shared Rust engine accepts the Prep
parameters on every platform; macOS, Windows, Linux and the web expose the
controls. Product spec: ticket 26. Linux implementation and validation:
[Linux port results](linux-prep-port.md).

- **Prep / Lab / Output:** Prep sits immediately before Lab. Tone has Highlights,
  Shadows, Contrast, Lift and Gain; Color has Color Boost and Saturation; Detail
  has Midtone Detail. All eight default to zero. Highlights spans −180…100,
  retaining Sawmill's extended recovery range; the others span −100…100.
- **Negative Highlights** is Negs' own, not the recovered tone table
  (`prep/highlights.rs`): a shoulder in stops over mid grey, applied as one
  gain on all three channels and read per region from a bilateral grid.
  Positive Highlights keeps the table. Specification, sources, the one
  guarantee it proves and the ablation behind each departure from published
  methods: [Negative Highlights](#negative-highlights).
- **Starting brightness:** Prep also has an independent Exposure control and
  **Match camera brightness**, which places the graded brightness against the
  RAW's embedded camera preview while limiting highlight crowding. Settings ›
  *Match new photographs to camera brightness* (on by default in the native
  apps) enables the per-photo switch on new opens. Matching re-solves when the
  selected look changes; manual Prep Exposure is an offset above that solution.
  JPEG/PNG/TIFF use their original pixels as the reference in the native apps.
  See [exposure placement](exposure-placement.md).
- **Default marker:** on macOS 26 each slider's track fills from its default
  (`NSSlider.neutralValue`), so a moved slider shows where it started.
- **New photograph:** on macOS each photo keeps its own edits in a sidecar
  beside it ([format](sidecar-format.md)); a photo without one resets Prep,
  Lab and Post adjustments, white balance, the border, crop, rotation and
  lens corrections, keeping film/paper, Image Size and output colour from
  the previous photo. Windows and Linux: Settings › New photographs. *Keep
  the previous edits* carries adjustments over as earlier versions did;
  *Start fresh* (the default) resets them as above. Relaunching restores the
  current photo's edits, including Prep. Fresh RAW opens are then matched to
  the camera's brightness when that's on.
- **Scopes:** the RGB histogram and waveform share bounded sampling; drag the
  handle below it to resize it (88–420 pt, remembered). The dropdown switches
  to RGB waveform and remembers the choice. Both use the
  developed preview, honour crop/straightening, exclude borders, and update off
  the main thread. The waveform follows quarter-turn rotation and uses bounded
  sampling even for very wide or tall images.
- **RAW on macOS:** test each file against Apple RAW 9, then Apple RAW 8, then rawler.
  Selection uses the filter's supported versions and completed render; no
  camera-model allowlist. Linux and Windows use rawler.
  See [camera results](raw-compatibility-2026-11-01.md).

## Processing and persistence

Prep ports Sawmill's recovered Resolve CameraRawAdjustFilter control math and
guided filter. Input decoding and white balance precede auto/manual exposure,
then Prep exposure and controls, then the film simulation. Prep exposure is
independent of Lab print compensation. The recovered controls operate in a Rec.709 encoded
domain and return signed scene-linear pixels to the input colour space. HDR
and negative values are retained. Neutral settings bypass every conversion.
This is a port of those controls, not a claim of complete Resolve RAW-decoder
or rendering parity.

Preview, Fast export, and Reference export share the same Prep stage. On the
GPU path, Prep with only Exposure set (what Match camera brightness gives) is a
uniform gain folded into the front pass's exposure scale with the camera
exposure: no CPU pass, and the source upload is kept. Its pixels differ from the
CPU multiply by float rounding (grain off: ≤ 1 code on 0.003 % of values; grain
on: a few isolated grain specks; approved 2026-11-04, see
[web Prep port](web-prep-port-plan.md)). Other active Prep invalidates
source-only GPU upload keys; successive edits cannot reuse stale prepared pixels. Reference builds retain the recovered f32 control math
inside the otherwise f64 pipeline. Whole-frame spatial processing runs on CPU
(in parallel) before the GPU film stage. Interactive previews apply it at
preview resolution. The native helper keeps the prepared photograph-size and
interactive frames (`Pipeline::with_prepared_frame`) keyed by everything Prep
reads, bit for bit: the Prep settings, both exposures before it, the input
decoding and the frame size. Lab edits that change none of those (print
exposure, filters, grain, …) skip Prep entirely.

Prep values are saved with the photograph's session and undo history. Film/Lab
presets preserve the photograph's existing Prep, just as they preserve Post.
Film-look LUT export excludes Prep because it is image-specific and spatial.

## Negative Highlights

The recovered Resolve table pinned its curve to 1 at the end of its range
and extended it past that end at its last, very steep slope. A sky that
exposure pushed there turned into a hard-edged white shape with hue shifts
(pixls.us Negs thread, #220 on). Negative values now run Negs' own
operator; zero and positive values still run the table, and Highlights 0
renders bit-identically to before.

The operator is base/detail tone mapping (Durand and Dorsey 2002), which is
also what darktable's tone equaliser does. It works out a gain from each
region's smoothed brightness and multiplies every pixel of the region by
it, so texture inside a region keeps its contrast. Two of its parts are
published methods used as published, and three are Negs' own. Each of the
three fixes a defect the ablation below measures in the published method.

### Sources

| Part | Source |
|---|---|
| Gain from a region's reading, detail kept | Durand and Dorsey 2002; darktable `toneequal.c` |
| Bilateral grid: splat, blur, slice | Chen, Paris and Durand 2007 |
| A curve per grid node, sliced trilinearly | Chen et al. 2016 (bilateral guided upsampling); Gharbi et al. 2017 (HDRNet) |
| Local curves kept monotonic | Common in local tone mapping, e.g. US 9418311 B2 |
| Isotonic regression by pool adjacent violators | Ayer et al. 1955 |
| **Negs:** the shoulder's formula and constants | Standard soft-knee shape; constants chosen below |
| **Negs:** the share blend of a narrow and a wide grid | Not found in the literature checked |
| **Negs:** isotonic regression down each grid column, with a slope floor | Not found in the literature checked |

### Specification

Let `H < 0` be the slider value and `Y` a pixel's linear luminance in the
input space (Rec. 709 weights after conversion to Rec. 709 primaries).

1. **Reading.** `g = max(log2(Y / 0.184), −12)`, in stops over mid grey;
   if `Y ≤ 0`, `g = −12`.
2. **Shoulder.** `a = 0.85 · min(1, −H/180)`. For `u = g − 0`, take
   `S(g) = 0` when `u ≤ 0`, and `S(g) = −a · (u + e^(−u) − 1)` otherwise.
   - The curve `g + S(g)` has a continuous slope.
   - The slope falls monotonically from 1 at mid grey toward `1 − a`.
   - The output has no ceiling: +2/+4/+8 stops come out at
     +1.20/+1.86/+3.04 at −150.
3. **Grid.** The frame's longer edge gets `c = 64 / max(w, h)` cells per
   pixel. Along brightness there are 146 nodes, `r_k = −12 + k/4`. Each
   pixel adds `(g, 1)` to the cell `(⌊(x + ½)c⌋, ⌊(y + ½)c⌋)`, split
   linearly between the two nodes either side of `g` (clamped to
   [−12, 24]). The grid keeps sums `(Σ w·g, Σ w)`.
4. **Narrow and wide grids.** `N` blurs the sums with [1 4 6 4 1]/16 across,
   then down; nothing past the frame is counted. `W` is `N` blurred five
   more times along brightness. Weights are scaled to cells (`× c²`), so a
   preview and an export read the same densities. Overall spread: about
   1.1 cells in space; 0.14 stops in brightness for `N`, 0.58 stops for `W`.
5. **Node change.** At each node, with `λ = 0.01`:
   - Narrow reading: `ĝ_N = (Σ_N w·g + λ r_k) / (n + λ)`, where `n` is the
     node's weight in `N`.
   - Wide reading: `ĝ_W`, the same from `W`, whose weight is `ω`.
   - Share: `σ = smoothstep(0.6, 1.2, n/ω)`, and 0 when `ω = 0`.
   - Change: `δ_k = S(ĝ_N) + σ · (S(ĝ_W) − S(ĝ_N))`.

   A node full of its own pixels (`σ = 1`) takes its region's change. A
   sparse node between regions takes the change at its own brightness.
6. **Rising.** Set the floor `m = ½ (1 − a)` and `z_k = r_k + δ_k − m r_k`.
   Replace `z` by the non-decreasing `ẑ` that minimises
   `Σ_k (n_k + 0.001) (ẑ_k − z_k)²`, computed with pool adjacent
   violators. Then `δ̂_k = ẑ_k + m r_k − r_k`.
7. **Slicing.** Interpolate `δ̂` trilinearly at
   `((x + ½)c − ½, (y + ½)c − ½)`, clamped to the grid, and at `g`'s place
   along brightness. Multiply all three channels by `2^δ̂`.

**Guarantee.** At any one place in the frame, a brighter pixel prints
brighter: the output reading rises at least half as steeply as the
shoulder's flattest part, so with slope `m = ½(1 − a)` (0.146 at −150,
0.075 at −180).

*Proof.* Fix the place. Its four spatial weights `w_j ≥ 0` sum to 1 and do
not depend on `g`. Along brightness, each column `j` holds
`δ̂_j(g) = ẑ_j(g) + m g − g`, where `ẑ_j` interpolates a non-decreasing
sequence linearly. The linear terms interpolate exactly, so the output
reading is `g + Σ w_j δ̂_j(g) = Σ w_j ẑ_j(g) + m g`. This is a sum of
non-decreasing terms plus `m g`, so its slope is at least `m`. A gain on all
three channels moves the luminance reading by exactly `δ̂`. This holds for
`g` in [−12, 24]; outside that range `δ̂` is constant and the slope is 1.
The stored changes are f32, which shifts this by rounding only.

Nothing is proven across places. Halos, bands and ripples are measured
instead, below and in `highlights_eval`.

### Ablation

`cargo test --release -p spektrafilm-core --lib highlights::ablation -- --ignored --nocapture`
prints these tables at −150 (`prep/highlights/ablation.rs`).

**Scenes and metrics.** The scenes are log-luminance rows across a
6000 × 200 frame, all in stops.
- **Halo, band, steps and lines** are each pixel's distance from the
  shoulder at its own reading. That is the right output wherever the base
  is the signal itself: either side of a hard edge, and all along a soft
  one.
- **Ripple** is the output minus its mean over eight cells, on four slow
  sky gradients. **Turns back** is the deepest drop after a rise.
- **Texture kept** is the share of a ±0.25…±1-stop texture's contrast on
  a +4 sky that survives.
- **Least slope at a place** is the flattest stretch of any place's curve,
  from −4 to +12, on four busy skies: a 1-stop step, ±2-stop clouds, noise
  and thin branches. Under 0 means a brighter speck prints darker than a
  dimmer one beside it.

| | halo, steps ≥ 3 st (px > 0.05) | steps of 1–2 st | thin lines | soft edge: band | soft edge: turns back | sky gradient: ripple | sky gradient: turns back | texture kept | least slope at a place |
|---|---|---|---|---|---|---|---|---|---|
| per-pixel curve | 0.000 (0) | 0.000 | 0.000 | 0.000 | 0.0000 | 0.0009 | 0.0000 | 30–31 % | +0.29 |
| guided filter, eps 0.01 | 0.010 (0) | 0.029 | 0.001 | 0.007 | 0.0001 | 0.0043 | 0.0000 | 32–47 % | +0.29 |
| guided filter, eps 0.1 | 0.082 (12) | 0.139 | 0.009 | 0.063 | 0.0005 | 0.0050 | 0.0000 | 42–83 % | +0.30 |
| guided filter, eps 1 | 0.440 (285) | 0.303 | 0.057 | 0.322 | 0.0034 | 0.0050 | 0.0000 | 76–98 % | +0.40 |
| bilateral grid, σr 0.58 st | 0.000 (0) | 0.114 | 0.000 | 0.298 | 0.0117 | 0.0044 | 0.0000 | 48–88 % | −0.43 |
| bilateral grid, σr 1.33 st | 0.023 (0) | 0.235 | 0.000 | 0.473 | 0.0014 | 0.0040 | 0.0000 | 68–87 % | −0.24 |
| bilateral grid, narrow only | 0.000 (0) | 0.000 | 0.000 | 0.035 | 0.0001 | 0.0038 | 0.0000 | 34–44 % | +0.09 |
| + rising, no share | 0.000 (0) | 0.114 | 0.000 | 0.292 | 0.0004 | 0.0044 | 0.0000 | 48–88 % | +0.15 |
| + share, no rising | 0.000 (0) | 0.114 | 0.000 | 0.050 | 0.0004 | 0.0043 | 0.0000 | 48–88 % | −1.14 |
| **Negs: + share + rising** | 0.000 (0) | 0.113 | 0.000 | 0.050 | 0.0004 | 0.0043 | 0.0000 | 48–87 % | +0.15 |

The guided filter is self-guided (He, Sun and Tang 2010), works on the
readings, and has a box matching the grid's spatial spread. That makes it
the kind of mask darktable's tone equaliser and Greycard read their curves
from. The bilateral grid rows are Chen, Paris and Durand's grid with this
shoulder. σr 1.33 stops is Durand and Dorsey's range width (0.4 in log10).

**What the table shows:**
- **Per-pixel curve.** It is right everywhere a pixel is its own region,
  but it keeps under a third of a sky's texture. That flat sky is why the
  operator is local at all.
- **Guided filter.** One `eps` trades halos against texture.
  - Small `eps` behaves like the per-pixel curve.
  - Large `eps` gives a halo of up to 0.44 stops along hard edges.
  - The best compromise, 0.1, still leaves 0.08 stops over 12 px at a
    hard edge (0.10 over 21 px at −180) and an outline round thin
    branches.
  - Its own curves rise by construction (+0.30).
- **The published bilateral grid.** It has no halo at hard edges: pixels
  three stops apart share no node, so this is by construction. It keeps
  48–88 % of texture. It has two defects:
  - **A band along soft edges, 0.30 stops.** A hazy ridge's in-between
    pixels sit in nodes next to the sky's brightness, so they take the
    sky's gain a stop too early: a grey band along the ridge, visible on
    real photographs. A wider range (σr 1.33) makes it worse.
  - **Curves that turn back at a place, slope −0.43.** Just above a
    region's brightness, the region's gain gives way to the shoulder's own
    faster than the scene rises. On a busy sky some brighter specks print
    darker than dimmer ones beside them.
- **Narrow grid only.** It has no band, but it reads every pixel as itself
  and keeps 34–44 % of texture, barely better than the per-pixel curve.
- **The share blend** fixes the band, 0.29 → 0.05, without losing texture:
  a node full of its own pixels reads its region, a sparse one reads
  itself. It does nothing for the turn-back (−1.14).
- **Rising** fixes the turn-back, −0.43 → +0.15, without losing texture,
  but does nothing for the band (0.29).
- **Negs** needs both and costs nothing measured against the published
  grid. Compared with the best guided filter it has no halo at hard edges
  or lines, less band and more texture. It is worse on one column: its
  guaranteed least slope at a place, +0.15, is half the guided filter's
  measured +0.30.

**Steps of one to two stops.** Every local operator here shades these: by
0.11 stops over about 100 px for both grids, 0.14 for the guided filter at
0.1. A brightness step inside the range width is treated as texture, which
keeps its contrast instead of compressing it. That is the same thing that
keeps a cloud's texture.

### Constants

The constants that set the operator's strength and scale are design
choices: the knee, softness, compression, cell count and range width. The
ones Negs added were chosen by measurement. Changing one at a time at −150:

| | halo, steps ≥ 3 st (px > 0.05) | steps of 1–2 st | thin lines | soft edge: band | soft edge: turns back | sky gradient: ripple | sky gradient: turns back | texture kept | least slope at a place |
|---|---|---|---|---|---|---|---|---|---|
| Negs | 0.000 (0) | 0.113 | 0.000 | 0.050 | 0.0004 | 0.0043 | 0.0000 | 48–87 % | +0.15 |
| rising floor 0 | 0.000 (0) | 0.114 | 0.000 | 0.050 | 0.0004 | 0.0043 | 0.0000 | 48–88 % | −0.00 |
| rising floor 0.25 | 0.000 (0) | 0.114 | 0.000 | 0.050 | 0.0004 | 0.0043 | 0.0000 | 48–88 % | +0.07 |
| rising floor 1 | 0.000 (0) | 0.105 | 0.000 | 0.041 | 0.0003 | 0.0068 | 0.0018 | 44–80 % | +0.29 |
| hold 0.0001 | 0.000 (0) | 0.114 | 0.000 | 0.050 | 0.0004 | 0.0043 | 0.0000 | 48–88 % | +0.15 |
| hold 0.01 | 0.000 (0) | 0.109 | 0.000 | 0.050 | 0.0004 | 0.0043 | 0.0000 | 46–85 % | +0.15 |
| range passes 3 | 0.000 (0) | 0.048 | 0.000 | 0.041 | 0.0003 | 0.0041 | 0.0000 | 44–85 % | +0.15 |
| range passes 8 | 0.000 (0) | 0.167 | 0.000 | 0.053 | 0.0005 | 0.0042 | 0.0000 | 52–88 % | +0.15 |
| share 0.4–0.8 | 0.000 (0) | 0.113 | 0.000 | 0.114 | 0.0004 | 0.0043 | 0.0000 | 48–87 % | +0.15 |
| share 0.9–1.8 | 0.000 (0) | 0.113 | 0.000 | 0.044 | 0.0004 | 0.0051 | 0.0000 | 48–87 % | +0.15 |

- **Knee 0, softness 1 stop.** Nothing under mid grey moves, so Highlights
  is not a contrast control. Softness 1 means the slope falls most of the
  way within a stop, with no corner.
- **Compression 0.85.** At full travel the brightest regions keep a slope
  of 0.15, leaving the film's own shoulder some contrast to roll off. This
  sets the slider's strength. At the same value the new −150 is gentler
  than the old table, which also darkened mid grey by about 0.4 stops.
- **64 cells, five range passes.** A region is read over about a
  sixteenth of the long edge (two cells each way). Brightness within about
  half a stop counts as texture; more than that is an edge.
  - The cell count is a scale, like the tone equaliser's smoothing
    diameter, and wasn't tuned.
  - With three range passes, 1–2-stop steps shade less (0.05) but texture
    keeps less (44–85 %). With eight, the reverse (0.17, 52–88 %).
  - It is fixed per frame, so a 1500 px preview and a 6000 px export
    agree to 0.007 stops (`highlights_eval`).
- **Quarter-stop steps.** Each pixel is split between the two nearest
  steps, so finer steps keep a sky's pixels out of the node just under the
  sky. With half-stop steps and no share blend, a real ridge (the dock
  photograph at −180) dipped 0.18 stops below the per-pixel curve. With
  quarter steps and the share blend it dips 0.07. The two weren't measured
  apart, and the step is fixed at compile time, so it isn't in the table.
  This needs 146 nodes per cell.
- **Share 0.6–1.2.** Lower edges, 0.4–0.8, let the band back (0.11).
  Higher edges, 0.9–1.8, ripple sky gradients more (0.005) and turn them
  back by 0.0024 at −180.
- **Prior λ = 0.01, hold 0.001.** A node holding under about 1 % of a
  cell's pixels reads as its own brightness. When pooled, such a node gives
  way to the region beside it.
  - Holding it ten times as firmly (0.01) costs 2–3 points of texture and
    turns sky gradients back by 0.004 at −180.
  - A tenth as firmly (0.0001) measures the same as 0.001.
- **Rising floor ½.**
  - **Floor 0:** curves go flat at a place, a band of brightnesses
    printing as one grey (116 k of 2.7 M sampled points had a slope under
    0.05).
  - **The whole least slope, 1:** pools nearly every place of a smooth
    sky. The pools shift from place to place and turn the sky back by
    0.002 stops every few cells (0.007 at −180), at a cost in texture.
  - **¼ and ½:** neither problem. ½ keeps the larger guaranteed slope.

Also tried and dropped:
- Smoothing the curves in space after pooling: the gradient turn-back
  stayed.
- A smoothness term in brightness.
- Nearest-node splatting: texture fell to 26 %.

### Limits

- **The scenes vary in one direction.** Corners and two-dimensional shapes
  are covered only by the synthetic preview-against-export scene in
  `highlights_eval`, and by eye on six public RAWs (`free_raws`):
  - comparisons of the old and new renders at 3× zoom;
  - brightness profiles along single columns
    (`spektrafilm-cli --example highlights_profile`).
- **At −180 the same ranking holds.** Hard edges and lines get 0. The band
  is 0.056, against the published grid's 0.357. The least slope at a place
  is +0.07, against −0.72.
  - Sky gradients turn back by up to 0.0011 stops (0.08 % luminance) at
    −180. The share blend is the cause: 0.0007 without rising.
  - No constant above removes it.
  - It is far below what can be seen, but a 16-bit export analysed
    numerically would show it.
- **Soft edges turn back by up to 0.0004 stops across places,** at
  rounding level. `highlights_eval` still prints "must be > 0" against
  them.
- **The film simulation is not in the loop.** These are Prep-stage
  measurements. What the print does to a 0.05-stop band depends on the
  film and paper.

## Verification

The implementation includes numerical golden tests, full-frame guided-filter
references, signed/HDR and colour-space checks, default/old-params compatibility,
CPU/GPU output checks, GPU cache transitions, RAW fallback tests, scope geometry
tests and slider/session lifecycle tests. The fork's own validation report, from before the port, lists the checks run
on its build machine: [validation results](prep-validation-2026-11-01.md).

## Open

- **Positive Highlights & luminance norm.** Positive Highlights still runs Resolve's table,
  which pins at +4.5 stops and darkens brighter HDR highlights; negative Highlights still
  reads Rec. 709 `Y`, which under-weights vivid blue skies next to white clouds. Details,
  measurements and options: [Highlights follow-ups](handoff-highlights-followups.md).
- **Web matching.** The web has no JPEG/PNG brightness match yet.
  Linux's native port is implemented, unreleased; see [results](linux-prep-port.md).
- **Highlights centring.** The range is −180…100 (the recovered extended recovery travel), so 0
  sits at 64 % of the track. Options: a piecewise mapping that centres 0, −100…100, or leave it.
- **Clipped RAW highlights.** rawler fades clipped photosites to neutral (no magenta) but
  reconstructs nothing; Apple's decoder has its highlight recovery on. Reconstruction (darktable's
  inpaint-opposed or guided Laplacians) would help negative Highlights on Windows and Linux.
- **macOS tab-switch lag.** Already on main before Prep (Lab → Output ≈ 180 ms, back ≈ 305 ms; → Prep
  110–170 ms). Keeping the tabs alive switches in 45–60 ms but makes a slider drag cost ≈ 50 %
  more main-thread time.
- **Apple RAW 9.** No RAW decodes with RAW 9 on macOS 26.5; it seems to arrive with macOS 27.
  The RAW 9 → 8 → rawler fallback needs testing there, and a real launch on macOS 14/15.
- **GPU Prep.** The recovered controls as a GPU pass, measured and parked on the
  `feature/prep-gpu` branch: Prep drags about 200 ms faster at 24 MP, rounding-level
  differences in preview and Fast export.
