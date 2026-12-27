#!/usr/bin/env bash
# Build and exercise the actual app before capturing the sample states.
set -euo pipefail
cd "$(dirname "$0")"
xcodegen generate
xcodebuild -project Selo.xcodeproj -scheme Selo -configuration Debug \
  -destination 'generic/platform=iOS Simulator' -derivedDataPath build/Derived \
  ARCHS="$(uname -m)" CODE_SIGNING_ALLOWED=NO build
app=build/Derived/Build/Products/Debug-iphonesimulator/Selo.app
test -d "$app/PlugIns/SeloShare.appex"
id=$(xcrun simctl list devices available -j | python3 -c '
import json, sys
devices = json.load(sys.stdin)["devices"]
print(next(d["udid"] for runtime, ds in devices.items() if "iOS-26" in runtime
           for d in ds if d["name"] == "iPhone 17 Pro"))')
xcrun simctl boot "$id" || true
xcrun simctl bootstatus "$id" -b
xcrun simctl install "$id" "$app"
bundle=io.github.fariszr.selo
mkdir -p Screenshots
xcrun simctl launch "$id" "$bundle"
sleep 6
container=$(xcrun simctl get_app_container "$id" "$bundle" data)
# Some runtimes also provide an App Group container to unsigned builds.
if ! test -f "$container/Library/Application Support/Selo/identity.key" &&
   ! find "$HOME/Library/Developer/CoreSimulator/Devices/$id/data/Containers/Shared" -path "*/Selo/identity.key" -print | grep -q .; then
  xcrun simctl spawn "$id" log show --last 1m --predicate 'process == "Selo"' | tail -80
  exit 1
fi
xcrun simctl status_bar "$id" override --time 9:41 --batteryState charged --batteryLevel 100
for screen in Welcome Devices Pair Settings Sharing Guide Dark; do
  if [[ $screen == Dark ]]; then xcrun simctl ui "$id" appearance dark; fi
  SIMCTL_CHILD_SELO_SCREEN=$screen xcrun simctl launch --terminate-running-process "$id" "$bundle"
  sleep 3
  xcrun simctl io "$id" screenshot "Screenshots/$screen.png"
done
