#!/usr/bin/env bash
# Builds the iOS app, signs it with your team, installs it on a connected
# iPhone or iPad and launches it with its console here.
#
#   ios/run-device.sh              the only connected device
#   ios/run-device.sh <device>     a name or identifier from `xcrun devicectl list devices`
#   ios/run-device.sh --no-engine  skip rebuilding the engine
#
# Signing is per developer: see ios/Signing.xcconfig.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
local_file="$root/ios/signing.local.xcconfig"
[ -f "$local_file" ] || { sed -n '1,7p' "$root/ios/Signing.xcconfig" >&2; echo "Missing $local_file" >&2; exit 1; }
bundle_id="$(sed -n 's/^PRODUCT_BUNDLE_IDENTIFIER *= *//p' "$local_file")"
: "${bundle_id:?PRODUCT_BUNDLE_IDENTIFIER not set in ios/signing.local.xcconfig}"

engine=1
device=""
for arg in "$@"; do
    case "$arg" in
        --no-engine) engine=0 ;;
        *) device="$arg" ;;
    esac
done

cd "$root"
[ "$engine" = 1 ] && ios/build-engine.sh
(cd ios && xcodegen generate --quiet)

xcodebuild -project ios/Negs.xcodeproj -scheme Negs -configuration Debug \
    -destination 'generic/platform=iOS' -derivedDataPath target/ios/DerivedData \
    -allowProvisioningUpdates build 2>&1 | grep -E "error:|warning: .*\.swift|BUILD (SUCCEEDED|FAILED)" || true
app="target/ios/DerivedData/Build/Products/Debug-iphoneos/Negs.app"
[ -d "$app" ] || { echo "No $app: the build failed (rerun xcodebuild above without the filter for the full log)" >&2; exit 1; }

if [ -z "$device" ]; then
    list="$(mktemp)"
    xcrun devicectl list devices --json-output "$list" >/dev/null
    device="$(python3 -c '
import json, sys
devices = [d for d in json.load(open(sys.argv[1]))["result"]["devices"]
           if d.get("connectionProperties", {}).get("tunnelState") != "unavailable"
           and d.get("hardwareProperties", {}).get("platform") == "iOS"]
if len(devices) != 1:
    sys.exit("Connect one iPhone or iPad (found %d); or pass a device from xcrun devicectl list devices" % len(devices))
print(devices[0]["identifier"])' "$list")"
    rm -f "$list"
fi

xcrun devicectl device install app --device "$device" "$app"
xcrun devicectl device process launch --terminate-existing --console --device "$device" "$bundle_id"
