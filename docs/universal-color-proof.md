# Universal Viewing & Export Color Proofing

Preview-only soft-proofing and PC-to-phone display matching shared by desktop
Rust (`crates/negs-app/src/soft_proof.rs`) and Android Kotlin
(`android/app/src/main/java/dev/negs/app/SoftProof.kt`).

## What it does

- **Target viewing profiles:** sRGB (Web / Standard Phone), Display P3 (OLED
  Phone / Mac), Adobe RGB (Print Lab), Rec. 2020, Matte Paper (D50), Glossy
  Paper (D50), plus desktop validation of custom `.icc`/`.icm` files via
  `negs_app::icc`.
- **Out-of-gamut overlay & stats:** Flags pixels leaving the target gamut and
  reports `% out of gamut`, `MAE`, signed luma shift, chroma delta, and PSNR.
- **Per-device viewing offset (preview only):** Display warmth (Bradford
  chromatic adaptation in Kelvin), midtone gamma, and black lift stored locally
  in preferences — never applied to exported files.
- **Calibration reference chart:** Deterministic 16-step grey wedge, shadow
  (1–8%) and highlight (92–99%) separation strips, 18% middle grey band, and
  skin/primary/gamut-boundary probes for side-by-side PC ↔ phone matching.

## Hardware note

Software soft-proofing cannot override OS display brightness, OLED tone
mapping, or uncalibrated ambient light sensors. Match screens at a steady
brightness level using the reference chart.

## Wiring status

The Rust module (`crates/negs-app/src/soft_proof.rs`, 6 tests) and the Android
soft-proof sheet (`SoftProof.kt` / `SoftProofSheet.kt` / `SoftProofTest.kt`)
are implemented. No desktop GPUI panel is wired to `soft_proof.rs` in this PR;
desktop integration remains follow-up work.

## Verification

```sh
cargo test --manifest-path app/Cargo.toml -p negs-app soft_proof
node android/check-i18n.mjs
```
