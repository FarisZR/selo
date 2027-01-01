<p align="center">
  <a href="https://getselo.app/"><img src="store-assets/google-play/en-US/images/featureGraphic.png" width="560" alt="Selo"></a>
</p>

# <img src="linux/data/icons/hicolor/scalable/apps/io.github.fariszr.Selo.svg" width="32" alt=""> Send files between your devices

[Selo](https://getselo.app/) sends files, folders, text and links between your
phone and computer over Wi-Fi or mobile data. Transfers are end-to-end encrypted
and free, with no account. Send to a sleeping laptop and the file waits.
If the connection drops, the transfer picks up where it stopped.

You can also share copied text and images, reply to Android notifications,
see incoming calls and battery levels, pause a video that plays on another
device, or ring a misplaced Android phone.
Choose what to share with each device.

## Get Selo

| Device | Install |
| --- | --- |
| Android 11+ | [GitHub APK](https://github.com/FarisZR/selo/releases/latest) · [Google Play](https://play.google.com/store/apps/details?id=com.fariszr.selo) |
| Windows 10 (2004+) or 11, x64 | [Download the installer](https://github.com/FarisZR/selo/releases/latest/download/selo-windows-x86_64-setup.exe). Windows may warn about an unknown publisher. |
| macOS 14+, Intel or Apple silicon | [Download the DMG](https://github.com/FarisZR/selo/releases/latest/download/Selo-macOS.dmg) · [CLI setup](macos/README.md#command-line). Selo isn’t notarized, so macOS may warn you on first launch. |
| iPhone and iPad, iOS 26+ | [Sideload the beta with AltStore Classic](ios/README.md#sideload-with-altstore-classic) |
| Linux, x86-64 or ARM64 | Run the command below for the app and CLI, or see [server and manual setup](linux/README.md) |

**Using Selo v0.11.0 or earlier on Android?** Let queued transfers finish
before installing the new app alongside the old one. Pair again and
[check that files arrive](android/README.md#moving-from-v0110-or-earlier)
before uninstalling the old app. Pairings and queues don’t carry over.

The GitHub APK adds automatic clipboard sharing from other apps on Android 13+
and full-screen ringing. [Compare Android downloads](android/README.md).

### Linux in one command

Run the [installer](linux/setup.sh) as your regular user in a systemd session.
It installs the app with [Flatpak](https://flatpak.org/setup/). For the CLI
and service, it uses sudo to add Selo's APT repository on Debian 12+ and
Ubuntu 22.04+, or DNF on Fedora and RHEL 9+. Elsewhere it offers Homebrew.
Existing Homebrew installations stay with Homebrew.

```sh
curl -fsSL https://getselo.app/install.sh | bash
```

## Send your first file

Choose **Add device** (**Pair a device** on Windows) and scan the QR code
with your other device. Pick a device to send a file. Paired devices accept
files automatically, so only pair your own. Keep Selo open to receive on
iPhone or iPad.

For a single transfer without pairing, open [Receive files](https://getselo.app/#receive)
on a computer and scan its code with **One-time transfer** on your phone.

If either device runs v0.9.0 or earlier, [update both devices](docs/guide.md#updating-selo)
to use the current transfer protocol.

[User guide](docs/guide.md) · [Agent skill](docs/guide.md#agents) ·
[Build and test](docs/development.md) · [Extend Selo](docs/extending.md) ·
[Releases](https://github.com/FarisZR/selo/releases) · [Privacy](https://getselo.app/privacy/) ·
[Report a security issue](SECURITY.md)

[MIT](LICENSE) · Based on [Wisp](https://github.com/vigov5/wisp) by Nguyen Anh Tien
and [Drift](https://github.com/vsamarth/drift) by Samarth Verma.
