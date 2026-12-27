#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
macos/build.sh screenshots
mkdir -p macos/build/screenshots
macos/build/Gallery.app/Contents/MacOS/Selo
