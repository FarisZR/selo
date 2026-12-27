#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
macos/build.sh screenshots
mkdir -p macos/build/screenshots
out=$(mktemp -d "$PWD/macos/build/screenshots.XXXXXXXX")
macos/build/Gallery.app/Contents/MacOS/Selo "$out"
test -s "$out/send.png"
mv "$out"/*.png macos/build/screenshots/
rmdir "$out"
