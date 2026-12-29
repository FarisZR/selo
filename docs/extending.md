# Building a Selo client

An e-ink reader can exchange reading progress without implementing file
transfers, a clipboard or phone notifications. Pick a name, agree on the
bytes it carries and list it on each device that can use those bytes. The
same rules apply to `file`, `clipboard`, `battery` and every name you add.

Try the [reading progress example](../crates/engine/examples/reading_progress.rs)
from the repository root.

```sh
cargo run -p selo-engine --example reading_progress
```

It pairs two local engines in temporary directories. The reader sends
`{"book":"The Odyssey","chapter":3}`. The laptop saves the update and prints
`The Odyssey · chapter 3`. Both list just `org.example.reader.progress.v1`.

## Declare what you take

Set [`Config::receives`](../crates/engine/src/lib.rs) in Rust or pass the
same list to [`Selo.start`](../crates/ffi/src/lib.rs) in Kotlin or Swift.
Use `[]` for a device that only sends. A device can send something it never
receives.

A laptop that also takes files and battery readings advertises this
`device.receives` in its greeting.

```json
{"file": {}, "battery": {}, "org.example.reader.progress.v1": {}}
```

- Each greeting replaces the list. An empty, missing or malformed list
  enables nothing. Each entry needs a valid name and an object. Send `{}`
  for that object and ignore details you don't recognize.
- Use up to 64 distinct names, each 1–64 ASCII characters. Use lowercase
  letters, digits, `.`, `_` and `-`. Leave no empty parts between dots or at
  either end. A reverse domain helps avoid collisions. No central registry
  or engine change is required.
- Match names exactly. Check `Peer.receives` before offering a send. For
  example, a device listing `clipboard` may have no use for
  `clipboard_image`. The receiver checks again on arrival.
- Use `set_receivable` to change one or more names together. A bad name or
  an overfull list leaves the old list intact. Supply current choices on
  startup. A user's feature settings can narrow the advertised list.
- The greeting carries the whole list in one exchange. A change updates
  connected peers only. An offline peer may have stale information until
  its next ordinary connection. Never wake a device to refresh its list.

Pairing identifies the device. A receive list tells you what it understands.
The sender decides what to share and with whom. Check the authenticated
peer before acting on a message. A name or an identity inside the payload
cannot establish who sent it.

## Exchange bytes

The [Rust API](../crates/engine/src/data.rs) and
[UniFFI bindings](../crates/ffi/src/lib.rs) take bytes directly. Your app
owns the encoding, validation and meaning of each update. For reading
progress, define how both clients identify a book, count chapters and
resolve changes made on two offline devices.

| Operation | When to use it |
| --- | --- |
| `send_data(peer, name, bytes)` | Queue an update that should survive a restart. The returned ID tracks the outgoing transfer. Observe `Event::Transfer` or `transfers()` for the result. |
| `send_live(peer, name, bytes)` | Send once and wait for a reply. This can dial the peer. It skips the queue, wake-up push and automatic retry. |
| `next_data()` | Wait for the first pending inbox item. Use one consumer. In Kotlin and Swift, call this on a background thread. |
| `pending_data()` | Inspect the inbox without waiting or removing anything. |
| `acknowledge_data(peer, name, id)` | Remove that item locally after saving the result. Use the peer, capability and ID from the received item. |

The engine routes declared names with no typed handler to the inbox.
For a name with an inline handler, such as `battery`, you can choose the
same inbox with `Engine::start_with_inbox(config, &["battery".into()])`.
Include `battery` in `config.receives` too. Choosing a handler leaves the
declaration unchanged. File and clipboard image streams use their own
streaming handlers. A Kotlin or Swift client using only the inbox can pass
an empty list of overrides and a null listener to `Selo.startWithInbox`.
The [Swift smoke test](../macos/Tests/EngineSmoke.swift) pairs a reader
that does exactly this.

