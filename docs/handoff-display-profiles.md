# Handoff: display profiles (Settings › Look › Viewer › Display profile)

**Status 2026-12-16: built, merged into `gpui-linux-port` (18f2917c) and with it into main (21fa1501).**
What was built and tested, and what is still open (Windows, ACM), is in
[gpui-linux-port.md](gpui-linux-port.md#display-profiles-as-built).

For a new agent. Noah approved the proposal in
[gpui-linux-port.md](gpui-linux-port.md) ("Colour profiles", items 1–3 and
5) on 2026-12-16. Read that section first: it has the research (darktable,
GIMP, RawTherapee, Krita, KWin, Mutter, Hyprland) and the reasons. Item 4,
the Wayland colour-management protocol, is a separate project and not part
of this handoff.

## What to build

1. **A setting**, shared by the Mac, Windows and Linux: Settings › Look ›
   Viewer › Display profile: **Automatic** (default, today's behaviour),
   **sRGB**, or **a chosen file** (`.icc`/`.icm`, through the portal / native
   open dialog). Under it a line says what the canvas uses and where it came
   from, for example:
   - "Dell P3424WEB, from colord"
   - "Display P3, from macOS"
   - "sRGB: no display profile found"
   - "MyLUT: a LUT-only profile, so the canvas shows sRGB"
   - With a chosen file on Wayland: "The desktop may apply its own profile
     too; turn that off, or the photograph is corrected twice."
2. **Automatic on Linux X11** (the window's raw handle is Xlib/Xcb), first
   that works:
   1. the XRandR output property `_ICC_PROFILE` of the output under the
      window's centre;
   2. the root window's `_ICC_PROFILE_n` (n = that output's Xinerama index,
      n > 0) or `_ICC_PROFILE` (screen 0), per the "ICC Profiles in X"
      specification 0.4;
   3. colord over the system bus (`org.freedesktop.ColorManager`:
      `FindDeviceByProperty("XRANDR_name", <output>)`, the device's first
      profile in `Profiles`, its `Filename`).
3. **Automatic on Linux Wayland** (raw handle is Wayland): sRGB, always. The
   compositor owns the output and may apply the monitor's profile itself
   (KWin, Mutter, Hyprland with `icc =`); Negs can't tell, and a second
   correction is worse than none. A chosen file still applies.
4. **Profile types**: unchanged maths. `icc::parse` takes matrix/TRC profiles;
   DisplayCAL's default (XYZ LUT + matrix) carries matrix tags and works. A
   LUT-only profile falls back to sRGB, and the line says so. Never apply
   `vcgt` (the loader does: dispwin, colord, the compositor, the OS).

## Effect on the other platforms

- **Mac and Windows** get the same row. Automatic stays exactly what it is
  (ColorSync's profile for the window's display; `GetICMProfileW` for the
  window's monitor); the line now names the source. sRGB and a chosen file
  are new there too. Mac renders must stay identical with Automatic: check
  with a screenshot before and after.
- **Windows 11 Auto Color Management (ACM)**: find out what happens when ACM
  is on for a monitor. If Windows then treats Negs' window as sRGB and maps
  it to the display itself, Negs converting to the monitor's profile is the
  same double correction as on Wayland, and Automatic should return sRGB
  when ACM is on (and say so). Krita's developers raised this in 2023
  (kimageshop list, "Upcoming problems with color management in Krita in
  Wayland and Windows 11"). Verify on the PC rather than assume; if it can't
  be settled, write down what you saw and leave Windows' Automatic as it is.
- **Web and Android**: untouched (the browser and Android do their own
  colour management).
- **Exports**: untouched. This is only about the canvas, thumbnails and
  tiles shown on screen.

If Noah wants the row only on Linux, the UI line is the only part to
`cfg`; keep the shared resolution code either way.

## Where things are

- `crates/negs-app/src/icc.rs`: `parse`, `MatrixProfile::transform`,
  `profile_name`, `describe_display(display_id)` (today's lookup + label;
  a LUT-only profile gives `"<name> (sRGB)"`).
- `crates/negs-app/src/platform/unix.rs`: `monitor_icc_profile_bytes` and
  `monitor_icc_profile_bytes_for_display`, macOS ColorSync lookup, **`None`
  on Linux** (the gap). `platform/windows.rs`: `monitor_profile_path(hwnd)`.
- `app/src/color_display.rs`: `active_display_profile(window, cx)` builds a
  `DisplayColorProfile { transform, label, display_key }`; on Windows it
  uses the window's HWND.
- `app/src/main.rs`: `refresh_display_profile` (on every paint; re-queries
  only when the display changes) and `recheck_display_profile`, which
  invalidates the canvas, tile caches and thumbnails and passes the
  transform to the model. Call `recheck_display_profile` when the setting
  changes. `NEGS_LOG_ICC=1` prints what was chosen.
- `app/src/settings_window.rs`: `Tab::Look` rows (`Row::Section("Viewer")`,
  `Row::List("Sheet", List::Sheet)`, `Row::Hint`). The test
  `sections(Tab::Look)` lists the sections.
- Settings storage: `crates/negs-app/src/session.rs` (`Prefs`, e.g.
  `viewer_sheet` stored as `viewerSheet`). Add `displayProfile`: `""` =
  Automatic, `"srgb"`, or an absolute path; a missing file falls back to
  Automatic and the line says the file is gone.
- File dialogs: `cx.prompt_for_paths(PathPromptOptions { .. })`, as in
  `app/src/main.rs` and `inspector.rs`.
- Crates already in the tree on Linux: GPUI's X11 backend uses `x11rb`, and
  `ashpd` brings `zbus`. Prefer those to new dependencies. The X11 and colord
  lookups need their own short-lived connections, off the UI thread or
  cached per display (a colord call can block for a D-Bus timeout).
- Which output the window is on: GPUI's `window.display(cx)` gives an id and
  bounds; match the bounds to the XRandR output (CRTC geometry), and use the
  window's raw handle to tell X11 from Wayland.

## Branch and rules

- Branch `display-profiles` from `gpui-linux-port` (not merged to main yet),
  in its own worktree. Sync to the Linux PC only over the LAN:
  `git push -f pc:/home/noah/Work/Negs display-profiles:refs/remotes/mac/display-profiles`,
  then build there in a worktree of `~/Work/Negs` (copy
  `~/.negs/gpui-linux/env.sh` and `build.sh` and change the path). Never sync
  through GitHub, never push to GitHub, no bare `git stash`. Commits end with
  the session's Co-Authored-By line.
- Every app run on the Mac or the PC host needs
  `NEGS_PROFILE_DIR=<scratch>` or it overwrites Noah's settings. Run the
  app's tests only on a branch that has `scratch-profile` (f3301cc4, in
  `gpui-linux-port`).
- On the PC: nothing on Noah's screen (headless Hyprland output only:
  `hyprctl output create headless NEGSTEST`, remove it afterwards and check
  DP-1 is back at x=0), no privileged or systemd containers (that ended his
  session once). Windows testing means the PC booted into Windows: ask Noah;
  Windows work only in `C:\Users\Noah\Projects\negs` and worktrees made with
  `C:\Users\Noah\.negs\wt.cmd`.

## Tests

- Unit (shared crate): resolution order with fake sources (output property
  beats root atom beats colord; Wayland gives sRGB unless a file is chosen;
  a missing file falls back; a LUT-only profile gives sRGB and its line);
  parsing the X property bytes; the labels. Add a small matrix/TRC and a
  LUT-only test profile under the crate's test data (make them; don't copy
  vendor profiles).
- X11 on the PC: the `negs-x11-test` image (Xvfb + openbox + lavapipe,
  `~/.negs/gpui-linux/x11test`). Set the root atom and the output property
  from a script (python-xlib or `xcffib`, or ArgyllCMS `dispwin -I`), run
  with `NEGS_LOG_ICC=1`, and check the label. Pixel check: a test profile
  with clearly different primaries changes the screenshot of a grey/colour
  chart the expected way, and sRGB doesn't.
- colord: in the same kind of container, start `dbus-daemon --system` and
  `colord` by hand (no systemd), import a profile and assign it with
  `colormgr`, then check Negs picks it when the X properties are absent.
- Wayland on the PC (headless output): Automatic says sRGB; a chosen file
  applies and shows the note.
- Mac: Automatic unchanged (label and a screenshot before and after); sRGB
  and a chosen file switch the canvas at once.
- Windows (when booted into Windows): Automatic unchanged, ACM on and off as
  above, chosen file and sRGB.
- `cargo test --release --manifest-path app/Cargo.toml -p negs-gpui -p negs-app`.

## Report

Update "Colour profiles" in gpui-linux-port.md (what was built, what was
tested where, the Windows ACM finding), `docs/linux-app.md` (move display
profiles out of "not yet"), and tell Noah what changed on the Mac and
Windows. Not merged until Noah says so.
