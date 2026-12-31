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
    -s) echo "${OS:-Linux}" ;;
    -m) echo "${ARCH:-x86_64}" ;;
esac
EOF
cat > "$root/bin/curl" <<'EOF'
#!/bin/sh
set -eu
case "$6" in
    homebrew.sh) test "$4" = https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh ;;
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
            if [ "$*" = "apt-get install -y selo flatpak" ]; then
                cp "$release/flatpak" "$release/../bin/flatpak"
            fi
        fi ;;
    *) exit 1 ;;
esac
EOF
cat > "$root/bin/flatpak" <<'EOF'
#!/bin/sh
set -eu
if [ "$2" = --system ]; then
    test -f "$release/system-install"
    if [ "$1" = update ]; then touch "$release/system-update"; fi
    exit 0
fi
test "$2" = --user
case "$1" in
    info) test -f "$release/installed" ;;
    install) cmp "$release/selo.flatpakref" "$6"; touch "$release/installed" ;;
    update) test "$5" = io.github.fariszr.Selo; touch "$release/updated" ;;
    *) exit 1 ;;
esac
EOF
cat > "$root/bin/brew" <<'EOF'
#!/bin/sh
set -eu
echo "$*" >> "$release/brew"
case "$1" in
    list) test "$*" = "list --cask -1"; echo "${CASK:-other}" ;;
    tap|trust) ;;
    update|upgrade|install) test "$1" != "${FAIL_BREW:-}" ;;
    *) exit 1 ;;
esac
EOF
cat > "$root/bin/open" <<'EOF'
#!/bin/sh
echo "$*" > "$release/open"
EOF
cat > "$root/bin/mv" <<'EOF'
#!/bin/sh
if [ "$1" = "${FAIL_MOVE:-}" ]; then exit 73; fi
exec /bin/mv "$@"
EOF
cat > "$root/bin/systemctl" <<'EOF'
#!/bin/sh
echo "$*" >> "$release/systemctl"
EOF
cat > "$root/bin/getconf" <<'EOF'
#!/bin/sh
echo "glibc ${GLIBC:-2.34}"
EOF
cat > "$root/bin/id" <<'EOF'
#!/bin/sh
echo "${MOCK_UID:-1000}"
EOF
chmod +x "$root/bin/"* "$release/selo"
ln -s /bin/true "$root/bin/apt-get"
ln -s /bin/true "$root/bin/dnf"
mkdir -p "$root/etc"
echo ID=ubuntu > "$root/etc/os-release"
sed "s|/usr/bin/selo|$root/usr/bin/selo|g; s|/etc/|$root/etc/|g;
     s|/opt/homebrew/bin|$root/opt/homebrew/bin|g; s|/usr/local/bin|$root/usr/local/bin|g;
     s|/home/linuxbrew/|$root/home/linuxbrew/|g; s|/run/ostree-booted|$root/ostree|g;
     s|in /Applications/|in $root/Applications/|g; s|/dev/tty|$root/tty|g" linux/setup.sh > "$root/setup"
bin=$HOME/.local/bin/selo
unit=$XDG_CONFIG_HOME/systemd/user/selo.service
dbus=$XDG_DATA_HOME/dbus-1/services/io.github.fariszr.Selo

if GLIBC=2.31 bash < "$root/setup" >/dev/null 2>&1; then exit 1; fi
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

# A failed move restores both the old unit and its enablement before retry.
if FAIL_MOVE="$dbus.service" bash < "$root/setup"; then exit 1; fi
test -x "$bin"
grep -Fxq "ExecStart=\"$bin\" daemon" "$unit"
grep -Fxq -- '--user enable selo.service' "$release/systemctl"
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

# Earlier installers wrote unquoted paths. Only migrate the original commands.
linux/install.sh --cli --binary "$release/selo"
sed -i 's/"//g' "$unit" "$dbus.service" "$dbus.Control.service"
echo "Exec=$bin service control --custom" > "$dbus.Control.service"
rm "$release/sudo"
if bash -s -- --cli < "$root/setup" >/dev/null 2>&1; then exit 1; fi
test ! -f "$release/sudo"
grep -Fxq "Exec=$bin service control --custom" "$dbus.Control.service"
echo "Exec=$bin service control" > "$dbus.Control.service"
bash -s -- --cli < "$root/setup"
test ! -e "$bin"
test ! -e "$unit"
test ! -e "$dbus.service"
test ! -e "$dbus.Control.service"
grep -Fxq "ExecStart=$bin daemon" "$HOME"/.local/selo-backup.*/selo.service

# A missing binary can still leave user units shadowing the package.
linux/install.sh --cli --binary "$release/selo"
rm "$bin"
bash -s -- --cli < "$root/setup"
test ! -e "$unit"
test ! -e "$dbus.service"
test ! -e "$dbus.Control.service"
echo custom > "$unit"
rm "$release/sudo"
if bash -s -- --cli < "$root/setup" >/dev/null 2>&1; then exit 1; fi
test ! -f "$release/sudo"
grep -Fxq custom "$unit"
rm "$unit"

