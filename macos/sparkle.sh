#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
mkdir -p build/sparkle
cd build/sparkle
if [[ ! -f dist.tar.xz ]]; then
    curl -fL --retry 3 https://github.com/sparkle-project/Sparkle/releases/download/2.11.1/Sparkle-2.11.1.tar.xz -o dist.tmp
    mv dist.tmp dist.tar.xz
fi
echo "d1ab0b72bb04127d1bc3c530a65521a69399149c772d18937e4b5a18a73ade98  dist.tar.xz" | shasum -a 256 -c -
tar -xf dist.tar.xz
