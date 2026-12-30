<p align="center">
  <img src="docs/assets/banner.png" alt="Selo — Keep all of your devices working together, over any network" width="100%">
</p>

<p align="center">
  <a href="https://github.com/FarisZR/selo/releases/latest"><img src="https://img.shields.io/github/v/release/FarisZR/selo?style=flat-square&color=2457D6&label=release" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/FarisZR/selo?style=flat-square&color=334155" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/Linux-GNOME%2048%E2%80%9351-3584e4?style=flat-square" alt="Linux GNOME 48-51">
  <img src="https://img.shields.io/badge/Linux-KDE%20Plasma%206.4%2B-1d99f3?style=flat-square" alt="Linux KDE Plasma 6.4+">
  <img src="https://img.shields.io/badge/iOS-26%2B-2457D6" alt="iOS and iPadOS 26+">
  <img src="https://img.shields.io/badge/Windows-10%20%2F%2011-0078D4?style=flat-square" alt="Windows 10 and 11">
  <img src="https://img.shields.io/badge/Android-11%2B-3ddc84?style=flat-square" alt="Android 11+">
</p>

Keep all of your devices working together over any network. Pair a new device
with any one you already trust and it joins your whole network: send files to
one device or all of them, share your clipboard, mirror phone notifications,
and see incoming calls. It works on the same Wi-Fi, across networks, and on
mobile data.

## Screenshots

### Linux — GNOME Shell extension & desktop app

<p align="center">
  <img src="docs/assets/gnome-extension.png" alt="Selo GNOME Shell Quick Settings extension, mirrored notification, and incoming call alert" width="100%">
  <br>
  <em>GNOME Shell Quick Settings with live transfer progress, paired devices, one-click clipboard send, mirrored notifications, and call alerts</em>
</p>

<p align="center">
  <img src="docs/assets/linux-app.png" alt="Selo GTK4 / Libadwaita app, Continuity preferences, and Nautilus right-click menu" width="100%">
  <br>
  <em>GTK4 / Libadwaita app, Continuity preferences, and Files (Nautilus) right-click menu</em>
</p>

### Linux — KDE Plasma system tray

<p align="center">
  <img src="docs/assets/kde-plasma.png" alt="Selo in the KDE Plasma system tray with a phone, laptop and two example transfers" width="640">
  <br>
  <em>Send files and your clipboard, track progress and cancel transfers in the Plasma panel</em>
</p>

### Android — Material 3 Expressive

<table align="center">
  <tr>
    <td align="center">
      <img src="docs/assets/android-home.png" alt="Selo Android devices and recent transfers" width="250">
      <br>
      <em>Devices &amp; recent transfers</em>
    </td>
    <td align="center">
      <img src="docs/assets/android-settings.png" alt="Selo Android continuity settings" width="250">
      <br>
      <em>Continuity settings</em>
    </td>
    <td align="center">
      <img src="docs/assets/android-pair.png" alt="Selo Android QR pairing screen" width="250">
      <br>
      <em>One-scan mesh pairing</em>
    </td>
  </tr>
</table>

## Principles

**Stay reachable.** Once paired, Android keeps connections open on Wi-Fi by
default, even when you leave Selo. A quiet notification shows which devices
are connected. On Linux a small daemon stays available. If a phone is asleep,
paired devices can still send an encrypted push to wake it or deliver a small
clipboard, notification or call update.

**Pair once into your network.** Devices vouch for one another with their keys,
so scanning one QR code introduces a new device to the rest without a server.
Removing a device disconnects it from all of them. Existing pairwise pairings
keep working and join the mesh after one new scan.

