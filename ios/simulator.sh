#!/usr/bin/env bash
# Use a disposable simulator so a walkthrough never changes a personal device.
set -euo pipefail
cd "$(dirname "$0")"
if [[ ${1:-all} != capture ]]; then
  xcodegen generate
  xcodebuild -project Selo.xcodeproj -scheme Selo -configuration Debug \
    -destination 'generic/platform=iOS Simulator' -derivedDataPath build/Derived \
    ARCHS="$(uname -m)" CODE_SIGNING_ALLOWED=NO build
fi
app=build/Derived/Build/Products/Debug-iphonesimulator/Selo.app
test -d "$app/PlugIns/SeloShare.appex"
if [[ ${1:-all} == build ]]; then exit 0; fi
runtime=$(xcrun simctl list runtimes -j | python3 -c '
import json, sys
print(next(r["identifier"] for r in reversed(json.load(sys.stdin)["runtimes"])
           if "iOS-26" in r["identifier"] and r["isAvailable"]))')
id=$(xcrun simctl create Selo com.apple.CoreSimulator.SimDeviceType.iPhone-17-Pro "$runtime")
trap 'xcrun simctl delete "$id"' EXIT
xcrun simctl bootstatus "$id" -b
xcrun simctl install "$id" "$app"
bundle=$(/usr/libexec/PlistBuddy -c "Print :CFBundleIdentifier" "$app/Info.plist")
mkdir -p Screenshots
xcrun simctl status_bar "$id" override --time 9:41 --batteryState charged --batteryLevel 100
for screen in Welcome Devices Pair OneTime Settings Sharing Guide Dark; do
  if [[ $screen == Dark ]]; then xcrun simctl ui "$id" appearance dark; fi
  SIMCTL_CHILD_SELO_SCREEN=$screen xcrun simctl launch --terminate-running-process "$id" "$bundle"
  sleep 3
  xcrun simctl io "$id" screenshot "Screenshots/$screen.png"
done
# Check engine startup separately from the gallery. Avoid a local network
# permission dialog covering the sample screens on a fresh simulator.
xcrun simctl launch --terminate-running-process "$id" "$bundle"
container=$(xcrun simctl get_app_container "$id" "$bundle" data)
for attempt in {1..30}; do
  if test -f "$container/Library/Application Support/Selo/Devices.json" ||
     find "$HOME/Library/Developer/CoreSimulator/Devices/$id/data/Containers/Shared" -path "*/Selo/Devices.json" -print | grep -q .; then
    echo "Engine started and wrote its first device snapshot."
    exit 0
  fi
  sleep 1
done
xcrun simctl spawn "$id" log show --last 1m --predicate 'process == "Selo"' | tail -80
exit 1
