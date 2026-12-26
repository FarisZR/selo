<p align="center">
  <img src="docs/assets/banner.png" alt="Selo — Keep all of your devices working together, over any network" width="100%">
</p>

<p align="center">
  <a href="https://github.com/FarisZR/selo/releases/latest"><img src="https://img.shields.io/github/v/release/FarisZR/selo?style=flat-square&color=2457D6&label=release" alt="Latest release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/FarisZR/selo?style=flat-square&color=334155" alt="MIT license"></a>
  <img src="https://img.shields.io/badge/Linux-GNOME%2048%E2%80%9351-3584e4?style=flat-square" alt="Linux GNOME 48-51">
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

**Idle costs nothing.** On Android, no foreground service, socket, or timer
runs while nothing is being transferred. Paired devices wake a phone with an
encrypted push message; small clipboard, notification, and call updates travel
inside that push without starting the engine at all. Outgoing notification and
clipboard bursts finish in about 2–3 seconds and close down again. On Linux a
small daemon waits with one open connection (about 27 MB of memory and 0.03% of
one core).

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

## Continuity

- **Shared clipboard:** copies sync across your devices automatically on GNOME
  (via the Shell extension) and when Selo gains focus or via the Quick Settings
  tile on Android. Private/password-manager copies (`EXTRA_IS_SENSITIVE` on
  Android, `x-kde-passwordManagerHint` on Linux) are skipped during automatic
  sync.
- **Notifications and calls:** opt in to Android Notification Access to mirror
  notifications and incoming call alerts (including VoIP apps) to your other
  devices. Dismissing a notification dismisses it on the other side, and
  answering or ending a call clears the ringing alert. No call-log or contacts
  permissions are used.
- **Per-device toggles:** turn clipboard sync, notification mirroring, or call
  alerts on or off in Settings (Android), Preferences (Linux), or `selo config`.

## Install on Linux (GNOME)

### Via Homebrew (recommended)

Requires [Homebrew](https://brew.sh) 6+ on Linux (x86_64 or ARM64) and GNOME
Shell 48–51:

```sh
brew tap fariszr/tap
brew trust fariszr/tap
brew install --cask selo
```

Then enable the background service and GNOME Shell extension once:

```sh
systemctl --user daemon-reload
systemctl --user enable --now selo.service
gnome-extensions enable selo@fariszr.github.io   # log out/in first if needed
```

For the Files ("Send to") right-click menu, make sure your distro's
`nautilus-python` package (`python3-nautilus` on Debian/Ubuntu,
`nautilus-python` on Fedora, `python-nautilus` on Arch) is installed and
restart Files (`nautilus -q`).

To update later:

```sh
brew update && brew upgrade selo
```

### From source

```sh
./linux/install.sh          # builds and installs into ~/.local
selo pair                   # shows a QR code
```

This sets up the background service, the Selo window, the GNOME Shell
extension and the "Send to" entry in Files. Everything also works from a
terminal: `selo send photo.jpg`, `selo send --all photo.jpg`,
`selo text "hello"`, `selo clip`, `selo config`, `selo devices`, and
`selo pair`. `./linux/install.sh --uninstall` removes it.

## Install on Android

Download the latest signed APK from
[GitHub Releases](https://github.com/FarisZR/selo/releases/latest), or track
`https://github.com/FarisZR/selo` in
[Obtainium](https://github.com/ImranR98/Obtainium) for automatic updates.

### Build from source

Needs the Android SDK with an NDK, JDK 21, and Rust with the Android targets:

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cd android
./gradlew assembleRelease
```

## Cutting a release

Push a version tag to build signed Android APKs and Linux x86_64/ARM64 tarballs
and publish a GitHub Release:

```sh
git tag v0.1.0
git push origin v0.1.0
```

## Good to know

- Paired devices are trusted: files arrive without asking. Pair only your own.
- Relays and address lookup are the public ones run by the
  [iroh](https://www.iroh.computer) project. To use your own relay on Linux,
  set `SELO_RELAY` for the service.
- To wake a phone, the push service has to be reachable. On a network without
  internet, open Selo on the receiving phone first.
- Not compatible with the apps it is based on. The transfer protocol is new.

## Where things are

See [AGENTS.md](AGENTS.md).

Based on [Wisp](https://github.com/vigov5/wisp) by Nguyen Anh Tien and
[Drift](https://github.com/vsamarth/drift) by Samarth Verma, MIT licensed.
