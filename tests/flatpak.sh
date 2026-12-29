#!/bin/bash
# Exercise D-Bus activation in a private session. Never touch the real user
# service or desktop extensions, even when testing on a developer's desktop.
set -euo pipefail
# The UI and daemon assertions below use English labels.
export LANGUAGE=en
app=io.github.fariszr.Selo
export FLATPAK_USER_DIR="${FLATPAK_USER_DIR:-${XDG_DATA_HOME:-$HOME/.local/share}/flatpak}"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export XDG_CONFIG_HOME="$root/config" XDG_DATA_HOME="$root/data" PATH="$root/bin:$PATH"
mkdir -p "$root/bin" "$XDG_DATA_HOME/dbus-1/services" "$XDG_CONFIG_HOME/systemd/user"
ln -s /bin/true "$root/bin/gnome-extensions"
ln -s /bin/true "$root/bin/systemctl"
desktop="$FLATPAK_USER_DIR/exports/share/applications/$app.desktop"
grep -q "Exec=.*flatpak run .* $app --pair" "$desktop"
grep -q 'x-scheme-handler/selo' "$desktop"
SELO_TEST_BINARY=$(realpath "$1")
export SELO_TEST_BINARY
export SELO_RELAY=https://127.0.0.1:1

# Open the Flatpak before the host CLI is installed, then start the service
# while the setup window is still open.
dbus-run-session -- bash -euo pipefail <<'SESSION'
app=io.github.fariszr.Selo
flatpak run --user --env=LANGUAGE=en --command=gjs "$app" -m /dev/stdin < tests/flatpak-setup.js &
setup=$!
trap 'kill "$setup" 2>/dev/null || true' EXIT
gdbus wait --session --timeout 15 "$app.SetupTest"
"$SELO_TEST_BINARY" daemon &
daemon=$!
trap 'kill "$setup" "$daemon" 2>/dev/null || true' EXIT
wait "$setup"
SESSION

cp linux/data/selo.service "$XDG_CONFIG_HOME/systemd/user/"
sed "s|/usr/bin/selo|$SELO_TEST_BINARY|" "linux/data/$app.Control.service" \
    > "$XDG_DATA_HOME/dbus-1/services/$app.Control.service"
dbus-run-session -- bash -euo pipefail <<'SESSION'
app=io.github.fariszr.Selo
flatpak run --user --env=LANGUAGE=en --command=gjs "$app" -m /dev/stdin 'Start service' < tests/flatpak-setup.js
"$SELO_TEST_BINARY" service disable
flatpak run --user --env=LANGUAGE=en --command=gjs "$app" -m /dev/stdin 'Enable service' < tests/flatpak-setup.js
"$SELO_TEST_BINARY" service enable
"$SELO_TEST_BINARY" daemon &
daemon=$!
trap 'kill "$daemon" 2>/dev/null || true' EXIT
gdbus wait --session --timeout 15 "$app"
# A desktop login must enable just that desktop without opening the app.
# Make notification delivery fail so the app has to show the tip instead.
dbus-test-tool echo --name=org.freedesktop.Notifications &
notifications=$!
trap 'kill "$notifications" "$daemon" 2>/dev/null || true' EXIT
gdbus wait --session --timeout 5 org.freedesktop.Notifications
dbus-test-tool echo --name=org.kde.plasmashell &
shell=$!
trap 'kill "$shell" "$notifications" "$daemon" 2>/dev/null || true' EXIT
for i in {1..60}; do
    if test -e "$XDG_CONFIG_HOME/selo/kde-setup-notice"; then break; fi
    sleep .2
done
test -e "$XDG_CONFIG_HOME/selo/kde-setup-notice"
test -f "$XDG_DATA_HOME/plasma/plasmoids/$app/contents/ui/main.qml"
test -x "$XDG_DATA_HOME/kio/servicemenus/$app.desktop"
test ! -e "$XDG_DATA_HOME/gnome-shell/extensions/selo@fariszr.github.io"
kill "$shell" "$notifications"
trap 'kill "$daemon" 2>/dev/null || true' EXIT
flatpak run --user --env=LANGUAGE=en --env=XDG_CURRENT_DESKTOP=KDE --command=gjs "$app" -m /dev/stdin KDE < tests/flatpak-setup.js
flatpak run --user --env=LANGUAGE=en --command=gjs "$app" -m /dev/stdin < tests/flatpak.js
"$SELO_TEST_BINARY" config | grep 'Selo integration test'
test -f "$XDG_DATA_HOME/gnome-shell/extensions/selo@fariszr.github.io/extension.js"
test -f "$XDG_DATA_HOME/nautilus-python/extensions/selo-nautilus.py"
test -f "$XDG_DATA_HOME/plasma/plasmoids/$app/contents/ui/main.qml"
test -x "$XDG_DATA_HOME/kio/servicemenus/$app.desktop"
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