On a device that sleeps between transfers, drain the inbox while the
engine is already running. A pending item survives shutdown. There is
no reason to poll or keep a service alive to wait for the next update.
For example, a Kotlin reader with just the progress capability can use
this in its normal wake or foreground handling.

```kotlin
for (item in selo.pendingData()) {
    if (item.capability != "org.example.reader.progress.v1") continue
    saveReadingProgress(item.deviceId, item.payload)
    selo.acknowledgeData(item.deviceId, item.capability, item.id)
}
```

Here `saveReadingProgress` is the application's own function. It should
validate the sender and data and return only after saving successfully.

**Delivery and processing happen separately.** The inbox writes the bytes
to disk before replying to the sender. They stay there across restarts
until the receiving app acknowledges them locally. To tell the reader
that the laptop applied the update, send a separate receipt under a name
the reader accepts.

Make processing safe to repeat. A crash can happen between saving progress
and acknowledging it. A lost reply can also leave the sender unsure about
delivery. The inbox recognizes repeats by peer, capability and message ID
while an item is pending and for a bounded history after removal. Independent
streams can arrive out of order.

Inline payloads can contain zero to 4 MiB of arbitrary bytes. The shared
inbox holds up to 256 messages and 16 MiB of Base64 payloads. When the
inbox is full, a queued send waits and retries. A live send returns an
error. Keep the engine's data directory private. It contains the identity
key, queued sends and pending messages.

## Evolve a capability

If an update needs a new interpretation, give it a new name. A reader
that can decode both `org.example.reader.progress.v1` and
`org.example.reader.progress.v2` lists both. Send one version both ends
understand. If there's no match, skip that update. Other capabilities
keep working. Only add fields to an existing schema when an older
receiver can safely ignore them.

## Implement the paired wire protocol

The pre-launch change to a common data frame requires both ends to speak
`selo-link/2`. Pairing uses `selo-pair/2` and introductions use
`selo-intro/2`. One-time guest transfers use `selo-once/1` and stay limited
to files or text. Adding an application capability leaves these protocol
versions alone.

After pairing, exchange `hello` messages on the authenticated link. For each
delivery, open a bidirectional QUIC stream. Write a four-byte unsigned
big-endian length and that many bytes of UTF-8 JSON. Frames are limited to
8 MiB. For an inline message, finish the sending side after the frame.

```json
{"type":"data","capability":"org.example.reader.progress.v1","id":"page-3","payload":"eyJib29rIjoiVGhlIE9keXNzZXkiLCJjaGFwdGVyIjozfQ=="}
```

The example above is 136 bytes without a trailing newline. Its length
prefix is `00 00 00 88`. Encode the payload with standard Base64 and
include padding when needed. Choose a fresh ID of 1–64 ASCII letters,
digits or hyphens. Reuse it only to retry the same bytes. A sender
repeating previously shared state on reconnect may set `"replay":true`.
The original message ID and payload stay the same.

Every capability uses the same frame. For `text`, the decoded payload is
UTF-8 text. For `battery`, it is JSON such as
`{"percent":85,"charging":true}`. For `file` and `clipboard_image`, set
`"stream":true`. The payload describes the files or image. Keep the stream
open and wait for `accept` with byte offsets before sending raw bytes.

Replies use the same length prefix. The inbox returns `{"type":"ack"}`
after accepting an item. The file and text handlers return
`{"type":"done"}` on completion. A refusal ends that request and leaves
the link usable. Read `code` in software and show `reason` to the user.

```json
{"type":"reject","code":"not_taken","reason":"The other device doesn’t accept this. It may need a newer Selo."}
```

Expect `not_taken` for undeclared, disabled or unreadable content. Stop
retrying that delivery. A full inbox returns `busy`. A broken or oversized
frame can end the stream without a reply. Rust clients can downcast an
error from `send_live` to `selo_engine::Refused` to inspect its code.
The bindings expose `NotTaken` and `Busy` for these refusals.

See the [wire definitions](../crates/engine/src/proto.rs), the
[independent reader test](../crates/engine/tests/mesh.rs) and the
[capability audit](extension-audit.md).
