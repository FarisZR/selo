#!/bin/sh
# Install the latest release for this user. Also used by install.sh for local builds.
set -eu

fail() {
    echo "$*" >&2
    exit 1
}

install_cli() {
    dbus="${XDG_DATA_HOME:-$HOME/.local/share}/dbus-1/services"
    units="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    mkdir -p "$HOME/.local/bin" "$dbus" "$units"
    install -m 755 "$1" "$bin"

    path=$(printf '%s' "$bin" | sed 's/[&|\\]/\\&/g')
    for file in selo.service io.github.fariszr.Selo.service io.github.fariszr.Selo.Control.service; do
        case "$file" in
            selo.service) dir="$units" ;;
            *) dir="$dbus" ;;
        esac
        sed "s|/usr/bin/selo|\"$path\"|" "$2/$file" > "$dir/$file"
        chmod 644 "$dir/$file"
    done
}

download() {
    curl -fsSL --retry 3 "https://github.com/FarisZR/selo/releases/latest/download/$1" -o "$1"
}

fetch() {
    [ -f SHA256SUMS ] || download SHA256SUMS
    download "$1"
    hash=$(awk -v file="$1" '$2 == file { print $1 }' SHA256SUMS)
    printf '%s  %s\n' "$hash" "$1" | sha256sum --check -
}

main() {
    bin="$HOME/.local/bin/selo"
    case "${1:-}" in
        --binary)
            install_cli "$2" "$(dirname "$0")/data"
            "$bin" service setup --quiet || true
            return ;;
        --cli) desktop=false ;;
        '') desktop=true ;;
        *) fail "Usage: setup.sh [--cli]" ;;
    esac
    [ "$(uname -s)" = Linux ] || fail "This installer is for Linux."
    [ "$(id -u)" != 0 ] || fail "Run this installer as your own user without sudo."
    case "$(uname -m)" in
        x86_64) arch=x86_64 ;;
        aarch64|arm64) arch=arm64 ;;
        *) fail "Selo requires x86-64 or ARM64 Linux." ;;
    esac
    if "$desktop"; then
        command -v flatpak >/dev/null || fail "Install Flatpak first. See https://flatpak.org/setup/"
    fi

    archive=''
    existing=$(command -v selo || true)
    if [ -L "$bin" ] || { [ -n "$existing" ] && [ "$existing" != "$bin" ]; }; then
        echo "Keeping ${existing:-$bin}. Use its package manager to update or reinstall the service."
    else
        systemctl --user show-environment >/dev/null || fail "Sign in to a session with systemd user services."
        archive="selo-cli-linux-$arch.tar.gz"
    fi

    tmp=$(mktemp -d)
    trap 'rm -rf -- "$tmp"' EXIT
    cd "$tmp"
    if [ -n "$archive" ]; then
        fetch "$archive"
        tar -xzf "$archive"
    fi
    if "$desktop"; then
        if flatpak info --user io.github.fariszr.Selo >/dev/null 2>&1; then
            flatpak update --user --noninteractive -y io.github.fariszr.Selo
        else
            fetch selo.flatpakref
            flatpak install --user --noninteractive -y --from ./selo.flatpakref
        fi
    fi
    if [ -n "$archive" ]; then
        install_cli ./selo ./data
        "$bin" service setup
        "$bin" service status
        if ! command -v selo >/dev/null; then
            echo 'Add ~/.local/bin to your PATH to use the selo command.'
        fi
    fi
    if "$desktop"; then
        echo "Open Selo from your applications menu."
    fi
}

# Wait for the complete script when piped from curl.
main "$@"
