# Handoff: test the Linux app on GNOME in a VM

For a new agent. Goal: find out whether the GPUI app (`app/`) and its Linux
packages work on GNOME as well as on Omarchy/Hyprland, fix what doesn't, and
write the results into [gpui-linux-port.md](gpui-linux-port.md) (section
"X11 and GNOME"). Read that doc first, and
[linux-app.md](linux-app.md) and [linux-distribution.md](linux-distribution.md).

## Ground rules (they come from real accidents)

- **The PC is Noah's working machine** (`ssh pc`, Omarchy with Hyprland,
  NVIDIA GTX 1660 Super, 12 threads, 15 GB). Never run a privileged container
  or a container with systemd as init there: on 2026-12-16 a
  `--privileged --cgroupns=host` GNOME container took over the host's
  session, ended Noah's Hyprland session and forced a reboot. Ordinary
  containers are fine; a VM inside an ordinary container is fine (below).
- **Nothing on Noah's screen.** No windows on his Hyprland session, no
  `hyprctl` changes. Everything runs in the VM, headless.
- **Keep the PC usable**: give the VM at most 4 vCPUs and 6 GB, run QEMU
  under `nice`, and stop the VM when not testing.
- **Git**: branch `gpui-linux-port` (or a branch from it) in the Mac worktree
  `.claude/worktrees/gpui-linux-port`. Sync to the PC only over the LAN:
  `git push -f pc:/home/noah/Work/Negs <branch>:refs/remotes/mac/<branch>`,
  then on the PC `cd ~/Work/Negs-gpui-linux && git reset -q --hard
  mac/<branch>`. Never through GitHub, never push to GitHub, no bare
  `git stash`. Commits end with the Co-Authored-By line from the session.
- **Settings**: any app run on the PC host or the Mac needs
  `NEGS_PROFILE_DIR=<scratch>`, or it overwrites Noah's real settings. Inside
  the VM it doesn't matter.
- Ask Noah before anything that needs his password (`sudo` on the PC).

## What is already known

- Headless GNOME Shell 51 in a container (before it went wrong): the app
  runs on Wayland with its own title bar (Minimise, Maximise, Close drawn
  top-right) and develops a photo on the CPU. Not checked: maximise,
  Settings, resizing from the window edges, Xwayland. The Shell sat in the
  Overview, so scripted keys went to its search field.
- X11 (Xvfb + openbox + lavapipe) and Hyprland's XWayland work.
- Packages built from `9da16a53` sit on the PC in
  `~/.negs/gpui-linux/pkgtest/`: `appimage/Negs-0.21.0-x86_64.AppImage`,
  `flatpak/negs-0.21.0-linux-x86_64.flatpak`,
  `arch/assets/negs-0.21.0-linux-x86_64.tar.gz` (per-user bundle; install
  with its `share/negs/install.py`). Rebuild after fixes with
  `~/.negs/gpui-linux/pkgtest.sh` (all formats, about 50 min) or the parts in
  it. A dev build: `~/.negs/gpui-linux/build.sh engine app`.
- Test photos: `~/.negs/gpui-linux/photos` on the PC (NEF and JPEG).

## The VM

The PC has `/dev/kvm` (world read/write) but no QEMU on the host. Run QEMU in
an ordinary container that gets only that device:

```sh
docker run -d --name negs-gnome-vm --device /dev/kvm \
  -v ~/.negs/gnome-vm:/vm -v ~/.negs/gpui-linux/pkgtest:/pkgs:ro \
  -v ~/.negs/gpui-linux/photos:/photos:ro <image with qemu-system-x86_64> \
  nice qemu-system-x86_64 -enable-kvm -cpu host -smp 4 -m 6G ...
```

No `--privileged`, no host cgroups, no systemd in the container: the VM's
systemd lives inside the VM, which can't reach the host's session.

Suggested guests:

1. **Fedora Workstation, current release** (GNOME 50 or 51; Flatpak users).
   The live ISO boots straight to a GNOME desktop as `liveuser` with
   passwordless sudo, so it needs no install. Give it a disk if Flatpak
   runtimes have to survive a reboot.
2. **Ubuntu 26.04 LTS** (GNOME 50; most AppImage users). No X11 session any
   more on GNOME 50, so X11 means Xwayland.
3. Optional: **GNOME OS nightly** (the newest GNOME; ships a QEMU disk image).

How to drive it, headless:

- Display: `-device virtio-vga -display none -vnc unix:/vm/vnc.sock` (or
  SPICE). Software rendering in the guest (llvmpipe), Vulkan through Mesa's
  lavapipe: the app works, slowly (about 20 s to develop a 24 MP RAW).
