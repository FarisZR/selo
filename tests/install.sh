#!/bin/bash
# Pipe the installer into a private home with fake package managers.
set -euo pipefail

root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
export HOME="$root/test user" XDG_DATA_HOME="$root/data" XDG_CONFIG_HOME="$root/config"
export PATH="$root/bin:$HOME/.local/bin:$root/usr/bin:/usr/bin:/bin" TMPDIR="$root/tmp" release="$root/release"
mkdir -p "$root/bin" "$TMPDIR" "$release" "$root/usr/bin"
cp linux/selo.flatpakref "$release/"
(cd "$release" && sha256sum selo.flatpakref > SHA256SUMS)
cp linux/packages/selo.asc "$release/"
cat > "$release/selo" <<'EOF'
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
case "$6" in
    selo.asc) test "$4" = "https://packages.getselo.app/selo.asc" ;;
    *) test "$4" = "https://github.com/FarisZR/selo/releases/latest/download/$6" ;;
esac
cp "$release/$6" "$6"
EOF
cat > "$root/bin/sudo" <<'EOF'
#!/bin/sh
set -eu
echo "$*" >> "$release/sudo"
case "$1" in
    install) cp "$3" "$release/installed-$3" ;;
    apt-get|dnf)
        if [ "$2" = install ]; then
            test -z "${FAIL_PACKAGE:-}"
            cp "$release/selo" "$release/../usr/bin/selo"
        fi ;;
    *) exit 1 ;;
esac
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
chmod +x "$root/bin/"* "$release/selo"
ln -s /bin/true "$root/bin/systemctl"
ln -s /bin/true "$root/bin/apt-get"
ln -s /bin/true "$root/bin/dnf"
sed "s|/usr/bin/selo|$root/usr/bin/selo|g; s|/etc/|$root/etc/|g" linux/setup.sh > "$root/setup"
bin=$HOME/.local/bin/selo
unit=$XDG_CONFIG_HOME/systemd/user/selo.service
dbus=$XDG_DATA_HOME/dbus-1/services/io.github.fariszr.Selo

if ARCH=i686 bash < "$root/setup" 2>/dev/null; then exit 1; fi
if MOCK_UID=0 bash -s -- --cli < "$root/setup" 2>/dev/null; then exit 1; fi
test ! -f "$release/sudo"

# A modified key must fail before any privileged operation.
echo damaged >> "$release/selo.asc"
if bash < "$root/setup" >/dev/null 2>&1; then exit 1; fi
test ! -f "$release/sudo"
cp linux/packages/selo.asc "$release/"

mkdir -p "$root/etc/apt/keyrings"
echo damaged > "$root/etc/apt/keyrings/selo.asc"
if bash < "$root/setup" >/dev/null 2>&1; then exit 1; fi
test ! -f "$release/sudo"
rm "$root/etc/apt/keyrings/selo.asc"

# Reproduce the old user installation with spaces in the home path.
linux/install.sh --cli --binary "$release/selo"
grep -Fxq "ExecStart=\"$bin\" daemon" "$unit"
grep -Fxq "Exec=\"$bin\" daemon" "$dbus.service"
grep -Fxq "Exec=\"$bin\" service control" "$dbus.Control.service"
grep -Fxq 'service setup --quiet' "$release/commands"
if FAIL_PACKAGE=1 bash < "$root/setup"; then exit 1; fi
test -x "$bin"
test -f "$unit"
test ! -f "$release/installed"

bash < "$root/setup"
grep -Fq "signed-by=$root/etc/apt/keyrings/selo.asc" "$release/installed-selo.list"
grep -Fxq 'apt-get install -y selo' "$release/sudo"
test ! -e "$bin"
test ! -e "$unit"
test ! -e "$dbus.service"
test ! -e "$dbus.Control.service"
cmp "$HOME"/.local/selo-backup.*/selo "$release/selo"
grep -Fxq 'service setup' "$release/commands"
test -f "$release/installed"
cp "$release/installed-selo.asc" "$root/etc/apt/keyrings/selo.asc"
bash < "$root/setup"
test -f "$release/updated"

rm "$release/installed" "$release/updated"
echo damaged >> "$release/selo.flatpakref"
if bash < "$root/setup" >/dev/null 2>&1; then exit 1; fi
test ! -f "$release/installed"

# Exercise DNF even on an APT host.
sed 's/command -v apt-get/false/' "$root/setup" > "$root/dnf-setup"
ARCH=aarch64 bash -s -- --cli < "$root/dnf-setup"
grep -Fxq 'gpgcheck=1' "$release/installed-selo.repo"
grep -Fxq 'repo_gpgcheck=1' "$release/installed-selo.repo"
grep -Fxq 'dnf install --refresh -y selo' "$release/sudo"
test ! -f "$release/installed"
test -z "$(ls -A "$TMPDIR")"

# A CLI installed by another manager owns its service files.
rm "$release/sudo"
ln -s /bin/false "$root/bin/selo"
echo managed > "$unit"
bash -s -- --cli < "$root/setup"
grep -Fxq managed "$unit"
test ! -f "$release/sudo"

rm "$root/bin/selo"
linux/install.sh --cli --binary "$release/selo"
linux/install.sh --cli --uninstall
test ! -e "$bin"
test ! -e "$unit"
