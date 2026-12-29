#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if [[ $# != 2 || ! $1 =~ ^[0-9]+\.[0-9]+\.[0-9]+$ || ! $2 =~ ^[0-9]+$ ]]; then
  echo "Usage: ios/package.sh X.Y.Z BUILD_NUMBER" >&2
  exit 2
fi

./native.sh device release
xcodegen generate --spec sideload.yml
xcodebuild -project SeloSideload.xcodeproj -scheme Selo -configuration Release \
  -destination 'generic/platform=iOS' -derivedDataPath build/Sideload \
  ARCHS=arm64 MARKETING_VERSION="$1" CURRENT_PROJECT_VERSION="$2" build

app=build/Sideload/Build/Products/Release-iphoneos/Selo.app
test -x "$app/Selo"
rm -rf build/dSYMs
mkdir -p build/dSYMs
ditto "$app.dSYM" build/dSYMs/Selo.app.dSYM
strip -S "$app/Selo"
Tests/check-symbols.sh "$app/Selo" build/dSYMs/Selo.app.dSYM
plutil -lint "$app/PrivacyInfo.xcprivacy"
test ! -e "$app/PlugIns"
test ! -e "$app/embedded.mobileprovision"
test "$(plutil -extract SeloPrivateStorage raw -expect bool "$app/Info.plist")" = true
test "$(plutil -extract CFBundleShortVersionString raw "$app/Info.plist")" = "$1"
test "$(plutil -extract CFBundleVersion raw "$app/Info.plist")" = "$2"
mkdir -p ../dist
stage=$(mktemp -d build/package.XXXXXX)
trap 'rm -rf "$stage"' EXIT
mkdir "$stage/Payload"
ditto "$app" "$stage/Payload/Selo.app"
ditto -c -k --norsrc --keepParent "$stage/Payload" "$stage/Selo-iOS.ipa"
unzip -tq "$stage/Selo-iOS.ipa" Payload/Selo.app/Selo Payload/Selo.app/Info.plist
mv "$stage/Selo-iOS.ipa" ../dist/
