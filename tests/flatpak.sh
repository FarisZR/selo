#!/bin/bash
# Exercise D-Bus activation in a private session. Never touch the real user
# service or GNOME extensions, even when testing on a developer's desktop.
set -euo pipefail
app=io.github.fariszr.Selo
export FLATPAK_USER_DIR="${FLATPAK_USER_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/flatpak}"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export XDG_CONFIG_HOME="$root/config" XDG_DATA_HOME="$root/data" PATH="$root/bin:$PATH"
mkdir -p "$root/bin" "$XDG_DATA_HOME/dbus-1/services" "$XDG_CONFIG_HOME/systemd/user"
ln -s /bin/true "$root/bin/gnome-extensions"
ln -s /bin/true "$root/bin/systemctl"
cp linux/data/selo.service "$XDG_CONFIG_HOME/systemd/user/"
sed "s|/usr/bin/selo|$(realpath "$1")|" "linux/data/$app.Control.service" \
    > "$XDG_DATA_HOME/dbus-1/services/$app.Control.service"

desktop="$FLATPAK_USER_DIR/exports/share/applications/$app.desktop"
grep -q "Exec=.*flatpak run .* $app --pair" "$desktop"
grep -q 'x-scheme-handler/selo' "$desktop"
SELO_TEST_BINARY=$(realpath "$1")
export SELO_TEST_BINARY
export SELO_RELAY=https://127.0.0.1:1
dbus-run-session -- bash -euo pipefail <<'SESSION'
app=io.github.fariszr.Selo
"$SELO_TEST_BINARY" daemon &
daemon=$!
trap 'kill "$daemon" 2>/dev/null || true' EXIT
gdbus wait --session --timeout 15 "$app"
flatpak run --user --command=gjs "$app" -m /dev/stdin < tests/flatpak.js
"$SELO_TEST_BINARY" config | grep 'Selo integration test'
test -f "$XDG_DATA_HOME/gnome-shell/extensions/selo@fariszr.github.io/extension.js"
test -f "$XDG_DATA_HOME/nautilus-python/extensions/selo-nautilus.py"
flatpak run --user "$app" &
pid=$!
trap 'kill "$pid" "$daemon" 2>/dev/null || true' EXIT
for i in {1..60}; do
    if xwininfo -name Selo >/dev/null 2>&1; then exit 0; fi
    sleep .2
done
echo "Selo window did not open" >&2
exit 1
SESSION
