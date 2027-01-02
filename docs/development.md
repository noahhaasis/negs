# Developing Negs

Build instructions, the CLI, numerical parity with the Python reference, performance notes and the source layout. For what Negs is and how to install it, see the [README](../README.md).

## Engine overview

The same spectral integration the original Python project does (RGB → film dye density → enlarger illuminant → print paper → scanner RGB), reimplemented in Rust with a GPU preview and a CPU export targeting numerical parity with a pinned Python reference at f64 precision.

- **Spectral pipeline.** Hanatos2025 RGB→raw spectral upsampling, full 81-wavelength film/print/scanner spectral integration, density-curve interpolation, halation, DIR couplers, grain (the same Poisson model, from a per-pixel random stream), glare, output CCTF encoding.
- **Live interactive preview** on the GPU (wgpu / Metal on macOS) — slider drags update at 60 fps on a 6 MP working image.
- **Reference-quality export** on the CPU at f64 — deterministic print-chain comparisons against Python main pass within `1e-6`; see [scope and measured results](upstream-sync.md).
- **Decoupled preview + export.** GUI uses f32 GPU for iteration, then shells out to a CLI for the final write: the f32 GPU binary (Fast, the default in the macOS app), which [measures within ΔE00 0.02 of the reference](gpu-vs-cpu-quality.md), or the f64 CPU binary (Reference). The export runs in a worker thread with a cancel button and proper child-process lifecycle.
- **Profiles bundled.** 30+ film and paper profiles in `data/profiles/` — Kodak Gold/Portra/Ektar, Fuji Velvia/Provia, Kodak Endura papers, Fuji Crystal Archive papers.
- **B&W stocks.** Updated upstream Double-X 5222, Tri-X Reversal 7266, and Kodak 2302 print-film calibrations, including development-time families. See [usage, provenance, and parity scope](handoff-bw-stocks.md).

## Build

Requires Rust 1.100.0, which `rustup` takes from `rust-toolchain.toml` (without
rustup: the app needs 1.100, the engine alone 1.89), and the standard system
toolchain. macOS packaging also requires Python 3.11+; set
`PYTHON=/path/to/python3` if needed.

```bash
git clone <this-repo> && cd negs

# macOS app (macOS 14+, Xcode command-line tools): the GPUI app in app/
bash scripts/package_macos_app.sh
open dist/negs-macos/Negs.app
# Installer and app-only update ZIP: dist/releases/

# f32 CLI — fast batch processor, defaults to GPU backend
cargo build --release -p spektrafilm-cli

# f32 CLI with experimental native CUDA backend option
cargo build --release -p spektrafilm-cli --features spektrafilm-gpu/cuda-backend

# f64 CLI — reference precision (CPU only; WGSL has no f64)
cargo build --release -p spektrafilm-cli --bin spektrafilm-f64 --features precision-f64

# Parity helper: decodes a RAW exactly like the GUI and writes a float TIFF
# (EXIF orientation applied; pass --no-orient to skip it)
cargo build --release -p spektrafilm-cli --bin decode_raw_gui
```

Windows builds use the WGSL/wgpu backend by default. The CPU fallback path avoids requiring a system OpenBLAS install on Windows, while macOS and Unix-like targets still use native BLAS providers.

WGSL is the default GPU backend and can be selected explicitly with `SPEKTRAFILM_BACKEND=wgpu`. An experimental native CUDA backend can be built with `--features spektrafilm-gpu/cuda-backend` and selected with `SPEKTRAFILM_BACKEND=cuda`. It uses CUDA 12 driver/NVRTC bindings through dynamic loading, so the NVIDIA driver and NVRTC runtime DLLs must be available. Set `SPEKTRAFILM_CUDA_DEVICE=1` (or another zero-based index) to pick a non-default CUDA device. Both GPU paths have a resident preview implementation: front pass, highlight boost, camera diffusion, camera lens blur, halation, DIR couplers, grain, density curves, enlarger diffusion, print/scan spectral reductions, glare, output gamut compression, scanner lens blur, unsharp, and one readback.

