#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build/sparkle
cd build/sparkle
version=2.11.1
archive="Sparkle-$version.tar.xz"
if [[ ! -f $archive ]]; then
    curl -fsSL --retry 3 "https://github.com/sparkle-project/Sparkle/releases/download/$version/$archive" -o "$archive.tmp"
    mv "$archive.tmp" "$archive"
fi
echo "d1ab0b72bb04127d1bc3c530a65521a69399149c772d18937e4b5a18a73ade98  $archive" | shasum -a 256 -c -
rm -rf Sparkle.framework bin
tar -xf "$archive" ./Sparkle.framework ./bin ./LICENSE
