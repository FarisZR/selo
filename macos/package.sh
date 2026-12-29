#!/usr/bin/env bash
# Build the universal GitHub download without a Developer ID or Sparkle keys.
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

macos/build.sh universal
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
ditto -c -k --keepParent macos/build/Selo.app "$stage/Selo-macOS.zip"
ditto -x -k "$stage/Selo-macOS.zip" "$stage"
app="$stage/Selo.app"
codesign --verify --deep --strict "$app"
plutil -extract CFBundleShortVersionString raw "$app/Contents/Info.plist" | grep -Fx "$1"
"$app/Contents/Helpers/selo" --version | grep -Fx "selo $version"
mkdir -p dist
mv "$stage/Selo-macOS.zip" dist/
echo "Built dist/Selo-macOS.zip"
