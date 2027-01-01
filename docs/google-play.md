# Google Play release

Selo uses `com.fariszr.selo` on both channels. The Play bundle supports
Android 11 and later, targets API 36 and includes arm64-v8a, armeabi-v7a and
x86_64. The direct APK also includes the optional Accessibility clipboard
service and full-screen ringing. Neither build requests a battery exemption.

## Before the first upload

1. In Play Console, verify the developer account and package ownership.
   Create a free app in **Tools**. Use the [English listing](../store-assets/README.md)
   and confirm that `apps@remal.org` receives Selo support requests.
2. Deploy the site and check the [privacy policy](https://getselo.app/privacy/)
   and [support contact](https://getselo.app/privacy/#contact) in a signed-out
   browser. Use the policy URL in Play Console. The [Android downloads](https://getselo.app/#android)
   link directly to the [Google Play listing](https://play.google.com/store/apps/details?id=com.fariszr.selo)
   using the app ID.
3. In [Play App Signing](https://support.google.com/googleplay/android-developer/answer/9842756),
   choose the option to provide the existing app signing key. Follow the
   Console's PEPK instructions privately. **Verify the app signing certificate
   before the first rollout.** In-place updates between GitHub and Play
   require the same app ID (`com.fariszr.selo`) and signing identity.

APKs through v0.11.0 used `io.github.fariszr.selo`. Even with the same key,
Android installs the new app separately. Follow the [migration steps](../android/README.md#moving-from-v0110-or-earlier)
before removing the old app.

The release workflow checks the APK signing certificate against this SHA-256
fingerprint.

```text
4d35077fcc9d57acba39a2c2d1dc19717fbc29f4f0566488b63d212d2748cf54
```

The upload key signs the AAB sent to Google. A separate upload key can be
registered in the Console. To use one in Actions, set all four repository
secrets together, `SELO_PLAY_KEYSTORE_BASE64`, `SELO_PLAY_KEYSTORE_PASSWORD`,
`SELO_PLAY_KEY_ALIAS` and `SELO_PLAY_KEY_PASSWORD`. Leaving all four unset
uses the existing APK signing credentials. Keep keystores and passwords out
of source control and build artifacts.

## Build and promote

The [release workflow](../.github/workflows/release.yml) publishes the APK
on GitHub. Stable `vX.Y.Z` tags also produce the **selo-playstore-aab**
Actions artifact for seven days. Download and unzip it, then use
`app-play.aab` in the internal track. There is no automatic Play upload.
Prereleases skip Play. CI uses a disposable key and a single ABI for checks.

For a local bundle, follow the [Android build prerequisites](../android/README.md#build-from-source).
Provide `SELO_KEYSTORE_FILE`, `SELO_KEYSTORE_PASSWORD`, `SELO_KEY_ALIAS`
and `SELO_KEY_PASSWORD` in the environment. The Gradle build also accepts
`storeFile`, `storePassword`, `keyAlias` and `keyPassword` in the ignored
`android/keystore.properties`. Use a private, absolute keystore path.

```sh
node store-assets/check.mjs
cd android
# Example only. Check the highest code on every track before choosing a version.
export SELO_VERSION_NAME=0.12.0 SELO_VERSION_CODE=1200
./gradlew --no-configuration-cache verifyPlayBundle lintPlay
jarsigner -verify -strict -keystore "$SELO_KEYSTORE_FILE" -storepass:env SELO_KEYSTORE_PASSWORD \
  app/build/outputs/bundle/play/app-play.aab "$SELO_KEY_ALIAS"
```

The final command uses the environment variables. The version code is
`major * 10000 + minor * 100 + patch`, with minor and patch in 0–99.
Choose a code above 900 and above all earlier uploads. Promote the same
tested bundle across tracks. Give changed binaries a new code.

## App access and declarations

All features are accessible without credentials, payments or a special
region. Give reviewers these instructions.

> Open the current version of Selo on two devices you control. Choose
> **Add device** on both. Show the code on one device and scan it on
> the other, or paste the pairing link. Skip optional setup with **Continue** or
> **Done**. Tap the paired device to send a file. Use its menu for
> **Send clipboard**, **Sharing** and **Ring**. Ring plays a loud sound
> on the receiving Android device. Tap **Stop** to silence it.
>
> To test without a second install, open [Receive files](https://getselo.app/#receive)
> on a computer. On Android choose **One-time transfer → Send**, select a
> file and scan the browser code. Keep the receiver open. Use a fresh code
> each time. Codes expire in ten minutes.

Declare no ads and no account creation. Complete the content rating, target
audience, countries, app access and other applicable policy questionnaires
for this publisher. The app allows private exchanges with paired devices
and one-time recipients. It has no public feed or searchable profiles.

### Foreground services

Use the [review recording](assets/play-review.mp4) for the
[foreground service declarations](https://support.google.com/googleplay/android-developer/answer/13392821).
Provide a link that opens without a login and check it in a signed-out
browser. The video shows the Play build on Android with sample devices.

| Type and video position | What starts it and why it must run | What stops it |
| --- | --- | --- |
| `connectedDevice` · 0:00 | Pairing enables Auto. It watches for Wi-Fi and maintains network connections to trusted devices. Interruption delays incoming transfers and status updates. A quiet notification shows connection status. | Select **Settings → Background connection → Battery saver** or remove the last device. |
| `dataSync` · 0:17 | A user sends a file or a trusted device initiates delivery. The service and foreground worker finish transfers, including retries, and show progress. Interruption pauses the transfer until the next opportunity to resume. | Complete or cancel the transfer. If Android times out the service, unfinished work is parked for retry. |
| `mediaPlayback` · 0:33 | The owner taps **Ring** on another paired device. The receiving phone plays a locating sound and vibrates. Interruption prevents the owner from finding it. | Tap **Stop** on the phone or requesting device, or wait five minutes. Disable **Find this device** to opt out. |

### Permissions and Data safety

Use the [policy](../web/static/privacy/index.html) and the [Data safety definitions](https://support.google.com/googleplay/android-developer/answer/10787469)
to review the final build and providers before attesting.

| Data or permission | Handling to review |
| --- | --- |
| Crash logs | Declare optional collection under **App info and performance → Crash logs**, for **Analytics** (diagnosing crashes). Signed production builds send the exception type, Selo code locations and version to Sentry over HTTPS. Reports are retained. Review the service-provider exception for sharing. Verify **Settings → About → Share crash reports** stops delivery. |
| Device or other IDs | Treat public discovery identifiers and push subscription identifiers as collected for app functionality. Review IP addresses, relay discovery, delivery metadata, provider retention and whether each provider qualifies as a service provider. Discovery can publish reachability information. Push registration occurs for paired devices. Do not mark the entire app as collecting nothing. |
| Files, text, clipboard, battery, media, notifications and calls | Only the sending and receiving devices can read end-to-end encrypted payloads. Apply the encrypted-content exception only to those contents. Relays and push services can see metadata. Verify the bundled UnifiedPush connector and embedded FCM distributor independently. |
| Optional phone and notification access | **Setup guide** explains background sharing before the system request. Phone state reports call status. Notification access can include messages, caller details, replies and dismissal actions. It also gives access to the title, artist and playback controls of what plays, which **Media controls** turns off. Users can filter apps under **Sharing**. No contacts, SMS or call-log permission is requested. |
| Camera, local network and files | QR scanning happens locally. A link works without a camera. Nearby discovery connects devices over the local network. The Android picker grants access to selected files. The app has no broad storage permission. |
| Deletion and retention | Remove a device to revoke trust, clear finished history, and delete downloads separately. Clearing app storage deletes local app data. Other devices keep their copies. There is no Selo account to delete. |

## Release checks

- Install from the internal track on a phone and tablet. Check Play’s
  pre-launch report, native library alignment and signing certificate in
  App integrity.
- **Migration from v0.11.0 or earlier.** Pair the old APK with another
  device and let queued transfers finish both ways. Install the Play build
  alongside it. Confirm the new app starts without the old pairings, history
  or queue. Pair again and verify a file arrives in each direction before
  uninstalling the old app.
- **In-place update.** Start with a direct APK that uses `com.fariszr.selo`,
  the same app signing certificate and a lower version code than the Play
  build. If no GitHub release qualifies, build that APK locally with the
  release key. Pair a device, take it offline and queue a file. Update from
  the internal track. Check that the pairing and history remain and that the
  file arrives when the device reconnects.
- Skip setup and test file transfer both ways. Test screen-off delivery on
  Wi-Fi and mobile data, reconnect after a restart, retry an interrupted file
  and check local-only delivery. Test FCM and a separate UnifiedPush provider.
- Check that automatic outgoing clipboard, notification and phone-state
  sharing wait for opt-in, including after an APK upgrade. Test manual sends,
  sensitive clips, reply, dismissal, per-device exclusions and revocation.
  On Android 15 or later, compare a normal message with a sample one-time
  code. Android [may hide the code](https://developer.android.com/about/versions/15/behavior-changes-all#otp_redaction)
  from Selo. Check Ring and Stop on a locked device.
- If the [personal-account testing rule](https://support.google.com/googleplay/android-developer/answer/14151465)
  applies, keep at least 12 testers continuously opted in to a closed test
  for 14 days before applying for production access. Review feedback and
  outstanding Console warnings before rollout.
