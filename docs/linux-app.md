# Negs on Linux

Negs on Linux is the same app as on the Mac and Windows: the GPUI app in
`app/`, on the Rust film engine (`spektrafilm-native` as a persistent helper
for the GPU preview, `spektrafilm` for Fast export, `spektrafilm-f64` for
Reference export). Until 0.21 Linux had its own GTK4/libadwaita app
(`linux/src`), removed on 2026-12-16; it is in git history. How the Linux port was done
and measured: [gpui-linux-port.md](gpui-linux-port.md).

## Requirements

- Wayland (any compositor) or X11.
- A Vulkan driver: the window is drawn with Vulkan. Mesa's lavapipe
  (`vulkan-swrast` on Arch, `mesa-vulkan-drivers` on Debian and Fedora) works
  without a GPU, slowly. The engine falls back to the CPU on its own.
- `xdg-desktop-portal` with a FileChooser backend for the Open and Save
  dialogs: GNOME's and KDE's bring their own; on Hyprland or Sway install
  `xdg-desktop-portal-gtk`.
- OpenBLAS (the per-user bundle, AppImage and Flatpak include it).

## Build and run from a checkout

Rust **1.100.0** (`rustup toolchain install 1.100.0 --profile minimal`), a C
toolchain, pkgconf, and the development files of OpenBLAS, Wayland,
xkbcommon (with X11), xcb and fontconfig. On Arch the PKGBUILD's `depends`
are enough.

```sh
bash linux/build.sh                      # the engine (target/release) and the app (app/target/release/Negs)
bash linux/run.sh /path/to/photo.NEF     # or a folder
```

`NEGS_PROFILE_DIR=/some/folder` isolates settings, presets and caches, for
test windows beside your own (each profile has its own single instance).
`cargo test --release --manifest-path app/Cargo.toml -p negs-gpui -p negs-app`
runs the app's tests; they never touch your profile.

## Where things are

- Settings `~/.config/negs/settings.json`, presets `~/.config/negs/Presets`,
  the editing session `~/.config/negs/session.json`, caches `~/.cache/negs`
  (Flatpak: under `~/.var/app/io.github.noahhaasis.negs`).
- Edits and ratings in a sidecar beside each photo (`IMG_0412.CR3.negs`),
  unless Settings › Photographs › Save ratings and edits next to photos is off.
- Deleted photos go to the Trash (freedesktop.org Trash, with Restore in the
  file manager); Undo puts them back.
- The first launch after the GTK app brings its presets and settings over and
  keeps its old session file as `session-gtk.json`.

## Local packages and installation

Commit the intended source first; package archives are made from that commit,
never from untracked files. Nothing is published.

```sh
bash linux/package.sh             # Arch package (makepkg), recipes in recipes/
bash linux/package.sh --bundle    # per-user bundle
python3 /path/to/unpacked/share/negs/install.py --from /path/to/unpacked
python3 ~/.local/share/negs/install.py --uninstall
```

Outputs are under `target/linux-package/<short-commit>/`. The per-user
installer records the files it owns and refuses to overwrite unowned or
modified ones; uninstalling keeps changed files, settings, photos, exports and
the Hyprland rule. Flatpak and AppImage: [linux-distribution.md](linux-distribution.md).
Releases: [linux-release.md](linux-release.md).

## Desktop integration

- App ID and window class `io.github.noahhaasis.negs`, matching the desktop
  file, so launchers and window switchers show the icon.
- On Hyprland, Sway and KDE the compositor draws the title bar's frame and
  Negs draws its menus and title inside; on GNOME, which leaves decorations to
  apps, Negs also draws Minimise, Maximise and Close. The title area moves the
  window, a double click maximises, a right click opens the window menu.
- Omarchy fades application windows. On a Hyprland **Lua** setup, the native
  package's launcher installs a Negs-only rule
  ([`linux/omarchy/negs-window-rules.lua`](../linux/omarchy/negs-window-rules.lua))
  that keeps photos fully opaque, with backups, and reloads Hyprland. Package
  installation as root never edits user configuration.
- A second `negs photo.jpg` hands the photo to the running window.
- The UI font follows GNOME's interface font, else fontconfig's `sans-serif`;
  reduced motion follows GNOME's animations setting; the power-saver profile
  makes thumbnails gentler, as Low Power Mode does on the Mac.
- Settings › Look › Viewer › Display profile: Automatic reads the X11
  monitor profile (the output's `_ICC_PROFILE`, the root window's, then
  colord); on Wayland and XWayland Automatic is sRGB, since the compositor
  converts the window to the monitor itself (with `wp_color_management_v1`,
  as on Hyprland, KWin and GNOME, the line says what it converts to). sRGB,
  or a chosen `.icc`/`.icm` file, override it. The line under it names the
  profile and its source.
- Updates come from the package (pacman, AUR, Flatpak, a newer AppImage):
  there is no Check for Updates.

## Not yet on Linux

- Resize edges and a shadow for the client-drawn window on GNOME.
