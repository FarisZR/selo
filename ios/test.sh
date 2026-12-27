#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
cargo rustc --locked -p selo-ffi --lib --crate-type staticlib
archive="${CARGO_TARGET_DIR:-target}/debug/libselo_ffi.a"
cargo run --locked -p selo-ffi --features bindgen --bin uniffi-bindgen -- \
  generate --library "$archive" --language swift --no-format --out-dir "$out"
mv "$out/SeloFFI.modulemap" "$out/module.modulemap"
swiftc -I "$out" "$out/SeloEngine.swift" ios/Shared/{Events,Outbox,History,Session}.swift \
  ios/Tests/EngineSmoke.swift "$archive" -o "$out/EngineSmoke"
"$out/EngineSmoke"
