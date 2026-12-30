#!/bin/bash
# Run the curl installer from stdin with a private home, release and service.
set -euo pipefail

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export HOME="$root/test user" XDG_DATA_HOME="$root/data" XDG_CONFIG_HOME="$root/config"
export PATH="$root/bin:$HOME/.local/bin:/usr/bin:/bin" TMPDIR="$root/tmp" release="$root/release"
mkdir -p "$root/bin" "$TMPDIR" "$release" "$root/stage/data"
cp linux/data/*.service "$root/stage/data/"
cp linux/selo.flatpakref "$release/"
cat > "$root/stage/selo" <<'EOF'
#!/bin/sh
echo "$*" >> "$release/commands"
EOF
cat > "$root/bin/uname" <<'EOF'
#!/bin/sh
case "$1" in
    -s) echo Linux ;;
    -m) echo "${ARCH:-x86_64}" ;;
esac
EOF
cat > "$root/bin/curl" <<'EOF'
#!/bin/sh
set -eu
test "$4" = "https://github.com/FarisZR/selo/releases/latest/download/$6"
cp "$release/$6" "$6"
EOF
cat > "$root/bin/flatpak" <<'EOF'
#!/bin/sh
set -eu
test "$2" = --user
case "$1" in
    info) test -f "$release/installed" ;;
    install) cmp "$release/selo.flatpakref" "$6"; touch "$release/installed" ;;
    update) test "$5" = io.github.fariszr.Selo; touch "$release/updated" ;;
    *) exit 1 ;;
esac
EOF
cat > "$root/bin/id" <<'EOF'
#!/bin/sh
echo "${MOCK_UID:-1000}"
EOF
chmod +x "$root/bin/"* "$root/stage/selo"
ln -s /bin/true "$root/bin/systemctl"

for arch in x86_64 arm64; do
    tar -C "$root/stage" -czf "$release/selo-cli-linux-$arch.tar.gz" .
done
(cd "$release" && sha256sum selo-*.tar.gz selo.flatpakref > SHA256SUMS)
bin=$HOME/.local/bin/selo
unit=$XDG_CONFIG_HOME/systemd/user/selo.service
dbus=$XDG_DATA_HOME/dbus-1/services/io.github.fariszr.Selo

bash < linux/setup.sh
test -x "$bin"
test -f "$release/installed"
grep -Fxq "ExecStart=\"$bin\" daemon" "$unit"
grep -Fxq "Exec=\"$bin\" daemon" "$dbus.service"
grep -Fxq "Exec=\"$bin\" service control" "$dbus.Control.service"
grep -Fxq 'service setup' "$release/commands"
bash < linux/setup.sh
test -f "$release/updated"

# Neither a bad CLI nor a missing Flatpak checksum should touch an installation.
rm "$release/installed" "$release/updated" "$release/commands"
echo damaged >> "$release/selo-cli-linux-x86_64.tar.gz"
if bash < linux/setup.sh >/dev/null 2>&1; then exit 1; fi
sed -i '/selo.flatpakref/d' "$release/SHA256SUMS"
if ARCH=aarch64 bash < linux/setup.sh >/dev/null 2>&1; then exit 1; fi
if ARCH=i686 bash < linux/setup.sh 2>/dev/null; then exit 1; fi
if MOCK_UID=0 ARCH=aarch64 bash -s -- --cli < linux/setup.sh 2>/dev/null; then exit 1; fi
test ! -f "$release/commands"
test ! -f "$release/installed"

ARCH=aarch64 bash -s -- --cli < linux/setup.sh
test ! -f "$release/installed"
test -z "$(ls -A "$TMPDIR")"
linux/install.sh --cli --uninstall
test ! -e "$bin"
test ! -e "$unit"
linux/install.sh --cli --binary "$root/stage/selo"
grep -Fxq 'service setup --quiet' "$release/commands"
test -f "$unit"

# A CLI installed by a package manager owns its service files.
ln -s /bin/false "$root/bin/selo"
echo managed > "$unit"
bash -s -- --cli < linux/setup.sh
grep -Fxq managed "$unit"
