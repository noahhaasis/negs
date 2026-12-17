# Dodge & Burn

Parts of the print given more or less light, as under an enlarger with a card or your hands. Step 3 of r33
(`docs/handoff-dodge-burn-step3.md`). Retouch's second tool, beside Heal; GPUI app only so far.

Code: `crates/spektrafilm-math/src/light_mask.rs` (the shapes and how much each pixel is covered),
`crates/spektrafilm-core/src/dodge_burn.rs` (adjustments, and the light they give), `Pipeline::light_mask` (the one place
that says where it acts). App: `crates/negs-app/src/dodge_burn.rs`, `model/dodge_burn.rs`, `app/src/dodge_burn_view.rs`.
Tests: `crates/spektrafilm-core/tests/dodge_burn.rs`, `dodging_and_burning_reach_every_render` in the helper.

## An adjustment

```json
{"stops": 0.5, "on": true, "acts": "print",
 "shape": {"kind": "brush", "strokes": [{"points": [[0.2, 0.3], [0.6, 0.5]], "radius": 0.06, "softness": 0.85}]}}
```

| Key | What |
|---|---|
| `stops` | More light on the paper: burning above 0, dodging below, −2 to 2. |
| `on` | Off changes nothing; the list's tick. |
| `acts` | `print`. A later version may act on something else; this one leaves those alone. |
| `shape` | `brush`: `strokes`, each `points` (at most 2000), `radius` (a fraction of the long side, up to 0.25), `softness` 0–1 and `erase`. Strokes in one adjustment don't build up: the strongest wins, and a rubbing-out stroke multiplies by (1 − its cover). `gradient`: `full` (full strength from this line) and `none` (nothing from this one), smoothstep between. `ellipse`: `centre`, `radii` (long-side fractions), `angle` (degrees, clockwise), `softness`, `outside`. |

Points are fractions of the unrotated, uncropped photograph, like `crop` and the repairs, so adjustments turn and crop with
it. Overlapping adjustments add their stops. Unknown keys are kept by the app.

## Where it happens

**On the print's exposure.** Each pixel's light on the paper is multiplied by 2^stops before the preflash is added and
before the enlarger's diffusion filter: a card covers the negative's image, not the fogging flash. At full strength,
with no preflash, a burn equals printing the whole photograph that much longer (to the last bit, CPU and GPU).

**No paper** (a film scan, a slide, a lab scan): the scan's linear light changes by the same stops, before glare and
encoding (a lab scan before its clamp). The pane says so in one line.

The mask is worked out per pixel from the whole photograph's coordinates, so tiles, drag frames, thumbnails and exports
agree. Auto exposure, the lab scanner's meter and the tone graph never see it. The film side stays cached on the GPU: a
stroke redraws only the print. No adjustments: nothing changes by a bit (all 496 golden renders).

The helper's `render`, `thumbnail` and `export_tiled` take `dodge_burn`, a list; the command line `--dodge-burn FILE`.
CUDA hands a chain with a mask to the per-stage path for now (`TODO(cuda)`).

## In the app

Retouch › Dodge & Burn (B; H is Heal). The pane: **Tool** (Light: Dodge, Burn; Shape: Brush, Gradient, Ellipse), the
chosen adjustment's sliders (strength, and the brush's size and softness or the oval's softness and Outside the oval),
**This print** (Lab's Print exposure, the list with on/off, name, shape and ×, and Show mask).

- A new adjustment is half a stop, burning or dodging as last chosen. Painting with a brush adjustment chosen adds to it;
  N starts another. ⌥ (Alt) rubs out of the chosen one.
- A gradient is dragged from full strength to nothing; its solid and dashed lines drag. An oval is dragged out from its
  middle; drag inside to move it, its edge to stretch it, the knob above to turn it.
- Keys: B, D (dodge/burn), `,` `.` and ⌥-scroll (size), `<` `>` (softness), M (mask), N, Delete, arrows (nudge, ⇧ ten),
  Space (move the photograph), `\` (without the retouching), Return and Esc (keep the work and put the tool down).
- Each stroke, drag or change is one undo step. The header's Reset clears repairs and adjustments together.
- Saved beside `repairs` as `dodgeBurn` ([sidecar-format.md](sidecar-format.md)). Never in a preset; Copy Edits
  Choosing… has a tick box for it, off unless chosen.

## Known limits

- Keep to edges (a brush that stops at an edge) is the next step.
- Pen pressure isn't read.
- Web and Android don’t show it yet.
