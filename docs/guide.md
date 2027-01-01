# Using Selo

[Android](../android/README.md) · [iPhone and iPad](../ios/README.md) ·
[Linux](../linux/README.md) · [macOS](../macos/README.md) ·
[Windows](../windows/README.md) · [Browser](../web/README.md)

## Pair your devices

Choose **Add device** (**Pair a device** on Windows) and scan the QR code
or paste the pairing link on your other device. Pairing with one device
introduces the new device to the rest.
Only pair devices you own. Files arrive without asking. Removing a device
disconnects it from the whole group.

Choose a device to send files, folders or text. Each device lists what it
accepts. If a device is offline, Selo keeps the transfer queued across
restarts. Leave the source files in place and unchanged until delivery.

A running transfer shows its speed and the time left. An offline device shows
when it was last connected.

## Updating Selo

**Selo v0.11.0 and earlier on Android** used a different app ID. Bring your devices
online and let queued transfers finish in both directions before updating.
Install the new app alongside the old one. Pairings, history and queued transfers
stay with the old app. [Pair again and test both directions](../android/README.md#moving-from-v0110-or-earlier)
before uninstalling it.

If either device runs v0.9.0 or earlier, update both devices. Paired transfers
use a [new protocol](extension-audit.md#upgrade-and-verification). For in-place
updates, pairings and queued transfers carry over. Android, GNOME and
`selo devices` show a note if connected devices report different versions.

## Agents

Install the CLI on [Linux](../linux/README.md) or [macOS](../macos/README.md#command-line)
and pair your devices. Copy the [selo skill](../skills/selo/SKILL.md) to
`~/.agents/skills/selo/SKILL.md` or your agent’s skills directory.
Run `selo devices` to see which names to use. Then ask your agent to
“Send report.pdf to my phone and check whether it arrived.”

## One-time transfers

Open **One-time transfer** (the QR button on iOS).
To receive, choose **Receive** on Android, iOS or macOS, or **Show code**
on Windows or Linux. Keep the code open while the sender scans it or uses
the one-time link.

On Android or iOS, tap **Send** and choose files or write text. Tap **Scan to send**
and scan the recipient’s code to start the transfer. If you have a link,
tap **Paste link**, then **Send**. You can switch between **Send** and
**Receive** without losing your draft. Rotating keeps the same code.
Switching back to **Send** closes it.

On a computer, paste the link and choose files or enter text. On a Mac,
choose **Send** first. The transfer appears in recent transfers as **Guest**.

Anyone with the code can send one transfer. Share it privately. It expires
after 10 minutes, when you stop receiving, or when you generate another code.
The same sender can resume the accepted transfer for up to 24 hours. Neither
device joins the other’s network or gains clipboard or notification access.

On Linux or macOS, run `selo receive` to display a QR code and link. Ctrl+C stops
waiting. To send, use one of these commands with the recipient’s link.

```sh
selo send-once "$link" picture.jpg notes.pdf
selo send-once "$link" --text "Meet at the entrance"
printf 'Meet at the entrance' | selo send-once "$link"
```

A computer can also [receive files in a browser](https://getselo.app/#receive).
Keep the tab open and download the files when they arrive. Choose **Clear files
and receive again** on a shared computer. Browser transfers use an encrypted
relay and need internet access. See the [browser guide](../web/README.md#receive-files).

## Direct connections and relays

**Connected** means a link is open right now. A paired Android phone can
also receive a push wake-up. On iPhone and iPad, keep Selo open to receive.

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

## Control media

A video playing on your tablet shows up on your phone and computer. Pause or
play it there, skip to another track or move to another position, as far as
its player allows.

| Device | Shares what it plays | Where you control the others |
| --- | --- | --- |
| Android | Yes, with **Notification access** | Media controls in the notification shade and on the lock screen, or beside the device in Selo |
| Linux | Yes, from any player that supports MPRIS | GNOME’s and Plasma’s own media controls, media keys, `playerctl` |
| Windows | Yes, from any player in the Windows media controls | Beside the device in Selo |
| macOS | No | Beside the device in Selo and in the menu bar |
| iPhone and iPad | No | Beside the device while Selo is open |

macOS and iOS offer apps no public way to see or control what other apps play.

Each device shares one player: the one that plays, or else the last one that
did. Selo sends the title, artist, app and position, but not the artwork or
the volume. None of it wakes a sleeping device. Computers connect to each
other when something starts to play. A phone or tablet takes part while it
is connected, which with Battery saver is only while you use Selo.

You can go on with something for ten minutes after a pause. Then it disappears
from your other devices until it plays again. On Linux, what plays on the
computer itself goes first and keeps the media keys: something paused on another
device disappears at once.

To keep it to yourself, turn off **Media controls** in Settings, or run
`selo config --media off`. On devices that share what they play, **Sharing**
has the same switch for a single device.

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
  reconnects. Open Selo on an iPhone or iPad to sync. Automatic clipboard
  reads on iOS are opt-in.
- **Notifications and calls:** open **Settings → Setup guide** and allow
  **Notification access** to mirror
  notifications and incoming call alerts (including VoIP apps) to your other
  devices. Dismissing a notification dismisses it on the other side, and
  answering or ending a call clears the ringing alert. Reply to supported
  messages from the mirrored notification. No call-log or contacts
  permissions are used.
- **Battery:** the device lists and `selo devices` show the battery of each
  connected device and whether it is charging. The level only travels over a
  connection that is open anyway and goes away with it. Servers do not get it.
  Linux computers need UPower to share theirs.
- **Media controls:** see what plays on a connected device and pause it from
  another one. See [Control media](#control-media).
- **Per-device toggles and call muting:** turn clipboard sync, notification
  mirroring, call alerts or media controls on or off for this device or per paired device in
  Settings (Android), the device row's sharing settings (Linux), or
  `selo config --device <NAME>`. On Linux, audio mutes automatically while a
  paired phone rings and restores afterward (`selo config --mute-on-call off`
  to disable).

### Choosing notification apps

On Android, open a device’s menu and choose **Sharing → Choose notification
apps**. Use **Send** to choose which apps can send notifications to that device
and **Receive** to choose which apps you see here. Blocked outgoing notifications
stay on your phone. Call alerts have their own switch.

Android 15 and later [may hide one-time codes](https://developer.android.com/about/versions/15/behavior-changes-all#otp_redaction)
from Selo, even with notification access. Check the original notification on
your phone if text is missing. Other sensitive messages can still appear on
paired devices. To share only selected apps, choose **Block all** under
**Send**, then turn on the apps you want for that device.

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
