#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ ${SELO_NATIVE_BUILT:-} != 1 ]]; then ios/native.sh host; fi
out=ios/build/Host
flags=(-I "$out")
if [[ $(uname -s) == Darwin ]]; then flags+=(-framework SystemConfiguration); fi
swiftc "${flags[@]}" "$out/SeloEngine.swift" locales/Strings.swift ios/Shared/{Events,Outbox,History,Session,Status}.swift \
  ios/Tests/EngineSmoke.swift "$out/host/libselo_ffi.a" -o ios/build/EngineSmoke
ios/build/EngineSmoke
