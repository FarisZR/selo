#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
NATIVE_DIR=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)

BIN_DIR="${HOME}/.local/bin"
DATA_HOME="${XDG_DATA_HOME:-${HOME}/.local/share}"
CONFIG_HOME="${XDG_CONFIG_HOME:-${HOME}/.config}"

EXT_UUID="selo@fariszr.github.io"
APP_ID="io.github.fariszr.Selo"

APP_DATA_DIR="${DATA_HOME}/selo-app"
DESKTOP_DST="${DATA_HOME}/applications/${APP_ID}.desktop"
METAINFO_DST="${DATA_HOME}/metainfo/${APP_ID}.metainfo.xml"
ICON_FULL_DST="${DATA_HOME}/icons/hicolor/scalable/apps/${APP_ID}.svg"
ICON_SYMB_DST="${DATA_HOME}/icons/hicolor/symbolic/apps/${APP_ID}-symbolic.svg"
DBUS_SVC_DST="${DATA_HOME}/dbus-1/services/${APP_ID}.service"
CONTROL_DST="${DATA_HOME}/dbus-1/services/${APP_ID}.Control.service"
SYSTEMD_DST="${CONFIG_HOME}/systemd/user/selo.service"
EXT_DST="${DATA_HOME}/gnome-shell/extensions/${EXT_UUID}"
NAUTILUS_DST="${DATA_HOME}/nautilus-python/extensions/selo-nautilus.py"

usage() {
    cat <<EOF
Usage: $(basename "$0") [--cli | --gnome] [--binary PATH | PATH]
       $(basename "$0") [--cli | --gnome] --uninstall

Install or remove Selo for the current user in ~/.local.
  --cli          Install or remove only the headless CLI and background service.
  --gnome        Install or remove only the GNOME desktop integration.
  --binary PATH  Use a prebuilt selo binary instead of building with cargo.
  --uninstall    Remove the selected components (keys and devices are kept).
Without --cli or --gnome, both are installed or removed.
EOF
}

escape_sed() {
    printf '%s' "$1" | sed 's/[&|\\]/\\&/g'
}

