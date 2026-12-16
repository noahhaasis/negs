# Handoff: the Negs window that Hyprland's XWayland never shows

For a new agent. Goal: find out why the GPUI app's window sometimes never
appears under Hyprland's XWayland, whose bug it is (Negs, GPUI, XWayland or
Hyprland), and fix it or report it upstream. Read
[gpui-linux-port.md](gpui-linux-port.md) first: the X11 section and
"Display profiles, as built" (the end of it is about this bug).

## How big it is

Small reach, bad when it hits. GPUI uses Wayland whenever `WAYLAND_DISPLAY`
is set, and the Flatpak only falls back to X11 without Wayland, so Negs runs
under XWayland only when someone forces it (unsets `WAYLAND_DISPLAY`). Then
the app starts but no window ever shows: from the user's side it is dead.
Plain X11 sessions (Xvfb + openbox, the AppImage smoke tests on Ubuntu,
Fedora and Arch) never showed it. GNOME's and KWin's XWayland are untested.
It is not a merge blocker for `display-profiles`; it should be understood
before Negs says X11 under Wayland works.

## What is known (Hyprland 0.57.2, XWayland 24.1.15, NVIDIA 620, 2026-12-16)

- The X window exists, is mapped, has `WM_STATE Normal` at GPUI's initial
  size (1610×1003), `_NET_WM_PID` and `WM_CLASS` set, but it is never a
  Hyprland client (`hyprctl -j clients` has no `xwayland` entry for it).
  `WM_STATE` is written by the window manager, so Hyprland's XWM saw the map
  request; the step that pairs the X window with its `wl_surface` (the
  `WL_SURFACE_SERIAL` / `xwayland_shell_v1` handshake) is the first suspect.
- Rates: the `gpui-linux-port` build failed 1 launch in 3; branch
  `display-profiles` with a profile file chosen (a few ms more work before
  the first frame) 4 in 4; the same branch with Automatic 0 in 4.
- Opening a second X connection while GPUI maps the window (during
  `NegsApp::new`), even one that sends nothing, made it fail every time;
  opening it 3 s later was fine. That is why `display-profiles` waits for the
  window's first activation before touching X. Timing around the first frame
  matters.
- Before the 0.57.2 update (Hyprland 0.56.2, XWayland 24.1.14, NVIDIA 615)
  it failed every time while the old GTK app showed; just after the update a
  few launches all worked, so it was written down as fixed outside the app.

## Tools on the PC (`ssh pc`)

- `~/.negs/display-profiles/wl_repeat.sh`: launches Negs several times on
  Wayland and XWayland on a headless output and prints whether a client
  appeared. `xwl_bisect.sh MODE…`: the same per `NEGS_DP_DEBUG` mode (the
  debug hooks were removed from the branch; add your own).
  `xinspect.py`: dumps the X tree, properties and `WM_STATE`.
- Headless output only: `hyprctl output create headless NEGSTEST`, place it
  at x=10000, launch with
  `hyprctl eval "hl.exec_cmd([[script]], { workspace = \"11 silent\" })"`,
  capture with `grim -o NEGSTEST`, then `hyprctl output remove NEGSTEST` and
  check DP-1 is back at x=0. Nothing on Noah's screen.
- `source ~/.negs/display-profiles/env.sh` first; every run needs
  `NEGS_PROFILE_DIR=<scratch>`.

## Suggested steps

1. Repeat the rates (10+ launches each) for the base build and the branch,
   so there is a number to beat. Read Hyprland's side in
   `$XDG_RUNTIME_DIR/hypr/*/hyprland.log`; don't change Noah's Hyprland
   config to get more logging.
2. Watch the X side with `xtrace` or `xscope` between Negs and XWayland to
   see the order of map, property changes and the first buffer, on a good
   and a bad launch.
3. A minimal GPUI app (one window, a red quad) under XWayland, launched the
   same way, 20 times, on gpui 0.2.2 (what Negs uses) and gpui 0.3.0
   (released 2026-12-09, platform code split into `gpui_platform_linux`).
   If it fails too, it is GPUI or below; then try a
   minimal x11rb or xcb window with the same timing (map, then a busy 50 ms
   before the first present).
4. Compare with GNOME's XWayland in the VM from
   [handoff-gnome-vm-test.md](handoff-gnome-vm-test.md) if that VM exists.
5. Report upstream with a minimal repro if it is Hyprland or XWayland (draft
   the issue in this doc; Noah posts it or approves posting).

## Ground rules

No privileged or systemd containers on the PC (one took down Noah's session
on 2026-12-16). Sync branches over the LAN only:
`git push -f pc:/home/noah/Work/Negs <branch>:refs/remotes/mac/<branch>`;
never push to GitHub, no bare `git stash`. Commits end with the session's
Co-Authored-By line. Write what you find into gpui-linux-port.md.
