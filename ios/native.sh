#!/usr/bin/env bash
# Run before generating the project. The simulator and device use distinct archives.
set -euo pipefail
cd "$(dirname "$0")/.."
out=ios/Generated
case ${1:-simulator} in
  simulator)
    sdk=iphonesimulator
    case $(uname -m) in
      arm64) target=aarch64-apple-ios-sim ;;
      x86_64) target=x86_64-apple-ios ;;
    esac ;;
  device) sdk=iphoneos; target=aarch64-apple-ios ;;
  host) sdk=host; out=ios/build/Host ;;
  *) echo "Usage: ios/native.sh [simulator|device|host] [debug|release]" >&2; exit 2 ;;
esac
profile=${2:-debug}
flags=(--locked)
# UniFFI reads its metadata symbols from the device archive before Xcode links it.
if [[ $profile = release ]]; then
  # Keep the Rust line tables in the archive until Xcode builds the app dSYM.
  flags+=(--release --config 'profile.release.strip="none"' --config 'profile.release.debug="line-tables-only"'
          --config 'profile.release.split-debuginfo="off"')
fi
build=${CARGO_TARGET_DIR:-target}
if [[ $sdk != host ]]; then
  export IPHONEOS_DEPLOYMENT_TARGET=26.0
  flags+=(--target "$target")
  build="$build/$target"
fi
mkdir -p "$out/$sdk"
cargo rustc -p selo-ffi --lib --crate-type staticlib "${flags[@]}"
archive="$build/$profile/libselo_ffi.a"
cp "$archive" "$out/$sdk/"
cargo run --locked -p selo-ffi --features bindgen --bin uniffi-bindgen -- \
  generate --library "$archive" --language swift --no-format --out-dir "$out"
mv "$out/SeloFFI.modulemap" "$out/module.modulemap"
