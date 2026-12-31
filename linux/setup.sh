#!/bin/sh
# Shared installer for Linux and macOS.
set -eu

fail() {
    echo "$*" >&2
    exit 1
}

find_brew() {
    if command -v brew; then return; fi
    for dir in /opt/homebrew/bin /usr/local/bin /home/linuxbrew/.linuxbrew/bin "$HOME/.linuxbrew/bin"; do
        if [ -x "$dir/brew" ]; then
            echo "$dir/brew"
            return
        fi
    done
    return 1
}

prepare_brew() {
    if [ -z "$brew_path" ]; then
        echo "Homebrew is a package manager that installs and updates Selo."
        printf 'Install Homebrew from https://brew.sh now? [y/N] ' >&2
        if ! read -r answer </dev/tty; then fail "Install Homebrew from https://brew.sh and try again."; fi
        case "$answer" in
            y|Y|yes|Yes|YES) ;;
            *) fail "Stopped without installing Homebrew." ;;
        esac
        curl -fsSL --retry 3 https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh -o homebrew.sh
        /bin/bash homebrew.sh </dev/tty
        brew_path=$(find_brew) || fail "Follow Homebrew's PATH instructions and run this command again."
    fi
    if ! command -v brew >/dev/null; then
        export PATH="${brew_path%/*}:$PATH"
        echo "Add ${brew_path%/*} to your PATH to use Homebrew in new terminals."
    fi
    brew tap fariszr/tap
    brew trust --cask fariszr/tap/selo
}

install_brew() {
    if "$brewed"; then
        brew update
        brew upgrade --cask --greedy fariszr/tap/selo
    else
        brew install --cask fariszr/tap/selo
    fi
}

mac_cli() {
    if ! "$brewed"; then
        for app in /Applications/Selo.app "$HOME/Applications/Selo.app"; do
            cli="$app/Contents/Helpers/selo"
            if [ -x "$cli" ]; then
                mkdir -p "$HOME/.local/bin"
                if [ ! "$bin" -ef "$cli" ]; then
                    [ ! -e "$bin" ] && [ ! -L "$bin" ] || fail "Check the existing command at $bin."
                    ln -s "$cli" "$bin"
                fi
                echo "Linked $bin to Selo.app. Include ~/.local/bin in your PATH."
                return
            fi
        done
    fi
    echo "Using Homebrew for the CLI. This includes Selo.app because it runs the background agent."
    prepare_brew
    install_brew
}

linux_manager() {
    if "$brewed"; then
        echo "Using Homebrew on Linux because it already manages your Selo CLI."
        manager=brew
        return
    fi
    existing=$(command -v selo || true)
    manager=external
    if [ -L "$bin" ]; then return; fi
    case "$existing" in
        ""|"$bin"|/usr/bin/selo) ;;
        *) return ;;
    esac
    ID= ID_LIKE=
    if [ -r /etc/os-release ]; then . /etc/os-release; fi
    manager=brew
    if [ ! -e /run/ostree-booted ]; then
        case " $ID $ID_LIKE " in
            *" debian "*|*" ubuntu "*) if command -v apt-get >/dev/null; then manager=apt; fi ;;
            *" fedora "*|*" rhel "*|*" centos "*) if command -v dnf >/dev/null; then manager=dnf; fi ;;
        esac
    fi
    if [ "$manager" = brew ]; then
        if [ -x /usr/bin/selo ]; then
            manager=external
        else
            echo "Using Homebrew on Linux because Selo has no supported APT or DNF repository for this system."
        fi
    fi
}

install_package() {
    repo=https://packages.getselo.app
    if [ "$manager" = apt ]; then
        key=/etc/apt/keyrings/selo.asc
    else
        key=/etc/pki/rpm-gpg/selo.asc
    fi
    libc=$(getconf GNU_LIBC_VERSION || true)
    if ! printf '%s\n' 'glibc 2.34' "$libc" | sort -VC; then
        fail "Selo packages require glibc 2.34 or later. Update your distribution first."
    fi
    command -v sudo >/dev/null || fail "Install sudo to add the Selo repository."
    echo "Using sudo to add the Selo repository and install the package with $manager."
    hash=b16f432e4e5f8661bfd1b9a84be3e11bf233fcb0623b825050123cc4a8aa4634
    set -- selo
    if "$desktop" && ! command -v flatpak >/dev/null; then
        echo "Installing Flatpak for the desktop app."
        set -- selo flatpak
    fi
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
        sudo apt-get install -y "$@"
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
        sudo dnf install --refresh -y "$@"
    fi
}

# Older installers left the executable path unquoted.
legacy_command() {
    grep -Fxq -e "$2=\"$bin\" $3" -e "$2=$bin $3" "$1"
}

