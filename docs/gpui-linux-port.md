# The GPUI app on Linux (Phase 7a)

Branch `gpui-linux-port`, started 2026-12-16 from `gpui-windows-port`
(`8da37e1e`), merged into main 2026-12-16 (`21fa1501`, not pushed). The Linux checkout is the worktree `~/Work/Negs-gpui-linux` on
the Omarchy box, fed from the Mac over ssh (`git push pc:/home/noah/Work/Negs
gpui-linux-port:refs/remotes/mac/gpui-linux-port`, then `merge --ff-only`
there), never through GitHub. The packages (Arch, per-user bundle, AppImage,
Flatpak) now ship the GPUI app, and the GTK4 app (`linux/src`) is removed.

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
  (and Windows) File › Open Folder… (Ctrl+O) asks for a folder and Open
  Photograph… (Ctrl+Alt+O) for a photograph; the empty canvas says so.
  Folder drops work as before.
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
- **GNOME** in a container (Shell 51, headless) got as far as a decorated
  window and a developed photo; the Shell stayed in its Overview, so the rest
  waited for the VM below.
- **Lesson**: GNOME Shell 51 needs logind, so that container ran systemd as
  init with `--privileged --cgroupns=host` and the host's cgroup tree
  writable. That systemd took over the host's session: Noah's Hyprland session
  ended and he had to log in again and reboot. Never again on a machine in
  use. GNOME testing goes on in a VM (QEMU/KVM inside an ordinary container
  on the PC), which also gives real input
  ([handoff-gnome-vm-test.md](handoff-gnome-vm-test.md), done: below).

### GNOME in a VM

Tested 2026-12-16 in QEMU/KVM inside an ordinary (unprivileged) container on
the PC, 4 vCPUs, 6 GB, Mesa lavapipe for Vulkan, input through QEMU's monitor
and window geometry from the Shell (`org.gnome.Shell.Eval` with unsafe mode
on through Looking Glass):

- **Fedora 45 Workstation** live: GNOME Shell 51.0, glibc 2.44. Dev build
  from the branch, the per-user bundle and the Flatpak (GNOME 51 runtime).
- **Ubuntu 26.04.1** desktop live: GNOME Shell 50.1 with Ubuntu's Dock and
  Tiling Assistant, glibc 2.43, FUSE 3 only. The AppImage.

What works, on Wayland with client decorations (GNOME offers no
server-side ones):

- The title bar: drag to move, double click to maximise and back, Minimise,
  Maximise/Restore and Close. Edges and corners resize (fixed, below).
- Super+Left/Right/Up/Down tile, maximise and restore, and dragging a tiled
  window off its edge untiles it; the window goes back to its floating size
  each time, as GNOME Text Editor and Ptyxis do (fixed, below). The same with
  Ubuntu's Tiling Assistant (its "fill the other half" picker comes up after
  a tile, as for every app).
- The size is remembered across launches, maximised included (fixed, below).
- Settings opens as its own window titled "Settings" (fixed, below); Escape
  closes it.
- File › Open and Ctrl+O show GNOME's portal file chooser, modal to the
  window; the NEF opened. Move to Trash asks, then the file is in
  `~/.local/share/Trash` with a correct `.trashinfo` (`gio trash --list`
  shows it) and Ctrl+Z brings it back. Show in Files opens Nautilus with the
  file selected. Opening a second file from the command line hands it to
  the running window.
- At 125 % and 150 % (fractional scaling) the window is sharp and the photo
  fills its frame; the Export dialog and the border colour popover sit where
  they should.
- The UI font follows GNOME's (Adwaita Sans 11 on Fedora).
- Per-user bundle (`install.py --from`): the launcher is found in Activities
  search with its icon, the Shell matches the window to
  `io.github.noahhaasis.negs.desktop`, and the welcome card shows on a new
  profile.
- Under Xwayland (`WAYLAND_DISPLAY` unset) Mutter decorates the window and it
  maximises, resizes and closes.
