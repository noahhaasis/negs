# Native iOS/iPadOS app: plan

Prepared 2026-12-20 against upstream `main` at `6fecaa11` (0.22.0).
Phase 0 is done, on the simulator and an iPhone 15 Pro; see [Phase 0 results](#phase-0-results).

Decided: built and signed with Boyan's paid Apple developer account, and
contributed back to `noahhaasis/negs`, so engine changes must leave the
desktop and Android helpers unchanged.

## Where things stand

- There is no iOS target. iPhone and iPad users get the web app (`web/`,
  WASM + WebGPU in Safari).
- The desktop apps are one Rust GPUI app (`app/`) over the shared Rust core
  `crates/negs-app`. The Swift macOS app and the Odin core are gone.
- **The Android app (`android/`, `docs/android-app.md`) is the template.** It
  is Kotlin + Compose with the web app's one-photo workflow: open, develop,
  export. Its engine is the desktop helper `spektrafilm-native`, unchanged,
  built for `aarch64-linux-android` and **run as a separate process**, JSON
  lines over stdin/stdout.
- **iOS apps cannot start processes.** That is the one real blocker. On iOS
  the engine has to run inside the app, and most of this plan follows from it.

## What carries over from Android

| Android piece | iOS equivalent | Work |
|---|---|---|
| `spektrafilm-native` as a child process | The same request handling, called in-process | Split the crate into lib + bin; add a small C ABI (below) |
| Vulkan through wgpu | Metal through wgpu (already enabled on macOS) | Add `target_os = "ios"` where the engine has Apple cfgs |
| `MemoryPolicy.kt`: GPU budget, FFT grid budget, preview sizes, export tiles, from measured RAM | Same numbers from `ProcessInfo.physicalMemory` and `os_proc_available_memory()` | Port the file; pass the same `SPEKTRAFILM_*` settings before opening the engine |
| `export_tiled` to disk, with progress and cancel | Same command | None; it is what makes 60 MP exports fit on a phone |
| `border_preview` on demand (no 50 MB border PNGs) | Same | None |
| `onTrimMemory` → engine drops caches / exits | `didReceiveMemoryWarning` / backgrounding → engine releases caches | A `release_caches` call |
| `Editor.kt`, `Controls.kt`, `Crop.kt`, `Border.kt`, `Presets.kt`, `Params.kt`, `UndoStack.kt` (ports of `web/*.js`) | SwiftUI equivalents | Port from the Kotlin, which is already shaped for touch |
| Presets as `<name>.json` + `.order.json` | Same files in the app's Documents | Files move between all the apps unchanged |
| `I18n.kt` + `web/locales/zh-CN.js` | Same string tables | Port; reuse the check script |

## Key decisions

### 1. Engine in-process, same protocol

Move `Session`, `parse_request` and `handle` out of
`crates/spektrafilm-native/src/main.rs` into `lib.rs`. The helper binary
(desktop, Android) becomes a thin stdin/stdout loop over the library, so its
protocol and the golden renders don't change.

A new crate, `crates/spektrafilm-ffi` (`crate-type = ["staticlib"]`), built
for `aarch64-apple-ios` and `aarch64-apple-ios-sim`:

```c
NegsEngine *negs_engine_open(const char *data_dir);
/* One JSON request in, one JSON response (or progress line) out: the
   helper's protocol, so Swift can mirror Android's Engine.kt. */
void negs_engine_call(NegsEngine *, const uint8_t *json, size_t len,
                      void (*on_line)(void *ctx, const uint8_t *, size_t), void *ctx);
void negs_engine_release_caches(NegsEngine *);  /* memory warning, background */
void negs_engine_close(NegsEngine *);           /* = helper EOF */
```

No separate cancel call: `export_tiled` already cancels through a file the
app creates (its `cancel_path`), which works in-process too. Done in phase 0;
see "Phase 1 results" for the checks.

Keep `main`'s `catch_unwind` + session reset. Swift calls it from one serial
queue, as the helper is serial today. Check how pixels come back today
(`render`, `thumbnail`): Android reads them from files or the JSON; an
in-process build can hand over a buffer instead, but only change that once
v1 works.

**What iOS loses: crash isolation.** On Android a killed engine leaves the
editor up and restarts. On iOS an engine crash or an out-of-memory kill takes
the whole app down. So: restore the edit on launch (Android's process-death
restoration does this already), and keep budgets on the safe side.

### 2. Memory

iOS kills apps over a per-device limit, with no swap. Android measured about
450 MB resident for a 24 MP photo.

- Port `MemoryPolicy.kt` as is: preview at screen size, at most 4.4 MP
  preview source, export in tiles.
- Request `com.apple.developer.kernel.increased-memory-limit`.
- Phase 2 measures peak footprint on the smallest supported iPhone before
  building UI on top.

### 3. RAW decoding

- rawler: pure Rust, nothing to do.
- Apple's RAW decoder (`spektrafilm-io`, `apple_raw.m`, Core Image, with a
  cached `CIRAWFilter`): built for iOS as for macOS (done in phase 0, see
  below). **Decision for phase 2:** requests with `max_source_pixels` (what
  Android sends, from `MemoryPolicy`) take `bounded.rs`'s rawler-only path and
  never reach Apple's decoder. iOS should probably not send it and let Apple
  decode at the preview size (`max_long_side`), which Core Image does
  cheaply; measure memory on large RAWs before deciding.