# Simulate a system without Flatpak, regardless of the host's PATH.
mv "$root/bin/flatpak" "$release/flatpak"
sed "s|command -v flatpak|test -x $root/bin/flatpak|g" "$root/setup" > "$root/no-flatpak"
bash < "$root/no-flatpak"
grep -Fxq 'apt-get install -y selo flatpak' "$release/sudo"

rm "$release/installed" "$release/updated"
touch "$release/system-install"
bash < "$root/setup"
test -f "$release/system-update"
test ! -f "$release/installed"
rm "$release/system-install"
echo damaged >> "$release/selo.flatpakref"
if bash < "$root/setup" >/dev/null 2>&1; then exit 1; fi
test ! -f "$release/installed"

# Detect derivatives by family even when both managers and Homebrew are available.
printf 'ID=rocky\nID_LIKE="rhel centos fedora"\n' > "$root/etc/os-release"
ARCH=aarch64 bash -s -- --cli < "$root/setup"
if grep -Eq '^(install|upgrade|tap) ' "$release/brew"; then exit 1; fi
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

# An existing cask stays on Homebrew, even on a distro with a native repo.
rm "$root/usr/bin/selo"
ln -s /bin/false "$root/bin/selo"
CASK=selo bash -s -- --cli < "$root/setup" > "$release/output"
grep -Fq 'Using Homebrew on Linux because it already manages' "$release/output"
grep -Fq 'brew update && brew upgrade --cask selo' "$release/output"
grep -Fxq 'upgrade --cask --greedy fariszr/tap/selo' "$release/brew"
test ! -f "$release/sudo"
test ! -f "$release/installed"
if CASK=selo FAIL_BREW=update bash -s -- --cli < "$root/setup"; then exit 1; fi
test ! -f "$release/sudo"
rm "$root/bin/selo" "$release/brew"

# Another distribution's native package must stay with its manager.
echo ID=arch > "$root/etc/os-release"
cp "$release/selo" "$root/usr/bin/selo"
bash -s -- --cli < "$root/setup" > "$release/output"
grep -Fq "Keeping $root/usr/bin/selo" "$release/output"
rm "$root/usr/bin/selo"

# Homebrew fallback restores a legacy installation if the cask fails.
linux/install.sh --cli --binary "$release/selo"
if FAIL_BREW=install bash -s -- --cli < "$root/setup" 2>/dev/null; then exit 1; fi
test -x "$bin"
grep -Fxq "ExecStart=\"$bin\" daemon" "$unit"
test -f "$dbus.service"
test -f "$dbus.Control.service"
cp linux/selo.flatpakref "$release/"
bash < "$root/setup" > "$release/output"
grep -Fq 'Using Homebrew on Linux because Selo has no supported APT or DNF' "$release/output"
grep -Fq 'brew update && brew upgrade --cask selo' "$release/output"
grep -Fxq 'trust --cask fariszr/tap/selo' "$release/brew"
grep -Fxq 'install --cask fariszr/tap/selo' "$release/brew"
test ! -e "$bin"
test -f "$release/installed"
test ! -f "$release/sudo"

# No Homebrew bootstrap without an explicit yes, even through a pipe.
mv "$root/bin/brew" "$release/mock-brew"
echo n > "$root/tty"
if bash -s -- --cli < "$root/setup" >/dev/null 2>&1; then exit 1; fi
cat > "$release/homebrew.sh" <<'EOF'
set -eu
mkdir -p "$HOME/.linuxbrew/bin"
cp "$release/mock-brew" "$HOME/.linuxbrew/bin/brew"
EOF
echo y > "$root/tty"
bash -s -- --cli < "$root/setup"
test -x "$HOME/.linuxbrew/bin/brew"

# Mac defaults to the universal DMG even if Homebrew already has Selo.
rm "$release/installed" "$release/brew"
OS=Darwin ARCH=arm64 CASK=selo bash < "$root/setup"
grep -Fxq 'https://github.com/FarisZR/selo/releases/latest/download/Selo-macOS.dmg' "$release/open"
test ! -f "$release/brew"
rm "$release/open"
OS=Darwin bash -s -- --cli < "$root/setup"
grep -Fxq 'install --cask fariszr/tap/selo' "$release/brew"
rm "$release/brew"
cli="$root/Applications/Selo.app/Contents/Helpers/selo"
mkdir -p "$(dirname "$cli")"
cp "$release/selo" "$cli"
OS=Darwin bash -s -- --cli < "$root/setup"
OS=Darwin bash -s -- --cli < "$root/setup"
test "$bin" -ef "$cli"
if grep -Eq '^(install|upgrade|tap) ' "$release/brew"; then exit 1; fi
test ! -f "$release/open"
test ! -f "$release/installed"
test ! -f "$release/sudo"
test -z "$(ls -A "$TMPDIR")"
