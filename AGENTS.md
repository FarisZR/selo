# Selo, native clients

Send files between your own paired devices. The rules that shape everything:

- **Idle costs nothing.** On Android no process, service, socket or timer runs
  while nothing is being transferred. A paired device wakes the phone with a
  Web Push message sent straight to its push service. On Linux one small
  daemon keeps one connection to a relay.
- **Pair once, then never ask.** Paired devices are trusted. Files arrive
  without a prompt and a tap on a device sends at once.
- **Nothing is lost.** Every transfer resumes where it stopped, and one for an
  unreachable device waits in a queue that survives restarts.
- **Send only what is taken.** Every device lists what it takes, and a client
  leaves out what it has no use for. Use the shared data envelope for
  every capability. Give incompatible schemas distinct names.
  See `docs/extending.md`.
- **No server of ours.** Pairing is a QR code or link, addresses come from
  iroh's discovery, wake-ups go through the platform's push service.

## Layout

- `crates/engine`: everything about devices and transfers. No UI, no platform.
- `crates/ffi` exposes the engine to Kotlin and Swift through UniFFI.
- `crates/commands` provides the shared Linux and macOS CLI.
- `crates/selo`: Linux daemon and command line. `src/bus.rs` is the D-Bus
  contract that the desktop pieces use.
- `android`: Kotlin and Jetpack Compose app.
- `linux` holds the GTK app, GNOME and Plasma integrations and installers.
- `macos` holds the Mac app, CLI and per-user agent.
- `ios` holds the iPhone and iPad app and optional Share extension.
- `windows` holds the Windows app, Rust bridge, installer and updates.
- `web` holds the site and one-time browser receiver.
- `skills/selo` explains how an agent can use an installed CLI.

## Style

- Small and plain. No abstraction without a second user, no dependency for
  what a few lines do. Comments say why, not what.
- User-facing text is short, concrete, in sentence case, without jargon:
  "Waiting for Tablet", not "Peer unreachable".
- Commits follow Conventional Commits with short messages.

## Checks

- `cargo test --workspace`, `cargo clippy --workspace --all-targets`,
  `cargo fmt --check`
