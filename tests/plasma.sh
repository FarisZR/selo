#!/bin/bash
# Run under a private X server and bus so no real clipboard or peers are used.
set -euo pipefail
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export HOME="$root" XDG_CONFIG_HOME="$root/config" XDG_DATA_HOME="$root/data"
export XDG_CACHE_HOME="$root/cache" XDG_RUNTIME_DIR="$root/run" XDG_STATE_HOME="$root/state"
export SELO_RELAY=https://127.0.0.1:1 QT_QPA_PLATFORM=xcb QT_QUICK_BACKEND=software
unset WAYLAND_DISPLAY SESSION_MANAGER
mkdir -pm700 "$XDG_RUNTIME_DIR" "$XDG_DATA_HOME/plasma/plasmoids"
ln -s "$PWD/linux/plasma" "$XDG_DATA_HOME/plasma/plasmoids/io.github.fariszr.Selo"
xvfb-run -a dbus-run-session -- bash -euo pipefail -s "$1" <<'SESSION'
app=io.github.fariszr.Selo
"$1" daemon &
daemon=$!
trap 'kill "$daemon" ${widget:-} ${monitor:-} 2>/dev/null || true' EXIT
gdbus wait --session --timeout 15 "$app"
dbus-monitor --session "type='method_call',interface='${app}1',member='PushClipboard'" > "$HOME/calls" &
monitor=$!
plasmawindowed "$app" &
widget=$!
gdbus wait --session --timeout 15 org.kde.klipper

copy() {
    printf '%s' "$1" | xclip -selection clipboard
    sleep .3
}
copy 'No recipients'
# A private second daemon supplies a genuine clipboard declaration.
python3 -B - "$1" <<'PYTHON'
from pathlib import Path
import subprocess
import sys
import tempfile

sys.path.insert(0, "tests")
import cli

cli.BINARY = Path(sys.argv[1]).resolve()
with tempfile.TemporaryDirectory() as root:
    with cli.device(Path(root), "Phone") as (_, env):
        with cli.process(cli.BINARY, "pair", env=env) as invite:
            subprocess.run([cli.BINARY, "pair", cli.link(invite)], check=True, timeout=30)
            assert invite.wait(timeout=30) == 0
PYTHON
copy 'selo://pair/test'
copy 'selo://receive/test'
copy 'From Plasma'
"$1" config --clipboard off
copy 'Private'
"$1" config --clipboard on
copy 'Shared again'
grep -q 'string "From Plasma"' "$HOME/calls"
grep -q 'string "Shared again"' "$HOME/calls"
test "$(grep -c 'member=PushClipboard' "$HOME/calls")" = 2
SESSION
