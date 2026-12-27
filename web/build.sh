#!/bin/sh
set -eu
cd "$(dirname "$0")/.."

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/web}"
cargo build --manifest-path web/Cargo.toml --locked --release --target wasm32-unknown-unknown
out=dist/web
mkdir -p "$out"
wasm-bindgen --target web --no-typescript --out-dir "$out" \
    "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/selo_web.wasm"
cp linux/data/icons/hicolor/scalable/apps/io.github.fariszr.Selo.svg "$out/selo.svg"
cp docs/assets/gnome-extension.png docs/assets/android-home.png "$out/"
cp web/static/* "$out/"
