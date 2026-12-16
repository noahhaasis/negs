# The GPUI app on Linux (Phase 7a)

Branch `gpui-linux-port`, started 2026-12-16 from `gpui-windows-port`
(`8da37e1e`). The Linux checkout is the worktree `~/Work/Negs-gpui-linux` on
the Omarchy box, fed from the Mac over ssh (`git push pc:/home/noah/Work/Negs
gpui-linux-port:refs/remotes/mac/gpui-linux-port`, then `merge --ff-only`
there), never through GitHub. The packages (Arch, per-user bundle, AppImage,
Flatpak) now ship the GPUI app; the GTK4 app
(`linux/src`) is still in the tree, unbuilt, until it is removed (checklist
at the end).

## Build and run

The engine as before (`spektrafilm-native`, `spektrafilm`, `spektrafilm-f64`
from the root workspace), then the app:

```sh
cargo build --release --manifest-path app/Cargo.toml
SPEKTRAFILM_ROOT=$PWD app/target/release/Negs [photo or folder]
```

GPUI needs no GTK: at run time it loads `libwayland-client`,
`libxkbcommon(-x11)`, `libxcb`, fontconfig/FreeType and the Vulkan loader
plus a driver. Open and Save dialogs go through `xdg-desktop-portal` and a
FileChooser backend (gtk, gnome, kde or hyprland's); Show in Files uses
`dbus-send` (`org.freedesktop.FileManager1`), else `xdg-open`.
`NEGS_PROFILE_DIR` isolates settings, as on the other platforms.

## What changed for Linux

- **Build**: GPUI's HTTP client pins `xattr 0.2.3`, which names
  `libc::ENOATTR`, gone from libc 0.2.187+ on Linux. Vendored with the one
  constant changed (`vendor/xattr`, `vendor/README.md`), patched in through
  `app/Cargo.toml`.
- **Open**: the portal's file chooser picks files *or* folders, so on Linux
  File › Open… (Ctrl+O) asks for a photograph and File › Open Folder…
  (Ctrl+Alt+O) for a folder; the empty canvas says so. Folder drops work as
  before.
- **Titlebar**: GPUI hit-tests `WindowControlArea` only on Windows. On Linux
  the title area moves the window on a press (`start_window_move`),
  maximises on a double click and shows the compositor's window menu on a
  right click (`titlebar::drag_area`). Minimise, Maximise and Close are
  drawn and clickable only when the compositor leaves decorations to the app
  (`draws_own_controls`): GNOME, where Negs asks for client decorations
  because Mutter lacks `xdg-decoration` and GPUI would otherwise report
  server decorations nobody draws. Hyprland, Sway and KDE decorate
  themselves, so the band shows the menus and title only.
- **App id** `io.github.noahhaasis.negs`, the desktop file's name, so the
  icon and the Omarchy opacity rule (`linux/omarchy`) apply.
- **One Negs per profile**: a second launch hands its photograph to the
  running window over a Unix socket in `$XDG_RUNTIME_DIR` and exits
  (`win.rs`), as `WM_COPYDATA` does on Windows; the window comes forward.
- **Trash** follows the freedesktop.org spec: `$XDG_DATA_HOME/Trash/files`
  plus an exclusively created `info/<name>.trashinfo` (path, local deletion
  time), removed again on Undo, so file managers list and restore it.
  Menus say Trash and Show in Files.
- **Settings** is a child window (`WindowKind::Floating`, the toplevel's
  parent set), which tiling compositors float as a dialog. Wayland
  compositors keep a floating window at the size they configured, so it can't
  fit each page's height as on the Mac and Windows: on Linux it keeps 780 DIP
  (less on short screens) and the page scrolls.
- **UI font**: GPUI's Linux text system knows no generic family and its own
  default (IBM Plex Sans) is rarely installed. Negs asks GNOME's `font-name`
  setting (what GTK apps show; Adwaita Sans on Omarchy), else fontconfig's
  `sans-serif`, on a thread started at launch (~20 ms).
- **Reduced motion** from GNOME's `enable-animations`, read once by that
  thread. **Low power** when the ACPI platform profile is `low-power`
  (power-profiles-daemon's power saver).
- **Help** has no Check for Updates: distribution packages update Negs.
- **JPEG decoding** (embedded RAW previews, thumbnails, JPEG photographs) at
  a DCT scale with `jpeg-decoder`, as ImageIO and WIC do on the Mac and
  Windows: the Nikon Z f's 3984×2656 preview for the canvas went from 451 ms
  to 68 ms, strip thumbnails from 40–55 ms to 13–25 ms each.
- **Engine data** is also found in `<prefix>/share/negs/data` beside
  `<prefix>/lib/negs`, the package layout `linux/stage.py` makes, and in the
  GTK launcher's `NEGS_DATA_DIR`.
- **Startup report**: `NEGS_LAUNCH_MONOTONIC_US` (CLOCK_MONOTONIC at `exec`,
  as the GTK app reads it) makes the stamps count from the launch; new stamps
  `main_entered`, `platform_ready`, `fonts_registered`, `window_opening` and
  `first_picture_on_screen` (the camera's preview or a kept develop).

## Verified on Omarchy

Hyprland 0.56.2 (Wayland), GTX 1660 Super with driver 615.78, 12 threads,
15.9 GB, 3440×1440 at 1.25. GUI checks ran on a headless Hyprland output so
the real screen stayed free; keys came from `wtype`.

- Opens a RAW, develops on the GPU (wgpu/Vulkan), histogram, inspector,
  stock names, strip; folder of 148 and of 3,000 photographs; grid with
  stars, picks, rejects and selection; Light Table and Contact Sheet themes;
  the open and fold flights.
- Settings floats; Ctrl+O and Ctrl+Alt+O open the portal's chooser (titles
  Open File / Open Folder).
- A second `Negs photo.jpg` with the same profile opened it in the first
  window and exited 0.
- Delete → Return moved the photograph to the trash with a valid
  `.trashinfo`.
- Tests on Linux: `negs-app` 301 passed (2 ignored), `app` 141 passed. One
  test assumed a hidden-file flag Linux doesn't have; it now uses a dot
  name there. macOS: 301 and 140 passed.
- After the system update (Hyprland 0.57.2, NVIDIA 620.85, same day) the
  packaged per-user bundle opened and developed a RAW on the GPU again
  (0.48 s) on Wayland, and under XWayland (see X11 below).

## Performance: GPUI vs the GTK4 app on the same PC

Same commit, same engine binaries, same photograph (`DSC_0262.NEF`, Nikon Z f,
24 MP), warm caches, each app with its own settled profile. Startup is 8
launches each, alternating (ABBA), shipping profile (thin LTO, 1 codegen
unit), on a 60 Hz headless output; ms from `exec`, medians.

| Startup | GPUI | GTK4 |
|---|---|---|
| `main` entered (dynamic linking) | 3 | 24 |
| inspector shown | 224 | 441 |
| first frame (GPUI composited / GTK presented) | 237 | 372 |
| window announced by Hyprland (`openwindow`) | 259 | 369 |
| camera preview on screen | 357 | 650 |
| developed photograph on screen | 1567 | 2696 |

Before the JPEG change the GPUI preview came at ~650 ms too.
`Application::new` takes ~175 ms of GPUI's 259: Blade creates the Vulkan
context there, and cosmic-text loads all ~800 system font files (a font
config of one family saved ~25 ms). Overlapping the two would need a GPUI
patch.

| After developing, idle (median of 3) | GPUI | GTK4 |
|---|---|---|
| app PSS | 275 MB | 284 MB |
| engine helpers | 1, 545 MB | 2, 593 MB |
| app CPU while idle | 0.7 % | 0.4 % |
| threads | 32 | 19 |

| Size (shipping profile) | GPUI | GTK4 |
|---|---|---|
| binary | 37.9 MB (33.2 stripped) | 3.5 MB (3.0 stripped) |
| shared libraries linked | 11 (Wayland, Vulkan, fontconfig loaded at run time) | 115, ~104 MB (GTK4, libadwaita…) |

The library's motion (GPUI only; the GTK app has no strip or grid),
`NEGS_FRAME_BENCH` on 148 photographs, 60 Hz:

| Phase | fps | frame p99 | frames > 25 ms | UI thread CPU |
|---|---|---|---|---|
| strip fling | 59.5 | 17.0 ms | 2 of 238 | 26 % |
| grid fling | 59.7 | 16.9 ms | 2 of 358 | 7 % |
| grid opens (flight) | 60.2 | 16.9 ms | 0 | 31 % |
| grid folds (flight) | 60.2 | 16.8 ms | 0 | 31 % |

Large folder (`scripts/prerelease_bench.py run --machine linux`, 3,000 hard
links, fresh profile so thumbnails load throughout, two runs;
`release/bench/linux/0.21.0.json` is the Linux baseline): strip 59.4 fps,
grid 59.8 fps, flights 60.2–60.7 fps, opening photographs 55.3 fps (p95
22.7 ms); UI thread idle 1.4 % while 1,257 previews were read.

Not measured: slider-drag latency (the box has no pointer injection;
`ydotool` isn't installed) and export times (same engine as the GTK app).
Developed thumbnails use one helper on this PC: `sheet_rules::helpers`
wants 16 GB for two and it reports 15.9 GB (the same under Windows).

## X11 and GNOME

Both were tested in containers on the PC, which left Noah's session alone
until the GNOME one didn't (below).

- **X11**: in an Arch container with Xvfb (a real X server), openbox as the
  window manager and Mesa's lavapipe as the Vulkan driver, the app opens a
  managed, server-decorated window (`_NET_CLIENT_LIST`, `WM_CLASS`
  `io.github.noahhaasis.negs`), develops the photo (on the CPU there), and
  Ctrl+G and Settings work. The AppImage smoke test (`linux/appimage/smoke.sh`)
  now runs the same way on Ubuntu, Fedora and Arch and fails unless the window
  reaches the screen. Under **Hyprland's XWayland** the window first existed
  and was mapped (`WM_STATE Normal`) but Hyprland never managed it, while the
  GTK app showed (Hyprland 0.56.2, XWayland 24.1.14, NVIDIA 615). After the
  system update installed that morning (Hyprland 0.57.2, XWayland 24.1.15,
  NVIDIA 620) the same packaged build is managed and draws its full window
  under XWayland, on the NVIDIA driver and on lavapipe alike: the bug was
  outside the app.
- **GNOME** (Shell 51, headless, Mesa software GL and Vulkan): the app runs on
  Wayland with client decorations, draws Minimise, Maximise and Close, and
  develops the photo. The Shell stayed in its Overview, so the scripted
  double click and Ctrl+, went to the search field: maximise, Settings and the
  Xwayland run under GNOME are still untested. Taking screenshots needed a
  test-only extension that turns on unsafe mode (`global.context.unsafe_mode`).
- **Lesson**: GNOME Shell 51 needs logind, so that container ran systemd as
  init with `--privileged --cgroupns=host` and the host's cgroup tree
  writable. That systemd took over the host's session: Noah's Hyprland session
  ended and he had to log in again and reboot. Never again on a machine in
  use. For GNOME use a VM (GNOME OS or Fedora Workstation in QEMU/KVM, or
  UTM on the Mac with an aarch64 build), which also gives real input and a
  look by hand.

## Colour profiles

Not done; Linux shows sRGB, as the GTK app did. The pipeline is ready (the
shared `icc::parse`/`transform` used on Windows and the Mac); only
`platform::monitor_icc_profile_bytes_for_display` has no Linux source. What
needs deciding is where the profile comes from:

- **X11**: the `_ICC_PROFILE` (`_ICC_PROFILE_n` per screen) root-window
  property, which colord, dispwin and DisplayCAL set. Clear, and what other
  photo editors read.
- **Wayland**: the compositor owns the output. With `wp_color_management_v1`
  (Hyprland, KWin 6, Mutter 48+) it says what it expects from a surface: if
  it applies the monitor's profile itself (KWin with a profile set in System
  Settings, GNOME with a colord profile), Negs must keep drawing sRGB, or
  the photo is corrected twice. Only where the compositor does nothing could
  Negs apply a profile itself, and Wayland offers no way to fetch one apart
  from colord. On this PC Hyprland has colour management on with the `srgb`
  preset and no ICC profile, and colord isn't installed: sRGB is already
  right here.
- **colord** (D-Bus, system bus): profiles assigned in GNOME Settings ›
  Colour, by output name. A fallback for X11 sessions without `_ICC_PROFILE`.

Proposal: X11 `_ICC_PROFILE`, else colord on X11; on Wayland sRGB, plus
later tagging the surface through `wp_color_management_v1` so wide-gamut
monitors get more than sRGB. GPUI 0.2.2 exposes the `wl_surface` through
`raw-window-handle`, enough to bind the protocol on the same connection.

## Flatpak

The GTK app's Flatpak was portal-only: no home access, files through
document-portal grants (`linux/src/portal.rs` mapped portal paths to host
paths to protect originals and show names). That fit an app that kept edits in
its session. The GPUI app writes a sidecar beside each photo, lists the
photo's folder in the strip and trashes deleted photos, none of which a
single-file grant allows. So the manifest now asks for `--filesystem=home`,
`/media`, `/run/media` and `/mnt`, like darktable on Flathub (it has `host`),
and Show in Files may talk to `org.freedesktop.FileManager1`. In the sandbox
the Trash is the host's (`HOST_XDG_DATA_HOME`) and the single-instance socket
sits in `$XDG_RUNTIME_DIR/app/<id>`. The portal identity code isn't needed
for files under those folders, as the chooser returns real paths there. The
alternative, staying portal-only, would need sidecars kept somewhere else
for portal files, Trash through `org.freedesktop.portal.Trash` (without Undo)
and a strip of one photo: a different app on Flatpak.

## Packages

What changed (all formats share `linux/stage.py`):

- `linux/build.sh` and `linux/cargo.sh` build `app/` (into `app/target`,
  `NEGS_UI_TARGET_DIR` to move it); the `packaged` feature is gone.
  `stage.py` installs `app/target/release/Negs` as `lib/negs/negs`;
  `notices.py` lists the app's crates, the vendored `xattr` included.
- **Arch** (`linux/arch/PKGBUILD`, the AUR and Omarchy recipes from
  `linux/release.py`): depends `wayland libxkbcommon libxkbcommon-x11 libxcb
  fontconfig vulkan-icd-loader vulkan-driver openblas xdg-desktop-portal
  python hicolor-icon-theme desktop-file-utils`, optdepends
  `xdg-desktop-portal-gtk`. `gtk4` and `libadwaita` are gone; `vulkan-driver`
  is now required, as the window needs Vulkan. `check()` runs the app's and
  the shared model's tests. The source archive includes `app/`; release
  metadata checks `app/Cargo.toml`'s version.
- **AppImage**: no GTK, libadwaita or libjpeg-turbo build and no libadwaita
  patch, only OpenBLAS; AppRun only names the data; no LGPL sources tarball.
  `smoke.sh` runs under Xvfb with lavapipe and checks the window composited.
- **Flatpak**: `cargo-sources-app.json` from `app/Cargo.lock` replaces the
  GTK lockfile's; permissions above; the GNOME 51 runtime stays (it has what
  the app needs; `org.freedesktop.Platform` would be smaller).
- **CI** (`.github/workflows/linux.yml`, `release.yml`): runs on `app/**` and
  `vendor/**` changes, installs the new depends (lavapipe for the GUI start),
  AppImage cache keys on `app/Cargo.lock`.
- The app: `NEGS_QUIT_AFTER_MS` (smoke tests), the GTK app's presets and
  settings imported at the first launch (`gtk_import.rs`), and its
  `session.json` (which this app also uses, in its own format) renamed to
  `session-gtk.json`.

Built and checked on the PC from this branch (2026-12-16):

| Format | Size (0.21.0 GTK release) | Checks |
|---|---|---|
| Arch package | 192 MiB (176 MB) | `makepkg` with `check()`: shared model 304, app 141, engine 25 tests; `verify_package.py` (payload, desktop file, CPU engine: 40 requests, f64 and Fast exports) |
| Per-user bundle | 209 MiB (191 MB) | `verify_package.py --require-bundled-openblas`; the AUR and Omarchy recipes generate |
| AppImage | 199 MiB (188 MB) | `smoke.sh` on clean Ubuntu 24.04, Fedora 43 and Arch: payload and engine checks, then the GUI under Xvfb with lavapipe reaches `first_window_composited`; bundles only OpenBLAS; glibc floor from Ubuntu 24.04 |
| Flatpak | 92 MiB (82 MB) | offline build from the vendored crates; inside the sandbox `verify_package.py` passes and no library is missing; permissions as above. The GUI start (`verify.sh`) only runs in CI under Xvfb, as on the PC it would open on Noah's screen |

Sizes are mostly the engine data and the embedded source archive; the GPUI
binary (37 MB) replaces the GTK binary plus, in the AppImage, the bundled GTK
stack. The packaged per-user bundle also ran on the GPU on a headless Hyprland
output (developed in 0.48 s) with a copy of Noah's GTK session: the import
brought over his favourite films, last save folder, export format and scope
height, and renamed the old file.

Found on the way: the live brightness test read `docs/card.jpg`, which release
source archives leave out, so Arch's `check()` failed; that half now skips
when the file isn't there. On a machine whose OpenBLAS is only in the main
checkout's dev sysroot, `package.sh` in a worktree doesn't find it for the
per-user bundle (`--openblas-prefix` by hand); release builds use the system
library.

## Retiring the GTK app

Nothing builds, tests or ships `linux/src` any more. To remove it:

1. Delete `linux/src/`, `linux/Cargo.toml`, `linux/Cargo.lock`,
   `linux/style.css`, and the GTK-only desktop tools `linux/check_borders.py`,
   `check_controls.py`, `check_desktop.py`, `check_engine.py`, `check_lens.py`,
   `check_presets.py`, `check_ui.py`, `desktop_test.py`, `desktop-env.sh`,
   `measure_ui.py`, `prepare_demo.py` and `install_preview.py`.
2. Keep `linux/catalog.json` and `generate_catalog.py` (the web app, the
   shared core and the Windows installer read the catalog; it could move to
   `data/`), `check_install.py` (the per-user installer) and all packaging.
3. Drop the GTK docs from `linux/release.py`'s `SOURCE_PATHS`
   (`linux-ui-parity.md`, `linux-ui-validation.md`, `linux-border-performance.md`,
   `linux-prep-port*.md`, `linux-post-main-validation.md`) and archive or
   delete them with the other `docs/linux-*` and `docs/handoff-*-linux*`
   documents; fix the comment in `crates/negs-app/src/help.rs` that names
   `linux/src/help.rs`.
4. Replace `docs/readme/linux-app.webp` (a GTK screenshot) in both READMEs.
5. Ship one release with the import, then the GTK app's `session-gtk.json`
   and `~/.local/share/negs/presets` can be ignored for good.

Before deleting: one more look for GTK features users rely on that the GPUI
app lacks. Known: none in editing (the GPUI app is a superset); the GTK app's
own preview cache keyed on `payload.json` has no counterpart (the GPUI app
has its own thumbnail and develop caches).

## Also fixed on the way

The app's tests (`negs-gpui`) wrote the real `settings.json`: the shared
crate's scratch profile only applied to its own tests. `negs-app` now has a
`scratch-profile` feature that the app's dev-dependency turns on, so no test
run writes a profile (checked with a fake `HOME`). Until this branch is
merged, running the app's tests elsewhere still resets the GPUI settings of
whoever runs them, as it reset Noah's Mac settings on 2026-12-16.
