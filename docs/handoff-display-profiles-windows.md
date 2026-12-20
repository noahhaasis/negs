# Handoff: test display profiles on Windows

For an agent on the PC booted into Windows (`ssh pc` then reaches Windows;
Noah boots it). Goal: build and test the Display profile setting from branch
main (where the display profiles were merged, with `gpui-linux-port`) on Windows, and settle the Windows 11 Auto Color
Management (ACM) question. Read
[gpui-linux-port.md](gpui-linux-port.md#display-profiles-as-built) ("Display
profiles, as built") and [handoff-display-profiles.md](https://github.com/noahhaasis/negs/blob/dbd81d07e6c5ec4a08b1767a853d56acd7fb6a54/docs/handoff-display-profiles.md)
("Effect on the other platforms") first.

## Ground rules

- All Windows work in `C:\Users\Noah\Projects\negs` (stays on main). Make a
  worktree with `C:\Users\Noah\.negs\wt.cmd display-profiles main build`:
  it fetches the Mac's branch over ssh into `negs\worktrees\display-profiles`.
  Scratch in `C:\Users\Noah\.negs\scratch\display-profiles`. Remove both when
  done. No other clones or `Projects\negs-*` folders.
- Every app run needs `NEGS_PROFILE_DIR=<scratch>` and `NEGS_ALLOW_MULTIPLE=1`,
  or it overwrites Noah's settings.
- Don't change Noah's monitor profile or ACM setting without asking him,
  and put back what was there afterwards (write down the original state
  first: Settings › System › Display › Color profile).
- Commits go on a branch of their own (merged into main once Noah agrees), end with the session's
  Co-Authored-By line, and reach the Mac by `git push` to the Mac over ssh or
  by Noah; never to GitHub. No bare `git stash`. Don't merge.

## 1. Build

The Windows code on this branch has never been compiled (the Mac couldn't
cross-check it). Build the GPUI app (`app/`) and fix what breaks: likely
spots are `native_window` (raw-window-handle Win32 → `HWND`) and the
`Automatic` closure in `app/src/color_display.rs`, and
`icc::monitor_profile(hwnd)`. Then
`cargo test --release --manifest-path app/Cargo.toml` and `-p negs-app`
(Mac: 314 + 140 pass).

## 2. The setting

Settings › Look › Viewer › Display profile, with a test photo:

- **Automatic**: the line reads "<profile name>, from Windows". The canvas
  must be pixel-identical to a main build from before the display profiles (`f82aefc5`) with the same photo
  (second worktree; screenshot the same region of both, count differing
  pixels; the Mac check found 0).
- **sRGB**: "sRGB: the canvas isn’t converted"; pixels as with no profile.
- **Choose File…**: the native open dialog (untested anywhere so far) with
  `crates/negs-app/testdata/icc/wide-gamma22.icc`: line "Negs Test Wide,
  from wide-gamma22.icc"; canvas pixels match the conversion within ±1
  (on the Mac sRGB (162, 65, 33) became (134, 78, 46)). Compute other
  expected values with `negs_app::icc::parse(..)` and its transform.
- `lut-only.icc`: "Negs Test LUT: a LUT-only profile, so the canvas shows
  sRGB". Rename the chosen file away: "… is gone, so Automatic: …".
- Changing the choice redraws the canvas, the strip's thumbnails and tiles
  at once. Settings survive a restart (`displayProfile` in settings.json).
- Two monitors, if there are: moving the window to the other one switches
  the profile and the line.

## 3. Windows 11 ACM

Question: when ACM ("Automatically manage color for apps") is on for a
monitor, does Windows treat Negs' window as sRGB and map it to the display
itself? Then Negs converting to the monitor profile corrects twice, and
Automatic should return sRGB with a line saying why, like Wayland does.

- Find out whether ACM is available and on for the PC's monitor, and read
  it from code: `DisplayConfigGetDeviceInfo` with
  `DISPLAYCONFIG_DEVICE_INFO_GET_ADVANCED_COLOR_INFO_2` (`activeColorMode`
  WCG means ACM) for the window's monitor. Note what `GetICMProfileW`
  returns with ACM on and off.
- Check Microsoft's documentation on ACM for unaware (sRGB) Win32 and
  DirectX swap chains like GPUI's. Screenshots are taken before the
  display transform, so they can't show it: if it matters, ask Noah to look
  at Automatic against sRGB with ACM on, using an obviously wrong profile.
- If it is settled: implement it (Automatic → sRGB when ACM is active, a
  line such as "sRGB: Windows manages colour for this display", and the
  double-correction note for a chosen file), with a unit test in
  `display_profile.rs`. If not: write down what you saw and leave Automatic
  as it is.

## Report

Add a Windows paragraph to "Display profiles, as built" in
gpui-linux-port.md (what passed, the ACM finding), and give Noah a short
summary.
