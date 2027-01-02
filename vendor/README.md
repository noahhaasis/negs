# Vendored crates

## rawler 0.8.0

[rawler](https://github.com/dnglab/dnglab) (LGPL-2.1, see `rawler/LICENSE`)
from crates.io, patched in through `[patch.crates-io]` in the workspace
`Cargo.toml`, `app/Cargo.toml` and `crates/negs-app/Cargo.toml` (the app's
own workspaces build `spektrafilm-io` too). Fourteen changes:

- `std::time::Instant` is `web_time::Instant` in
  `imgop/sensor/bayer/ppg.rs`, `imgop/sensor/xtrans/{bilinear,markesteijn}.rs`,
  `decompressors/crx/decoder.rs` and `dng/writer.rs`, plus the `web-time`
  dependency. `std::time::Instant::now()` panics on `wasm32-unknown-unknown`,
  which killed the browser engine on every Bayer or X-Trans RAW. `web_time` is
  `std::time` natively.
- `RawDevelop::develop_intermediate_owned` (`imgop/develop.rs`) and
  `crop_in_place` (`pixarray.rs`) develop and crop without a second copy of
  the sensor data, for the browser's memory limit on phones.
  `spektrafilm-io` calls `develop_intermediate_owned`, so it no longer builds
  against crates.io rawler. The pixels are bit-identical.
- `RawDevelop` demosaics X-Trans with rawler's own Markesteijn 1-pass
  (`XTransMarkesteijnDemosaic`, `imgop/develop.rs`) instead of its bilinear
  X-Trans demosaic, which averages every same-colour sample in a 5×5 window
  and made Fuji RAWs look blurred by a Gaussian of about 1 to 1.5 px. 1-pass
  matches LibRaw's Markesteijn 3-pass within about 1% at every spatial
  frequency (X-T1, X-E2), and takes about 0.5 s instead of 0.14 s for a
  16 MP frame on an M1 Pro. Bayer and every other sensor are unchanged.
  The row and column probe in `build_hex_lut`
  (`imgop/sensor/xtrans/markesteijn.rs`) adds 48, a whole CFA repeat, so a
  -1 no longer overflows `CFA::color_at` in debug builds; release builds
  wrapped to the same cell, so the pixels are bit-identical.
- `RawDevelop::xtrans` (`XTransDemosaic`, `imgop/develop.rs`) chooses the
  X-Trans demosaic: Markesteijn by default, or the bilinear one, which holds
  about 12 bytes a pixel less at its peak (Markesteijn's cropped copy of the
  mosaic and its green bounds). Only the web's reduced copy of an X-Trans sensor
  over 30 MP (the 40 MP ones) on phones asks for bilinear (`spektrafilm-wasm`,
  `REDUCED_XTRANS_BILINEAR_ABOVE`), which an iPhone otherwise doesn't survive.

- The NEF decoder (`decoders/nef.rs`) allows a dummy decode (metadata only)
  of Nikon HE/HE★ files, which it can't decompress, so `spektrafilm-io` can
  develop LibRaw's sensor data with rawler's metadata for the camera. A real
  decode of those files still fails as before.

- The DNG decoder (`decoders/dng.rs`) keeps the file's AnalogBalance in the
  decoded image's `dng_tags`. iPhone 18 ProRAW stores values already scaled
  by it (AsShotNeutral 1, 1, 1), and `spektrafilm-io`'s Daylight, Tungsten
  and Custom white balance need it to work out the camera's neutral (issue
  #31). As shot is unchanged.

- `decode_strips` (`decoders/mod.rs`) treats a single strip as covering the
  whole image even when `RowsPerStrip` is smaller (Xiaomi 17T DNG preview
  SubIFDs write `RowsPerStrip = 1` with one strip, which previously panicked
  across Rayon workers in `strips[strip]`; issue #62) and returns an error
  rather than panicking when there are too few strips (`strip_data` also
  rejects empty `StripOffsets`, and `JpegDecompressor`/`LJpegDecompressor`
  reject short or too-narrow streams instead of leaving black/sheared rows).
  `dynamic_image_from_ifd` decodes single-strip 8-bit lossy JPEG previews
  directly without widening to `u16` and copying back.

- `TiffAscii::new_from_raw` (`formats/tiff/value.rs`) reads text that isn't
  UTF-8 as Latin-1 instead of replacing it with `!!!INVALID UTF8!!!`, which
  exports carried over as the photographer's name or copyright.

- The Markesteijn demosaic (`imgop/sensor/xtrans/markesteijn.rs`) no longer
  takes its horizontal and vertical estimates for each other in a tile of odd
  width, which only the right edge of an odd-width region has. Tiled exports
  demosaic such regions all over the picture. Even widths, which every X-Trans
  camera in rawler's list has, are bit-identical.

- `RawImage::apply_scaling` (`rawimage.rs`) converts and scales with all
  threads, and `develop_intermediate_owned` keeps a three-channel image in its
  buffer instead of copying it. The pixels are bit-identical; a 24 MP linear
  DNG opens about 75 ms sooner and needs 290 MB less at that point.

- The DNG decoder (`decoders/dng.rs`):
  - moves the CFA pattern back from the active area's corner the right way.
    Only X-Trans DNGs whose active area begins at a row or column that isn't a
    multiple of 3 had wrong colours;
  - scales a linear or monochrome image whose black levels repeat over several
    pixels (BlackLevelRepeatDim), or aren't as many as its white levels, while
    decoding (`RawImage::apply_scaling`, `rawimage.rs`); rawler skipped them.
    What it returns then has black 0 and white 1;
  - keeps LinearResponseLimit in `dng_tags`, for `spektrafilm-io`'s highlight
    reconstruction.

- `correct_blacklevel_cfa` (`imgop/raw.rs`) also scales the last row and
  column of a mosaic of odd height or width, which kept their raw values.
  Even sizes are bit-identical and as fast.

- `RawDevelop` (`imgop/develop.rs`) moves the default crop by the active
  area's corner only after a demosaic, the only step that crops to the active
  area. Linear and monochrome DNGs with such a corner were cropped too far up
  and to the left.

- Damaged DNGs are errors instead of enormous allocations, infinite pixels or
  endless loops: a white level not above black (also in Adobe's DNG SDK), more
  than 2^31 samples, uncompressed images and tags larger than the file, tiles
  of no size (`decoders/{dng,mod}.rs`, `formats/tiff/{entry,reader}.rs`), and
  mosaics under 6 pixels a side (`imgop/sensor/bayer/ppg.rs`). An active area
  past the image's edges ends there.

Tests, benches and `data/testdata` are left out. Remove this directory and
the patches once upstream rawler takes these changes.

## LibRaw 0.23.0-Snapshot202611

[LibRaw](https://www.libraw.org) by LibRaw LLC (LGPL-2.1 or CDDL-1.0, see
`libraw/LICENSE.LGPL`, `libraw/LICENSE.CDDL` and `libraw/COPYRIGHT`), from
[GitHub](https://github.com/LibRaw/LibRaw) at master `d270dbf` (2026-11-18):
the 202611 snapshot, which added Nikon HE/HE★ decoding, and its fixes since.
`crates/negs-libraw` compiles it with the `cc` crate for the native engine,
never for the browser. Negs uses it only for RAW files rawler can't decode,
and only to unpack the sensor data (see `crates/spektrafilm-io/src/libraw.rs`).

Kept: `src`, `libraw`, `internal`, the licences, `COPYRIGHT`, `README.md` and
`Changelog.txt`, unchanged. Left out: the samples, docs, build files, the
RawSpeed, DNG SDK and GoPro integrations, and `src/*/*_ph.cpp` (placeholders
the upstream build doesn't compile either). The build skips the RawSpeed, X3F
and LCMS sources, which are empty without their optional libraries, and
defines none of LibRaw's optional features (OpenMP, zlib, JPEG, LCMS).

To update: download the new snapshot, replace the kept directories and files,
and check `crates/negs-libraw/src/shim.cpp` against `libraw/libraw.h` (it
overrides the Nikon HE tile loops, `nikonhe_decode_loop1`–`3`).

## GPUI 0.3.0

[GPUI](https://github.com/zed-industries/gpui) (Apache-2.0, see each crate's
`LICENSE-APACHE`) from crates.io: `gpui`, `gpui_platform_apple`,
`gpui_platform_macos`, `gpui_platform_windows` and `gpui_platform_linux`,
patched in through `[patch.crates-io]` in `app/Cargo.toml`. Kept: everything except `examples`,
`benches` and their `[[example]]`/`[[bench]]` tables, `Cargo.lock`,
`Cargo.toml.orig` and `.cargo_vcs_info.json`. The app names the platform crates
itself (`app/src/gpui_os.rs`) instead of depending on `gpui_platform`, which
turns on gpui's `windows-manifest`, clashing with the `negs.manifest` that
`app/build.rs` embeds.

Changes, each marked `Negs:`.

`gpui/src/window.rs`: `Window::paint_glyph_sideways`, a glyph turned a quarter
clockwise, for the words on the inspector's side tabs. The shaders already
take a transformation; only `paint_glyph` didn't. Monochrome only (no subpixel
rendering).

Display P3 on macOS
(`gpui_platform_apple/src/{metal_renderer.rs,shaders.metal,text_system.rs}`):
always tag the `CAMetalLayer` with `kCGColorSpaceDisplayP3` (the default sRGB
tag caused macOS to convert Negs' colour-managed canvas a second time while
clipping wide-gamut previews to sRGB; 0.3.0's `WindowOptions::use_display_p3`
sets the same tag but converts nothing), convert GPUI's sRGB UI colours (`hsla_to_rgba` and Oklab
gradients) into Display P3 in the Metal shader so chrome stays accurate, and
rasterise colour emoji into Display P3.

`CursorStyle::None` (`gpui/src/platform.rs`), which 0.2.2 had and 0.3.0
dropped: no pointer at all while the healing and dodge & burn brushes draw
their ring in its place. 0.3.0 only hides the pointer until the mouse moves.
- macOS (`gpui_platform_macos/src/window.rs`): a 1×1 transparent `NSCursor` in
  the view's cursor rects (`blank_cursor`). This replaced the app's own
  `NSCursor` workaround.
- Windows (`gpui_platform_windows/src/util.rs`): no cursor, so WM_SETCURSOR
  sets none.
- Linux: Wayland sets no cursor surface (`wayland/client.rs`: set, restore
  after a hide, pointer enter); X11 uses its invisible cursor
  (`x11/client.rs`). The cursor-name and shape tables only map it so the
  matches stay complete (`platform.rs`, `wayland.rs`).

`gpui_platform_linux/src/linux/wayland/window.rs`: a Wayland window goes back
to its floating size when the compositor un-tiles it without a size. GNOME
sends a 0×0 configure ("the client picks") for Super+Down on a tiled window
and for a drag off the screen edge, and GPUI kept the tiled size, so Negs
stayed half the screen wide. Un-maximising a window that was tiled first gave
the tiled size back too. `window_bounds` now holds only untiled sizes, as
GTK's floating size does, and is used for those configures; an explicit size
from the compositor still wins.

`gpui_platform_windows/src/events.rs`: a press on the top resize strip isn't
given to the app, where a view under it (the menu words, a caption button)
would take it and the window wouldn't resize. 0.3.0 hit-tests that strip
before the title bar's areas, but still offers the app the press.

`gpui_platform_macos/src/window.rs` and `gpui_platform_apple/src/metal_renderer.rs`:
a display tick is skipped while three frames wait to be shown. The display link
can tick at 120 Hz on a ProMotion display that Low Power Mode holds at 60; each
tick then waited for a drawable on the main thread, and a trackpad's events
came late and all at once.

Dropped with 0.3.0, which does the same itself: the Windows top-edge hit-test
order, a title bar press counting as the app's only when propagation stops,
and `DispatchEventResult` being public. Also dropped: the `xattr` patch
(0.3.0's HTTP client no longer reads tar files).

To update: run each crate from `~/.cargo/registry/src/*/` through the same
trimming, and carry the `Negs:` changes over (or drop one once GPUI does the
same). `grep -rn "Negs:" vendor/gpui*` lists them.