## Build storage

Each worktree has its own Rust build outputs (`target/`, and `app/target` for
the app's own workspace). Development and test
builds use limited debug information (`debug = 1`) to keep source locations and
backtraces without full variable/type information for every dependency. Use
`CARGO_PROFILE_DEV_DEBUG=2 CARGO_PROFILE_TEST_DEBUG=2` for a debugging session
that needs to inspect local variables.

With builds stopped, preview or remove disposable outputs in the current checkout:

```bash
python3 scripts/cleanup_storage.py                                  # dry run
python3 scripts/cleanup_storage.py --apply                          # incremental caches (all workspaces), old study TIFFs, packaging scratch
python3 scripts/cleanup_storage.py --apply --sweep 7 --worktrees    # also sweep stale Cargo artifacts and remove clean merged .claude/worktrees/*
python3 scripts/cleanup_storage.py --debug --apply                  # also remove complete development builds
```

The cleanup covers all Cargo workspaces (`target/`, `app/target/`,
`crates/negs-app/target/`, `crates/negs-sheet/target/`) and keeps RAW inputs,
source snapshots, scripts, logs, measurement JSON, release packages, and dirty
or unmerged worktrees. It does not delete whole `target/` directories: root
`target/` also contains experiment inputs and handoff material. macOS
packaging removes its temporary app copies on exit and saves the audit report in
`dist/negs-macos/package-report.json` (or the configured `DIST_DIR`).

A full golden matrix retains roughly 6 GiB of dumps. Use
[`run --hashes-only`](../scripts/golden/README.md) for repeat runs checked with
`compare --exact`; retain dumps for numeric tolerance and GPU quality checks.
Reuse output labels instead of keeping a new directory for every run. Once a
worktree is finished, review its status and merge ancestry, then retire it with
`git worktree remove <path>` rather than leaving its build products indefinitely.

## Usage

### GUI

The macOS package is the GPUI app (`app/`, the same app as on Windows and
Linux) with the macOS menu bar, undo/redo, native file dialogs, Open With from
Finder, and color-managed image display. The SwiftUI app it replaced is in git
history. Pinch to zoom, scroll or drag to pan, and double-click to fit (a
fitted photograph's double-click shows the grid). Export remains cancellable and uses the original image at the selected working
resolution. The export panel's **Engine** pop-up chooses **Fast (GPU)**, the
default, which renders like the preview and is several times quicker (Q3 60 MP:
about 6 s instead of 33 s), or **Reference (CPU, 64-bit)**. Fast matches the
reference within ΔE00 0.02 at default settings, at most one 8-bit step; grain is
the same pattern, up to rounding. The choice is
remembered. When the preview is already at export size (not limited to 12 MP),
a Fast export saves it directly instead of developing the photograph again,
which is the same file byte for byte. If no GPU is available, Fast falls back to the 32-bit CPU engine and
the status bar says so. All existing adjustment groups are available in the
inspector.

Release builds support **Negs → Check for Updates…** and automatic checks
configured in Settings. Normal quit and update restart save the current photograph,
adjustments, crop, rotation, and borders for the next launch. Undo history and work
lost to a crash are not restored. Local builds without a feed/key disable updates.
The app is ad-hoc signed, without paid Apple signing or notarization; downloaded
builds may need **System Settings → Privacy & Security → Open Anyway** on first
launch. See [macOS installation, versioning, and releases](macos-distribution.md).

### CLI

```bash
# f32 GPU (fast)
./target/release/spektrafilm process input.ORF -o out.png \
    --film kodak_gold_200 --paper kodak_portra_endura --data-dir data

# f32 native CUDA, when built with spektrafilm-gpu/cuda-backend
SPEKTRAFILM_BACKEND=cuda \
    ./target/release/spektrafilm process input.ORF -o out.png \
    --film kodak_gold_200 --paper kodak_portra_endura --data-dir data

# f64 CPU (reference)
SPEKTRAFILM_BACKEND=cpu \
    ./target/release/spektrafilm-f64 process input.ORF -o out.png \
    --film kodak_gold_200 --paper kodak_portra_endura --data-dir data

# Override any params via JSON (matches RuntimeParams struct)
... --params my_params.json

# Image Size: develop the film so the cropped photograph is 9000 px on its
# longest side. The source is resized before the film (grain and halation form
# at that size), the crop still applies after it, and --long-edge/--short-edge
# still only reduce the finished, bordered file. See docs/image-size.md.
echo '{"io": {"photo_long_side_px": 9000}}' > size.json
./target/release/spektrafilm process input.NEF -o out.tiff \
    --film kodak_portra_400 --params size.json --crop 0.25,0.25,0.5,0.5 --data-dir data

# RAW input WB (also available via io.raw_white_balance in --params)
./target/release/spektrafilm process input.ORF -o out.png \
    --film kodak_gold_200 --raw-wb custom --raw-temperature 3200 --raw-tint 0.85

# Input colour: JPEG/PNG/TIFF are read with their ICC profile or tags by
# default. Assume a space (optionally linear), or pass values through to
# io.input_color_space / io.input_cctf_decoding as Negs 0.8 did. Params files
# that set those fields and no io.input_interpretation keep that meaning.
./target/release/spektrafilm process untagged.tif -o out.png --input-colour "Display P3"
./target/release/spektrafilm process scan.tif -o out.png --input-colour manual --params old.json

# List available film + paper profiles
./target/release/spektrafilm list-profiles --data-dir data
```

## Parity

The gamut defaults are experimental `28bf883`'s: the smooth input boundary,
the D65 compression center and the OkLCh output compressor
([gamut handoff](handoff-experimental-gamut.md)). All 24 tested B&W cases
pass against pinned Python `28bf883`, including saturated inputs, with
maximum final RGB error `5.313e-10`; colour-profile normalization remains a
separate port.

Colour management (input profiles, the spectral boundary guard, output
adaptation, the preview space) is described in [colour management](colour-management.md).
Two of its defaults deliberately differ from upstream for colours upstream
handles badly: `settings.spectral_boundary: "guard"` (input with a negative
X, Y or Z) and `settings.output_adaptation: "via_d65"` (non-D65 output
whites). Neither changes input with non-negative XYZ or D65 outputs, so the
standard parity cases pass at the defaults. The parity runner gives Rust upstream's arithmetic for
both; `--negs-colour-defaults` measures Negs' own.

The [repeatable parity runner](../scripts/parity/README.md) checks intermediate f64 arrays and final RGB against an explicitly selected Python checkout. The [October 2026 audit](upstream-sync.md) passes all 12 tested cases against upstream main `3bb2c2d`, with maximum final linear RGB error `3.631e-9`. The sibling Python checkout is on experimental `28bf883`, which changes the model and fails all six tested Portra/Endura cases. Version `0.3.4` alone does not identify a stable reference.

Historical measurements from the initial port against Python v0.3.2 (bare chain, no stochastic FX) follow. They are numerical comparisons, not byte identity, and were not reproduced on the original image in the current audit:

| Stage | Max diff | Mean diff | Identical pixels |
|---|---|---|---|
| `log_raw` (post-Hanatos + log10) | **8.9 × 10⁻¹⁵** | 3.4 × 10⁻¹⁶ | — |
| Film density CMY | **1.1 × 10⁻¹⁵** | 1.7 × 10⁻¹⁶ | — |
| Print density CMY | **3.1 × 10⁻¹⁵** | 3.0 × 10⁻¹⁶ | — |
| Final PNG (8-bit) | **1 / 255** | 0.00004 / 255 | **99.9962 %** |

With grain on, the pattern is Negs' own: Python draws Binomial(Poisson(λ), p) from one numpy stream for the whole image, Negs draws Poisson(λp), the same distribution, from a stream per pixel. That gives the CPU, the GPU and tiled exports the same pattern, and one flipped count no longer changes the rest of the image. `grain_statistics.rs` checks the statistics against Python.

The LUT path (`use_enlarger_lut` + `use_scanner_lut`, the typical export config) uses a bit-exact port of Python's PCHIP 3D interpolation (`crates/spektrafilm-math/src/pchip3d.rs` ↔ `spektrafilm/utils/fast_interp_lut.py`). Parity numbers above hold for both the LUT and non-LUT paths.

## Performance

The [Leica Q3 memory investigation](memory-study-q3.md) measures the current
memory reductions and optional serial grain. The [memory optimization handoff](https://github.com/noahhaasis/negs/blob/6a55c88e2d3d003fee35e02fded02e19c35cf82e/docs/handoff-memory.md)
records the agreed next steps: GPU scratch reuse, then CPU buffer ownership/reuse,
while retaining full-resolution previews.

[Benchmarks](benchmarks.md) compare export time and peak memory against
spektrafilm-rs and Python spektrafilm at 24 and 60 MP, for the CPU reference
(with and without *Use less memory*) and the GPU; `scripts/benchmark/` reproduces them.

What makes the CPU path fast:

- **PCHIP LUTs** for the spectral integrations (enlarger + scanner) — same approximation Python uses, same accuracy budget. Optional: the app's Reference export leaves them off.
- **`vForce vvpow`** for `10^x` on the spectral chain — Accelerate's SIMD pow, bit-identical to libm `pow(10, x)`.
- **Accelerate BLAS dgemm** for the spectral reductions — a single `cblas_dgemm` per contraction, parallelised internally by Accelerate. (It is not safe to call concurrently from multiple threads, so the matmul is never split across rayon.)
- **Parallelised hot per-pixel loops** in the printing and scanning post-stages.

GPU preview path uses wgpu compute shaders (`crates/spektrafilm-shaders/wgsl/`). All shaders are f32 (WGSL has no f64); the GPU path drives the live preview and the default *Fast* export, while *Reference* export runs the f64 CPU path. A full-resolution GPU render takes about 0.9 s at 24 MP and 2.1 s at 60 MP on an M1 Pro.

## Layout

For an interactive, source-linked walkthrough of RAW decoding, stock simulation, printing, scanning, and export, open [the Anatomy explainer](anatomy/index.html) in a browser. Its charts use samples from the bundled profile JSON; regenerate it with `node docs/anatomy/build.mjs` after profile changes.

```
crates/
  spektrafilm-math/    f64 reference math (spectral, interp, PCHIP, RNG, vForce bindings)
  spektrafilm-model/   stochastic + physical models (grain, halation, DIR couplers, glare)
  spektrafilm-core/    pipeline orchestration, profiles, stage definitions
  spektrafilm-gpu/     ComputeBackend trait + CPU (rayon + BLAS) and wgpu backends
  spektrafilm-shaders/ WGSL / Metal / CUDA compute shaders
  spektrafilm-io/      image + camera RAW loading (rawler) and PNG/JPEG/TIFF saving
                       with the source's camera EXIF, shared by the CLI and GUI
  spektrafilm-cli/     `spektrafilm` (process, list-profiles, gen-lut) + `decode_raw_gui`
  spektrafilm-native/  persistent image-engine helper for the desktop apps
  negs-app/            the desktop apps' model: edits, library, sessions, help texts
app/                   the GPUI desktop app (macOS, Windows, Linux): its own workspace
data/
  profiles/            film + paper JSON profiles (spectral sensitivities, density curves, etc.)
  luts/                Hanatos2025 spectral basis + standard observer CMFs (.npy)
  filters/             neutral-print enlarger filter database
scripts/parity/        Python ↔ Rust comparison harness (spektra_compare.py, etc.)
docs/upstream-sync.md  verified Python references, parity results, porting backlog
```

External RAW developer plugins are documented in [developer-plugins.md](developer-plugins.md).

