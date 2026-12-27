# Selo for macOS

Requires macOS 14 or newer, Xcode 27 with its command line tools for the latest appearance, and stable Rust. On older Macs, you can build with Xcode 16 or newer. From the repository root, run

```sh
macos/build.sh release
ditto macos/build/Selo.app /Applications/Selo.app
open /Applications/Selo.app
```

Omit `release` for a development build. The script builds for the current Mac, generates Swift bindings, packages the engine in the app and signs both locally. This is an ad hoc signature for testing. Distribution outside the build machine needs a Developer ID signature and notarization.

## Using Selo

- Choose **Add device**. Scan the code on the other device or choose **Use a code** to scan with this Mac’s camera or paste a link. A link opened from another app still requires choosing **Pair**.
- Select a device to see its history. Drop files on a device to send immediately, or on **All transfers** to pick a recipient or send to all. Use ⌘O to choose files and folders and ⌘N to send text. In Finder, select files and choose **Services → Send with Selo**. The service also accepts selected text.
- Use **One-time transfer** to send or receive files or text without pairing. Keep the code open while the sender connects. A new code replaces the previous one.
- Search transfers by device, name or text. Press ⌘1, ⌘2 or ⌘3 to show all transfers, received items or sent items. Control-click the toolbar to customize it.
- Received files go to `~/Downloads/Selo`. Clearing history leaves them there. The engine stores identity, device settings and outstanding sends under `~/Library/Application Support/Selo`. Leave source files in place until delivery so a restarted Mac can reopen them.
- Closing the window leaves Selo available in the menu bar. Quitting stops delivery until the next launch. Turn on **Open at login** in Settings to keep it available after a restart.
- Open **Selo → Settings** (⌘,) for relay and continuity preferences. Automatic clipboard sending starts off. When enabled, Selo checks for changes once a second while there is an eligible device. It skips invitations, items marked private or transient, and text over 256 KB. You can also send clipboard text manually.
- Allow local network access for direct transfers and notifications for phone alerts. Use the menu beside a device to change **Sharing**, filter notification apps or remove the device from your network. Muting a mirrored app leaves its notifications on the phone. Dismissing one tells the phone to dismiss it too.
- This client receives other devices’ notifications and call alerts. It does not collect notifications or call state from other Mac apps. Call muting uses the current audio output’s mute control when supported.

## Checks

```sh
macos/test.sh
macos/screenshots.sh
```

The first command works on macOS and Linux with Swift 6. It runs two real engines with temporary identities, verifies transfers and continuity events, then restarts both with a folder and text queued. The second runs a separate Mac gallery build with sample devices, writes PNGs to `macos/build/screenshots` and exits. It does not open a pairing session.

On a Mac, also check Finder Services, camera access, local network access, notification actions, login and sleep/wake. With a paired Android phone, ring, answer and end a call. Confirm that a previously muted output stays muted and that Selo restores an output it muted.
