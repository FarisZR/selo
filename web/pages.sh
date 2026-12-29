#!/bin/sh
# The Cloudflare Pages build. Its image has no Rust, or Clang for WebAssembly.
set -eu
cd "$(dirname "$0")/.."

tools=$(mktemp -d)
fetch() {
    curl -fsSL --retry 3 -o "$tools/archive" "$1"
    echo "$2  $tools/archive" | sha256sum -c -
    mkdir "$tools/$3"
    tar -xzf "$tools/archive" -C "$tools/$3" --strip-components=1
}

# Must match wasm-bindgen in Cargo.lock.
bindgen=0.2.131
fetch "https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$bindgen/wasm-bindgen-$bindgen-x86_64-unknown-linux-musl.tar.gz" \
    98086fb6ceb07d67906c476c7d1ea86fa1a0c6b8ccf5d1023acdaf7088fec862 bindgen
fetch https://github.com/WebAssembly/wasi-sdk/releases/download/wasi-sdk-35/wasi-sdk-35.0-x86_64-linux.tar.gz \
    92848e3c1e3ba924d88489232ab916af7e7ff143ae9dd5f0e437ee0ba4e88d72 clang

curl -fsSL --retry 3 https://sh.rustup.rs |
    sh -s -- -y --no-modify-path --profile minimal --default-toolchain stable --target wasm32-unknown-unknown

export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$tools/bindgen:$PATH"
export CC_wasm32_unknown_unknown="$tools/clang/bin/clang"
export AR_wasm32_unknown_unknown="$tools/clang/bin/llvm-ar"
./web/build.sh
