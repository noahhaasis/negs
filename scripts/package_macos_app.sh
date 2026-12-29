#!/usr/bin/env bash
set -euo pipefail

# Negs.app: the GPUI app (app/, the `Negs` binary), the engine executables,
# the film data and Sparkle (scripts/fetch_sparkle.sh), universal, with a ZIP,
# DMG and source archive in dist/releases.
# --dev: an app to try changes on this Mac. Apple silicon only, built in the
# shared target/ and app/target (so it reuses what `cargo build --release`
# and `cargo test --release` built there), into dist/negs-macos-dev. No source
# archive, zip, DMG or package audit. Never publish it.
# --dev --debug: the GPUI app in debug. Much slower to draw, so don't judge
# timing, scrolling or launch with it.
DEV=0
APP_PROFILE=release
for arg in "$@"; do
    case "$arg" in
        --dev) DEV=1 ;;
        --debug) APP_PROFILE=debug ;;
        *) echo "Unknown option: $arg (use --dev, --dev --debug, or nothing)" >&2; exit 2 ;;
    esac
done
if [[ $APP_PROFILE == debug && $DEV != 1 ]]; then
    echo "--debug only goes with --dev" >&2
    exit 2
fi
if [[ $DEV == 1 ]]; then
    BUILD_TARGET_DIR="${BUILD_TARGET_DIR:-target}"
    DIST_DIR="${DIST_DIR:-dist/negs-macos-dev}"
fi

ICON_SOURCE="${ICON_SOURCE:-assets/negs-icon.png}"
ICON_ICNS="${ICON_ICNS:-}"
BUILD_TARGET_DIR="${BUILD_TARGET_DIR:-target/macos-app}"
DIST_DIR="${DIST_DIR:-dist/negs-macos}"
APP_NAME="${APP_NAME:-Negs}"
APP_BUNDLE="$DIST_DIR/$APP_NAME.app"
PYTHON="${PYTHON:-python3}"
RELEASE_DIR="${RELEASE_DIR:-dist/releases}"

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo_root"

# Validate metadata before doing expensive build work. Public release settings
# come from CI; local packages intentionally have no live update configuration.
"$PYTHON" scripts/macos_release.py >/dev/null
release_name="$("$PYTHON" scripts/macos_release.py --field name)"

# Keep the binary deployment target consistent with Info.plist.
export MACOSX_DEPLOYMENT_TARGET=14.0
# Xcode 27.3's strip corrupts proc-macro dylibs ("mis-aligned LINKEDIT string
# pool"), so rustc can't load them (E0463). Leave build-time crates unstripped;
# the shipped executables are still stripped.
export CARGO_PROFILE_RELEASE_BUILD_OVERRIDE_STRIP=false

# Universal app: build every executable for Apple silicon and Intel.
# TODO(intel): the x86_64 slices use Rust's default baseline (SSE4.1). Every
# Intel Mac that runs macOS 14 has AVX2/FMA, so measure the CPU path and f64
# export with RUSTFLAGS="-C target-cpu=x86-64-v3" on Intel hardware (Rosetta
# here can't run AVX2) and switch if it is faster and renders the same.
rust_targets=(--target aarch64-apple-darwin --target x86_64-apple-darwin)
if [[ $DEV == 1 ]]; then
    # Host architecture into $BUILD_TARGET_DIR/release, where plain cargo builds go.
    rust_targets=()
fi
binaries=(Negs spektrafilm-native spektrafilm spektrafilm-f64)
# CI builds each architecture's executables, the app's included, in parallel
# jobs and places them under $BUILD_TARGET_DIR/<target>/release before calling
# this script.
if [[ "${NEGS_PREBUILT_RUST:-}" == 1 ]]; then
    for target in aarch64-apple-darwin x86_64-apple-darwin; do
        for binary in "${binaries[@]}"; do
            test -f "$BUILD_TARGET_DIR/$target/release/$binary" || {
                echo "Missing prebuilt $target $binary" >&2
                exit 1
            }
        done
    done
else
    # rust-toolchain.toml pins a toolchain that starts with the host target only.
    if [[ $DEV != 1 ]] && command -v rustup >/dev/null; then
        for target in aarch64-apple-darwin x86_64-apple-darwin; do
            rustup target list --installed | grep -qx "$target" || rustup target add "$target"
        done
    fi
    cargo build --locked --release -p spektrafilm-native ${rust_targets[@]+"${rust_targets[@]}"} --target-dir "$BUILD_TARGET_DIR"
