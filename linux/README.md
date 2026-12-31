# Selo for Linux

## Install or update

On Debian 12+, Ubuntu 22.04+, Fedora or RHEL 9+ with x86-64 or ARM64,
run this as your regular user. You need a systemd user session, sudo, curl,
Bash and [Flatpak](https://flatpak.org/setup/).

```sh
curl -fsSL https://getselo.app/install.sh | bash
```

The [installer](setup.sh) adds Selo's signed repository to APT or DNF
and installs the command line and background service in `/usr/bin/selo`.
It starts the service for your account and installs the desktop app with
Flatpak. Open **Selo** from your applications menu.

**Used the old installer?** Run the command once to switch. After the package
installs, the script backs up the old `~/.local/bin/selo` and its service
files under `~/.local/selo-backup.*`. Open a new terminal to clear cached
command paths. Paired devices, queued transfers and disabled services stay
as they are. Existing Homebrew installations stay with Homebrew.

System updates now include the CLI. To update right away, use the command
for your package manager, then restart the service and update the app.

| Package manager | Update the CLI |
| --- | --- |
| APT | `sudo apt-get update && sudo apt-get install --only-upgrade selo` |
| DNF | `sudo dnf upgrade --refresh selo` |
| Homebrew | `brew update && brew upgrade --cask selo` |

```sh
selo service setup
flatpak update --user io.github.fariszr.Selo
```

For the CLI and service alone, omit Flatpak and run

```sh
curl -fsSL https://getselo.app/install.sh | bash -s -- --cli
```

**Share crash reports** in Preferences controls the desktop app, daemon
and CLI together. To turn off [crash reports](https://getselo.app/privacy/#diagnostics)
without opening the app, create the preference file. Remove it to turn them back on.

```sh
mkdir -p "${XDG_CONFIG_HOME:-$HOME/.config}/selo"
touch "${XDG_CONFIG_HOME:-$HOME/.config}/selo/no-crash-reports"
```

## Homebrew and manual setup

If you prefer to manage the CLI with [Homebrew](https://brew.sh) 6+, run the following commands.
This is all you need on a headless server. The Linux app uses the same
service, paired devices and transfer queue.

```sh
brew tap fariszr/tap
brew trust --cask fariszr/tap/selo
brew install --cask fariszr/tap/selo
```

Homebrew maps the old `selo-cli` name to `selo`. If you already have the CLI,
run `brew update` before upgrading. Your devices and queue stay in place.

Homebrew sets up, enables, and starts `selo.service` automatically. Use the CLI or Preferences in the desktop app to manage the service.

```sh
selo service status
selo service disable
selo service enable
```

## GNOME and KDE Plasma

Open [Install Selo](https://flatpak.fariszr.com/selo.flatpakref)
in GNOME Software or KDE Discover, or use [Flatpak](https://flatpak.org/setup/).

```sh
flatpak install --user https://flatpak.fariszr.com/selo.flatpakref
flatpak run io.github.fariszr.Selo
```

If you open the app before installing the service, choose **Copy commands**
and run the installer in a terminal.
Leave the window open. Selo connects automatically when the service starts.

The app comes from the [signed FarisZR repository](https://flatpak.fariszr.com/).
Flathub supplies the GNOME runtime. Transfers continue when you close the
window. The app uses the file chooser for sending and has read-only access
to Downloads to open received files. If the service uses a custom
`SELO_DOWNLOAD_DIR`, grant the Flatpak read access to that folder too.

**Moving from Homebrew?** Run `brew uninstall --cask selo-gnome` before
installing the Flatpak. Keep `selo` installed and run
`brew update && brew upgrade --cask selo`. You don't need to pair again.

Selo automatically enables the matching integration on GNOME or KDE Plasma
once the Flatpak and the running `selo` service are both present. You
can install them in either order. Other desktops use the same GTK window
without automatic integration.

The service links the bundled extensions into your user profile so they can
run outside the sandbox. Selo shows a one-time notification or in-app tip
when it sets up your desktop. If the menus haven't appeared yet, log out and
back in. You can turn either integration off in **Preferences → Desktop integration**.
Selo remembers each choice across logins and updates. Turn the integrations
off before uninstalling the Flatpak to remove the links.

- **GNOME Quick Settings and Files** supports GNOME Shell 48–51. For the Files
  menu, install `python3-nautilus` on Debian/Ubuntu or `nautilus-python` on
  Fedora and Arch, then restart Files. Preferences shows the package to
  install if it's missing. If needed, enable **Selo** in Extensions.
- **KDE Plasma and Dolphin** supports Plasma 6.4 or later. Open **Selo** in
  the system tray to send files or your clipboard to one device or all of
  them, track progress, cancel transfers or add a device. Look under hidden
  icons when idle. The widget uses Plasma’s clipboard manager for text and the
  Wayland clipboard protocol for images (text only on X11) while **Shared
  clipboard** is on. In Dolphin, right-click local files
  or folders, choose **Send with Selo…** and select a device in Selo.

What plays on your other devices appears as a player of its own over MPRIS, so
the media controls of GNOME and Plasma, media keys and `playerctl` work on it.

## Headless servers and scripts

To keep the service running after logout and pair a server, run

```sh
loginctl enable-linger "$USER"
selo config --name "Dev Server" --notifications off --calls off
selo pair                   # shows a QR code + link; or `selo pair "selo://pair/..."`
```

You can also control what a device sends to each peer individually (for
example, keeping call alerts off for a server while leaving them on for a
laptop), and toggle automatic muting during incoming phone calls on Linux:

```sh
selo config --device "Dev Server" --calls off --notifications off --media off
selo config --mute-on-call on|off
```

Pairing with any one device already in your network introduces this machine to
all of them. Then scripts and agents can send files straight to your phone or
laptop.

```sh
selo devices
selo send -d Phone report.pdf
selo send --background -d Phone build.apk
selo send --all release-notes.txt
selo text -d Phone "Build finished"
selo clip "https://example.com"
selo ring Phone
```

## From source

To test the desktop Flatpak locally with the matching service and the Flathub
remote configured, run

```sh
./linux/install.sh --cli
flatpak-builder --user --install-deps-from=flathub --install --force-clean \
    target/flatpak linux/io.github.fariszr.Selo.yml
flatpak run io.github.fariszr.Selo
```

To test the Plasma widget against a local debug build, run
`bash tests/plasma.sh target/debug/selo` with Plasma 6.4+, Xvfb, xauth,
xclip and dbus-monitor installed. This uses a private desktop and session bus.

For a native GNOME development install, install Python 3 and gettext for
[translations](../docs/translating.md). Remove any Flatpak integration links first.

```sh
./linux/install.sh --cli    # builds and installs only the CLI and daemon
./linux/install.sh --gnome  # installs only the GNOME integration
./linux/install.sh          # installs both
selo pair                   # shows a QR code
```

Pass `--uninstall` with `--cli`, `--gnome`, or neither to remove the matching
components (your paired devices and keys are kept).
