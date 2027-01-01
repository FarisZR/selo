# Selo for Android

Requires Android 11 or later. Both downloads use `com.fariszr.selo`. Pair with a
QR code or link, then send files from Selo or the Android share menu.

- **[GitHub Releases](https://github.com/FarisZR/selo/releases/latest)** offers
  the signed APK. Download the `.apk`, open it in Downloads and tap **Install**.
  It includes optional **Automatic clipboard** from other apps on Android 13+
  using Accessibility, and a full-screen alert when you ring the phone.
  For updates, track `https://github.com/FarisZR/selo` in
  [Obtainium](https://github.com/ImranR98/Obtainium).
- The **[Google Play](https://play.google.com/store/apps/details?id=com.fariszr.selo)**
  build uses a ringing notification with a **Stop** action. It can send
  clipboard contents when you open Selo if you enable **Send clipboard on open**.

Both builds can receive clipboard updates automatically and send with the
**Send clipboard** Quick Settings tile. Choose what to share in each device’s
**Sharing** menu. See the [user guide](../docs/guide.md) and
[privacy policy](https://getselo.app/privacy/) for permissions and storage.

Both official builds send limited crash reports to Sentry. Turn off
**Settings → About → Share crash reports** to stop sharing.

## Moving from v0.11.0 or earlier

The old APK used `io.github.fariszr.selo`. Android installs the new version
as a separate app. Your pairings, transfer history and queue stay in the old app.

1. Bring your devices online and let all transfers to and from the old app finish.
2. Install the new APK or Google Play app alongside the old one. In the new app,
   open **Settings → Device name** and choose a different name so you can
   tell the two apart on your other devices.
3. Choose **Add device** and pair again. Send a test file in each direction
   and check that both arrive. Review **Sharing** for each device.
4. Once both files arrive, uninstall the old app. On another paired device,
   remove the entry with the old name.

## Build from source

Needs the Android SDK with an NDK, JDK 21, and Rust with the Android targets:

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cd android
SELO_VERSION_NAME=local ./gradlew assembleRelease
```

See [Google Play releases](../docs/google-play.md) for signing, bundle checks,
listing assets and reviewer instructions.