- LibRaw (`negs-libraw`, C++ through `cc`): should cross-compile. If it fights
  the iOS SDK, ship without it at first; rawler and Core Image cover most
  cameras.

### 4. UI: SwiftUI, not GPUI

GPUI 0.2 has no iOS backend that we know of; confirm in phase 0. A
SwiftUI app ported from the Android screens is the direct route. `negs-app`
(the desktop core) is built around the desktop library, grid and `Host`
trait; the phone app, like Android, doesn't need it for v1. Revisit if the iOS
app grows a library view.

### 5. Files and Photos

- **Open:** `PHPickerViewController` (Photos, including ProRAW and RAW) and
  the Files document picker.
- **Export:** to Photos (`PHAssetCreationRequest`), Files, or the share sheet,
  as Android's export + Share.
- **Presets and LUTs:** import from Files / share sheet; `.cube` export
  through the document picker.

### 6. Project setup

- `ios/project.yml` (XcodeGen): app target `Negs`, iOS 26+, iPhone and iPad,
  linking `NegsEngine.xcframework`; `data/` as a bundle resource.
- `ios/build-engine.sh` (like `android/build-engine.sh`): builds
  `spektrafilm-ffi` for device and simulator and wraps them with
  `xcodebuild -create-xcframework`.
- One-time: `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`.
- **Signing:** the simulator needs nothing. Device builds, TestFlight and
  the App Store use Boyan's paid developer account (upstream has none: the
  README says the Mac app isn't notarized for that reason).

## Phases

| # | Phase | Done when |
|---|---|---|
| 0 | **Toolchain spike** | `spektrafilm-ffi` builds for iOS device and simulator; a blank SwiftUI app renders the sample DNG through it on Metal, in the simulator and on one device. Record app size and time to first frame. |
| 1 | **Engine library split** | `spektrafilm-native` is lib + thin bin; desktop and Android helpers unchanged; Rust tests and goldens byte-identical; a Rust test drives the FFI with the helper's own test requests. |
| 2 | **Memory budget** | `MemoryPolicy` ported; open, edit and `export_tiled` the large test RAWs (56 MB Fuji, 40 MP X-Trans, 60 MP) on the smallest supported iPhone and an iPad without being killed. Peaks recorded in this doc. |
| 3 | **Editor, Android scope** | Open, stocks with tile previews, controls, crop and straighten, borders, brightness match, hold for original, export to Photos/Files/Share, undo/redo, restore after relaunch. |
| 4 | **Presets, LUT, language** | Presets library (same files as desktop/Android), web preset links, `.cube` export, English and 简体中文. |
| 5 | **iPad layout and polish** | Sidebar inspector on iPad, keyboard shortcuts, Pencil for crop. |

Phase 0 is the go/no-go: wgpu on iOS Metal, the Core Image decoder and the
static link all show up there in a day or two, before any UI work.

## Phase 0 results

2026-12-20, branch `ios-phase0`, iPhone 18 Pro simulator (iOS 27.2) on an
Apple silicon Mac. Engine release build, app Debug build.

