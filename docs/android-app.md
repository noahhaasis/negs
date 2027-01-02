# Android app

A native Android app (Kotlin, Jetpack Compose) with the web app's
one-photo workflow: open a photo, develop it, export it. Folder `android/`.

## How it fits together

```
Compose UI (android/app/src/main/java/dev/negs/app)
  Editor.kt       the edit, the render pump, previews, export, brightness
                  match, LUT export, favourites, presets (web/app.js)
  Presets.kt      preset names, the presets folder, web preset links
  Controls.kt     the inspector's controls (web/controls.js)
  LabScan.kt      the lab scanners: choosing one, its defaults and names
  Crop.kt         crop geometry and the crop session (web/crop.js)
  Border.kt       border settings and layout (web/border.js)
  ui/             photo view, crop editor, sheet with tabs, stock grid
  Engine.kt       starts the engine process, JSON lines over stdin/stdout
        │
        ▼
libspektrafilm_native.so: crates/spektrafilm-native, the desktop apps'
helper, built for aarch64-linux-android and run as a separate process
```

The engine is the desktop helper unchanged, not a new JNI crate: the same
protocol, caches and exports as the Windows/Linux apps. Android only lets an
app run programs from its native library directory, so the helper ships as
`lib*.so` with `useLegacyPackaging` (unpacked on install).

Its own process is the resource management the browser didn't give us:

- The photograph's memory (≈450 MB resident for 24 MP) is outside the UI's
  heap. If the engine is killed, the editor stays up, the next request
  starts it again, and every request names the photo, which it reloads.
- `onTrimMemory`: out of sight, the engine's preview caches go; in the
  background (`TRIM_MEMORY_BACKGROUND`) the engine exits, and returning
  renders again.
- `MemoryPolicy.kt` sets limits from measured RAM (`ActivityManager`), not the
  web's `pointer: coarse`: the GPU admission budget (2/5 of RAM, through
  `SPEKTRAFILM_WGPU_MEMORY_LIMIT_MB`), the diffusion FFT grid budget (160 MiB
  under 6 GB, 512 MiB under 10 GB, exact above), bounded preview decoding,
  and previews at the screen's size.
- Full-resolution exports use the engine's memory-bounded `export_tiled`
  command directly to disk (no full-size preview write), with streaming
  progress updates, cooperative cancellation, and format/quality/colour-space/
  bit-depth/metadata options.
- 35mm border previews are rendered on demand via `border_preview` from
  `material.png` instead of bundling ~50 MB of pre-rendered border PNGs.
- Editor state includes undo/redo, live film/output histogram, control help
  tooltips, horizontal flip, and process-death restoration.

Engine changes: `target_os = "android"` joins Linux in the Vulkan cfgs
(capacity checks, software-adapter rejection) and joins Windows/wasm in using
the plain dgemm loops instead of OpenBLAS.

## Build and run

```sh
android/build-engine.sh                  # engine → app/src/main/jniLibs (NDK 28, API 29)
cd android && ./gradlew assembleDebug    # needs local.properties sdk.dir
adb install -r app/build/outputs/apk/debug/app-debug.apk
android/smoke-engine.sh [photo]          # the engine alone over adb: catalog, render, save
```

Toolchain: `sdkmanager "ndk;28.2.13676358" "platforms;android-35"
"build-tools;35.0.0" emulator`. `build-engine.sh` adds the Rust target,
`aarch64-linux-android`, to the toolchain in `rust-toolchain.toml`.
The emulator must be 35.x or newer for the API 35 image (31.2 boot-looped).

## Tested on the emulator (Pixel 4, API 35, arm64, 4 GB)

- Engine over adb: Vulkan through the emulator to the Mac GPU; a 24 MP
  render in ≈2 s, JPEG saved.
- App: data unpacked on first launch, catalog, sample opened, 2280×1520
  settled preview in ≈0.4–0.6 s, stock tiles with previews, Exposure drag
  (interactive frames, then settled), export to Pictures/Negs with Share.
- Engine killed (`kill -9`) mid-session: UI stays, next edit restarts it.
- `am send-trim-memory dev.negs.app BACKGROUND`: engine exits; reopening
  restarts it and renders.
- Crop: aspect ratios, landscape/portrait, straighten (dial and slider),
  quarter turns, Back cancels. The preview and stock tiles show the crop;
  the export is cropped the same way. Handles near the screen's edges are
  kept from the back gesture.
