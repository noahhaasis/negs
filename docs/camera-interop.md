# Camera Interop, Sensor Cleanup & HaldCLUT Tools

Pure-Rust modules ported into `crates/negs-app/src/camera_interop/` with zero
new crate dependencies:

- `makernotes.rs` — Fujifilm MakerNotes IFD parser (film simulation, tone, color,
  sharpness, NR, clarity, grain, dynamic range, white balance).
- `recipe.rs` / `film_simulation.rs` / `settings_card.rs` — camera recipe schema,
  naming-space normalization, printable Markdown recipe cards, and three starter
  recipes (`ACROS + R`, `Kodachrome 64`, `Verita 200D`).
- `dephone.rs` — smartphone small-sensor artifact cleanup (oversharpen halo
  damping and NR/watercolor recovery).
- `reconstruct.rs` — single-channel highlight reconstruction, clipping stats,
  and per-image confidence score.
- `wb_locus.rs` — Planckian blackbody locus in CIE 1931 xy (2000–12000 K).
- `agree.rs` — numeric render-vs-reference metrics (`mae`, `psnr`, `ssim_luma`,
  signed `mean_delta`, `chroma_delta`).
- `hald_clut.rs` — HaldCLUT PNG identity generation, PNG encoding, and
  HaldCLUT-to-`.cube` resampling (colour-only; excludes spatial stages).

## Intentionally excluded

- Uncalibrated camera LUTs (no fitted LUT is bundled without held-out
  verification receipts).
- Unverified proprietary MakerNote optical tags.
- Optional neural depth models requiring external weight downloads.
- Contact sheet layout (already covered by `negs-sheet`).

## Wiring status

This PR ships the pure-Rust `camera_interop` modules and their unit tests only.
No desktop GPUI panel or Android UI entry point is wired to these functions yet;
they are exposed for follow-up UI and controller integration.

## Verification

```sh
cargo test --manifest-path app/Cargo.toml -p negs-app camera_interop
```
