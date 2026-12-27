#!/usr/bin/env bash
# Run before generating the project. The simulator and device use distinct archives.
set -euo pipefail
cd "$(dirname "$0")/.."
case ${1:-simulator} in
  simulator)
    sdk=iphonesimulator
    case $(uname -m) in
      arm64) target=aarch64-apple-ios-sim ;;
      x86_64) target=x86_64-apple-ios ;;
    esac ;;
  device) sdk=iphoneos; target=aarch64-apple-ios ;;
  *) echo "Usage: ios/native.sh [simulator|device] [debug|release]" >&2; exit 2 ;;
esac
profile=${2:-debug}
flags=()
if [[ $profile = release ]]; then flags+=(--release); fi
export IPHONEOS_DEPLOYMENT_TARGET=26.0
out=ios/Generated
mkdir -p "$out/$sdk"
cargo rustc --locked -p selo-ffi --lib --crate-type staticlib --target "$target" "${flags[@]}"
archive="${CARGO_TARGET_DIR:-target}/$target/$profile/libselo_ffi.a"
cp "$archive" "$out/$sdk/"
cargo run --locked -p selo-ffi --features bindgen --bin uniffi-bindgen -- \
  generate --library "$archive" --language swift --no-format --out-dir "$out"
mv "$out/SeloFFI.modulemap" "$out/module.modulemap"
