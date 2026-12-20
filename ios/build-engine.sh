#!/usr/bin/env bash
# Builds the film engine in-process for iOS: crates/spektrafilm-ffi as a static
# library for devices and the simulator, wrapped as
# target/ios/NegsEngine.xcframework, and the engine's data as
# target/ios/data (without what the app never reads, as android/ does).
# iOS apps can't start the helper process the other apps use.
#
#   ios/build-engine.sh                 device + simulator
#   ios/build-engine.sh --sim           simulator only (faster)
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
targets=(aarch64-apple-ios aarch64-apple-ios-sim)
[ "${1:-}" = "--sim" ] && targets=(aarch64-apple-ios-sim)

# The repo's build env sets the macOS deployment target; iOS has its own.
unset MACOSX_DEPLOYMENT_TARGET
export IPHONEOS_DEPLOYMENT_TARGET=18.0

cd "$root"
args=()
for target in "${targets[@]}"; do
    cargo build --locked --release -p spektrafilm-ffi --target "$target"
    args+=(-library "target/$target/release/libspektrafilm_ffi.a" -headers crates/spektrafilm-ffi/include)
done
rm -rf target/ios/NegsEngine.xcframework
mkdir -p target/ios
xcodebuild -create-xcframework "${args[@]}" -output target/ios/NegsEngine.xcframework >/dev/null

rsync -a --delete --exclude 'profile-sources/' --exclude 'borders/35mm/full/' --exclude 'borders/35mm/half/' \
    --exclude '*_LICENSE.txt' data/ target/ios/data/
echo "built target/ios/NegsEngine.xcframework (${targets[*]}) and target/ios/data ($(du -sh target/ios/data | cut -f1))"
