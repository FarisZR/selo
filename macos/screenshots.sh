#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
macos/build.sh screenshots
out=macos/build/screenshots
mkdir -p "$out"
rm -f "$out"/{welcome,transfers,dark,pairing,once,send,settings}.png "$out/request"
macos/build/Gallery.app/Contents/MacOS/Selo &
pid=$!
capture=
stop_capture() {
    if [[ -n $capture ]]; then
        kill "$capture" 2>/dev/null || true
        wait "$capture" 2>/dev/null || true
        rm -f "$out/$name.tmp.png"
        capture=
    fi
}
trap 'stop_capture; kill "$pid" 2>/dev/null || true' EXIT
SECONDS=0
while kill -0 "$pid" 2>/dev/null; do
    if (( SECONDS > 65 )); then
        sample "$pid" 1 -file "$out/sample.txt" || true
        head -100 "$out/sample.txt" || true
        exit 1
    fi
    if [[ -n $capture ]]; then
        # Gallery may have already drawn its fallback and moved to the next window.
        if [[ -e $out/$name.png || -s $out/request ]]; then
            stop_capture
        elif ! kill -0 "$capture" 2>/dev/null; then
            if wait "$capture" && [[ -s $out/$name.tmp.png ]]; then
                mv -n "$out/$name.tmp.png" "$out/$name.png"
            fi
            rm -f "$out/$name.tmp.png"
            capture=
        fi
    fi
    if [[ -s $out/request ]]; then
        read -r number name <<< "$(cat "$out/request")"
        rm -f "$out/request"
        screencapture -x -o -l"$number" "$out/$name.tmp.png" &
        capture=$!
    fi
    sleep 0.1
done
wait "$pid"
stop_capture
trap - EXIT
for screen in welcome transfers dark pairing once send settings; do test -s "$out/$screen.png"; done
