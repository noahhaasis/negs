# The GPUI app on Linux (Phase 7a)

Branch `gpui-linux-port`, started 2026-12-16 from `gpui-windows-port`
(`8da37e1e`). The Linux checkout is the worktree `~/Work/Negs-gpui-linux` on
the Omarchy box, fed from the Mac over ssh (`git push pc:/home/noah/Work/Negs
gpui-linux-port:refs/remotes/mac/gpui-linux-port`, then `merge --ff-only`
there), never through GitHub. Packaging still ships the GTK4 app
(`linux/src`); the cutover plan is at the end and waits for Noah's Go.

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

## Open

- **X11**: GPUI's X11 backend starts and renders (stamps up to the developed
  photograph) under Hyprland's XWayland, and the window exists and is mapped
  (`WM_STATE Normal`), but Hyprland never manages it, while the GTK app on
  X11 shows. Needs a real Xorg session (Ubuntu or Mint on X11) to tell a
  GPUI problem from an XWayland one.
- **GNOME** untested: the client-decorated window has working buttons and
  title drag but no resize edges or shadow yet.
- **Monitor ICC**: Linux shows sRGB (colord isn't asked), as the GTK app did.
- **Flatpak**: the GTK app's document-portal path identity (`linux/src/portal.rs`)
  isn't ported; needed before a Flatpak of the GPUI app.
- **Startup**: Vulkan context and font loading in `Application::new`, above.

## Packaging cutover (after Go)

1. `linux/build.sh`: build `app/` (`cargo build --release --locked
   --manifest-path app/Cargo.toml`) instead of `linux/`.
2. `linux/stage.py`: copy `app/target/release/Negs` to `lib/negs/negs`;
   `linux/notices.py`: `app/Cargo.toml` instead of `linux/Cargo.toml`.
3. `linux/arch/PKGBUILD`: depends without `gtk4`/`libadwaita`, with
   `wayland libxkbcommon libxkbcommon-x11 libxcb fontconfig freetype2
   vulkan-icd-loader xdg-desktop-portal`; `check()` runs the app's tests.
4. AppImage (`linux/appimage/bundle.py`): no GTK to bundle.
5. Flatpak: cargo sources from `app/Cargo.lock`; `org.freedesktop.Platform`
   could replace `org.gnome.Platform`; the portal paths first (above).
6. CI (`.github/workflows/linux.yml`): build and test `app/`, cache keys on
   `app/Cargo.lock`.
7. Retire `linux/src` after the first GPUI release installs and updates
   cleanly.
