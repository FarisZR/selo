#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
unset SELO_NATIVE_BUILT

case "$(uname -s):${1:-}" in
    Linux:)
        cargo fmt --check
        cargo clippy --locked --workspace --all-targets -- -D warnings
        cargo test --locked --workspace
        macos/test.sh
        echo "Engine and Swift checks passed. AppKit and screenshots require macOS."
        exit 0 ;;
    Darwin:|Darwin:--launch) ;;
    *) echo 'Usage: macos/check.sh [--launch (macOS only)]' >&2; exit 2 ;;
esac

cargo test --locked -p selo-engine
macos/build.sh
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
    sleep 3
    kill "$pid"
    wait "$pid" || true
    trap - EXIT
fi

macos/screenshots.sh
ditto -c -k --keepParent macos/build/Selo.app macos/build/Selo.zip
echo "App and screenshots saved in macos/build."
