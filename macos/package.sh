#!/usr/bin/env bash
# The release job signs the final disk image for Sparkle.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# != 1 || ! ${1:-} =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]; then
    echo "Usage: macos/package.sh X.Y.Z" >&2
    exit 2
fi
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
if [[ $1 != "${version%%[-+]*}" ]]; then
    echo "Release $1 does not match the Cargo version $version." >&2
    exit 1
fi

mode=universal
if [[ -n ${DEVELOPER_ID:-} || -n ${NOTARY_PROFILE:-} ]]; then mode=distribution; fi
mkdir -p macos/build
swiftc -target "$(uname -m)-apple-macosx14.0" -D SELO_CRASH_REPORTS -D SELO_HELPER ios/App/Crash{Reports,Envelope}.swift \
    ios/Tests/CheckCrashes.swift -o macos/build/CheckCrashes
macos/build/CheckCrashes
macos/build.sh "$mode"

stage=$(mktemp -d)
mount=
cleanup() {
    if [[ -n $mount ]]; then hdiutil detach "$mount"; fi
    rm -rf "$stage"
}
trap cleanup EXIT
dmg="$stage/Selo-macOS.dmg"
mkdir "$stage/image" "$stage/volume"
ditto macos/build/Selo.app "$stage/image/Selo.app"
ln -s /Applications "$stage/image/Applications"
hdiutil create -srcfolder "$stage/image" -volname Selo -fs APFS -format ULFO "$dmg"
if [[ $mode == distribution ]]; then
    codesign -s "$DEVELOPER_ID" --timestamp "$dmg"
    if [[ -n ${NOTARY_PROFILE:-} ]]; then
        xcrun notarytool submit "$dmg" --keychain-profile "$NOTARY_PROFILE" --wait
        xcrun stapler staple "$dmg"
        xcrun stapler validate "$dmg"
    fi
    codesign --verify --strict "$dmg"
fi

hdiutil attach -nobrowse -readonly -mountpoint "$stage/volume" "$dmg"
mount="$stage/volume"
test "$(readlink "$mount/Applications")" = /Applications
app="$mount/Selo.app"
bundle="$app/Contents"
sparkle="$bundle/Frameworks/Sparkle.framework/Versions/B"
codesign --verify --deep --strict --all-architectures "$app" "$sparkle/Autoupdate" "$sparkle/Updater.app"
for binary in "$bundle"/{MacOS/Selo,Helpers/selo,Helpers/selo-agent,Frameworks/libselo_ffi.dylib} \
              "$sparkle"/{Sparkle,Autoupdate,Updater.app/Contents/MacOS/Updater}; do
    test -x "$binary"
    lipo "$binary" -verify_arch arm64 x86_64
done
for binary in "$bundle"/{MacOS/Selo,Helpers/selo,Helpers/selo-agent,Frameworks/libselo_ffi.dylib}; do
    ios/Tests/check-symbols.sh "$binary" macos/build/dSYMs/{arm64,x86_64}/"${binary#"$bundle"/}.dSYM"
done
otool -L "$bundle/MacOS/Selo" | grep -F '@rpath/Sparkle.framework/Versions/B/Sparkle'
plutil -extract CFBundleShortVersionString raw "$bundle/Info.plist" | grep -Fx "$1"
plutil -extract SUPublicEDKey raw "$bundle/Info.plist" | grep -Fx "$(cat macos/sparkle.pub)"
"$bundle/Helpers/selo" --version | grep -Fx "selo $version"
hdiutil detach "$mount"
mount=
mkdir -p dist
mv "$dmg" dist/
echo "Built dist/Selo-macOS.dmg"