- AppImage on Ubuntu: runs on a fresh 26.04.1 with only FUSE 3 (its runtime
  needs no FUSE 2) and no libxkbcommon-x11, now that it carries it (fixed,
  below), and with `--appimage-extract-and-run`. With no desktop file Ubuntu's Dock shows it
  under a generic icon, as for any AppImage that isn't integrated.
- Flatpak: found in Activities with its icon after the install, starts
  from there, and reads the desktop's font through the Settings portal
  (Comfortaa set on the desktop showed in the app). Photos in `~/Pictures`
  and on a USB stick (`/run/media/…`) open through the portal chooser and
  from the command line; their sidecars land beside them; Move to Trash
  puts them in the user's Trash (`gio trash --list` shows them, Files
  restores them) and Undo brings them back (fixed, below). The first portal
  call of a session takes about 8 s on this VM before the chooser shows.
- Speed on lavapipe (no GPU, 4 vCPUs): window on screen 0.30 s, preview
  0.64 s, the NEF developed in 30–39 s; the app 405 MB PSS, the engine
  368 MB RSS.

Fixed:

- **Resizing.** A client-decorated window resizes only if the app asks the
  compositor to; GPUI leaves that to the app, and Negs never did, so on
  GNOME its edges didn't resize. `titlebar::resize_edges` lays 5 px bands
  (10 px corners) along the untiled edges that call `start_window_resize`.
  GTK puts its handles outside the window, in the shadow; ours are just
  inside the edge, as Windows' frame does.
- **Untiling.** GPUI forgot the floating size while tiled: Mutter sends an
  empty size when it untiles, and GPUI then kept the tiled size, so the
  window stayed half the screen tall. Fixed in a vendored GPUI 0.2.2
  (`vendor/gpui`, `[patch.crates-io]`, see `vendor/README.md`); reporting
  it upstream: [handoff-gpui-upstream.md](handoff-gpui-upstream.md).
- **Saved size.** GPUI on Wayland knows no displays until the first window
  is up, and `place.rs` threw the saved size away when it couldn't find its
  display. With no displays known it now keeps the size and lets the
  compositor place the window.
- **Settings title.** GPUI on Wayland ignores `TitlebarOptions.title`;
  the Settings window sets its title once it exists.