fi
if [[ "${NEGS_PREBUILT_RUST:-}" != 1 ]]; then
    cargo build --locked --release -p spektrafilm-cli --bin spektrafilm ${rust_targets[@]+"${rust_targets[@]}"} --target-dir "$BUILD_TARGET_DIR"
    cargo build --locked --release -p spektrafilm-cli --bin spektrafilm-f64 --features precision-f64 ${rust_targets[@]+"${rust_targets[@]}"} --target-dir "$BUILD_TARGET_DIR"
fi
# The app is its own workspace (app/Cargo.toml). --dev builds it where plain
# `cargo build --manifest-path app/Cargo.toml` does, in app/target.
if [[ $DEV == 1 ]]; then
    app_flags=()
    [[ $APP_PROFILE == release ]] && app_flags=(--release)
    cargo build --locked ${app_flags[@]+"${app_flags[@]}"} --manifest-path app/Cargo.toml
    app_binary="app/target/$APP_PROFILE/Negs"
elif [[ "${NEGS_PREBUILT_RUST:-}" != 1 ]]; then
    cargo build --locked --release --manifest-path app/Cargo.toml "${rust_targets[@]}" --target-dir "$BUILD_TARGET_DIR"
fi
sparkle_dir="$(bash scripts/fetch_sparkle.sh "$BUILD_TARGET_DIR")"
if [[ $DEV == 1 ]]; then
    universal_dir="$BUILD_TARGET_DIR/release"
else
    universal_dir="$BUILD_TARGET_DIR/universal-apple-darwin/release"
    app_binary="$universal_dir/Negs"
    mkdir -p "$universal_dir"
    for binary in "${binaries[@]}"; do
        lipo -create -output "$universal_dir/$binary" \
            "$BUILD_TARGET_DIR/aarch64-apple-darwin/release/$binary" \
            "$BUILD_TARGET_DIR/x86_64-apple-darwin/release/$binary"
    done
fi

rm -rf "$DIST_DIR"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources" "$APP_BUNDLE/Contents/Frameworks" "$RELEASE_DIR"
# Preserve framework symlinks, executable bits and Sparkle’s nested signatures.
ditto "$sparkle_dir/Sparkle.framework" "$APP_BUNDLE/Contents/Frameworks/Sparkle.framework"

cp "$app_binary" "$APP_BUNDLE/Contents/MacOS/Negs"
cp "$universal_dir/spektrafilm-native" "$APP_BUNDLE/Contents/MacOS/spektrafilm-native"
cp "$universal_dir/spektrafilm" "$APP_BUNDLE/Contents/MacOS/spektrafilm"
cp "$universal_dir/spektrafilm-f64" "$APP_BUNDLE/Contents/MacOS/spektrafilm-f64"
cp -R data "$APP_BUNDLE/Contents/Resources/data"
# Newsreader is built into Negs (app/fonts); its licence (OFL 1.1) ships beside it.
cp app/fonts/OFL-Newsreader.txt "$APP_BUNDLE/Contents/Resources/OFL-Newsreader.txt"
cp "$sparkle_dir/LICENSE" "$APP_BUNDLE/Contents/Resources/Sparkle-LICENSE.txt"
cp LICENSE "$APP_BUNDLE/Contents/Resources/LICENSE.txt"
# The vendored RAW decoders compiled into the engine (vendor/README.md).
cp vendor/rawler/LICENSE "$APP_BUNDLE/Contents/Resources/rawler-LICENSE.txt"
cp vendor/libraw/LICENSE.LGPL "$APP_BUNDLE/Contents/Resources/LibRaw-LICENSE.LGPL.txt"
cp vendor/libraw/LICENSE.CDDL "$APP_BUNDLE/Contents/Resources/LibRaw-LICENSE.CDDL.txt"
cp vendor/libraw/COPYRIGHT "$APP_BUNDLE/Contents/Resources/LibRaw-COPYRIGHT.txt"
cp vendor/libheif/COPYING "$APP_BUNDLE/Contents/Resources/libheif-COPYING.txt"
cp vendor/libde265/COPYING "$APP_BUNDLE/Contents/Resources/libde265-COPYING.txt"
cp vendor/x265/COPYING "$APP_BUNDLE/Contents/Resources/x265-COPYING.txt"
# The app's accent colour, the warm grey of its outlines: menus, default
# buttons and focus take it instead of the system blue (Info.plist names it).
xcrun actool app/macos/Assets.xcassets --compile "$APP_BUNDLE/Contents/Resources" \
    --platform macosx --minimum-deployment-target 14.0 --accent-color AccentColor \
    --output-partial-info-plist "$BUILD_TARGET_DIR/assets-partial.plist" >/dev/null
