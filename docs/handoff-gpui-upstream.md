# Handoff: report Negs' GPUI fixes upstream (Zed)

For a new agent. Goal: get the Wayland bug Negs patched in `vendor/gpui`
fixed in GPUI itself (the `gpui` crate lives in
[zed-industries/zed](https://github.com/zed-industries/zed), `crates/gpui`),
so Negs can drop its vendored copy one day. Optionally report two smaller
Linux bugs found the same day. Read [vendor/README.md](../vendor/README.md)
("gpui 0.2.2") and [gpui-linux-port.md](gpui-linux-port.md) ("X11 and
GNOME") first.

## Ground rules

- **Anything posted to GitHub goes out under Noah's account and is public.**
  Draft the issue and the PR text first, show them to Noah, and post only
  after he says yes, each time. Don't open more than he agreed to.
- Zed wants contributors to sign its CLA before a PR is merged (a bot asks
  on the PR). That's Noah's signature: tell him, don't do it.
- Work in a fork of zed under Noah's GitHub account (`gh repo fork`), on a
  branch of your own, never on Negs' repositories. Negs itself isn't pushed
  to GitHub in this task.
- Testing needs GNOME. Use the VM from
  [handoff-gnome-vm-test.md](handoff-gnome-vm-test.md) (QEMU in an
  ordinary container on the PC, nothing on Noah's screen, no privileged
  containers). If it's already gone, rebuild it as that doc says.

## 1. The bug (the one that matters)

**Wayland: after un-tiling, a window keeps its tiled size.** With GNOME
(Mutter, GNOME Shell 51 on Fedora 45 here), take any GPUI window with
client-side decorations (Zed itself on GNOME):

1. Window floating at, say, 1380×860.
2. Super+Left: tiled to the left half (960×1048 on 1920×1080).
3. Super+Down (or drag the title bar off the edge): the window stays
   960×1048. GTK apps (GNOME Text Editor) go back to their own size.
4. Variant: Super+Left, then Super+Up (maximise), then Super+Down: GPUI
   gives back 960×1048 instead of 1380×860.

Measured with GNOME Shell's `get_frame_rect()` through `org.gnome.Shell.Eval`
(see the `shell.py` helper in `~/.negs/gnome-vm/share` on the PC): before the
patch Negs stayed at 960×1048 in both cases, after it 1380×860, same as
Text Editor.

**Why**: on un-tiling, Mutter sends `xdg_toplevel.configure` with size 0×0
("the client chooses") and no tiled states. In
`crates/gpui/src/platform/linux/wayland/window.rs` (the configure handling
in `handle_surface_configure`, around `got_unmaximized`), GPUI:

- treats a missing size as "keep the current size" except right after
  un-maximising, and
- stores every non-maximised configured size in `state.window_bounds`, the
  size it restores to, including tiled sizes.

So the "restore" size is whatever the window last had while tiled.

**The fix** (Negs' patch, against crates.io gpui 0.2.2):

```diff
                 if let Some(mut configure) = state.in_progress_configure.take() {
                     let got_unmaximized = state.maximized && !configure.maximized;
+                    let got_untiled = state.tiling.is_tiled()
+                        && !configure.tiling.is_tiled()
+                        && configure.size.is_none();
                     state.fullscreen = configure.fullscreen;
                     state.maximized = configure.maximized;
                     state.tiling = configure.tiling;
@@
                     if !configure.fullscreen && !configure.maximized {
-                        configure.size = if got_unmaximized {
+                        configure.size = if (got_unmaximized && !state.tiling.is_tiled())
+                            || got_untiled
+                        {
                             Some(state.window_bounds.size)
                         } else {
                             compute_outer_size(state.inset(), configure.size, state.tiling)
                         };
-                        if let Some(size) = configure.size {
+                        if let Some(size) = configure.size
+                            && !state.tiling.is_tiled()
+                        {
                             state.window_bounds = Bounds {
```

(`state.maximized` implies `Tiling::tiled()` in GPUI, so `got_untiled` also
covers un-maximising. `window_bounds` then only ever holds untiled sizes,
like GTK's "floating size". An explicit size from the compositor still wins.)

### Steps

1. **Check upstream first.** Clone zed's `main`, open
   `crates/gpui/src/platform/linux/wayland/window.rs` and see whether the
   configure handler changed since 0.2.2. Search zed's issues for
   "tiled size", "untile", "Super+Down", "unmaximize size wayland": if an
   issue exists, the job is a comment with the repro (and the PR linked
   to it), not a new issue.
2. **Reproduce with Zed itself**, not Negs, so the report is about their
   code: build Zed from `main` (or install its Linux release tarball) in
   the Fedora VM, run it on GNOME, follow the steps above, note the sizes.
   If Zed on `main` doesn't reproduce it, find out why (fixed upstream?
   Zed sets something Negs doesn't?) and report that to Noah instead.
3. **Port the patch** to `main` (names may have moved), build Zed with it,
   repeat the steps: both cases must give back the floating size, and
   maximise/restore from floating, interactive resize while tiled, and
   fullscreen must behave as before. Also try KDE or Sway if easy (both
   send explicit sizes on un-tile, so nothing should change there).
4. **Draft** the issue (title, GNOME/Mutter version, steps, expected vs
   actual, the cause in two sentences) and the PR (the diff, how it was
   tested, `Release Notes: - Fixed windows keeping their tiled size after
   being un-tiled on GNOME (Wayland).` in Zed's release-note format; check
   their current PR template and CONTRIBUTING for the exact form). Show
   both to Noah.
5. With his OK: open the issue, then the PR from the fork referencing it.
   Note the URLs in `vendor/README.md` under "gpui 0.2.2", and add a line
   to [gpui-linux-port.md](gpui-linux-port.md).

## 2. Two smaller ones (optional, issues only, ask Noah)

Negs works around both in its own code, so they're worth an issue each
only if Noah wants; don't open PRs for them unasked.

- **Wayland ignores `WindowOptions.titlebar.title`.** The X11 backend sets
  `WM_NAME`/`_NET_WM_NAME` from it when the window is created
  (`x11/window.rs`, `params.titlebar`); the Wayland backend never calls
  `xdg_toplevel.set_title` until the app calls `set_window_title`. A window
  opened with only the option shows untitled in GNOME's Overview and
  Alt+Tab. Negs calls `set_window_title` itself (`settings_window.rs`).
- **`cx.displays()` is empty on Wayland when the first window is opened.**
  The outputs (`wl_output`) arrive after the first roundtrip, so an app that
  checks a saved window position against the displays at launch (Negs'
  `place::from_prefs`) finds none. Negs now trusts the saved size when no
  displays are known. An issue would ask whether GPUI should do a roundtrip
  for outputs before `run`'s callback, or document it.

Check upstream `main` for each first, as above.

## Report

Tell Noah what exists upstream already, what you posted (URLs), and what's
waiting on him (the CLA, review comments). If upstream merges the fix,
updating Negs means taking a GPUI release that has it and deleting
`vendor/gpui` and its `[patch.crates-io]` line; note that in
`vendor/README.md` rather than doing it unasked.
