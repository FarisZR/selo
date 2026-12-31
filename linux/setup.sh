#!/bin/sh
# Install the CLI through the system package manager and the app for this user.
set -eu

fail() {
    echo "$*" >&2
    exit 1
}

install_package() {
    repo=https://packages.getselo.app
    if command -v apt-get >/dev/null; then
        manager=apt
        key=/etc/apt/keyrings/selo.asc
    elif command -v dnf >/dev/null; then
        manager=dnf
        key=/etc/pki/rpm-gpg/selo.asc
    else
        fail "Selo needs APT or DNF. For Homebrew see https://github.com/FarisZR/selo/blob/main/linux/README.md"
    fi
    command -v sudo >/dev/null || fail "Install sudo to add the Selo repository."
    echo "Using sudo to add the Selo repository and install the package with $manager."
    hash=b16f432e4e5f8661bfd1b9a84be3e11bf233fcb0623b825050123cc4a8aa4634
    if [ -f "$key" ]; then
        printf '%s  %s\n' "$hash" "$key" | sha256sum --check --status - || fail "Unexpected signing key in $key."
    else
        curl -fsSL --retry 3 "$repo/selo.asc" -o selo.asc
        echo "$hash  selo.asc" | sha256sum --check --status - || fail "Invalid Selo signing key."
        sudo install -Dm644 selo.asc "$key"
    fi
    if [ "$manager" = apt ]; then
        echo "deb [signed-by=$key] $repo/apt ./" > selo.list
        sudo install -m644 selo.list /etc/apt/sources.list.d/selo.list
        sudo apt-get update
        sudo apt-get install -y selo
    else
        cat > selo.repo <<REPO
[selo]
name=Selo
baseurl=$repo/rpm
gpgkey=file://$key
gpgcheck=1
repo_gpgcheck=1
includepkgs=selo
metadata_expire=1h
REPO
        sudo install -m644 selo.repo /etc/yum.repos.d/selo.repo
        sudo dnf install --refresh -y selo
    fi
}

migrate_cli() {
    # Old user units take precedence over the new system package.
    backup=$(mktemp -d "$HOME/.local/selo-backup.XXXXXXXX")
    echo "Saving the old installation in $backup"
    systemctl --user disable selo.service
    for file in "$unit" "$dbus.service" "$dbus.Control.service" "$bin"; do
        if [ -f "$file" ]; then mv "$file" "$backup/"; fi
    done
}

install_app() {
    if flatpak info --user io.github.fariszr.Selo >/dev/null 2>&1; then
        flatpak update --user --noninteractive -y io.github.fariszr.Selo
    else
        for file in SHA256SUMS selo.flatpakref; do
            curl -fsSL --retry 3 "https://github.com/FarisZR/selo/releases/latest/download/$file" -o "$file"
        done
        awk '$2 == "selo.flatpakref" {print $1 "  selo.flatpakref"}' SHA256SUMS | sha256sum --check -
        flatpak install --user --noninteractive -y --from ./selo.flatpakref
    fi
    echo "Open Selo from your applications menu."
}

main() {
    case "${1:-}" in
        --cli) desktop=false ;;
        '') desktop=true ;;
        *) fail "Usage: setup.sh [--cli]" ;;
    esac
    [ "$(uname -s)" = Linux ] || fail "This installer is for Linux."
    [ "$(id -u)" != 0 ] || fail "Run this installer as your own user without sudo."
    case "$(uname -m)" in
        x86_64|aarch64|arm64) ;;
        *) fail "Selo requires x86-64 or ARM64 Linux." ;;
    esac
    if "$desktop"; then
        command -v flatpak >/dev/null || fail "Install Flatpak first. See https://flatpak.org/setup/"
    fi

    tmp=$(mktemp -d)
    trap 'rm -rf -- "$tmp"' EXIT
    cd "$tmp"
    bin="$HOME/.local/bin/selo"
    existing=$(command -v selo || true)
    if [ -L "$bin" ] || { [ -n "$existing" ] && [ "$existing" != "$bin" ] && [ "$existing" != /usr/bin/selo ]; }; then
        echo "Keeping ${existing:-$bin}. Use its package manager to update or reinstall the service."
    else
        systemctl --user show-environment >/dev/null || fail "Sign in to a session with systemd user services."
        unit="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/selo.service"
        dbus="${XDG_DATA_HOME:-$HOME/.local/share}/dbus-1/services/io.github.fariszr.Selo"
        if [ -e "$bin" ]; then
            grep -Fxq "ExecStart=\"$bin\" daemon" "$unit" || fail "Move your custom $bin before installing Selo."
            for file in "$dbus.service" "$dbus.Control.service"; do
                if [ -e "$file" ]; then
                    grep -Fq "Exec=\"$bin\" " "$file" || fail "Check the custom service in $file before installing Selo."
                fi
            done
        fi
        install_package
        test -x /usr/bin/selo || fail "The package did not install /usr/bin/selo."
        if [ -e "$bin" ]; then migrate_cli; fi
        /usr/bin/selo service setup
        /usr/bin/selo service status
        echo "Use $manager to update the service. Run 'selo service setup' after upgrading to restart it."
    fi
    if "$desktop"; then install_app; fi
}

# Wait for the complete script when piped from curl.
main "$@"
