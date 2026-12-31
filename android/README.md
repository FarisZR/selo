# Selo for Android

Requires Android 11 or later. Both versions use the same app ID. Pair with a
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

Versions up to 0.11.0 used another app ID, so newer ones install as a separate
app. Pair your devices again, then uninstall the old one.

Both builds can receive clipboard updates automatically and send with the
**Send clipboard** Quick Settings tile. Choose what to share in each device’s
**Sharing** menu. See the [user guide](../docs/guide.md) and
[privacy policy](https://getselo.app/privacy/) for permissions and storage.

Both official builds send limited crash reports to Sentry. Turn off
**Settings → About → Share crash reports** to stop sharing.

## Build from source

Needs the Android SDK with an NDK, JDK 21, and Rust with the Android targets:

```sh
rustup target add aarch64-linux-android armv7-linux-androideabi x86_64-linux-android
cd android
SELO_VERSION_NAME=0.11.0 SELO_VERSION_CODE=1100 ./gradlew assembleRelease
```

See [Google Play releases](../docs/google-play.md) for signing, bundle checks,
listing assets and reviewer instructions.
