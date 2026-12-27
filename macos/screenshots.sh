#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
macos/build.sh screenshots
out=macos/build/screenshots
mkdir -p "$out"
rm -f "$out"/{welcome,transfers,dark,pairing,once,send,settings}.png "$out/request"
macos/build/Gallery.app/Contents/MacOS/Selo &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' EXIT
SECONDS=0
while kill -0 "$pid" 2>/dev/null; do
    if (( SECONDS > 65 )); then
        sample "$pid" 1 -file "$out/sample.txt" || true
        head -100 "$out/sample.txt" || true
        exit 1
    fi
    if [[ -s $out/request ]]; then
        read -r number name <<< "$(cat "$out/request")"
        rm -f "$out/request"
        (
            if screencapture -x -o -l"$number" "$out/$name.tmp.png"; then
                mv "$out/$name.tmp.png" "$out/$name.png"
            fi
        ) &
    fi
    sleep 0.1
done
wait "$pid"
trap - EXIT
for screen in welcome transfers dark pairing once send settings; do test -s "$out/$screen.png"; done