**No server of ours.** The push goes from your device straight to the push
service the phone already uses: Google's, or any
[UnifiedPush](https://unifiedpush.org) provider such as ntfy on phones without
Google services. Each phone creates its own key for this and gives it only to
its paired devices. Connections are direct whenever the networks allow it, and
otherwise go through a relay that sees only encrypted data.

**Nothing is lost.** An interrupted transfer continues where it stopped, even
after a restart. If the other device is off, the files wait and go out when it
is back.

## One-time transfers

Open **One-time transfer** (the QR button on iOS).
To receive, tap **Receive** on Android or iOS, or
**Show code** on Windows or Linux. Keep the code open while the sender scans it or
uses the one-time link.

On Android or iOS, tap **Send** and choose files or write text. Tap **Scan to send**
and scan the recipient’s code to start the transfer. If you have a link,
tap **Paste link**, then **Send**. You can switch between **Send** and
**Receive** without losing your draft. Rotating keeps the same code.
Switching back to **Send** closes it.

On Windows or Linux, paste the link and choose files or enter text. The transfer
appears in recent transfers as **Guest**.

Anyone with the code can send one transfer. Share it privately. It expires
after 10 minutes, when you stop receiving, or when you generate another code.
The same sender can resume the accepted transfer for up to 24 hours. Neither
device joins the other’s network or gains clipboard or notification access.

On Linux, run `selo receive` to display a QR code and link. Ctrl+C stops
waiting. To send, use one of these commands with the recipient’s link.

```sh
selo send-once "$link" picture.jpg notes.pdf
selo send-once "$link" --text "Meet at the entrance"
printf 'Meet at the entrance' | selo send-once "$link"
```

## Direct connections and relays

**Connected** means a link is open right now. A phone without an open link
can still receive a transfer through a push wake-up.

On Android, choose **Settings → Background connection**.

- **Auto** (default) keeps connections open on Wi-Fi. When you switch to
  mobile data, Selo closes idle connections and uses push for incoming
  transfers. It reconnects automatically when Wi-Fi returns.
- **Always connected** keeps connections open on Wi-Fi and mobile data.
  A file or clipboard update can use the existing connection immediately.
  Keeping mobile connections open may use more battery.
- **Battery saver** stops the background connection service. Selo connects
  when you open the app, send something or receive a wake-up, then disconnects
  when idle. Incoming transfers can take longer to start.

**Push** lets a paired device wake Selo over the internet through Firebase
Cloud Messaging or a UnifiedPush provider. For example, when you send a file
from a laptop to a disconnected phone, the laptop sends an encrypted wake-up.
The phone connects back automatically and the file travels over the Selo
connection. Small clipboard, notification and call updates can fit in the
encrypted message itself.

All three modes allow transfers over mobile data. Auto and Always connected
show a quiet status notification if you enable **Settings → Allow
notifications**. The service stops when you remove the last paired device.

If a paired phone stays offline after an update or a force stop, open Selo
once. If transfers arrive late while the screen is off, open **Settings →
Background activity** in Selo to review Android’s battery settings.

If you’re upgrading from v0.9.0 or earlier, update Selo on both devices.
The new version uses a [different protocol](docs/extension-audit.md#upgrade-and-verification)
for paired transfers. Your devices stay paired and queued transfers resume
when both devices reconnect. Android, GNOME and `selo devices` show a note
if connected devices report different versions.

For transfers without internet, keep both devices on the same local network.
Open Selo on any device using Battery saver. On Android
17 and later, allow **Nearby devices** when prompted. To review access later,
open **Settings → Setup guide → Local network**. Wi-Fi networks that isolate
clients can prevent direct connections.

Selo uses public iroh relays by default. To choose a different home relay for
this device, enter the HTTPS address of an iroh relay under **Settings → Relay
server** on Android or iOS, **Settings → Relay** on Windows or **Preferences →
Relay server** in the Linux app. Clear the field to restore public relays.
Configure each device separately. Address discovery
is unchanged and a peer can still advertise its own relay.

```sh
selo config --relay https://relay.example.org
selo config
selo config --relay default
```

The Linux service’s `SELO_RELAY` environment variable overrides this setting.
Selo reports relay connection failures and rate limits in the app, desktop
notifications and CLI. Direct local transfers can still work during an outage.

## Shared links

Share a link from your phone’s browser, or run `selo text "https://…"`, and it
opens in the default browser on a paired Linux, macOS or Windows computer. The
text must be only an `http` or `https` link. Anything else arrives as text.
On Linux the notification lets you open or copy the link again. A computer
without a desktop session only keeps the text.

Copying a link never opens it on your other devices, and neither does a link
from a guest with a one-time code.

## Ring a device

Choose **Ring** on a paired Android phone from another phone or computer, or run
`selo ring Phone` on Linux or macOS, to make it ring loudly and vibrate even on
silent. It plays on the built-in speaker at full alarm volume until you tap
**Stop** on the phone, stop it from the device that asked (or press Ctrl+C in
the terminal), or five minutes pass, then puts the alarm volume back.
On Google Play, tap the ringing notification to open the controls or tap
**Stop** directly on the notification.

If the phone is asleep, Selo wakes it through push. A wake-up older than two
minutes is ignored so an offline phone does not ring hours later. Ringing over
a live connection works even if the device clocks differ. Do Not Disturb in
total silence, or with alarms blocked, keeps the phone silent and reports that
back.

To turn it off for an Android device, switch off **Settings → Find this
device**. That takes the **Ring** action off your other devices.

Only Android devices can be rung. iPhone, iPad, Linux, macOS and Windows
clients can ring a paired Android device, but cannot be rung themselves: iOS
does not wake this client in the background or allow loud alerts without
Apple’s critical alerts entitlement, and computers cannot be woken from sleep.

## Continuity

- **Shared clipboard** syncs text and images on Windows, macOS, Android, iOS, and
  through the GNOME Shell extension or the KDE Plasma widget (Wayland). Images
  up to 16 MiB sync automatically and up to 64 MiB when sent manually; an
  automatic image never wakes a sleeping phone, and images are not re-sent on
  reconnect. On Android, the **Send clipboard** Quick Settings tile sends a
  copy without opening the main window. The Google Play build receives
  automatically and can send while you use Selo if you turn on **Settings →
  Send clipboard on open**.
  The direct APK also offers **Settings → Automatic clipboard** on Android 13
  and later. Enable **Selo automatic clipboard** in Accessibility to send
  while you use other apps. When Android shows a copy
  preview, the service briefly displays a clipboard indicator and sends what
  you just copied to the paired devices you enabled. Android keeps the optional
  service bound. It does not inspect screen contents, poll, or keep a network
  connection open. Some keyboards and Android versions suppress the preview.
  Automatic sync skips items marked sensitive and Selo invitation links.
  Only the device where you copied the text offers it when another device
  reconnects. To send clipboard text to a named device, update Selo there
  and reconnect first. Older versions can forward received text to other devices.
- **Notifications and calls:** open **Settings → Setup guide** and allow
  **Notification access** to mirror
  notifications and incoming call alerts (including VoIP apps) to your other
  devices. Dismissing a notification dismisses it on the other side, and
  answering or ending a call clears the ringing alert. No call-log or contacts
  permissions are used.
- **Battery:** the device lists and `selo devices` show the battery of each
  connected device and whether it is charging. The level only travels over a
  connection that is open anyway and goes away with it. Servers do not get it.
  Linux computers need UPower to share theirs.
- **Per-device toggles and call muting:** turn clipboard sync, notification
  mirroring, or call alerts on or off for this device or per paired device in
  Settings (Android), the device row's sharing settings (Linux), or
  `selo config --device <NAME>`. On Linux, audio mutes automatically while a
  paired phone rings and restores afterward (`selo config --mute-on-call off`
  to disable).

### Choosing notification apps

On Android, open a device’s menu and choose **Sharing → Choose notification
apps**. Use **Send** to choose which apps can send notifications to that device
and **Receive** to choose which apps you see here. Blocked outgoing notifications
stay on your phone. Call alerts have their own switch.

On Windows or Linux, choose **Mute app here** on a mirrored notification to silence that
app from that phone. The original notification stays on the phone. To undo
this, open **Sharing** for the phone in Selo and turn the app back on.

Receiving devices list apps as notifications arrive, even when blocked.
**Allow all** and **Block all** also apply to new apps. For example, to allow
only one app on Linux, list the app IDs, block all, then enable that app.

```sh
selo notifications --device Phone
selo notifications --device Phone --all off
selo notifications --device Phone --app org.example.chat on
```

## Install on macOS

The [native Mac app](macos/README.md) requires macOS 14 or newer. It includes
the `selo` command and a per-user background agent. Both the window and the
command line use the same paired devices and queue.

Until the first Mac release, [build from source](macos/README.md#build-from-source).
Once published, download `Selo-macOS.dmg` from [GitHub Releases](https://github.com/FarisZR/selo/releases)
and drag Selo to Applications, or use Homebrew 6+.

```sh
brew tap fariszr/tap
brew trust --cask fariszr/tap/selo
brew install --cask fariszr/tap/selo
open -a Selo
```

The Mac cask links the bundled command. For a disk image install, choose
**Selo → Settings → General → Install in ~/.local/bin**. The signed app checks
for updates to the whole bundle. Homebrew selects the package for your operating system.

Drop files on a device, use **Services → Send with Selo** in Finder or send
from the terminal. Received files appear in `~/Downloads/Selo`.

```sh
selo devices --json
selo send --background --json -d Phone report.pdf
selo transfers --json
```

## Install on Linux

### CLI and background service

On x86-64 and ARM64, start with [Homebrew](https://brew.sh) 6+ on Linux.
This is all you need on a headless server. The Linux app uses the same
service, paired devices and transfer queue.

```sh
brew tap fariszr/tap
brew trust --cask fariszr/tap/selo
brew install --cask fariszr/tap/selo
```

Homebrew maps the old `selo-cli` name to `selo`. If you already have the CLI,
run `brew update` before upgrading. Your devices and queue stay in place.

Homebrew sets up, enables, and starts `selo.service` automatically. Check or
toggle it anytime from the CLI (or from Preferences in the desktop app):

```sh
selo service status
selo service disable
selo service enable
```

### GNOME and KDE Plasma

Open [Install Selo](https://flatpak.fariszr.com/selo.flatpakref)
in GNOME Software or KDE Discover, or use [Flatpak](https://flatpak.org/setup/).

```sh
flatpak install --user https://flatpak.fariszr.com/selo.flatpakref
flatpak run io.github.fariszr.Selo
```

If you open the app before installing the service, choose **Copy commands**
and run them in a terminal with [Homebrew](https://brew.sh) installed.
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

### Headless servers and scripts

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
selo config --device "Dev Server" --calls off --notifications off
selo config --mute-on-call on|off
```

Pairing with any one device already in your network introduces this machine to
all of them. Then scripts and agents can send files straight to your phone or
laptop:

```sh
selo devices
selo send -d Phone report.pdf
selo send --background -d Phone build.apk
selo send --all release-notes.txt
selo text -d Phone "Build finished"
selo clip "https://example.com"
selo ring Phone
```

To update later:

```sh
brew update && brew upgrade --cask selo
flatpak update --user io.github.fariszr.Selo  # desktop app
```

### From source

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
[translations](docs/translating.md). Remove any Flatpak integration links first.

```sh
./linux/install.sh --cli    # builds and installs only the CLI and daemon
./linux/install.sh --gnome  # installs only the GNOME integration
./linux/install.sh          # installs both
selo pair                   # shows a QR code
```

Pass `--uninstall` with `--cli`, `--gnome`, or neither to remove the matching
components (your paired devices and keys are kept).

## Build for iPhone and iPad

The [native SwiftUI app](ios/README.md) supports iOS and iPadOS 26. Pair
with a QR code or link, send items from Files, Photos or the share sheet,
and find downloads in the Selo folder in Files.

Open Selo to receive. iOS controls background time and cannot wake this
native client with Android’s Web Push mechanism. Selo can display alerts
from paired devices and share call activity while running. It cannot forward
other iOS apps’ notifications. See the [setup and platform notes](ios/README.md)
for signing, clipboard settings and background retries.

## Install on Windows

On Windows 10 (version 2004 or later) or Windows 11 on x64, run
`selo-windows-x86_64-setup.exe` from [GitHub Releases](https://github.com/FarisZR/selo/releases/latest).
It installs for your account and includes the .NET runtime. Windows may show an
unknown publisher warning on first install.

Selo checks GitHub once a day while running. It downloads updates and restarts
in the tray after transfers and calls finish. Close the window to let it
restart. Open **Settings → Updates** to check now or turn off automatic updates.
The portable ZIP requires manual updates. To switch from the ZIP, choose **Quit
Selo** in the tray before running the installer.

- Choose **Pair a device** and scan the QR code on your phone, or paste a
  pairing link. Use **One-time transfer** for a guest.
- Drop files or folders into the window, or enter text. Select a device to send.
  **Transfers** shows progress and where received files went. **Open downloads**
  opens your Windows Downloads folder.
- Open **Phone** for mirrored notifications and calls. Use **Sharing** beside
  each device to choose what to sync and which apps can notify you. **Settings**
  controls automatic clipboard sync, call muting and media pause.
- Closing the window leaves Selo in the system tray. Enable automatic startup
  and File Explorer’s **Send to → Selo** shortcut in **Settings**. Choose
  **Quit Selo** before uninstalling. Pairings, keys and queued transfers stay
  in `%LOCALAPPDATA%\Selo`.

### Build from source

Install the .NET 10 SDK, stable Rust for x64 MSVC and the Visual Studio C++
build tools. Install Inno Setup 6 to build the installer, or omit `-Installer`
for the portable ZIP alone. Run in PowerShell from the repository root.

```powershell
./windows/build.ps1 -Installer
dotnet run --project windows/tests
dotnet run --project windows/sign -- dist 1.2.3 --test
```

The build writes the ZIP and installer to `dist`. The [Windows client](windows/app)
uses WPF and the [Rust library](windows/native) in the same process. The test
starts two clients with temporary profiles and local connections. On Linux,
run `cargo build -p selo-windows` followed by `dotnet run --project windows/tests`
to exercise the same bridge without a Windows desktop.

Run `dotnet run --project windows/sign -- --test` to check signed updates
without building an installer. Pull requests run the Windows checks selected
by [the changed files](.github/ci.py). To get a self-contained ZIP and installer
for a branch, run [CI](.github/workflows/native.yml) manually in GitHub Actions.

## Install on Android

Download the latest signed APK from
[GitHub Releases](https://github.com/FarisZR/selo/releases/latest), or track
`https://github.com/FarisZR/selo` in
[Obtainium](https://github.com/ImranR98/Obtainium) for automatic updates.
The [Android download page](https://getselo.app/#android) shows Google Play
when the listing is available. See the [privacy policy](https://getselo.app/privacy/)
for sharing and storage controls.

### Build from source

Needs the Android SDK with an NDK, JDK 21, and Rust with the Android targets:

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cd android
./gradlew assembleRelease
```

See [Google Play releases](docs/google-play.md) for signing, bundle checks,
listing assets and reviewer instructions.

## Building your own client

Every client lists what it can receive. An e-ink reader can exchange just
reading progress. A laptop can add files and clipboard updates to the same
list. The [client guide](docs/extending.md) shows how to define a capability
and send your own bytes with Rust, Kotlin or Swift. Try the
[reading progress example](crates/engine/examples/reading_progress.rs)
or read the [capability audit](docs/extension-audit.md).

## Testing the clients

The engine exposes one [event API](crates/engine/src/lib.rs). Linux handles
those events in the daemon. Android uses the same listener for live delivery
and messages that fit in a push. `cargo test --workspace` covers the protocol,
including blocked senders and per-device notification settings.

For a client test, pair two disposable Android emulators with a test Linux
daemon on a separate session bus. Use English, distinct device names and no
other paired devices. Finish setup on both phones, grant notification and
phone permissions, and leave sharing enabled. Run this from the test bus
with the two emulator serials from `adb devices`.

```sh
python3 tests/clients.py emulator-5554 emulator-5556
```

Add `--background` with both emulators on Wi-Fi in the default connection
mode to check idle links, notification delivery and file transfers after
leaving both apps.

The test sends clipboard text, shared text and files in every direction.
It checks both receivers for each phone’s notifications, dismissals and
simulated calls, then toggles the per-app filters. It changes the test
clipboards and leaves the test files in Downloads. It requires `adb`,
`busctl` and `gdbus`.

## Cutting a release

Push a version tag to publish the Linux CLI archives, the desktop Flatpak
installer and repository inputs, the Windows x64 installer and ZIP, and the signed
Android APK to GitHub Releases.

Only stable `vX.Y.Z` tags publish automatic updates. Prereleases ship the ZIP.
The [signing tool](windows/sign)
signs the NetSparkle feed with Ed25519 and ML-DSA-65. Both signatures and the
installer’s SHA-384 digest and Ed25519 signature must verify before installation.
GitHub Actions uses `SELO_WINDOWS_PRIVATE_KEY` and `SELO_WINDOWS_MLDSA_SEED`
(each a base64-encoded 32-byte seed). Back up both privately. The matching
[public keys](windows/updates) ship in the client. Changing keys requires a
migration for installed clients. Pull requests use disposable test keys.
These signatures are separate from Windows Authenticode.

The [Homebrew tap](https://github.com/FarisZR/homebrew-tap) tracks the CLI.
The [Flatpak publisher](https://github.com/FarisZR/flatpak) checks the
installer, verifies both architecture bundles in `selo-repository-inputs.tar`
and signs them alongside GSeek. The signing key stays in that repository’s
Actions secrets. Wait for both publishers before announcing the release.

```sh
git tag v0.3.0
git push origin v0.3.0
```

## Good to know

- Paired devices are trusted: files arrive without asking. Pair only your own.
- Push wake-ups require internet access. If a phone is disconnected and
  cannot receive push, open Selo to reconnect.
- Not compatible with the apps it is based on. The transfer protocol is new.

## Where things are

See [AGENTS.md](AGENTS.md).

Based on [Wisp](https://github.com/vigov5/wisp) by Nguyen Anh Tien and
[Drift](https://github.com/vsamarth/drift) by Samarth Verma, MIT licensed.
