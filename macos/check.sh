#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
unset SELO_NATIVE_BUILT
python3 -B -m unittest discover -s macos/Tests -p 'test_*.py'
for script in macos/*.sh; do bash -n "$script"; done
swiftc -frontend -parse -D SPARKLE macos/*.swift macos/App/*.swift

case "$(uname -s):${1:-}" in
    Linux:)
        cargo fmt --check
        cargo clippy --locked --workspace --all-targets -- -D warnings
        cargo test --locked --workspace
        cargo build --locked -p selo
        python3 tests/cli.py "${CARGO_TARGET_DIR:-target}/debug/selo"
        macos/test.sh
        echo "Engine and Swift checks passed. AppKit and screenshots require macOS."
        exit 0 ;;
    Darwin:|Darwin:--launch) ;;
    *) echo 'Usage: macos/check.sh [--launch (macOS only)]' >&2; exit 2 ;;
esac

cargo test --locked -p selo-engine
macos/build.sh
swiftc macos/XPC.swift macos/Tests/CheckHandshake.swift -o macos/build/CheckHandshake
codesign -fs - -i io.github.fariszr.Selo.CheckHandshake macos/build/CheckHandshake
macos/build/CheckHandshake
export SELO_NATIVE_BUILT=1
macos/test.sh

# Launch only in a disposable account. Selo normally opens the user's paired devices.
if [[ ${1:-} = --launch ]]; then
    log=macos/build/launch.log
    macos/build/Selo.app/Contents/MacOS/Selo > "$log" 2>&1 &
    pid=$!
    trap 'kill "$pid" 2>/dev/null || true' EXIT
    for attempt in {1..20}; do
        grep -q 'Selo engine ready' "$log" && break
        kill -0 "$pid" 2>/dev/null || break
        sleep 1
    done
    if ! grep -q 'Selo engine ready' "$log"; then
        echo "Selo failed to start. See $log." >&2
        exit 1
    fi
    cli=macos/build/Selo.app/Contents/Helpers/selo
    "$cli" devices --json | python3 -c 'import sys,json; assert isinstance(json.load(sys.stdin),list)'
    "$cli" transfers --json | python3 -c 'import sys,json; assert isinstance(json.load(sys.stdin),list)'
    kill "$pid"
    wait "$pid" || true
    trap - EXIT
    # Fail if this command needs to relaunch the GUI to reach the agent.
    SELO_NO_LAUNCH=1 "$cli" devices --json
fi

macos/screenshots.sh
echo "App and screenshots saved in macos/build."
