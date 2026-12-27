#!/usr/bin/env bash
# Linux can also run the Swift integration tests against these bindings.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${SELO_NATIVE_BUILT:-} = 1 ]]; then exit 0; fi
out=macos/build
mkdir -p "$out"
profile=${1:-debug}
flags=(--locked)
if [[ $profile = release ]]; then flags+=(--release --config 'profile.release.strip="debuginfo"'); fi
case $(uname -s) in
    Darwin) ext=dylib ;;
    Linux) ext=so ;;
esac
cargo build -p selo-ffi --lib "${flags[@]}"
lib="libselo_ffi.$ext"
cp "${CARGO_TARGET_DIR:-target}/$profile/$lib" "$out/"
cargo run --locked -p selo-ffi --features bindgen --bin uniffi-bindgen -- \
    generate --library "$out/$lib" --language swift --no-format --out-dir "$out"
mv "$out/SeloFFI.modulemap" "$out/module.modulemap"
if [[ $ext = dylib ]]; then
    install_name_tool -id "@rpath/$lib" "$out/$lib"
    codesign -fs - "$out/$lib"
fi
