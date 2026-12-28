# Selo for macOS

Selo.app includes the window, the `selo` command and one per-user background
agent. The agent opens the device identity, relay and queue. The window and
command line talk to it over XPC. Selo registers the agent on first launch.
If macOS asks, allow it under **System Settings → General → Login Items**.
Keep Selo.app in Applications. The agent runs at login, and the app's **Open
at login** preference controls the menu bar and window separately.

## Install

After the first Mac release, download `Selo-macOS.dmg` from
[GitHub Releases](https://github.com/FarisZR/selo/releases) and drag Selo to
Applications. Choose **Selo → Settings → General → Install in ~/.local/bin**
to link the command, then include that directory in your shell or agent's
`PATH`. You can also run `/Applications/Selo.app/Contents/Helpers/selo`
directly. The [Homebrew installation](../README.md#install-on-macos) links
the command for you. Neither method needs a separate daemon package.

Signed distribution builds check for updates while the app is running.
Use **Selo → Check for Updates…** or change automatic checks and installation
in **Settings → Updates**. The app, CLI and agent update together. Selo asks
Sparkle to delay relaunch during active transfers. Offline sends remain queued.

## Command line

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

Requires macOS 14 or newer, Xcode 27 with its command line tools for the latest appearance, and stable Rust. On older Macs, you can build with Xcode 16 or newer. From the repository root, run

```sh
macos/build.sh release
ditto macos/build/Selo.app /Applications/Selo.app
open /Applications/Selo.app
```

Omit `release` for a development build. Both local modes use ad hoc signatures for the current Mac and omit Sparkle. Only distribute the signed, notarized build described below.

## Using Selo

- Choose **Add device**. Scan the code on the other device or choose **Use a code** to scan with this Mac’s camera or paste a link. A link opened from another app still requires choosing **Pair**.
- Select a device to see its history. Drop files on a device to send immediately, or on **All transfers** to pick a recipient or send to all. Use ⌘O to choose files and folders and ⌘N to send text. In Finder, select files and choose **Services → Send with Selo**. The service also accepts selected text.
- Use **One-time transfer** to send or receive files or text without pairing. Keep the code open while the sender connects. Close the code before starting a second one in the terminal or the app.
- Search transfers by device, name or text. Press ⌘1, ⌘2 or ⌘3 to show all transfers, received items or sent items. Control-click the toolbar to customize it.
- Received files go to `~/Downloads/Selo`. Clearing history leaves them there. The engine stores identity, device settings and outstanding sends under `~/Library/Application Support/Selo`.
- Keep queued files in place and unchanged until delivery. If Selo detects an edit while waiting, it stops the transfer. Send the file again to share the new version. Failed file sends remain in recent history across restarts until cleared or displaced by newer transfers.
- Closing the window leaves Selo available in the menu bar. Quitting the app leaves file transfers and the CLI running through the background agent. Keep the app open for clipboard monitoring, notifications, call muting and automatic update checks.
- Open **Selo → Settings** (⌘,) for relay and continuity preferences. Automatic clipboard sending starts off. When enabled, Selo checks for changes once a second while there is an eligible device. It skips invitations, items marked private or transient, text over 256 KB, and automatic images over 16 MiB. You can also send clipboard text or images (up to 64 MiB) manually.
- Allow local network access for direct transfers and notifications for phone alerts. Use the menu beside a device to change **Sharing**, filter notification apps or remove the device from your network. Muting a mirrored app leaves its notifications on the phone. Dismissing one tells the phone to dismiss it too.
- This client receives other devices’ notifications and call alerts, and can
  ring a paired Android device from its menu, the menu bar popover or
  `selo ring`. It does not collect notifications or call state from other Mac
  apps, and Macs cannot be rung. Call muting uses the current audio output’s
  mute control when supported.

## Local checks

```sh
macos/check.sh
```

Run this from the repository root. Linux with Swift 6 and dbus-daemon runs the workspace checks, exercises the shared CLI against two isolated Linux services, and tests the Swift adapter against the agent in process. On a Mac or in a macOS VM, run it from Terminal in a signed-in desktop session. It tests the engine, builds and checks the app signature, runs the Swift test, then saves `macos/build/Selo.zip` and seven PNGs in `macos/build/screenshots`. The gallery uses sample devices and opens no pairing session.

In a disposable Mac test account, use `macos/check.sh --launch` to also launch the packaged app and verify the CLI connects before and after quitting the app. This opens the account’s real Selo data and can request notification access.

For just the Swift test, run `macos/test.sh` on either platform. It pairs two engines with temporary identities, verifies transfers and continuity events, then restarts both with a folder and text queued.

On a Mac, also check Finder Services, camera access, local network access, notification actions, login and sleep/wake. With a paired Android phone, ring, answer and end a call. Confirm that a previously muted output stays muted and that Selo restores an output it muted.


## Publish a Mac release

Use a Mac with Xcode, Rust, Python 3 and GitHub CLI access to the repository.
Prepare a Developer ID Application certificate and a Keychain profile for
`xcrun notarytool`. Set `DEVELOPER_ID` to the signing identity, `TEAM_ID` to the
Apple team ID and `NOTARY_PROFILE` to that profile name. Set up
[Sparkle signing](https://sparkle-project.org/documentation/publishing/) once.

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
macos/sparkle.sh
macos/build/sparkle/bin/generate_keys
```

Back up the private key securely and use the same signing key for later
releases. Only its public key goes in the app. Use a clean checkout of the
published stable GitHub tag whose version matches the workspace. To build,
notarize and publish the Mac assets for that tag, run

```sh
macos/release.py vX.Y.Z --publish
```

Omit `--publish` for a local build that still submits to Apple for notarization.
Move that build out of `macos/build/vX.Y.Z` before rebuilding the same version.
The script signs both architectures and their nested helpers, notarizes and
staples the disk image, and uses Sparkle to sign the final image and feed.
It uploads `Selo-macOS.dmg` and `appcast.xml` to the versioned GitHub release.
It also publishes a copy of the signed feed at the fixed `macos-updates`
prerelease. This keeps the feed available when another platform ships alone.
Keep the original signed files and `digests.json` in `macos/build/vX.Y.Z`.
After an interrupted upload, rerun `macos/release.py vX.Y.Z --publish --resume`.
This verifies the original pair and the GitHub checksums, uploads missing files
and stages the new feed before switching the public URL. If the switch fails,
the script attempts to restore the old feed. Never edit a signed feed or
replace a versioned download.

The [tap](https://github.com/FarisZR/homebrew-tap) reads GitHub Releases on
its usual schedule and pins the newest complete Mac image by SHA-256. Before
publishing broadly, test an upgrade on a Mac with a queued send, check
`selo --version`, then verify delivery after reconnecting the recipient.