- Screenshots: QMP `screendump` (`-qmp unix:/vm/qmp.sock,server,nowait`),
  then copy the file to the Mac and look at it.
- Commands in the guest: the QEMU guest agent if the guest runs it
  (`-chardev socket,path=/vm/qga.sock,server=on,wait=off,id=qga0 -device
  virtio-serial -device virtserialport,chardev=qga0,name=org.qemu.guest_agent.0`,
  then `guest-exec`), or type once into a terminal over VNC/QMP to start
  `sshd` and forward a port (`-nic user,hostfwd=tcp:127.0.0.1:2222-:22`).
- Input: QMP `input-send-event` (keys, absolute pointer with
  `-device usb-tablet`) or a VNC client library. Close the Overview first
  (Escape, or `Main.overview.hide()` through `org.gnome.Shell.Eval` once
  unsafe mode is on; `~/.negs/gpui-linux/gnometest/ext` holds the tiny
  extension that turns it on, and `shell.py` and `shot.py` beside it drive
  the Shell over D-Bus).
- Files in: a 9p/virtiofs share of `/pkgs` and `/photos`
  (`-virtfs local,path=/pkgs,mount_tag=pkgs,security_model=none,readonly=on`),
  or `scp` once `sshd` runs.

Delete the container, the image and `~/.negs/gnome-vm` at the end (ISO and
disk are several GB).

## What to test

Run each with `NEGS_STARTUP_REPORT=/tmp/startup.txt` and keep the reports.

**Wayland (the default on GNOME)**

- Window: title bar drag; double-click maximises and restores; Minimise,
  Maximise, Close; resizing from all four edges and corners (GNOME doesn't
  draw edges for client-decorated windows; the app has to); the window
  remembers its size; Super+Up and Super+arrow tiling.
- Settings (Ctrl+,) opens as its own window; the colour popover, menus and
  the export dialog sit where they should.
- File › Open (Ctrl+O) and Open Folder (Ctrl+Alt+O) show GNOME's portal
  chooser; the photo opens; Show in Files opens Nautilus with the file
  selected (`org.freedesktop.FileManager1`).
- Delete → the photo goes to GNOME's Trash (Nautilus shows it, Restore
  works), and Undo brings it back.
- A second launch with a file opens it in the first window.
- Dash and Activities: the icon shows, search finds "Negs", the running
  window groups under the launcher icon (app id `io.github.noahhaasis.negs`
  matches the desktop file).
- Fractional scaling (Settings › Displays, 125 % and 150 %; on older GNOME
  enable `scale-monitor-framebuffer`): text and the photo are sharp, the
  photo fills its frame exactly.
- Light and dark style, the UI font (GNOME's `font-name`, Adwaita Sans), and
  "Reduce animation" off/on (the app reads `enable-animations`).

**Xwayland**: unset `WAYLAND_DISPLAY` and launch from a terminal. The window
appears, is decorated (by Mutter or by the app), maximises and closes.
(Under Hyprland's XWayland it wasn't managed at first; that turned out to be
outside the app.)

**Packages**

- Flatpak on Fedora: `flatpak install --user /pkgs/flatpak/...flatpak` (it
  pulls the GNOME 51 runtime from Flathub, so the VM needs network). Start it
  from Activities. Photos anywhere in the home folder and on a mounted USB
  stick (`/run/media`) open, sidecars land beside them, Trash works.
- AppImage on Ubuntu: Ubuntu lacks FUSE 2, so first check the message the
  AppImage prints without `libfuse2t64`, then install it and run the
  AppImage normally. Check `--appimage-extract-and-run` too.
- Per-user bundle: `install.py` puts a launcher in Activities; uninstall
  leaves settings.

**Numbers** (software rendering, so only compare with each other): window on
screen, preview, developed, from the startup report; memory with
`smem`/`/proc/<pid>/smaps_rollup`.

## When something fails

Fix it on the branch, keep each fix small, and say in the commit what
GNOME did differently. Likely spots: `app/src/titlebar.rs` (client-side
decorations, edges, double-click), `app/src/win.rs` (single instance,
Linux socket), `app/src/motion.rs` and `theme_gpui.rs` (GNOME settings),
GPUI itself under `vendor/` if it is a platform bug. Rebuild packages only
once at the end, then repeat the package checks.

## Report

Update gpui-linux-port.md ("X11 and GNOME") with what was checked, on which
guest and GNOME version, screenshots worth keeping (small WebP in
`docs/readme/` only if a README needs one), and what is still open. Tell
Noah what failed and what you changed.
