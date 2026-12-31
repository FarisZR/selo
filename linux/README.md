# Selo for Linux

## Install or update

On x86-64 or ARM64 Linux, run this as your regular user in a systemd
session with curl and Bash.

```sh
curl -fsSL https://getselo.app/install.sh | bash
```

The [installer](setup.sh) installs the CLI and background service with
your package manager and the desktop app with [Flatpak](https://flatpak.org/setup/).
Open **Selo** from your applications menu.

- On Debian 12+ and Ubuntu 22.04+ it uses APT. On Fedora and RHEL 9+ it
  uses DNF. Both use sudo to add Selo's signed repository, install
  `/usr/bin/selo` and install Flatpak if needed.
- On other distributions or if Homebrew already manages Selo, it tells
  you why it chose Homebrew and how to update the CLI. It asks before
  installing Homebrew. For the desktop app, install Flatpak first.

**Used the old installer?** Run the command once to switch.
The script backs up the old `~/.local/bin/selo` and its service
files under `~/.local/selo-backup.*`. Open a new terminal to clear cached
command paths. Paired devices, queued transfers and disabled services stay
as they are.

APT and DNF include the CLI in system updates. To update right away, use the command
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

### CLI only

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

### Manual migration

If the old installer put Selo in `~/.local/bin`, its user service takes
precedence over the system package. To switch without running the script,
finish any transfers and close the app first.

1. Follow the [APT or DNF instructions](https://getselo.app/#linux). Confirm
   that `/usr/bin/selo --version` works before moving any files.
2. Run `systemctl --user cat selo.service`. Check that the user unit starts
   `~/.local/bin/selo`. If it does, run `systemctl --user disable --now selo.service`.
3. Move the old binary and its service files to a backup directory. Only
   move files from the old installer. Leave custom services and Homebrew
   files in place. The default paths are

   - `~/.local/bin/selo`
   - `~/.config/systemd/user/selo.service`
   - `~/.local/share/dbus-1/services/io.github.fariszr.Selo.service`
   - `~/.local/share/dbus-1/services/io.github.fariszr.Selo.Control.service` (if present)

   If you set `XDG_CONFIG_HOME` or `XDG_DATA_HOME`, use those directories
   in place of `~/.config` or `~/.local/share`.
4. Run `/usr/bin/selo service setup` again as your regular user. Open a new
   terminal and check that `command -v selo` prints `/usr/bin/selo` and
   `systemctl --user cat selo.service` shows `ExecStart=/usr/bin/selo daemon`.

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