- **Flatpak desktop settings.** In the sandbox `gsettings` reads the
  sandbox's own defaults (Adwaita Sans, animations on) whatever the desktop
  says (checked in the GNOME 51 runtime: `true 'Adwaita Sans 11'` against
  the desktop's `false 'Noto Sans 11'`, which the portal returned); the app
  now asks the Settings portal there, as GTK does.
- **Flatpak Trash.** Move to Trash put photographs in
  `~/.var/app/io.github.noahhaasis.negs/data/Trash`, where Files doesn't
  look and nothing empties it: the app used `HOST_XDG_DATA_HOME`, which
  Flatpak sets only when the host sets `XDG_DATA_HOME` (GNOME doesn't), and
  fell back to the sandbox's own. In a Flatpak it falls back to
  `~/.local/share` now. Photos on another drive are still copied into that
  home Trash rather than the drive's own `.Trash-1000`, which GNOME would
  use; the specification allows both.
- **AppImage on Ubuntu 26.04.** It stopped at once: libxkbcommon-x11 not
  found. Ubuntu's desktop no longer installs it and `bundle.py` counted it
  as a host library. Bundling it alone then crashed on Fedora 43 under X11
  (`xkb_x11_state_new_from_device`): it reaches into libxkbcommon's
  internals, and the AppImage's older copy met Fedora's libxkbcommon 1.11.
  The pair is bundled now, with libxcb-xkb. The smoke test installs neither
  in its containers any more; installing them is how it had passed.

Two shared-model tests failed the Arch package's `check()` only under load
(the star sprite budget; the match-off test's command order) and were
fixed in the tests. The VM tests ran on builds from before the display
profiles and the latest main were merged in. From the merged branch
(5cbfd611) all packages were rebuilt on the PC: the AppImage passed its
smoke test on Ubuntu 24.04, Fedora 43 and Arch; the Flatpak built; the Arch
package built with `check()` passing (321 shared-model, 146 app and 27
engine tests) and `verify_package.py` passing, then the per-user bundle and
checksums. That last step needs OpenBLAS at `/usr/lib` or in
`target/linux-toolchain/sysroot` of the checkout it runs in; a worktree on
the PC has neither, so it was run with `--openblas-prefix` pointing at the
main checkout's sysroot (CI installs `openblas`).

Title bar buttons (branch `gnome-button-layout`): where Negs draws its own
buttons (GNOME on Wayland) it shows what GNOME's
`org.gnome.desktop.wm.preferences button-layout` says, as GTK windows do:
Close alone under GNOME's default (`appmenu:close`, Fedora), all three
under Ubuntu's, buttons left of the menu bar when they are set there, none
for `:`. Settings shows its Close where the layout puts Close. The launch
probe reads the setting with the font (through the Settings portal in the
Flatpak); elsewhere, and on Windows, it stays Minimise, Maximise, Close on
the right. Checked under a private headless sway on the PC with
`XDG_CURRENT_DESKTOP=GNOME` and a scratch keyfile GSettings backend, one
screenshot per layout; not yet in a GNOME session or the Flatpak.

Open, all looks rather than faults (for Noah):

- The window has no shadow or outline on GNOME, so Settings in front of the
  main window blends into it. GTK apps draw a shadow around their own
  windows; GPUI can leave room for one (`set_client_inset`), which would
  also move the resize handles out into it.
- Under Xwayland Mutter's title bar is light while the app is dark;
  `_GTK_THEME_VARIANT=dark` on the window would make it dark.

## GPUI 0.3.0 on the PC (2026-12-28)

Before is `f2ec6ede` (GPUI 0.2.2, blade), after is 0.3.0 (wgpu). GTX 1660,
NVIDIA 620, Hyprland; a private headless sway for pointer tests; GNOME Shell 51
in the VM.

| Launch, medians of 4 | 0.2.2 | 0.3.0 | 0.3.0 with `warm_fonts` |
|---|---|---|---|
| window on screen | 227–235 ms | 327 ms | 254 ms |
| camera preview on screen | 299–308 ms | 368 ms | 322 ms |
| developed photograph | 1.23 s | 1.26 s | 1.25 s |
| app PSS | 236 MB | 253 MB | 266 MB |

- cosmic-text 0.19 opens every installed font when a style is first drawn
  (~9 ms a style with 800 fonts). `theme_gpui::warm_fonts` does it on a
  background thread while the GPU starts. What is left is wgpu's start.
- `line_clamp(1)` with an ellipsis cuts names that fit: 0.3.0 adds up letter
  widths without kerning. `one_line` uses `truncate()`, which measures first.
- The 3,000-photo tour stays at ~60 fps, with less CPU in the strip (34/30 to
  22/22 %) and the same or slightly more in the grid; the grid's worst frame
  went from 18–19 to 28 ms.
- The photograph is pixel-identical at 100 % on Hyprland for all six display
  profile cases (grain and glare off). The driver still tags the surface sRGB,
  now twice: once for GPUI's trial swapchain and once for the real one.
- With Vulkan validation on, 0.3.0 reports only
  `VUID-StandaloneSpirv-None-10684` (naga's layout decorations). 0.2.2
  reported `VUID-vkDestroyImage-image-01000`: images destroyed while the GPU
  still used them.
- Arch package, per-user bundle, AppImage (Ubuntu 24.04, Fedora 43, Arch) and
  Flatpak build with Rust 1.100.0 and pass their checks. KDE wasn't tested.
- A drag that ends without a drop (Escape) leaves "drop to open it" on the
  canvas until the next drag. 0.2.2 did the same; not fixed.

## Colour profiles

Built on branch `display-profiles` (2026-12-16; in main since `21fa1501`), on the Mac,
Windows and Linux alike: Settings › Look › Viewer › **Display profile**,
Automatic (default), sRGB, or a chosen `.icc`/`.icm` file, with a line under
it saying what the canvas uses and where it came from. The research and the
proposal it follows are below; what was built and tested is in
[Display profiles, as built](#display-profiles-as-built).

### How others do it (checked 2026-12-16)

- **darktable** reads the X11 `_ICC_PROFILE` atom and colord, and a
  preference chooses which. In the display-profile menu a profile can be
  picked by hand (from `~/.config/darktable/color/out`), and
  `darktable-cmstest` prints what it found per monitor. On Wayland it doesn't
  tag its surface, so a colour-managing compositor treats it as sRGB. The
  usual pixls.us advice: turn the compositor's ICC off and let darktable
  correct, or pick the profile by hand when the atom and colord disagree
  under XWayland.
- **GIMP 3** (GTK 3) and **RawTherapee**: a system monitor profile on X11
  plus a manual file in their preferences; neither speaks the Wayland
  protocol.
- **Krita** got SDR Wayland colour management in 2025 (tested on KWin only);
  6.0 still prefers XWayland unless `QT_QPA_PLATFORM=wayland`. Manual monitor
  profiles per screen in its settings.
- **Compositors**: KWin applies a monitor's ICC to everything and treats
  untagged windows as sRGB; Mutter has had `wp_color_management_v1` since 48
  and ICC support since 49; Hyprland 0.57 takes an `icc =` per monitor and
  maps sRGB content to it. None hands the monitor profile to apps (digiKam's
  bug report): the Wayland way is that an app tags its surface and the
  compositor converts.

### Proposal

1. **Settings › Viewer › Display profile**: Automatic (default), sRGB, or a
   chosen `.icc`/`.icm` file. The row says what's in use and where it came
   from ("Dell P3424WEB, from colord", "sRGB: no profile found"). Everyone in
   that crowd expects the manual override, and showing the source is what
   `darktable-cmstest` is for there.
2. **Automatic on X11**: the XRandR output property `_ICC_PROFILE` of the
   output the window is on, then the root window's `_ICC_PROFILE` /
   `_ICC_PROFILE_n` atoms, then colord over D-Bus (device by output name).
   That's what dispwin, DisplayCAL, colord and GNOME on X11 set, and the
   order darktable's "all" uses.
3. **Automatic on Wayland**: sRGB, never a guessed profile. The compositor
   owns the output; if it applies the monitor's profile, a second correction
   in Negs would be wrong, and Negs can't tell whether it does. A manual
   profile still applies, with a note under the row that the compositor's
   own profile should then be off.
4. **Later, Wayland done properly**: bind `wp_color_management_v1` on GPUI's
   connection (wl_surface and wl_display through `raw-window-handle`, a
   `wayland-client` foreign-display backend, its own event queue), read the
   compositor's preferred image description, render to it and tag the
   surface. No double correction is possible then, and wide-gamut monitors
   get more than sRGB. That would put Negs ahead of darktable and GIMP (GTK
   3 can't do it) and beside Krita. A few days, mostly testing on KWin,
   Mutter and Hyprland. *Built read-only (2026-12-16): the surface can't be
   tagged beside GPUI's Vulkan driver; see "Wayland colour management, as
   built" below.*
5. **Profile types**: matrix/TRC works; a LUT-only profile falls back to
   sRGB and says so in the row. DisplayCAL's default (XYZ LUT + matrix)
   carries matrix tags and works through those. Calibration curves (`vcgt`)
   stay with the loader (dispwin, colord, the compositor); Negs never applies
   them.

Items 1–3 and 5 are a day or two and the same for every desktop; 4 is its
own project.

Approved by Noah (2026-12-16), items 1–3 and 5, on all three desktop
platforms: [handoff-display-profiles.md](https://github.com/noahhaasis/negs/blob/dbd81d07e6c5ec4a08b1767a853d56acd7fb6a54/docs/handoff-display-profiles.md).

### Display profiles, as built

- **Shared** (`crates/negs-app/src/display_profile.rs`): the setting
  (`displayProfile` in settings.json: `""` Automatic, `"srgb"`, or a path),
  `resolve` (choice + what the platform found → transform, line, note) and
  the X11 lookup order. The maths is `icc.rs`, unchanged. Lines: "Display,
  from macOS", "Dell P3424WEB, from colord", "…, from XRandR", "…, from the X
  root window", "sRGB: no display profile found", "sRGB: the canvas isn’t
  converted", "Negs Test LUT: a LUT-only profile, so the canvas shows sRGB",
  "Gone.icc is gone, so Automatic: …". On Wayland Automatic stays sRGB and
  says what the compositor converts to (next section); without the protocol
  it says "sRGB: on Wayland the monitor’s profile is the desktop’s to
  apply", and a chosen file gets the note about double correction. The line doubles as the image
  caches' key, so a change re-renders the canvas, tiles and thumbnails.
- **Linux X11** (`platform/x11_icc.rs`): its own x11rb connection (GPUI
  already has x11rb) finds the output under the window's centre (XRandR CRTC
  geometry), then reads the output's `_ICC_PROFILE`, the root's
  `_ICC_PROFILE[_n]` (n from Xinerama) and colord (zbus, already there
  through ashpd; `FindDeviceByProperty("XRANDR_name")`, first profile's
  `Filename`) on a thread with a 500 ms deadline. Two GPUI 0.2.2 limits shaped
  it: its X11 window panics in `window_handle()`/`display_handle()`
  (`unimplemented!`; fixed upstream in gpui 0.3.0, zed PR #50768, so the
  search can go when Negs moves to 0.3), so the backend comes from
  `cx.compositor_name()` and the X window is found by `_NET_WM_PID`; and its X11 "display" is the whole X
  screen, so the output key is ours (it changes when the window moves to
  another output).
- **XWayland** counts as Wayland: Automatic gives sRGB ("under XWayland …")
  and a chosen file gets the note. It is recognised by `XDG_SESSION_TYPE=wayland`
  without touching X, else by the `XWAYLAND` extension.
- **No X connection before the window has been active once.** GPUI maps the
  window just before `NegsApp::new`; opening a second X connection then
  (even one that sends nothing) made Hyprland's XWayland never manage the
  window, every time. Until activation Automatic shows sRGB; the activation
  recheck then applies the profile (openbox: at once).
- **Mac and Windows**: Automatic is what it was (ColorSync for the window's
  display; `GetICMProfileW` for the window's monitor), with the source in
  the line. sRGB and a chosen file are new there too.

Tested 2026-12-16:

- Unit: `display_profile` (10 tests: lookup order with fakes, Wayland, a
  missing file, LUT-only, labels, output under the window's centre); test
  profiles made by `crates/negs-app/testdata/icc/make_profiles.py` (Rec. 2020
  primaries with gamma 2.2, and a LUT-only one). App and shared crate: 314 +
  140 tests pass on the Mac, 314 + 141 on Linux.
- **Mac**: Automatic renders the photo byte-identical to `gpui-linux-port`
  (0 of 751 296 pixels differ; label "Display, from macOS"). With the wide
  test profile chosen, canvas pixels match the computed conversion to ±1
  (sRGB (162, 65, 33) → (134, 78, 46), computed (134, 78, 47)); sRGB and a
  LUT-only file leave it unconverted; a missing file falls back with its
  line.
- **X11** (`negs-x11-icc`: the X11 bench plus colord and python-xlib,
  `~/.negs/display-profiles/x11icc` on the PC): no profile → sRGB line; root
  atom → "Negs Test Wide, from the X root window"; output property (LUT-only)
  beats the root atom; colord (system bus and colord started by hand, a
  `normal`-scope device with `XRANDR_name=screen`) → "…, from colord"; root
  beats colord; sRGB beats everything. Pixels with the wide profile (root,
  colord or chosen file) match the computed conversion to ±1; sRGB is
  identical to no profile. In Settings (xdotool), Automatic → sRGB switches
  the canvas and the strip's thumbnails at once.
- **Wayland** (Hyprland, headless output): Automatic → the Wayland line;
  chosen file → converted to ±1 of the computed values, with the note.
  XWayland: Automatic → the XWayland line; chosen file → its line and note.
- **Windows** (2026-12-17, Windows 10 22H2, a Dell P3424WEB with Dell's own
  matrix/TRC profile, 125%): built from main without changes. Automatic gives
  "DELL P3424WEB Color Profile, D6500, from Windows", with the photo and the
  strip pixel-identical to the build before the display profiles
  (c207b772). Automatic and `wide-gamma22.icc` match the computed conversion
  to ±1, except for a few pixels outside sRGB, which a screenshot of the sRGB
  canvas can't predict. sRGB, a LUT-only file and a missing file give their
  lines and the right pixels. Choose File… opens the native dialog. The
  choice redraws the canvas (fitted and at 100%) and the strip at once and
  survives a restart. One bug, on every platform: Compare kept the old
  profile's colours while it was open; fixed in `compare_view.rs`
  (`display_changed`).
- **Not tested**: the portal's and the Mac's Choose File… dialog (there the
  chosen path was tested through settings.json), moving between two monitors
  on Windows, changing the monitor's profile in Windows while Negs runs, KWin
  and Mutter with a real profile.
- **Windows 11 Auto Color Management**: not tried, as the PC runs Windows 10.
  By Microsoft's documentation ([ICC profile behavior with Advanced
  Color](https://learn.microsoft.com/en-us/windows/win32/wcs/advanced-color-icc-profiles))
  Automatic is already right: with Advanced Color on, asking for a display's
  default profile returns "no profile", and Windows treats an 8-bit window as
  sRGB and converts it. So Automatic should stay sRGB ("sRGB: no display
  profile found") and correct once. A chosen file would be corrected twice,
  and the row has no note about that on Windows yet. To confirm on a Windows
  11 machine: the line with ACM on.

### Wayland colour management, as built

Proposal item 4, merged into this branch with the display profiles (18f2917c).

- **Reading works, tagging can't be done from the app.** `app/src/wayland_cm.rs`
  binds `wp_color_manager_v1` on GPUI's own connection (wayland-backend's
  foreign display from `raw-window-handle`, its own event queue, GPUI's
  `wl_surface` by pointer) and asks for the window's preferred image
  description; `preferred_changed` refetches it, and its identity is the
  display key, so moving to another output rechecks. Tagging the surface
  was built and failed: the Vulkan driver's WSI (NVIDIA 620 here; Mesa does
  the same for `VK_EXT_swapchain_colorspace`) creates the surface's one
  `wp_color_management_surface_v1` when GPUI makes its swapchain and tags
  it sRGB, so a second one is the protocol error `surface_exists` and the
  app dies. Converting into the display's description and tagging it (and
  showing more than sRGB) needs GPUI/wgpu to choose the swapchain's colour
  space; that's upstream work.
- **So the canvas stays sRGB on Wayland**, the driver tags it sRGB, and the
  compositor converts it to the display. The line says what to: "sRGB: the
  compositor reports an sRGB display", "sRGB, which the compositor converts
  to custom primaries with gamma 2.2", "… to Display P3 with the sRGB
  curve", or that an HDR output maps it. sRGB primaries with the sRGB curve
  or gamma 2.2 count as sRGB, compared after adaptation (Hyprland reports a
  monitor ICC's primaries with its D50 white).
- **A chosen file** is still applied by Negs. Its note now depends on what
  the compositor says: none on an sRGB display (the sRGB-tagged canvas
  passes through), "The compositor converts the window for this display too,
  so the photograph is corrected twice; Automatic leaves it to the
  compositor." otherwise, and the old "may" note without the protocol.
- **Compositors** (2026-12-16): Hyprland 0.57.2 (parametric only, no ICC
  descriptions; an `icc =` monitor shows up as its primaries and gamma 2.2),
  Mutter 51.2 and KWin 6.8.4 headless (sRGB with gamma 2.2) all answer.
  Mutter and KWin with a real monitor profile are untested: KWin's virtual
  output is "incapable" of ICC, and Mutter takes profiles from colord.
- **Tested**: unit tests for the maths and lines (`display_profile`, 18 with
  `icc`; the primaries Hyprland reported rebuild the test profile's
  colorants to 1e-4). On Hyprland's headless output with `icc =` the sRGB
  test profile and then `wide-gamma22.icc`: the lines above, the
  description changing when the window reaches the output, and the note.
  Negs itself on headless Mutter and KWin in a container
  (`~/.negs/wcm-compositors` on the PC, image `negs-wl-cm`; KWin needs
  `--cap-add SYS_NICE`, nothing privileged): no protocol errors, the sRGB
  line, a chosen file without note. `grim` captures the frame before
  Hyprland's output transform, so the compositor's own conversion can't be
  checked by screenshot. `~/.negs/wpcm` holds a probe that prints what a
  compositor says (no window).
- App and shared crate: 140 + 318 tests on the Mac, 141 + 318 on Linux.

**XWayland race, not from this branch**: under Hyprland's XWayland the
window sometimes exists, mapped with `WM_STATE Normal` at GPUI's initial size,
but Hyprland never manages it, so it never shows. The `gpui-linux-port` build
did it in 1 of 3 launches; this branch with a chosen file (a few ms more work
before the first frame) in 4 of 4, with Automatic in 0 of 4. It looks like
the symptom the X11 section below records as gone after the 0.57 update.
Handoff: [handoff-xwayland-unmanaged-window.md](handoff-xwayland-unmanaged-window.md).
Windows: [handoff-display-profiles-windows.md](handoff-display-profiles-windows.md).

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

Decided (Noah, 2026-12-16): keep home and removable-media access.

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

## The GTK app removed

Noah's Go on 2026-12-16; the GTK4 app is in git history before its removal.

- Deleted `linux/src/`, `linux/Cargo.toml`, `linux/Cargo.lock`,
  `linux/style.css` and the GTK-only desktop tools (`check_borders.py`,
  `check_controls.py`, `check_desktop.py`, `check_engine.py`, `check_lens.py`,
  `check_presets.py`, `check_ui.py`, `desktop_test.py`, `desktop-env.sh`,
  `measure_ui.py`, `prepare_demo.py`, `install_preview.py`), which only used
  each other.
- Kept `linux/catalog.json` and `generate_catalog.py` (the web app, the
  shared core and the Windows installer read the catalog), `check_install.py`,
  `verify_package.py` and all packaging. `payload.json` is still written,
  though nothing reads it now that the GTK preview cache is gone.
- `stage.py` reads the version from `app/Cargo.toml`; `check_install.py`
  looks for the app's sources in the source archive; the source archive
  carries the current Linux docs only. The GTK docs stay in `docs/` with a
  note at the top, as the SwiftUI app's did.
- The GTK app's features had all reached the GPUI app, which is a superset
  on editing. Its users get their presets and settings at the first launch
  (`gtk_import.rs`). After a release or two, `session-gtk.json` and
  `~/.local/share/negs/presets` can be left alone for good, and the import
  removed.
- Still to do: `docs/readme/linux-app.webp` in both READMEs shows the GTK app.

## Also fixed on the way

The app's tests (`negs-gpui`) wrote the real `settings.json`: the shared
crate's scratch profile only applied to its own tests. `negs-app` now has a
`scratch-profile` feature that the app's dev-dependency turns on, so no test
run writes a profile (checked with a fake `HOME`). Until this branch is
merged, running the app's tests elsewhere still resets the GPUI settings of
whoever runs them, as it reset Noah's Mac settings on 2026-12-16.
