#!/usr/bin/env bash
# Fetches Sparkle, the Mac app's updater, pinned and checked, into
# target/sparkle/<version> once, and prints that folder. It holds
# Sparkle.framework (bundled in Negs.app/Contents/Frameworks, loaded by
# app/src/updates.rs) and bin/ (generate_appcast and sign_update, for
# scripts/prepare_macos_update.py). The archive is the one Sparkle publishes
# for Swift packages; its checksum is the one in Sparkle's Package.swift.
#
#   scripts/fetch_sparkle.sh [target dir]
set -euo pipefail

version=2.10.0
sha256=17e28312b8e18ab7cdbbe09a6fb28cc55a5479ec6c371dbc07cdecd2a14fd959

repo_root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
target_dir="${1:-$repo_root/target}"
out="$target_dir/sparkle/$version"

if [[ ! -f "$out/.complete" ]]; then
    rm -rf "$out"
    mkdir -p "$out"
    archive="$out/Sparkle-for-Swift-Package-Manager.zip"
    curl -fsSL -o "$archive.part" \
        "https://github.com/sparkle-project/Sparkle/releases/download/$version/Sparkle-for-Swift-Package-Manager.zip"
    echo "$sha256  $archive.part" | shasum -a 256 -c - >/dev/null
    mv "$archive.part" "$archive"
    # ditto keeps the framework's symlinks and nested signatures.
    ditto -x -k "$archive" "$out/unpacked"
    ditto "$out/unpacked/Sparkle.xcframework/macos-arm64_x86_64/Sparkle.framework" "$out/Sparkle.framework"
    ditto "$out/unpacked/bin" "$out/bin"
    cp "$out/unpacked/LICENSE" "$out/LICENSE"
    rm -rf "$out/unpacked" "$archive"
    touch "$out/.complete"
fi
echo "$out"