has_nautilus_python() {
    for p in \
        /usr/lib/nautilus/extensions-4/libnautilus-python.so \
        /usr/lib64/nautilus/extensions-4/libnautilus-python.so \
        /usr/lib/*/nautilus/extensions-4/libnautilus-python.so \
        /usr/local/lib/nautilus/extensions-4/libnautilus-python.so \
        /usr/local/lib64/nautilus/extensions-4/libnautilus-python.so
    do
        if [ -f "$p" ]; then
            return 0
        fi
    done
    return 1
}

nautilus_python_package() {
    distro=""
    like=""
    if [ -r /etc/os-release ]; then
        distro=$(sed -n 's/^ID=//p' /etc/os-release | tr -d '"' | head -n 1)
        like=$(sed -n 's/^ID_LIKE=//p' /etc/os-release | tr -d '"' | head -n 1)
    fi
    case " $distro $like " in
        *" fedora "*|*" rhel "*|*" centos "*) printf '%s' "nautilus-python" ;;
        *" debian "*|*" ubuntu "*) printf '%s' "python3-nautilus" ;;
        *" suse "*|*" opensuse "*) printf '%s' "python-nautilus-common-files" ;;
        *) printf '%s' "nautilus-python" ;;
    esac
}

refresh_caches() {
    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database "${DATA_HOME}/applications" >/dev/null 2>&1 || true
    fi
    if command -v gtk4-update-icon-cache >/dev/null 2>&1; then
        gtk4-update-icon-cache -q -t -f "${DATA_HOME}/icons/hicolor" >/dev/null 2>&1 || true
    elif command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -t -f "${DATA_HOME}/icons/hicolor" >/dev/null 2>&1 || true
    fi
}

install_cli() {
    bin_path="$1"

    if [ -z "$bin_path" ]; then
        if ! command -v cargo >/dev/null 2>&1; then
            printf 'cargo not found; pass the path to a built selo binary.\n' >&2
            exit 1
        fi
        (cd "$NATIVE_DIR" && cargo build --release -p selo)
        bin_path="${NATIVE_DIR}/target/release/selo"
    fi

    if [ ! -x "$bin_path" ]; then
        printf 'Binary not found or not executable: %s\n' "$bin_path" >&2
        exit 1
    fi

    mkdir -p \
        "${BIN_DIR}" \
        "${DATA_HOME}/dbus-1/services" \
        "${CONFIG_HOME}/systemd/user"

    install -m 755 "$bin_path" "${BIN_DIR}/selo"

    bin_esc=$(escape_sed "${BIN_DIR}")
    sed "s|/usr/bin/selo|${bin_esc}/selo|g" \
        "${SCRIPT_DIR}/data/${APP_ID}.service" > "${DBUS_SVC_DST}"
    chmod 644 "${DBUS_SVC_DST}"
    sed "s|/usr/bin/selo|${bin_esc}/selo|g" \
        "${SCRIPT_DIR}/data/${APP_ID}.Control.service" > "${CONTROL_DST}"
    chmod 644 "${CONTROL_DST}"

    sed "s|/usr/bin/selo|${bin_esc}/selo|g" \
        "${SCRIPT_DIR}/data/selo.service" > "${SYSTEMD_DST}"
    chmod 644 "${SYSTEMD_DST}"

    "${BIN_DIR}/selo" service setup --quiet || true

    printf 'Installed Selo CLI and background service.\n'
    printf 'Run `selo pair` to join your device network.\n'
    printf 'Disable it anytime with `selo service disable`.\n'
    printf 'On a headless server, run `loginctl enable-linger "$USER"` so the service stays running after logout.\n'
}

uninstall_cli() {
    if [ -x "${BIN_DIR}/selo" ]; then
        "${BIN_DIR}/selo" service teardown --quiet || true
    elif command -v systemctl >/dev/null 2>&1; then
        systemctl --user disable --now selo.service >/dev/null 2>&1 || true
    fi

    rm -f \
        "${BIN_DIR}/selo" \
        "${DBUS_SVC_DST}" \
        "${CONTROL_DST}" \
        "${SYSTEMD_DST}"

    if command -v systemctl >/dev/null 2>&1; then
        systemctl --user daemon-reload >/dev/null 2>&1 || true
    fi

    printf 'Removed Selo CLI and background service. Your paired devices and keys in %s/selo were kept.\n' "${DATA_HOME}"
}

install_gnome() {
    if [ -L "$EXT_DST" ] || [ -L "$NAUTILUS_DST" ]; then
        printf '%s\n' 'Remove the existing GNOME integration links before installing from source.' >&2
        exit 1
    fi
    mkdir -p \
        "${BIN_DIR}" \
        "${APP_DATA_DIR}" \
        "${DATA_HOME}/applications" \
        "${DATA_HOME}/metainfo" \
        "${DATA_HOME}/icons/hicolor/scalable/apps" \
        "${DATA_HOME}/icons/hicolor/symbolic/apps" \
        "${EXT_DST}/icons" \
        "${DATA_HOME}/nautilus-python/extensions"

    install -m 755 "${SCRIPT_DIR}/app/selo-app" "${BIN_DIR}/selo-app"
    for js in i18n.js main.js bus.js window.js qr.js reply.js; do
        install -m 644 "${SCRIPT_DIR}/app/${js}" "${APP_DATA_DIR}/${js}"
    done

    bin_esc=$(escape_sed "${BIN_DIR}")
    sed "s|^Exec=selo-app|Exec=${bin_esc}/selo-app|" \
        "${SCRIPT_DIR}/data/${APP_ID}.desktop" > "${DESKTOP_DST}"
    chmod 644 "${DESKTOP_DST}"

    install -m 644 "${SCRIPT_DIR}/data/${APP_ID}.metainfo.xml" "${METAINFO_DST}"
    install -m 644 "${SCRIPT_DIR}/data/icons/hicolor/scalable/apps/${APP_ID}.svg" "${ICON_FULL_DST}"
    install -m 644 "${SCRIPT_DIR}/data/icons/hicolor/symbolic/apps/${APP_ID}-symbolic.svg" "${ICON_SYMB_DST}"

    install -m 644 "${SCRIPT_DIR}/gnome-extension/metadata.json" "${EXT_DST}/metadata.json"
    install -m 644 "${SCRIPT_DIR}/gnome-extension/extension.js" "${EXT_DST}/extension.js"
    install -m 644 "${SCRIPT_DIR}/gnome-extension/stylesheet.css" "${EXT_DST}/stylesheet.css"
    install -m 644 "${SCRIPT_DIR}/gnome-extension/icons/${APP_ID}-symbolic.svg" \
        "${EXT_DST}/icons/${APP_ID}-symbolic.svg"

    install -m 644 "${SCRIPT_DIR}/nautilus/selo-nautilus.py" "${NAUTILUS_DST}"

    python3 "${NATIVE_DIR}/locales/build.py" gnome "$DATA_HOME"
    refresh_caches

    if command -v xdg-mime >/dev/null 2>&1; then
        xdg-mime default "${APP_ID}.desktop" x-scheme-handler/selo >/dev/null 2>&1 || true
    fi

    if command -v gnome-extensions >/dev/null 2>&1; then
        gnome-extensions enable "${EXT_UUID}" >/dev/null 2>&1 || true
    fi

    printf 'Installed Selo GNOME integration. Log out and back in once to load the GNOME Shell extension.\n'
    if ! has_nautilus_python; then
        pkg=$(nautilus_python_package)
        printf 'For the Files context menu, install %s and restart Files.\n' "$pkg"
    fi
    if ! command -v selo >/dev/null 2>&1 && [ ! -x "${BIN_DIR}/selo" ]; then
        printf 'Install the CLI separately with `./linux/install.sh --cli` or `brew install --cask fariszr/tap/selo`.\n'
    fi
}

uninstall_gnome() {
    if command -v gnome-extensions >/dev/null 2>&1; then
        gnome-extensions disable "${EXT_UUID}" >/dev/null 2>&1 || true
    fi

    rm -f \
        "${BIN_DIR}/selo-app" \
        "${DESKTOP_DST}" \
        "${METAINFO_DST}" \
        "${ICON_FULL_DST}" \
        "${ICON_SYMB_DST}" \
        "${NAUTILUS_DST}"

    rm -rf "${APP_DATA_DIR}" "${EXT_DST}"

    refresh_caches
    printf 'Removed Selo GNOME integration.\n'
}

MODE="install"
DO_CLI=0
DO_GNOME=0
BINARY=""

while [ $# -gt 0 ]; do
    case "$1" in
        --cli)
            DO_CLI=1
            shift
            ;;
        --gnome)
            DO_GNOME=1
            shift
            ;;
        --uninstall)
            MODE="uninstall"
            shift
            ;;
        --binary|-b)
            [ $# -ge 2 ] || { usage >&2; exit 1; }
            BINARY="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        -*)
            printf 'Unknown option: %s\n' "$1" >&2
            usage >&2
            exit 1
            ;;
        *)
            if [ -n "$BINARY" ]; then
                usage >&2
                exit 1
            fi
            BINARY="$1"
            shift
            ;;
    esac
done

if [ "$DO_CLI" -eq 0 ] && [ "$DO_GNOME" -eq 0 ]; then
    DO_CLI=1
    DO_GNOME=1
fi

if [ "$DO_CLI" -eq 0 ] && [ -n "$BINARY" ]; then
    printf '--binary cannot be used with --gnome alone.\n' >&2
    usage >&2
    exit 1
fi

if [ "$MODE" = "uninstall" ]; then
    if [ "$DO_GNOME" -eq 1 ]; then
        uninstall_gnome
    fi
    if [ "$DO_CLI" -eq 1 ]; then
        uninstall_cli
    fi
else
    if [ "$DO_CLI" -eq 1 ]; then
        install_cli "$BINARY"
    fi
    if [ "$DO_GNOME" -eq 1 ]; then
        install_gnome
    fi
fi