| | |
|---|---|
| Catalog (90 profiles) | 54 ms |
| First render, sample DSC_2498.dng, 1709×2560, Portra 400 | 1519 ms, backend `wgpu (GPU)` (Metal) |
| First frame after launch | 1625 ms |
| Memory after first render (`phys_footprint`) | 149 MiB |
| Second render, Ektar 100 (cached source) | 114 ms; 183 MiB |
| Engine static library (`libspektrafilm_ffi.a`) | 93 MB per arch, before stripping and dead-code removal |
| Bundled engine data (`target/ios/data`) | 40 MB |

What it took:

- `spektrafilm-native` is a library (`Engine::handle_line`) plus a thin
  stdin/stdout binary. The helper's 33 tests pass and it answers the protocol
  as before.
- `crates/spektrafilm-ffi`: the C ABI in `include/spektrafilm_ffi.h`, with a
  round-trip test.
- iOS uses Accelerate for BLAS, as macOS does (`spektrafilm-core` and
  `spektrafilm-gpu` Cargo.toml): OpenBLAS doesn't build for iOS.
- `ios/build-engine.sh`, `ios/project.yml` (XcodeGen) and the spike app in
  `ios/Negs/`.

### On a device

2026-12-20, iPhone 15 Pro (`iPhone16,1`, A17 Pro), 7681 MiB RAM, of which
iOS lets the app use 3360 MiB (`os_proc_available_memory` at launch). Same
builds, run from Xcode, signed with Boyan's team.

| | Device | Simulator |
|---|---|---|
| Catalog | 58 ms | 54 ms |
| First render, 1709×2560 | 2622 ms, `wgpu (GPU)` | 1519 ms |
| First frame after launch | 2735 ms | 1625 ms |
| Memory after first render | 480 MiB | 149 MiB |
| Second film (Ektar 100) | 472 ms; 526 MiB | 114 ms; 183 MiB |

- The engine works on a real iPhone GPU. Phase 0's go/no-go is a **go**.
- Memory on the device is about 3× the simulator's: on iOS, GPU buffers count
  toward the app's footprint. 526 MiB for a 4.4 MP photo leaves room under
  3.3 GiB, but a 24–60 MP RAW will need Android's budgets (phase 2).
- The first render includes compiling the Metal shaders; Xcode's console
  shows wgpu's shader warnings (unused `OKLRAB_K2_`, `MAX_RADIUS`). A shader
  cache or pipeline warm-up at launch is worth checking in phase 2.
- The console also shows `fopen failed for data file: errno = 2` several
  times after the catalog. The string isn't in the engine or its crates; it
  is probably an iOS framework. Renders were unaffected. Worth one look.

### Apple's RAW decoder on iOS

`apple_raw.m` now builds for iOS (`spektrafilm-io/build.rs`; the 16
`target_os = "macos"` gates around it include `ios`), and the app links Core
Image, ImageIO and CoreGraphics. When Apple's decoder declines a file, the
engine now says why on stderr (`INFO Apple RAW declined …; using rawler`)
instead of falling back silently.

The sample DNG, decoded without `max_source_pixels` after the caches were
released (decode + render):

| | Decoder | Time | Memory after |
|---|---|---|---|
| iPhone 15 Pro | Apple RAW | 679 ms | 560 MiB |
| Simulator | Apple RAW | 519 ms | 199 MiB |

With `max_source_pixels` the same file goes through rawler (see decision 3).
Core Image on iOS 27 offers decoders 6.dng–9.dng for it. The
`fopen failed for data file` lines didn't appear in this run.

Not covered yet:

- **Metal threadgroup limits** in `wgpu_backend.rs` are macOS-only
  (`unused mut` warning at `size` on iOS); check whether iOS GPUs need them.
- **Golden comparison:** the iOS render wasn't compared with the desktop
  goldens.

Building in a Claude session: the session sandbox blocks Xcode's build system,
the simulator service and XcodeGen's file writes. With Xcode's MCP server
(`claude mcp add --transport stdio xcode -- xcrun mcpbridge`, Xcode open on
`ios/Negs.xcodeproj`) a session can build and run on the simulator or a
device and read the console. `ios/build-engine.sh` runs in the sandbox with
`CFLAGS="-fmodules-cache-path=$TMPDIR/clang-modules"` (clang's module cache is
otherwise outside it). Without the MCP server, from a terminal:

