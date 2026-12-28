# Selo for iPhone and iPad

Requires iOS or iPadOS 26. The SwiftUI app and Share extension use the same
Rust engine as Android and Linux, through generated UniFFI bindings.

## Run on a simulator

Use Xcode 26 with an iOS 26 Simulator runtime, XcodeGen and stable Rust.
From the repository root on an Apple silicon Mac, run

```sh
brew install xcodegen
rustup target add aarch64-apple-ios-sim
./ios/native.sh simulator
cd ios
xcodegen generate
open Selo.xcodeproj
```

Choose the Selo scheme and an iPhone or iPad. On an Intel Mac use the
`x86_64-apple-ios` Rust target. Regenerate the project when source files
are added or removed. Run the native script again after changing Rust.
The archives for the device and simulator use separate directories.

CI builds the app and Share extension for iOS source changes. Edits to the
Swift integration test or the shared files it exercises run that test on Linux.
The native library and generated bindings are cached separately for each
platform. To launch the simulator and capture screenshots on GitHub, choose
**Actions → iOS → Run workflow**.

To run the walkthrough from the repository root, build the simulator
archive and run `./ios/simulator.sh`. It checks that the extension is embedded,
captures example screens and launches the app with a fresh Rust identity. See
`ios/Screenshots`. Sample devices and the nonfunctional QR code are compiled
only for debug simulator builds. The script uses an iPhone 17 Pro simulator.

## Run on a device

```sh
rustup target add aarch64-apple-ios
./ios/native.sh device release
cd ios
xcodegen generate
open Selo.xcodeproj
```

Select your development team for both targets. Set `SELO_ID` in
`project.yml` to a bundle identifier you control and regenerate. Register the
App Group `group.<SELO_ID>` for the app and `.share` extension. Both must have
the same group for a shared identity, device list, queue and inbox. Unsigned
simulator builds can run with private storage when groups are unavailable.

## Use

- Choose **Add device** on either device. Keep the code visible and scan
  it on the other device, or copy and paste the pairing link. Opening a
  `selo://pair/…` link from outside Selo asks before granting trust.
- To send without pairing, tap the QR button for **One-time transfer**.
  Choose files or enter text, then scan the recipient’s code or paste the
  link. On the other device, choose **Receive** and leave the screen open.
  A code accepts one transfer and expires after ten minutes.
- Tap a device or **All devices** to pick files. The menu also sends photos,
  videos, text and clipboard contents, and lets you ring a paired Android
  device to find it. From other apps choose **Share → Selo**.
  If no device is paired yet, save the items and select a recipient in Selo
  after pairing.
- Received files appear in **Files → On My iPhone → Selo** (or **On My iPad**).
  Tap a transfer to preview it, copy text or open a web link. Clearing Recent
  keeps the files. Offline transfers stay queued until delivered or cancelled.
- Long-press the app icon to send to a paired device. Add Selo’s **Send
  clipboard** action to Shortcuts for use in Control Center. Automatic reads
  on open are opt-in because iOS may ask for paste access and copied secrets
  cannot always be distinguished from ordinary text. Both text and images are
  supported (up to 16 MiB automatically, 64 MiB manually).
- Under **Settings**, rename the device, set a relay server, review notification
  access and choose what to share. Select a device and open **Notification
  apps** to filter incoming alerts by app. Selo remembers names and choices
  for paired devices, without storing alert contents.

## Background and notification limits

Open Selo on the receiving iPhone or iPad. Selo keeps the screen on during
transfers and while displaying a pairing code. To wait for incoming files,
enable **Settings → Keep screen on while waiting** and leave Selo visible.
Switching apps restores Auto-Lock.

Selo reconnects when you return and tells paired Android devices they can
retry queued sends. It checks for local clipboard changes before applying
older text from a reconnect. Reading the clipboard automatically is opt-in.

There is no push provider server. Android Web Push subscriptions cannot wake
a suspended native iOS app. Because iOS also restricts loud background alerts
to apps with Apple’s critical alerts entitlement, iPhone and iPad can ring
paired Android devices but cannot be rung themselves. A send can continue with
system-granted background time. The queue retries when iOS schedules processing
or when Selo reopens.

Your other devices see the battery of this one only while Selo is connected.

While running, Selo receives mirrored peer notifications, sends dismissals
back and shows incoming call alerts. CallKit supplies active call state,
without caller information. Selo cannot read ordinary notifications posted
by other iOS apps. Check camera scanning, the share sheet, call transitions,
background time and paste permissions on a signed device.

## Swift integration check

Run `ios/test.sh` on Linux with Swift 6 and Rust installed. It builds the
host archive, generates Swift bindings, starts two real engines and checks
pairing, preferences, exclusive access to a shared identity, delivering an
import after the first session stops, preserving same-name downloads, clearing
history, sending text, clipboard text and images, notification filters, unpairing
and one-time file and text transfers.
