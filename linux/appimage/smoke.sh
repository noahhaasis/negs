#!/usr/bin/env bash
# Run an AppImage on clean distribution containers with an ordinary desktop
# library set but no GTK 4, libadwaita or OpenBLAS: payload and CPU engine
# checks, then a GUI start and quit under Xvfb, an X11 server, with Mesa's
# software Vulkan (lavapipe): the window must reach the screen
# (first_window_composited in the startup report). Containers have no FUSE, so
# this exercises the runtime's extract-and-run path; normal FUSE mounting
# needs a real desktop test.
#   linux/appimage/smoke.sh APPIMAGE [ubuntu fedora arch]
set -euo pipefail
root="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)"
image=$(readlink -f "$1")
shift
systems=("${@:-ubuntu fedora arch}")
read -r -a systems <<< "${systems[*]}"
run() { # container-image install-command
    docker run --rm -v "$image:/negs.AppImage:ro" -v "$root/linux:/checks/linux:ro" \
        -v "$root/scripts:/checks/scripts:ro" "$1" bash -euo pipefail -c "
        $2 >/dev/null
        for lib in libgtk-4.so.1 libadwaita-1.so.0 libopenblas.so.0; do
            if ldconfig -p | grep -q \"\$lib\"; then echo \"host unexpectedly has \$lib\"; exit 1; fi
        done
        cd /tmp && /negs.AppImage --appimage-extract >/dev/null
        OPENBLAS_NUM_THREADS=1 python3 /checks/linux/verify_package.py --prefix /tmp/squashfs-root/usr --format appimage
        # The window composites once a photograph is on its canvas: the app's
        # icon, copied so its sidecar can be written beside it.
        cp /checks/linux/icons/negs-512.png /tmp/photo.png
        set +e
        NEGS_PROFILE_DIR=/tmp/profile NEGS_QUIT_AFTER_MS=12000 SPEKTRAFILM_BACKEND=cpu \
            NEGS_STARTUP_REPORT=/tmp/startup.txt \
            timeout 120 xvfb-run -a -s '-screen 0 1920x1080x24' /negs.AppImage --appimage-extract-and-run /tmp/photo.png > /tmp/gui.log 2>&1
        status=\$?
        set -e
        cat /tmp/gui.log /tmp/startup.txt 2>/dev/null || true
        if [ \$status -ne 0 ] || grep -E 'panicked|cannot open shared object|symbol lookup error' /tmp/gui.log \\
            || ! grep -q first_window_composited /tmp/startup.txt; then
            echo \"GUI smoke test failed (exit \$status)\"; exit 1
        fi"
}
desktop_debian='libfontconfig1 libwayland-client0 libxkbcommon0 libxkbcommon-x11-0 libxcb1 libdbus-1-3
    libvulkan1 mesa-vulkan-drivers fonts-dejavu-core xvfb xauth python3 binutils'
desktop_debian=$(echo $desktop_debian)
for system in "${systems[@]}"; do
    echo "== $system"
    case $system in
        ubuntu) run ubuntu:24.04 "apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends $desktop_debian" ;;
        fedora) run fedora:43 "dnf install -y --setopt=install_weak_deps=False fontconfig libwayland-client libxkbcommon libxkbcommon-x11 libxcb dbus-libs vulkan-loader mesa-vulkan-drivers dejavu-sans-fonts xorg-x11-server-Xvfb xorg-x11-xauth xvfb-run python3 binutils findutils" ;;
        arch) run archlinux:base "pacman -Syu --noconfirm --needed fontconfig wayland libxkbcommon libxkbcommon-x11 libxcb dbus vulkan-icd-loader vulkan-swrast ttf-dejavu xorg-server-xvfb xorg-xauth python binutils" ;;
        *) echo "Unknown system $system"; exit 1 ;;
    esac
done
echo 'AppImage smoke tests passed.'