check_legacy() {
    legacy=false
    if "$brewed"; then return; fi
    unit="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user/selo.service"
    dbus="${XDG_DATA_HOME:-$HOME/.local/share}/dbus-1/services/io.github.fariszr.Selo"
    if [ -e "$unit" ] || [ -e "$bin" ]; then
        legacy_command "$unit" ExecStart daemon || fail "Check the custom installation at $bin and $unit."
        legacy=true
    fi
    if [ -e "$dbus.service" ]; then
        legacy_command "$dbus.service" Exec daemon || fail "Check the custom service in $dbus.service."
        legacy=true
    fi
    if [ -e "$dbus.Control.service" ]; then
        legacy_command "$dbus.Control.service" Exec "service control" || fail "Check the custom service in $dbus.Control.service."
        legacy=true
    fi
}

migrate_cli() {
    if ! "$legacy"; then return; fi
    mkdir -p "$HOME/.local"
    backup=$(mktemp -d "$HOME/.local/selo-backup.XXXXXXXX")
    echo "Saving the old installation in $backup"
    enabled=false
    if [ -f "$unit" ] && systemctl --user is-enabled --quiet selo.service; then
        enabled=true
        systemctl --user disable selo.service
    fi
    for file in "$unit" "$dbus.service" "$dbus.Control.service" "$bin"; do
        if [ -f "$file" ]; then mv "$file" "$backup/"; fi
    done
}

cleanup() {
    rm -rf -- "$tmp"
    # Restore a partial migration if a move or the cask install failed.
    if [ -n "$backup" ]; then
        for file in "$unit" "$dbus.service" "$dbus.Control.service" "$bin"; do
            if [ -f "$backup/${file##*/}" ]; then mv "$backup/${file##*/}" "$file"; fi
        done
        systemctl --user daemon-reload
        if "$enabled"; then systemctl --user enable selo.service; fi
    fi
}

linux_cli() {
    linux_manager
    if [ "$manager" = external ]; then
        echo "Keeping ${existing:-$bin}. Use its package manager to update or reinstall the service."
        return
    fi
    systemctl --user show-environment >/dev/null || fail "Sign in to a session with systemd user services."
    check_legacy
    if [ "$manager" = brew ]; then
        if "$desktop" && ! command -v flatpak >/dev/null; then
            fail "Install Flatpak first. See https://flatpak.org/setup/"
        fi
        prepare_brew
        # The cask needs the same paths as the old user service files.
        migrate_cli
        install_brew
        backup=
        echo "Homebrew manages the Linux CLI. Update it with 'brew update && brew upgrade --cask selo'."
    else
        install_package
        test -x /usr/bin/selo || fail "The package did not install /usr/bin/selo."
        migrate_cli
        backup=
        /usr/bin/selo service setup
        /usr/bin/selo service status
        echo "Use $manager to update the service. Run 'selo service setup' after upgrading to restart it."
    fi
}

install_app() {
    if flatpak info --user io.github.fariszr.Selo >/dev/null 2>&1; then
        flatpak update --user --noninteractive -y io.github.fariszr.Selo
    elif flatpak info --system io.github.fariszr.Selo >/dev/null 2>&1; then
        flatpak update --system --noninteractive -y io.github.fariszr.Selo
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
    [ "$#" -le 1 ] || fail "Usage: setup.sh [--cli]"
    case "${1:-}" in
        --cli) desktop=false ;;
        '') desktop=true ;;
        *) fail "Usage: setup.sh [--cli]" ;;
    esac
    os=$(uname -s)
    case "$os" in
        Linux|Darwin) ;;
        *) fail "This installer supports Linux and macOS." ;;
    esac
    [ "$(id -u)" != 0 ] || fail "Run this installer as your own user without sudo."
    case "$(uname -m)" in
        x86_64|aarch64|arm64) ;;
        *) fail "Selo requires x86-64 or ARM64." ;;
    esac
    if [ "$os" = Darwin ] && "$desktop"; then
        dmg=https://github.com/FarisZR/selo/releases/latest/download/Selo-macOS.dmg
        echo "Open the downloaded DMG and drag Selo to Applications."
        open "$dmg" || fail "Download the DMG from $dmg"
        return
    fi

    tmp=$(mktemp -d)
    backup=
    trap cleanup EXIT
    cd "$tmp"
    bin="$HOME/.local/bin/selo"
    brew_path=$(find_brew || true)
    brewed=false
    if [ -n "$brew_path" ] && "$brew_path" list --cask -1 | grep -Exq 'selo(-cli)?'; then brewed=true; fi
    if [ "$os" = Darwin ]; then
        mac_cli
        return
    fi

    linux_cli
    if "$desktop"; then
        command -v flatpak >/dev/null || fail "Install Flatpak first. See https://flatpak.org/setup/"
        install_app
    fi
}

# Wait for the complete script when piped from curl.
main "$@"