chmod +x "$APP_BUNDLE/Contents/MacOS/Negs" \
    "$APP_BUNDLE/Contents/MacOS/spektrafilm-native" \
    "$APP_BUNDLE/Contents/MacOS/spektrafilm" \
    "$APP_BUNDLE/Contents/MacOS/spektrafilm-f64"

"$PYTHON" scripts/macos_release.py --plist "$APP_BUNDLE/Contents/Info.plist" > "$DIST_DIR/release.json"

if [[ -n "$ICON_ICNS" ]]; then
    cp "$ICON_ICNS" "$APP_BUNDLE/Contents/Resources/negs.icns"
elif [[ -f "$ICON_SOURCE" ]]; then
    iconset="$BUILD_TARGET_DIR/negs.iconset"
    rm -rf "$iconset"
    mkdir -p "$iconset"
    sips -s format png -z 16 16 "$ICON_SOURCE" --out "$iconset/icon_16x16.png" >/dev/null
    sips -s format png -z 32 32 "$ICON_SOURCE" --out "$iconset/icon_16x16@2x.png" >/dev/null
    sips -s format png -z 32 32 "$ICON_SOURCE" --out "$iconset/icon_32x32.png" >/dev/null
    sips -s format png -z 64 64 "$ICON_SOURCE" --out "$iconset/icon_32x32@2x.png" >/dev/null
    sips -s format png -z 128 128 "$ICON_SOURCE" --out "$iconset/icon_128x128.png" >/dev/null
    sips -s format png -z 256 256 "$ICON_SOURCE" --out "$iconset/icon_128x128@2x.png" >/dev/null
    sips -s format png -z 256 256 "$ICON_SOURCE" --out "$iconset/icon_256x256.png" >/dev/null
    sips -s format png -z 512 512 "$ICON_SOURCE" --out "$iconset/icon_256x256@2x.png" >/dev/null
    sips -s format png -z 512 512 "$ICON_SOURCE" --out "$iconset/icon_512x512.png" >/dev/null
    sips -s format png -z 1024 1024 "$ICON_SOURCE" --out "$iconset/icon_512x512@2x.png" >/dev/null
    iconutil -c icns "$iconset" -o "$APP_BUNDLE/Contents/Resources/negs.icns"
fi

cat > "$DIST_DIR/README.txt" <<'README'
Negs for macOS

Open the disk image, drag Negs.app to Applications, and double-click it.
For ZIP downloads, unzip the app and move it to Applications.
No Rust, Homebrew, or separate data download is needed.
Negs requires macOS 14 or newer and runs natively on Apple silicon and
Intel Macs.

Interface:
- The macOS menu bar, native open/save dialogs, and Open With from Finder.
- Pinch to zoom, scroll or drag to pan, double-click to fit.

Backends:
- macOS uses the WGSL/wgpu backend through Metal by default.
- CUDA is not available on modern macOS builds.

f64 export:
- spektrafilm-f64 is bundled inside Negs.app/Contents/MacOS.
- The GUI uses it for CPU f64 Export.

Black and white stocks:
- Film: Kodak Tri-X 400 / 400TX, D-76, 8 min, 35 mm (camera negative, experimental).
- Tri-X 400 pairs automatically with the experimental neutral Ilford
  Multigrade RC Deluxe grade-2 paper. This is a fixed-grade rendering for
  neutral B&W negatives; paper tint and stock-specific grain are not measured.
- Film: Kodak Double-X 5222 or Kodak Tri-X 7266 reversal.
- For Double-X prints, select Kodak 2302 in the paper/print selector.
- Tri-X 7266 uses direct film scan. Development times are available for Double-X/2302.

