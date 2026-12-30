# Build and test Selo

Start in the repository root with stable Rust. Each platform guide lists the
other tools it needs.

- [Android APK](../android/README.md#build-from-source) and [Play bundle](google-play.md)
- [iOS sideload build](../ios/README.md#build-the-sideloadable-ipa) and [simulator](../ios/README.md#run-on-a-simulator)
- [Linux CLI, Flatpak and desktop integrations](../linux/README.md#from-source)
- [Mac app, agent and CLI](../macos/README.md#build-from-source)
- [Windows installer and portable ZIP](../windows/README.md#build-from-source)
- [Website and browser receiver](../web/README.md#build)

See the [repository layout](../AGENTS.md), [client guide](extending.md),
[capability audit](extension-audit.md), [translations](translating.md)
and [release process](releasing.md).

```sh
cargo fmt --check
cargo clippy --workspace --all-targets
cargo test --workspace
python3 locales/build.py check
python3 -B .github/test_ci.py
bash tests/install.sh
node --test tests/downloads.mjs
```

## Testing the clients

The engine exposes one [event API](../crates/engine/src/lib.rs). Linux handles
those events in the daemon. Android uses the same listener for live delivery
and messages that fit in a push. `cargo test --workspace` covers the protocol,
including blocked senders and per-device notification settings.

For a client test, pair two disposable Android emulators with a test Linux
daemon on a separate session bus. Use English, distinct device names and no
other paired devices. Finish setup on both phones, grant notification and
phone permissions, and leave sharing enabled. Run this from the test bus
with the two emulator serials from `adb devices`.

```sh
python3 tests/clients.py emulator-5554 emulator-5556
```

Add `--background` with both emulators on Wi-Fi in the default connection
mode to check idle links, notification delivery and file transfers after
leaving both apps.

The test sends clipboard text, shared text and files in every direction.
It checks both receivers for each phone’s notifications, dismissals and
simulated calls, then toggles the per-app filters. It changes the test
clipboards and leaves the test files in Downloads. It requires `adb`,
`busctl` and `gdbus`.
