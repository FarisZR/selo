# Selo for macOS

Send files, folders, text and links between your devices. The window and
the `selo` command use the same paired devices and transfer queue.

[Download the DMG](https://github.com/FarisZR/selo/releases/latest/download/Selo-macOS.dmg)
for macOS 14 or later on Apple silicon or Intel. Selo isn’t notarized, so
[macOS may warn you on first launch](https://support.apple.com/en-us/102445).

## Updates

Selo checks GitHub Releases automatically and verifies the signature of
each update. The app, CLI and agent update together. Selo waits for active
transfers to finish before restarting. Choose **Selo → Check for Updates…**
to check now or **Settings → Updates** to change the defaults. If you have
an older build without this menu, quit Selo and install the DMG once.
macOS may ask you to approve permissions again.

## Crash reports

The GitHub build sends the crash type, app version and Selo code locations
to Sentry when macOS delivers a crash report. Turn off **Settings → General
→ Share crash reports** for the app, background agent and command line.
Selo discards older reports if you turn it back on.

## Command line

To set up the CLI from Terminal, run

```sh
curl -fsSL https://getselo.app/install.sh | bash -s -- --cli
```

This links the command from Selo.app in Applications. On a fresh Mac, it
uses [Homebrew](https://brew.sh) and asks before installing Homebrew.
The cask includes Selo.app because the CLI needs its background agent.
Without `--cli`, the installer opens the DMG download in your browser.

From the app, choose **Selo → Settings → General → Install in ~/.local/bin**
and include that directory in your `PATH`. You can also run
`/Applications/Selo.app/Contents/Helpers/selo` directly.

```sh
selo pair
selo devices --json
selo send -d Phone report.pdf
selo text --background --json -d Phone "Build finished"
selo transfers --json
selo cancel TRANSFER_ID --json
selo ring Phone
```

Linux and macOS run the same command code from `crates/commands`. The Linux
adapter talks to D-Bus. The Swift adapter uses XPC via typed UniFFI callbacks.
The Linux service commands and `--mute-on-call` setting stay Linux-specific.

The command can start the containing app on first use in a signed-in Mac
session. A CLI invoked by an automation must run as the same user. Use
`--help` for one-time transfers, clipboard and sharing controls. A device ID
works anywhere a name is accepted. Ambiguous names fail without sending.

`devices` and `transfers` return JSON arrays with `--json`. Transfer history
omits message bodies. `send`, `text` and `send-once` return an object with
`ids` and `status` (`queued` with `--background`, otherwise `done` after
delivery). A queued receipt confirms acceptance only. Check each ID in
`transfers --json` for the final phase. `cancel --json` returns the ID.
Errors go to standard error and give a nonzero exit status.

## Build from source

Install Xcode 16 or later with its command line tools and stable Rust.
From the repository root, run

```sh
macos/build.sh release
ditto macos/build/Selo.app /Applications/Selo.app
open /Applications/Selo.app
```

Omit `release` for a development build. Both commands build for the current Mac.

### Package the GitHub download

Choose **Actions → Apple packages → Run workflow** to build a branch.
Unpack the `selo-macos` artifact to get `Selo-macOS.dmg`.

The release workflow runs the following steps on macOS. Replace `X.Y.Z` with
the numeric version from the root `Cargo.toml`. No Apple account is needed.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
macos/package.sh X.Y.Z
```

The script builds both architectures, signs the app and its helpers ad hoc,
then mounts the disk image, verifies its contents and runs the CLI. It checks
the matching debug symbols in `macos/build/dSYMs`. The result is
`dist/Selo-macOS.dmg`. Test opening it and sending a file on a second Mac
before announcing a release.

## Using Selo

- Choose **Add device**. Scan the code on the other device or choose **Use a code** to scan with this Mac’s camera or paste a link. A link opened from another app still requires choosing **Pair**.
- Select a device to see its history. Drop files on a device to send immediately, or on **All transfers** to pick a recipient or send to all. Use ⌘O to choose files and folders and ⌘N to send text. In Finder, select files and choose **Services → Send with Selo**. The service also accepts selected text.
- Use **One-time transfer** to send or receive files or text without pairing. Keep the code open while the sender connects. Close the code before starting a second one in the terminal or the app.
- Search transfers by device, name or text. Press ⌘1, ⌘2 or ⌘3 to show all transfers, received items or sent items. Control-click the toolbar to customize it.
- Received files go to `~/Downloads/Selo`. Clearing history leaves them there. The engine stores identity, device settings and outstanding sends under `~/Library/Application Support/Selo`.
- Keep queued files in place and unchanged until delivery. If Selo detects an edit while waiting, it stops the transfer. Send the file again to share the new version. Failed file sends remain in recent history across restarts until cleared or displaced by newer transfers.
- Closing the window leaves Selo available in the menu bar. Keep the app open for clipboard monitoring, notifications and call muting.
- Selo’s background agent keeps transfers running after you quit. Allow it in **System Settings → General → Login Items** if prompted.
- Open **Selo → Settings** (⌘,) for relay and continuity preferences. Automatic clipboard sending starts off. When enabled, Selo checks for changes once a second while there is an eligible device. It skips invitations, items marked private or transient, text over 256 KB, and automatic images over 16 MiB. You can also send clipboard text or images (up to 64 MiB) manually.
- Allow local network access for direct transfers and notifications for phone alerts. Use the menu beside a device to change **Sharing**, filter notification apps or remove the device from your network. Muting a mirrored app leaves its notifications on the phone. Dismissing one tells the phone to dismiss it too.
- This client receives other devices’ notifications and call alerts, and can
  ring a paired Android device from its menu, the menu bar popover or
  `selo ring`. It does not collect notifications or call state from other Mac
  apps, and Macs cannot be rung. It controls what plays on other devices from
  the sidebar and the menu bar, but macOS offers no public way to share what
  plays on the Mac. Call muting uses the current audio output’s
  mute control when supported.

## Local checks

```sh
macos/check.sh
```

Run this from the repository root. Linux with Swift 6 and dbus-daemon runs the workspace checks, exercises the shared CLI against two isolated Linux services, and tests the Swift adapter against the agent in process. On a Mac or in a macOS VM, run it from Terminal in a signed-in desktop session. It tests the engine, builds and checks the app signature, runs the Swift test, then saves `macos/build/Selo.app` and seven PNGs in `macos/build/screenshots`. The gallery uses sample devices and opens no pairing session.

In a disposable Mac test account, use `macos/check.sh --launch` to also launch the packaged app and verify the CLI connects before and after quitting the app. This opens the account’s real Selo data and can request notification access.

For just the Swift test, run `macos/test.sh` on either platform. It pairs two engines with temporary identities, verifies transfers and continuity events, then restarts both with a folder and text queued.

On a Mac, also check Finder Services, camera access, local network access, notification actions, login and sleep/wake. With a paired Android phone, ring, answer and end a call. Confirm that a previously muted output stays muted and that Selo restores an output it muted.

## Release updates

Every [stable release](../docs/releasing.md) includes the universal DMG
and a signed [Sparkle feed](https://github.com/FarisZR/selo/releases/latest/download/appcast.xml).
The feed points to the DMG on that exact tag. Selo verifies the feed and
the disk image with the [public key](sparkle.pub) built into the app.
Prereleases do not change the feed.

After packaging, run `python3 -B macos/Tests/check_update.py` on macOS to
test signing on a temporary copy. It checks that Sparkle rejects changes to
either file. The branch workflow runs this test without the release key.

Before announcing an update, install the previous release, queue a send
to an offline device and start a large transfer to another device. Check
for updates and confirm that Selo restarts after the active transfer finishes.
Run `selo --version` and `selo devices --json` to check the CLI and agent.
Reconnect the offline device and confirm the queued file arrives.