Source:
- The matching source archive is available beside the download.

Updates:
- Negs > Check for Updates checks manually.
- Settings lets you turn automatic checks off or on.
- Your photograph and adjustments are restored after a normal quit or update.
- Undo history and work after a crash are not restored.

Gatekeeper:
- This package is ad-hoc signed. It is not Apple-notarized.
- If macOS blocks it after download, dismiss the alert, open System Settings >
  Privacy & Security, and click Open Anyway for Negs. Confirm Open.
  You only need to do this on the first launch.
README

{
    date -u '+Built: %Y-%m-%dT%H:%M:%SZ'
    echo "Build host: $(uname -m)"
    lipo -archs "$APP_BUNDLE/Contents/MacOS/Negs"
    rustc -vV
    git rev-parse HEAD
    git status --short
    "$PYTHON" scripts/macos_release.py
    # Set by .claude/settings.json for agents; CI builds have none of these.
    env | grep '^CARGO_PROFILE_' || echo "Cargo profile: Cargo.toml as is"
} > "$DIST_DIR/BUILD-INFO.txt"

# Snapshot the actual working source, including uncommitted port changes.
# Exclude build products and local files unrelated to reproducing the app.
if [[ $DEV != 1 ]]; then
    COPYFILE_DISABLE=1 tar --exclude='.DS_Store' --exclude='__pycache__' --exclude='app/target' \
        -czf "$DIST_DIR/SOURCE.tar.gz" Cargo.toml Cargo.lock rust-toolchain.toml LICENSE README.md \
        app crates vendor data assets scripts docs .github release
fi

# Ad-hoc sign our own executables and the outer app. Do not recursively
# overwrite Sparkle's supplied signatures. No Apple account is required.
# Sign the helpers before Negs: signing the main executable checks its
# neighbours, and the linker only ad-hoc signs arm64 slices, not x86_64.
for binary in spektrafilm-native spektrafilm spektrafilm-f64 Negs; do
    codesign --force --sign - "$APP_BUNDLE/Contents/MacOS/$binary"
done
codesign --force --sign - "$APP_BUNDLE"
codesign --verify --deep --strict --verbose=2 "$APP_BUNDLE"
plutil -lint "$APP_BUNDLE/Contents/Info.plist"
if [[ $DEV == 1 ]]; then
    echo "Dev app: $repo_root/$APP_BUNDLE"
    exit 0
fi

# Only the app goes in the update archive. Corresponding source is a separate
# release asset so it doesn't double every updater download.
zip_path="$RELEASE_DIR/$release_name.zip"
ditto -c -k --sequesterRsrc --keepParent "$APP_BUNDLE" "$zip_path"
cp "$DIST_DIR/SOURCE.tar.gz" "$RELEASE_DIR/$release_name-source.tar.gz"
cp "$DIST_DIR/README.txt" "$RELEASE_DIR/INSTALL.txt"
cp "$DIST_DIR/BUILD-INFO.txt" "$RELEASE_DIR/BUILD-INFO.txt"

# A native drag-to-Applications installer, with no system-wide components.
stage="$(mktemp -d "$BUILD_TARGET_DIR/package.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/dmg"
ditto "$APP_BUNDLE" "$stage/dmg/$APP_NAME.app"
ln -s /Applications "$stage/dmg/Applications"
cp "$DIST_DIR/README.txt" "$stage/dmg/Installation.txt"
hdiutil create -volname "Negs" -srcfolder "$stage/dmg" -format UDZO -ov "$RELEASE_DIR/$release_name.dmg"
hdiutil verify "$RELEASE_DIR/$release_name.dmg"
"$PYTHON" scripts/verify_macos_package.py --zip "$zip_path" \
    --source "$RELEASE_DIR/$release_name-source.tar.gz" \
    --output-dir "$stage/unpacked"
# Keep the small audit report, then let the EXIT trap remove both app copies.
cp "$stage/unpacked/package-report.json" "$DIST_DIR/package-report.json"
(
    cd "$RELEASE_DIR"
    shasum -a 256 "$release_name.zip" "$release_name.dmg" "$release_name-source.tar.gz" > SHA256SUMS
)
echo "Packaged: $repo_root/$RELEASE_DIR/$release_name.dmg"
