# Grain in frames smaller than the export

The grain's blur, unsharp mask and clumps, the glare's blur and the scanner's
blur and unsharp mask are set in pixels of the export. A reduced frame (a
slider's, the quick frame after an edit, the limited preview, a contact sheet's
(`--develop-edge`), every web frame below 100 %) used to take those numbers as its own pixels. Now it predicts the
export area-averaged to its size: `Pipeline::with_pixel_scale(s)`, `s` the
frame's long side over the export's, at most 1. At 1 nothing is multiplied and
every byte is as before.

`RuntimeParams` keeps the export's numbers, so presets, sidecars and cache keys
don't change. The scale is applied where the numbers are read:
`spektrafilm_model::preview_scale`, `GrainSettings::pixel_scale`,
`scanning::{sigma_px, glare_px}`.

Three things the reference (the export averaged down in linear light) decided:

- **Lengths are `s·σ`, uncorrected.** Widening small sigmas to the variance
  they ask for made edges sharper than the reference's. Plain scaling follows
  it best, because averaging the source already softened it.
- **The clump weights stay the export's.** Weights worked out again from the
  scaled sigmas keep the reduced frame's own RMS, which leaves the clumps too
  faint: 0.65 of the reference at s = 0.25, range 16. Averaging an export down
  averages each band; it doesn't weigh them again.
- **The noise needs a gain.** A blur far below a pixel takes nothing out of
  noise drawn per pixel, so scaled lengths alone left grain 0–29 % too strong.
  `preview_scale::noise_gain` works the ratio out from the kernels. Grain takes
  it as finer particles (`1 / gain²` as many), not as a weaker residual, so
  plain grain needs no grain-mod pass and stays on CUDA. Glare takes it, and
  `s`, as less roughness: its unevenness is drawn per pixel with one spread
  whatever the pixel's size, and was up to 3.5× too strong.

## Measured

18 % grey, 6000×4000 export, s = 0.25, 0.33, 0.5, 0.75; Ektar 100, Portra 400,
Superia 1600, Tri-X; clumping 0, 50 and 100, range 4 and 16. Luminance RMS over
the reference's:

| | before | after |
|---|---|---|
| Colour | 0.32–0.92 | 0.997–1.013 |
| Tri-X | 0.44–0.99 | 0.965–1.011 |

Left over: the grain's shape. Its 1/e correlation length was up to 2.4× the
reference's; it is now 0.56–1.02× it. At s = 0.33 the power spectrum is within
about 30 % of the reference's at every frequency, with a little too much at the
fine end. Matching it would take a blur of the grain apart from the picture.

`crates/spektrafilm-core/examples/grain_preview_probe.rs` renders the frames;
`tests/preview_scale.rs` holds the result.

## Not scaled

Film, paper and preset tiles and developed thumbnails (the helper's
`thumbnail`, the web's `thumbnail`) still take the lengths as their own pixels.
The same factor fits them (480 px of a 24 MP export: RMS 1.01–1.03 of the
reference, from 0.14–0.55), but it would change every stored thumbnail's look.