- Borders: solid, keyline, the 120 film frame and the 35mm strip (with the
  film's edge print, turned for portrait) preview as they export; a
  6384 × 5880 35mm export matched the preview.
- Border colours: desktop's White, Black, Warm and Cream, the app's Paper white
  and Grey, and Custom (hex and RGB sliders; one undo step); a preset's other
  colour shows as Custom.
- Match camera brightness on the sample DNG: −0.33 EV, solved in ≈1–2 s
  (`brightness_reference`, then `place_exposure`); Exposure is the offset
  above it; turning it off keeps the brightness; an export waits for a
  pending match.
- Export LUT… (⋮ menu): a 33³ `.cube` through the system's save dialog.
- Favourites: web's defaults, star or long-press a tile, kept in prefs.
- Presets: Import… (several files; one refused with the engine's reason),
  tiles with the photo developed through each, tap to apply (film, paper,
  Lab, and the Prep sliders if the file carries them; the Prep exposure stays,
  and the brightness match re-solves; one saved from a
  [choice of settings](presets-design.md#choosing-what-a-preset-saves) changes only those and
  brings its border), the New preset sheet on API 33 (portrait, landscape,
  360×740 dp, Chinese; saved files match the ticks; ticks and name survive
  rotation and process death; saves after the engine is killed; keyboard
  Done saves nothing), tiles that name what a preset leaves alone and draw
  its border or the photo's,
  Rename, Move earlier/later, Delete, Share… (the file plus a web link; the
  link decodes with web/presets.js), a web link shared to Negs, a preset
  file shared to Negs ("name 2" on a clash), applying with no photo open,
  Save as file… (byte-identical to the imported file), a tapped `/try` link
  (app closed and open; added once across a turn, process death and a return
  from recents; without a preset it only opens the app; emulator, with the
  link allowed by hand).
- Lab scanners: each on a colour negative, a black-and-white film and a
  slide, Raw negative and back to paper; undo and redo; restart; a preset
  saved with a tuned Noritsu and applied after Reset adjustments. With Auto
  balance on Density + Colour, a full-size tiled TIFF export matched the
  preview (mean difference 0.2 of 255 over a 16 × 12 grid, no visible seams).
  Phone and tablet (1280 × 800 dp) layouts.

## Lab scanners

As desktop. The paper list starts with the Lab Scanners
group (Frontier, Noritsu, Neutral and, for negatives, Raw negative), with
tiles rendered on the photograph. A scanner stays chosen through a film
change and the remembered paper comes back with any paper tile. Scan film
directly is offered for slide films only.

While a scanner is on, the Scan tab starts with the Lab Scanner section
(Controls.kt); sliders the edit leaves at `null` show the film's own value for
that scanner, from the catalog's `lab_scan`, and Reset returns them to
`null`. The Print tab and Film Base show as skipped, and the scanner is named
where the paper would be: the Stock header, presets and LUT file names.

With Auto balance on Density only or Density + Colour, the scanner sets the
brightness, so Match camera brightness isn't solved: a match of 0 EV is applied
(the Exposure offset stays, exports don't wait), and the note under Exposure
says so. Turning Auto balance off or choosing a paper solves again.

## Presets

As desktop's library (docs/presets-design.md), not the web's one-at-a-time
import: one `<name>.json` per preset in `files/presets/`, with desktop's
`.order.json`, name rules and name keys, so files move between the apps
unchanged. The engine's `preset_import` / `preset_export` read and write
them.

New preset opens a sheet (ui/PresetSheetUi.kt) with desktop's
[choice of settings](presets-design.md#choosing-what-a-preset-saves): the
groups and the settings changed on this photograph (PresetSheet.kt,
PresetEdits.kt), on a copy of the edit and border taken as it opens and kept
in saved state. `preset_export` gets the ticks as `selection`, and the
border. The ticked groups are remembered after a save.

The tiles are the helper's `thumbnail` with `preset`, keyed on the
photograph, its crop, the preset, and what of the edit shows through it: the
film or paper it leaves and the params outside `preset_import`'s `takes`.
The preset's border, else the photograph's, is drawn over that picture in
Compose (`drawPresented`), so a border change renders nothing.

Incoming: preset files opened with or shared to Negs are added to the
presets, and so is a `#preset=` link, shared as text or tapped
(`https://getnegs.com/try`, with or without the slash). A tapped link without
a preset only opens the app. Share… sends the file with the link as text;
Save as file… writes a copy through the system's save dialog.

Android opens tapped links in Negs by itself only once the site serves
`https://getnegs.com/.well-known/assetlinks.json` (as `application/json`,
without a redirect):

```json
[
  {
    "relation": ["delegate_permission/common.handle_all_urls"],
    "target": {
      "namespace": "android_app",
      "package_name": "dev.negs.app",
      "sha256_cert_fingerprints": [
        "9A:CC:FC:99:26:D6:71:EF:F4:24:31:0A:65:86:B7:C1:AC:88:2B:B0:DA:A0:6F:DE:7A:0B:4F:7A:41:3E:B9:8A"
      ]
    }
  }
]
```

The package is `applicationId` in `android/app/build.gradle.kts`. The
fingerprint is the release certificate's (`CN=Negs`), read from a published
APK with `apksigner verify --print-certs`; a new signing key needs a new one.
Until the file is there the links open in the browser, unless allowed by hand
(app info › Open by default). A debug build has another certificate:
`adb shell pm set-app-links-user-selection --user 0 --package dev.negs.app true getnegs.com`.

Desktop sorts by dragging; here the tile menu has Move earlier/later.

Not testable here: real phone GPUs (Mali/Adreno drivers, speed), memory
behaviour on a real 4–8 GB phone. Needs one device or Firebase Test Lab.

## Language

Settings › Language: English or 简体中文, else the phone's language. As on
the web, strings pass through `tr()` (I18n.kt) with their English as the
key, against web/locales/zh-CN.js (copied into the assets at build time)
and then `app/src/main/assets/locales/zh-CN.android.jsonc`, the app's own
strings the web doesn't have. Switching redraws at once; messages already
shown stay as they were. `node android/check-i18n.mjs` checks that every
string the app shows has a translation and every app-own entry is used.

## Not done yet

- Presets: drag to sort; negative scans' preset rules (the app has no
  negative scan).
- The crop isn't kept per photo (the web app doesn't either).
- Thumbnails run at the interactive slot; a settled `preview_long_side` in
  the helper would keep the preview's resample identical to the web's.
- Remaining APK size: 21 MB LUTs (the 50 MB pre-rendered 35mm border PNGs
  have been replaced by on-demand `border_preview` rendering).
- Comparing Android exports with the Linux/Windows Vulkan goldens.
