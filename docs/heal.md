# Heal

Dust, hairs and small distractions covered with a clean patch from elsewhere in the photograph. Ticket 32, and
`docs/handoff-heal-dodge-burn-build.md`. This is the engine; the app's Retouch tab comes next.

Code: `crates/spektrafilm-core/src/heal.rs` (the repair) and `heal/search.rs` (where it copies from). Tests:
`tests/heal.rs` and `repairs_reach_every_render_and_leave_the_photograph_alone` in the helper.

## A repair

```json
{"points": [[0.435, 0.102]], "radius": 0.006, "source": [0.03, 0.001]}
```

| Key | What |
|---|---|
| `points` | The brush's path, as fractions of the unrotated photograph's width and height from the top left, like `crop`. One point is a spot. May run past the edge (−0.5 to 1.5), at most 2000. Thin a stroke out before saving it. |
| `radius` | The brush's radius as a fraction of the long side, up to 0.1. |
| `source` | From the repair to its source, as fractions of the width and height. Chosen once, then kept. |

Repairs apply in order: a later one may copy from, or lie over, an earlier one. Unknown keys are ignored, so the app can keep
more beside them (whether lens correction was on, for one). Values out of range are refused when read.

## Where it happens

On the decoded photograph at its full size, in linear light, before anything else reads it. Everything after that is made
from the repaired pixels, so the preview, the drag frame, the export and the tiled export can't disagree. Two reads are smaller than the photograph
and are healed at their own size: Android's capped preview and a thumbnail's reduced decode.

For a real negative that is after its flat field and before its density is read.

These read the photograph **without** its repairs: auto exposure and the lab scanner's meter, a negative's base and Auto,
Match camera brightness, the tone graph's histogram, and the original view.

No repairs: the step is skipped and nothing changes by a bit (checked with all 496 golden renders).

## How it works

- **Whole pixels** are copied, so the patch keeps its noise.
- **The light is matched by ratio**, per channel in ProPhoto's primaries, where no real colour is negative (a deep blue
  sky's red is, in linear sRGB).
- The ratio is measured in a band around the brush, as means over cells a quarter of the radius wide. Inside, it is a plane
  fitted to the nearby band. That keeps a gradient a gradient, needs no solver that has to settle, and costs the same for any
  brush size.
- **Cells that disagree with the rest are left out** (reweighted over the brush's whole width). This is what stops a roof
  from smearing into a patch of sky.
- The patch fades out over 12% of the radius outside the brush.
- **The source** is the nearby place whose band fits best once the light is matched, with nothing standing out inside it. The
  search covers 48 directions and 8 distances in a reduced view, then lines the ten best up to the pixel.

## Asking the helper

- `render`, `thumbnail` and `export_tiled` take `repairs`, a list. `save` writes what was rendered.
- `heal_sources` (`input`, `source_generation`, `params`, `points`, `radius`, and `repairs` made before this one) answers
  `sources`, best first, each with its `source` and `misfit` (about 0.03 in open sky, above 0.2 where nothing fits). Keep the first with the
  repair; step through the others for *Another source*.
- `catalog`'s `capabilities.heal` says the helper knows all this.
- The command line takes `--repairs FILE`, a JSON list.

## Measured (17 December 2026, M-series Mac)

Ratio against difference, same sources, clean places healed where the right answer is known (error in stops, RMS, median). Taken
before the search was improved; it has since brought the skyline to 0.45:

| | Ratio | Difference | Difference below zero light |
|---|---|---|---|
| Sunset sky (Sony A230) | 0.022 | 0.022 | 0 of 100 |
| Blue sky and clouds (JPEG) | 0.044 | 0.044 | 0 of 100 |
| Skyline | 0.57 | 0.63 | 1 of 100 |
| Busy photograph (`IMG_5610.CR2`) | 0.23 | 0.24 | 2 squares in 80 repairs |

Through the helper, 51 MP photograph (`M50R3197.dng`):

| | ms |
|---|---|
| Find a source | 14 |
| Drag frame after adding a spot (after an exposure change: 34) | 41 |
| Settled preview after adding a spot (after an exposure change: 473) | 485 |
| 100 spots solved at once, drag frame | 151 |
| A hair across half the frame | 167 |

Memory: a full command-line export of the same photograph peaks at 4.42–4.44 GB without repairs and 4.41–4.43 GB with 100
(three runs each). The 100 repairs take about 0.1 s there.

## Known limits

- A brush smaller than the speck leaves a faint ring where the speck's soft edge shows.
- Where nothing nearby matches, the result is only as good as the source: a brush over the tip of a roof lays sky over it and
  leaves a round bite. A weaker penalty for detail inside the source was tried and copied antennas onto roofs.
- Changing an early repair solves the later ones again (about 1 ms per spot).
- Lens correction switched after healing moves the photograph under its repairs (step 5 of the handoff).
- The web app has no sidecars, so no repairs reach it yet.
- darktable wasn't compared.
