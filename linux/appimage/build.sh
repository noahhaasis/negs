#!/usr/bin/env bash
# Runs inside the linux/appimage/Dockerfile image (see package.sh).
#   build.sh SOURCE_ARCHIVE OUTPUT_DIRECTORY
# Builds the pinned OpenBLAS under a private prefix (cached in /cache), then
# Negs, assembles the AppDir and writes the AppImage. The app (GPUI) needs no
# toolkit: Wayland, X11, xkbcommon, fontconfig and Vulkan come from the host.
set -euo pipefail
source_archive=$(readlink -f "$1")
out=$(readlink -f "$2")
epoch=${SOURCE_DATE_EPOCH:?Set SOURCE_DATE_EPOCH to the source commit time}
cache=${NEGS_APPIMAGE_CACHE:-/cache}
prefix=/opt/negs-deps
jobs=$(nproc)

OPENBLAS_VERSION=0.3.34
OPENBLAS_SHA256=cd7e129868320cc2d033afa920e31202dfe0b8066a5b66661900ccc0f197dfed
RUNTIME_VERSION=20251108
RUNTIME_SHA256=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
# Same OpenBLAS configuration as the Flatpak manifest.
OPENBLAS_FLAGS=(DYNAMIC_ARCH=1 TARGET=GENERIC NUM_THREADS=128 USE_OPENMP=0 USE_THREAD=1 NO_AFFINITY=1 ONLY_CBLAS=1 NO_STATIC=1)

mkdir -p "$cache/src" "$out"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
tar -xzf "$source_archive" -C "$work"
src=$(echo "$work"/negs-*)
fetch() { # url sha256
    local file="$cache/src/$(basename "$1")"
    if ! echo "$2  $file" | sha256sum -c --quiet >/dev/null 2>&1; then
        curl -sSfL --retry 3 -o "$file.part" "$1"
        echo "$2  $file.part" | sha256sum -c --quiet >&2
        mv "$file.part" "$file"
    fi
    printf '%s\n' "$file"
}
blas_tar=$(fetch "https://github.com/OpenMathLib/OpenBLAS/releases/download/v$OPENBLAS_VERSION/OpenBLAS-$OPENBLAS_VERSION.tar.gz" "$OPENBLAS_SHA256")
runtime=$(fetch "https://github.com/AppImage/type2-runtime/releases/download/$RUNTIME_VERSION/runtime-x86_64" "$RUNTIME_SHA256")

# The private prefix is cached per input set; /opt is rebuilt from it.
key=$(printf '%s\n' "$OPENBLAS_SHA256" "${OPENBLAS_FLAGS[*]}" | cat - "$src/linux/appimage/Dockerfile" \
      | sha256sum | cut -c1-16)
stack="$cache/stack-$key"
if [ ! -f "$stack/.complete" ]; then
    rm -rf "$stack" "$cache/build"
    mkdir -p "$cache/build" "$stack"
    tar -xzf "$blas_tar" -C "$cache/build"
    make -C "$cache/build/OpenBLAS-$OPENBLAS_VERSION" -j"$jobs" MAKE_NB_JOBS="$jobs" "${OPENBLAS_FLAGS[@]}"
    make -C "$cache/build/OpenBLAS-$OPENBLAS_VERSION" "${OPENBLAS_FLAGS[@]}" PREFIX="$stack$prefix" install
    sed -i "s|$stack||g" "$stack$prefix"/lib/pkgconfig/openblas.pc
    touch "$stack/.complete"
    rm -rf "$cache/build"
fi
rm -rf "$prefix" && mkdir -p "$(dirname "$prefix")" && cp -a "$stack$prefix" "$prefix"
export PKG_CONFIG_PATH="$prefix/lib/pkgconfig"

# Negs from the exact release source archive.
version=$(python3 -c 'import sys, tomllib; print(tomllib.load(open(sys.argv[1], "rb"))["package"]["version"])' "$src/app/Cargo.toml")
export CARGO_HOME="$cache/cargo" NEGS_ENGINE_TARGET_DIR="$cache/target" NEGS_UI_TARGET_DIR="$cache/app-target"
bash "$src/linux/build.sh"

appdir="$work/AppDir"
python3 "$src/linux/stage.py" --format appimage --destdir "$appdir" --prefix /usr \
    --engine-target "$cache/target" --ui-target "$cache/app-target" --source-archive "$source_archive"
python3 "$src/linux/appimage/bundle.py" "$appdir" --search "$prefix/lib" --ledger "$out/library-ledger.json"
licenses="$appdir/usr/share/licenses/negs/bundled"
mkdir -p "$licenses"
tar -xzOf "$blas_tar" "OpenBLAS-$OPENBLAS_VERSION/LICENSE" > "$licenses/OpenBLAS-LICENSE"
cat > "$licenses/README" <<NOTICE
This AppImage bundles OpenBLAS $OPENBLAS_VERSION (BSD-3-Clause), built from its
release source with the flags in Negs's linux/appimage/build.sh.
NOTICE
cp "$src/linux/appimage/AppRun" "$appdir/AppRun"
cp "$appdir/usr/share/applications/io.github.noahhaasis.negs.desktop" "$appdir/"
cp "$appdir/usr/share/icons/hicolor/256x256/apps/io.github.noahhaasis.negs.png" "$appdir/"
ln -sf io.github.noahhaasis.negs.png "$appdir/.DirIcon"

# mksquashfs takes file and filesystem times from SOURCE_DATE_EPOCH.
mksquashfs "$appdir" "$work/negs.squashfs" -root-owned -noappend -comp zstd -Xcompression-level 19 -quiet
image="$out/Negs-$version-x86_64.AppImage"
cat "$runtime" "$work/negs.squashfs" > "$image"
chmod 755 "$image"

printf 'AppImage: %s\n' "$image"