```sh
ios/build-engine.sh --sim
cd ios && xcodegen generate && cd ..
xcodebuild -project ios/Negs.xcodeproj -scheme Negs -sdk iphonesimulator -arch arm64 \
    -derivedDataPath target/ios/DerivedData CODE_SIGNING_ALLOWED=NO build
xcrun simctl install booted target/ios/DerivedData/Build/Products/Debug-iphonesimulator/Negs.app
xcrun simctl launch booted com.negs.ios
```

## Phase 1 results

The engine split (`spektrafilm-native` as lib + thin bin) and the C ABI
landed in phase 0. Phase 1 checked that they change nothing:

- **Old helper, new helper, FFI: identical.** `scripts/check_native_macos.py`
  (the helper's end-to-end check: 40 requests covering render, save, crop,
  straighten, rotate, LUT export, exposure placement, Prep, reopen, errors)
  ran against the helper built from `6fecaa11` (before the split), the split
  helper, and `crates/spektrafilm-ffi/examples/ffi_helper` (the same protocol
  through the C ABI). All three passed, and a recorder between the script and
  each helper saw the same 40 replies and the same SHA-256 for all 28 files
  the requests wrote; only the `*_ms` timings differ. The same held for the
  sample DNG (four renders, `original`, TIFF saves, with and without
  `max_source_pixels`). CPU backend: the session sandbox has no Metal.
- **Rust test:** `spektrafilm-ffi`'s
  `sample_raw_matches_the_helper_engine_line_for_line_and_byte_for_byte`
  renders, saves and reads the original of the sample DNG through the C ABI
  and through `Engine` directly, and requires the same replies and bytes.
- **Goldens:** `scripts/golden/run.py` renders with the `spektrafilm` and
  `spektrafilm-f64` CLIs, which don't use `spektrafilm-native`. On macOS the
  other phase 0 changes only widen `cfg`s to iOS and add a stderr line, so the
  CLIs compile from the same code. The golden inputs are made from Noah's
  photos, which aren't on this machine, so the golden run itself wasn't
  repeated here; run `run.py run --hashes-only` + `compare --exact` against
  `manifests/macos-arm64.json` on a machine that has them.

To repeat the three-way check:

```sh
cargo build --release -p spektrafilm-native -p spektrafilm-cli --bin spektrafilm
cargo build --release -p spektrafilm-cli --bin spektrafilm-f64 --features precision-f64
cargo build --release -p spektrafilm-ffi --example ffi_helper
scripts/check_native_macos.py                                   # the helper
scripts/check_native_macos.py --helper target/release/examples/ffi_helper
```

## Phase 2 results

`ios/Negs/MemoryPolicy.swift` is Android's `MemoryPolicy.kt`, applied the same
way: environment variables, set before the engine opens. Two iOS changes:
GPU memory counts against the app's own limit (`phys_footprint`), so the GPU
budget is the smaller of Metal's `recommendedMaxWorkingSetSize` and two fifths
of the app's limit (Android: two fifths of the RAM); and the app requests
`com.apple.developer.kernel.increased-memory-limit`. The spike opens (quarter
preview, then the screen-sized one), edits (film + 1 EV) and `export_tiled`s
each RAW with Android's fields, and records each step's peak footprint
(sampled every 20 ms) and the kernel's peak since launch
(`ledger_phys_footprint_peak`).

iPhone 15 Pro (`iPhone16,1`, 7681 MiB RAM). The entitlement raised the app's
limit from 3360 to **6144 MiB**; Metal's working set is 5461 MiB, so the GPU
budget is 2457 MiB. Peak footprint per step, MiB:

| RAW | Size | Open | Edit | Export (tiles, time) | After `release_caches` |
|---|---|---|---|---|---|
| Sample DNG | 4 MP | 556 | 577 | 675 (1, 0.9 s) | 171 |
| GFX 100 II, uncompressed, 198 MiB | 102 MP | 808 | 794 | **3321** (48, 48 s) | 1632 |
| GFX 100 II, compressed, 58 MiB | 102 MP | 869 | 1016 | **3589** (48, 53 s) | 1676 |
| X-Trans, 56 MiB | 26 MP | 607 | 603 | 1280 (12, 19 s) | 581 |

