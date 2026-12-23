# Vendored crates

## rawler 0.8.0

[rawler](https://github.com/dnglab/dnglab) (LGPL-2.1, see `rawler/LICENSE`)
from crates.io, patched in through `[patch.crates-io]` in the workspace
`Cargo.toml`, `app/Cargo.toml` and `crates/negs-app/Cargo.toml` (the app's
own workspaces build `spektrafilm-io` too). Seven changes:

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

## xattr 0.2.3

[xattr](https://github.com/Stebalien/xattr) (MIT/Apache-2.0, see
`xattr/LICENSE-*`) from crates.io, patched in through `[patch.crates-io]` in
`app/Cargo.toml`. GPUI's HTTP client reads tar files with `zed-async-tar`,
which pins xattr 0.2. That version names `libc::ENOATTR`, which libc 0.2.187+
dropped on Linux (it was an alias of `ENODATA`), so the GPUI app didn't build
on Linux. One change: `src/sys/mod.rs` uses `ENODATA` on Linux and Android.

## gpui 0.2.2

[GPUI](https://github.com/zed-industries/zed/tree/main/crates/gpui)
(Apache-2.0, see `gpui/LICENSE-APACHE`) from crates.io, patched in through
`[patch.crates-io]` in `app/Cargo.toml`. Kept: `src`, `build.rs`, `docs`,
`resources`, `tests`, the licence and README. Left out: `examples` (4.7 MB of
sample code and images) and their `[[example]]` entries in `Cargo.toml`.

Five changes, each marked `Negs:`.

In `src/platform/linux/wayland/window.rs`: a
Wayland window goes back to its floating size when the compositor un-tiles
it without a size. GNOME sends a 0×0 configure ("the client picks") for
Super+Down on a tiled window and for a drag off the screen edge, and GPUI
kept the tiled size, so Negs stayed half the screen wide. Un-maximising a
window that was tiled first gave the tiled size back too. `window_bounds` now
holds only untiled sizes, as GTK's floating size does, and is used for those
configures; an explicit size from the compositor still wins.

In `src/window.rs`: `Window::paint_glyph_sideways`, a glyph turned a quarter
clockwise, for the words on the inspector's side tabs. The shaders already
take a transformation; only `paint_glyph` didn't. And `DispatchEventResult` is
public, as `dispatch_event` already was, so `app/src/bench.rs` can call it.

In `src/platform/windows/events.rs`: the top edge of a window with our own
title bar resizes it (diagonally at the corners over the side frames). The title bar's drag and caption
areas were hit-tested first, so dragging the edge moved the window. A press
there also no longer reaches the app, where a view could take it. Upstream
(`gpui_platform_windows` 0.3.0) has the hit-test order; it does not skip the
press.

In the same file: a press on a title bar area is only the app's if a listener
stops propagation, not if it merely prevented the default, which the window's
focus grab does on every click. GPUI 0.3.0 does the same.

To update: take the new crate from `~/.cargo/registry/src/*/gpui-*`, drop
`examples` and the `[[example]]` tables, and carry the `Negs:` changes over
(or drop one once GPUI does the same).

## libde265 1.1.3

[libde265](https://github.com/strukturag/libde265) by struktur AG (LGPL-3.0, see
`libde265/COPYING`), from GitHub at tag `v1.1.3` (`ba62bf4cfb3242f3bf0a45617ff09e35236e4d82`).
`crates/negs-libheif` compiles the portable C++ fallback decoder (no x86/ARM
assembly) with the `cc` crate so every platform decodes HEIC/HEIF identically
without system libraries or OS codec packs.

Kept: `libde265/` root sources and headers, `extra/win32cond.{c,h}`, `COPYING`,
`AUTHORS`, `README.md`. Left out: SIMD subdirs, encoder, tools, tests, docs,
and build files.

## x265 4.1

[x265](https://bitbucket.org/multicoreware/x265_git) by MulticoreWare (GPL-2.0+,
see `x265/COPYING`), from Bitbucket at tag `4.1` (`1d117bed4747758b51bd2c124d738527e30392cb`).
`crates/negs-libheif` compiles both 8-bit (`EXPORT_C_API=1`, `LINKED_10BIT=1`)
and 10-bit (`EXPORT_C_API=0`, `X265_NS=x265_10bit`) C++ encoders with
`ENABLE_ASSEMBLY=0` so 8-bit and 10-bit HEIC export work uniformly across
Windows, macOS, Linux, and Android.

Kept: `source/common/` root files, `source/encoder/` root files,
`source/dynamicHDR10/hdr10plus.h` (included by `encoder.h`), `source/x265.h`,
`source/x265_config.h.in`, `COPYING`. Left out: assembly subdirs (`x86`, `arm`,
`aarch64`, `ppc`), tests, CLI, and docs.

## libheif 1.23.7

[libheif](https://github.com/strukturag/libheif) by struktur AG (LGPL-3.0, see
`libheif/COPYING`), from GitHub at tag `v1.23.7` (`12a259a5882dd99d45ec5fc77e296a3b620d1e2e`).
`crates/negs-libheif` compiles core libheif statically with built-in
`decoder_libde265` and `encoder_x265` plugins (`ENABLE_PLUGIN_LOADING=0`, no
uncompressed codec, no experimental API).

Kept: `libheif/` core (including `plugins_{windows,unix}.h`), `api/`
(including `heif_experimental.h`, excluded `.cc`), `codecs/` (plus
`codecs/uncompressed/*.h` headers only), `color-conversion/`, `image/`,
`image-items/` (excluding `unc_image.cc`), `sequences/`,
`plugins/{decoder_libde265,encoder_x265}.{cc,h}`,
`plugins/{nalu_utils,encoder_mask}.{h,cc}`, `plugins/encoder_input_check.h`,
`COPYING`, `README.md`. Left out: dynamic plugin loaders (`.cc`),
`codecs/uncompressed/*.cc`, other codec plugins, examples, tests, docs,
fuzzers, and build files.
