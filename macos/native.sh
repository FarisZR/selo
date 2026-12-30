#!/usr/bin/env bash
# Linux can also run the Swift integration tests against these bindings.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${SELO_NATIVE_BUILT:-} = 1 ]]; then exit 0; fi
out=macos/build
mkdir -p "$out"
profile=${1:-debug}
flags=(--locked --features desktop-cli)
if [[ $profile = release ]]; then
    flags+=(--release --config 'profile.release.strip="none"' --config 'profile.release.debug="line-tables-only"'
            --config 'profile.release.split-debuginfo="packed"')
fi
case $(uname -s) in
    Darwin) ext=dylib ;;
    Linux) ext=so ;;
esac
cargo build -p selo-ffi --lib "${flags[@]}"
lib="libselo_ffi.$ext"
cp "${CARGO_TARGET_DIR:-target}/$profile/$lib" "$out/"
cargo run --locked -p selo-ffi --features bindgen --bin uniffi-bindgen -- \
    generate --library "$out/$lib" --language swift --no-format --out-dir "$out"
{ cat "$out/SeloFFI.modulemap"; echo; cat "$out/SeloCLIFFI.modulemap"; } > "$out/module.modulemap"
# Encode UniFFI records directly for the app and agent, without duplicating their fields.
sed -E -e 's/^public struct ([A-Za-z]+): Equatable, Hashable \{/public struct \1: Codable, Equatable, Hashable {/' \
    -e 's/^public enum (DataBody|MediaAction): Equatable, Hashable \{/public enum \1: Codable, Equatable, Hashable {/' \
    -e 's/^public enum (DeviceKind|Phase|CallPhase): Equatable, Hashable \{/public enum \1: String, Codable, Equatable, Hashable {/' \
    "$out/SeloEngine.swift" > "$out/Records.tmp"
mv "$out/Records.tmp" "$out/SeloEngine.swift"
if [[ $ext = dylib ]]; then
    install_name_tool -id "@rpath/$lib" "$out/$lib"
    codesign -fs - "$out/$lib"
fi