Previews (Android's 4.4 MP cap, bounded rawler) stay under ~1 GiB even at
102 MP: 2.5–3 s for the first frame, ~440 ms per edit. Nothing was killed.

Findings:

- **Exports decode the whole frame to `f32` on iOS.** `ExportSource::open_path`
  skips the compact 16-bit `CompactRawSensor` (Android's path) wherever
  `prefers_apple_raw()`, so tiled exports match whole-frame renders from
  Apple's decoder on macOS. Phase 0 made that true on iOS, so a 102 MP export
  holds a 1.2 GiB `f32` source (`source_kind: full-f32`) before rendering.
  3.3–3.6 GiB fits the 15 Pro's 6 GiB limit, but not the ~3.3 GiB limit
  without the entitlement, nor smaller iPhones'. And with the preview cap on,
  previews come from rawler while exports come from Apple's decoder.
- **Memory stays high after an export.** `release_caches` resets the engine
  session, but 1.6 GiB stays until the next render; likely Apple's cached
  `CIRAWFilter` / Core Image caches (`apple_raw.m`) or wgpu's buffer pool.
  To check before phase 3.
- The X-Trans test file is 26 MP, not 40 MP; the plan's 40 MP X-Trans case is
  still untested.

### Compact exports under a memory policy

`ExportSource::open_path` now takes the compact sensor wherever a memory
policy is set (`SPEKTRAFILM_MAX_PREVIEW_SOURCE_PIXELS`), Apple RAW or not;
desktop is unchanged (`tests/tiled_export_memory_bounded.rs`). On the same
iPhone, export peak footprint, MiB:

| RAW | `full-f32` before | Compact (`bayer-sensor` / `xtrans-sensor`) |
|---|---|---|
| GFX 100 II, uncompressed | 3321 (48 s) | 1271–1309 (71–152 s) |
| GFX 100 II, compressed | 3589 (53 s) | 1133–1385 (86–188 s) |
| X-Trans 26 MP | 1280 (19 s) | 788–842 (29–33 s) |

Under half the memory, but slower: each tile is demosaiced from the sensor
on the CPU. Times rose across back-to-back runs as the phone warmed up, so
take the lower figures. Metal reports 1 MiB allocated after
`release_caches`; the 400–700 MiB the app keeps is CPU memory (static
engine tables and the allocator), not the GPU.

### Core Image, in tiles

`ios/Negs/CoreImageProbe.swift` asks Core Image alone (no engine) for what a
native `ExportSource` would need: `CIRAWFilter` rendered region by region
into one reused RGBA float buffer, and a `scaleFactor` preview.

| RAW | Preview (time, peak) | Export tiles (tiles, time, peak) | Decoder |
|---|---|---|---|
| GFX 100 II, uncompressed | 1.5 s, 951 | 30 × 2121², 2.4 s, 523 | RAW 8 |
| GFX 100 II, compressed | 1.7 s, 1290 | 30 × 2121², 9.0 s, 1218 | RAW 8 |
| X-Trans 26 MP | 5.4 s, 391 | 6 × 2121², 0.6 s, 526 | RAW 8 |

Peaks include 300–900 MiB that the engine run before it left behind; Core
Image's own share is ~300 MiB per file. Developing all 102 MP takes seconds
where the compact source spends most of a minute, and no full frame is ever
held. Fujifilm RAFs get RAW 8 here, not 9. The probe uses Core Image's
default settings; `apple_raw.m`'s white balance, highlight recovery and lens
correction still have to carry over.

### Native export source

`apple_raw.m` now shares its filter setup (`configure_filter`) between
whole-frame reads and new region reads (`sf_apple_raw_open` / `_render` /
`_close`): one held `CIRAWFilter`, developed full size and upright, rendered
a tile at a time; tiles past the edges repeat the edge pixels.
`spektrafilm_io::raw::AppleRawRegion` wraps it (and declines everything where
Apple RAW isn't built), and `ExportSource::AppleRaw` (`source_kind:
apple-region`) uses it under a memory policy, falling back to the compact
sensor when Apple declines the file, or when Negs would lens-correct it
itself, which needs the whole frame. Desktop is unchanged.

iPhone 15 Pro, export peak footprint (MiB) and time:

| RAW | `full-f32` | Compact | `apple-region` |
|---|---|---|---|
| Sample DNG | 675 | | 691, 0.9 s |
| GFX 100 II, uncompressed | 3321, 48 s | ~1300, 71 s+ | **1025, 46 s** |
| GFX 100 II, compressed | 3589, 53 s | ~1300, 86 s+ | **858, 51 s** |
| X-Trans 26 MP | 1280, 19 s | ~820, 29 s | 724, 21 s |

As fast as holding the whole frame, at under a third of its memory.

**Does it match a whole-frame Apple export?** The spike exports each RAW
both ways (memory policy off, then on) and compares the pixels:

- Sample DNG (1 tile) and X-Trans (12 tiles): identical files.
- GFX 100 II (48 tiles): 0.23% and 0.49% of samples differ, by up to 34 and
  55 of 255.

`CoreImageProbe.compareRegions` traces that to Core Image itself: for the
GFX RAF (RAW 8), the whole frame twice is identical, but tiles of 2121,
tiles of 1000 and the whole frame all differ from each other in ~2.2% of
pixels (worst 0.027 in linear light), spread through the frame, not at the
seams, and not from highlight recovery. Core Image's development of this
file depends on the region rendered, so no margin makes tiles match. The
`tiled_export` rule that tiles match the whole frame can't hold exactly for
such files; the differences are Core Image's, at its own precision.

`crates/spektrafilm-io/tests/apple_raw_region.rs` checks regions against the
whole frame on the sample DNG; it needs Core Image rendering, so it runs on
macOS outside a sandbox (it fails inside one, at the whole-frame read, as
`apple_raw_filter_cache_is_bit_identical_across_settings` does).

### Apple previews under a memory policy

Under a preview cap, where Apple RAW is built in, the engine now asks Apple
first: `raw::decode_apple_capped` develops the RAW no larger than the cap
through Core Image's `scaleFactor` (a pixel cap alongside `max_long_side` in
`apple_raw.m`). Whatever Apple declines falls back to bounded rawler, with an
`INFO apple declined … for a bounded preview` line. Desktop sends no cap, so
it is unchanged. Previews and `apple-region` exports now come from the same
decoder.

iPhone 15 Pro, iOS 27, preview cap 4.4 MP (peak MiB):

| RAW | Quick preview | Settled | Edit | Export (`apple-region`) |
|---|---|---|---|---|
| Sample DNG, 4 MP | 488 ms, 359 | 435 ms, 545 | 522 ms, 603 | 0.7 s, 657 |
| GFX 100 II, 102 MP, 198 MiB | 1688 ms, 593 | 411 ms, 581 | 421 ms, 644 | 45 s, 876 |
| GFX 100 II, 102 MP, 58 MiB | 1443 ms, 936 | 408 ms, 870 | 418 ms, 911 | 120 s, 1376 |
| X-Trans, 26 MP | 2132 ms, 1192 | 488 ms, 1330 | 438 ms, 1482 | 14 s, 1489 |

- The first frame of a 102 MP RAW takes 1.4–1.7 s, down from rawler's
  2.5–3 s. All four files read "developed by apple".
- The 58 MiB GFX export's 92 s render (46 s before) came last in a long run,
  likely heat; it needs a cool rerun before it counts.
- Peaks rise across the run as files are opened one after another in one
  process; the first file's numbers are the clean ones.

### Minimum iOS 26

The app now targets iOS 26 (`project.yml`, the Xcode target and
`build-engine.sh`): highlight recovery on `CIRAWFilter` needs no
availability check. iOS 27 adds Apple RAW 9 for more cameras (its models
download on demand, `downloadResources`), and `plannedPeakMemory` on
`CIRenderInfo`, which could size tiles from Core Image's own estimate. These
can be used behind `#available(iOS 27, *)` without raising the minimum again.

## Phase 3 results (in progress)

The editor at Android's scope is in `ios/Negs/Model` (a port of Android's
Editor, Params, Catalog, Controls, Crop, Border, ExportOptions and
SessionStore) and `ios/Negs/Views` (SwiftUI, iOS 26). The phase 2
measurement spike still runs with the `-spike` launch argument.

- `Engine.swift` runs the photograph's renders and exports before stock
  previews, as Android's Engine does, and passes export progress on as it
  arrives.
- The preview is drawn as it exports: the crop, straightening, flip and
  turn, then the border (the 120 frame from `data/borders`, 35mm strips from
  `border_preview`, cached in Caches) and the vignette, a SwiftUI Metal
  shader (`Views/Vignette.metal`, Android's AGSL).
- The session keeps the photograph's path relative to Application Support,
  since the app container's path changes between installs.

Checked in the iPhone 18 Pro simulator (iOS 27.2): open the sample, stock
tiles, change film, Exposure slider, undo, crop and straighten, vignette,
solid and 35mm borders, export to Share (a 1346 × 2016 JPEG), and restore
after relaunch. Not yet checked: Photos and Files pickers, Save to Photos
and Files, the brightness match note, hold for original, and large RAWs on
the iPhone 15 Pro.

## Phase 4 results

- **Presets:** the last tab, as on Android. `Model/Presets.swift` ports
  Android's PresetName, PresetLibrary (the same files and `.order.json` as
  desktop and Android, in Application Support/presets) and PresetLink (the
  web's links: a version byte and raw DEFLATE, here Apple's Compression).
  New, apply, rename, delete, move, import `.json` from Files, share (the
  file and its web link), save to Files, and paste a link with a
  PasteButton, which reads the clipboard only when tapped, so iOS doesn't
  ask. Tiles preview the photograph through each preset.
- **LUT:** More › Export LUT… writes a 33³ `.cube` through the engine and
  saves it to Files.
- **Language:** iOS's own: the phone's language, or Settings › Negs ›
  Language. `ios/sync-strings.py` makes `zh-Hans.lproj/Localizable.strings`
  from the web's dictionary, Android's and `ios/Negs/zh-CN.ios.jsonc` (iOS's
  own 45 strings), keeping only keys the Swift sources use: 321 now.
  `--check` fails if the file is stale or a shown label has no translation.
  `tr()` keeps the web's English keys and `{name}` holes; SwiftUI's literal
  labels read the same table.

Checked in the iPhone 18 Pro simulator: save a preset, its tile and ring,
apply it over another film (with undo), share and copy its link, paste the
link back as "Kodak Ektar 100 2", export a LUT (35,949 lines), and the
interface in 简体中文 after choosing it in Settings. Installed on the iPhone
15 Pro; not checked there.

## Phase 5 results so far

- **Sidebar:** at regular width (iPad, and large iPhones in landscape) the
  inspector is a sidebar, 320–400 pt wide, beside the photograph; crop
  mode puts its bar under the photograph and dims the sidebar. Compact
  width keeps the phone's three-height panel. The app now lists every
  orientation for iPad, which iPad multitasking needs.
- **Keyboard:** `Views/EditorCommands.swift` fills iPadOS's menu bar and
  the ⌘ shortcut list: Open from Photos ⌘O, Open from Files ⇧⌘O, Undo ⌘Z,
  Redo ⇧⌘Z, Export ⌘E, Export LUT ⌥⌘E, Crop ⌘K (as the web), Rotate ⌘R and
  ⇧⌘R, the inspector's tabs ⌘1–⌘9. Return and Escape finish or cancel a
  crop; `\` held shows the original, as on the web. The web's bare C and
  R would fire while typing in the stock search, so they take ⌘ here.
- **Pencil and pointer:** in crop mode, a hovering Pencil tip or trackpad
  pointer highlights the corner, edge or frame a touch would grab. Pencil
  squeeze shows the original while held; double-tap switches to it and
  back, unless the user set double-tap to do nothing.

Checked in the iPad Air 11-inch simulator: the sidebar with the sample
open, its stock tiles, crop mode. The iPhone 18 Pro layout is unchanged.
Not checked: the shortcuts, hover and Pencil, which need a hardware
keyboard, trackpad or Pencil (the simulator here runs without its window).

## Open questions

1. **Agree the engine split with Noah** before phase 1 lands upstream: it
   moves `spektrafilm-native/src/main.rs` into `lib.rs`.
2. **iPhone first or iPad first?** The plan follows Android (phone first,
   iPad layout later).
3. **Minimum iOS:** 18 assumed.
4. **Bundle ID for release:** local device builds use
   `com.boyangeorgiev.negs`; `project.yml` keeps the placeholder
   `com.negs.ios` for the simulator. Pick the App Store ID before TestFlight.
