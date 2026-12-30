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
- Match names exactly. Use `Peer.receives` for pickers and automatic sends. For
  example, a device listing `clipboard` may have no use for
  `clipboard_image`. The receiver checks again on arrival.
- Use `set_receivable` to change one or more names together. A bad name or
  an overfull list leaves the old list intact. Supply current choices on
  startup. A user's feature settings can narrow the advertised list.
- The greeting carries the whole list in one exchange. A change updates
  connected peers only. An offline peer may have stale information until
  its next ordinary connection. Never wake a device to refresh its list.
  An explicit `send_data`, `send_data_path` or `send_live` can be the first
  contact after a change. If there is no live link, the engine checks the
  fresh greeting before sending the header or body. An offline queued
  send can therefore fail later if the peer declines that name.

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
| `send_data(peer, name, bytes)` | Queue bytes for delivery, even across restarts. Track the returned ID in `Event::Transfer` or `transfers()`. |
| `send_data_path(peer, name, path)` | Queue a file's contents under that name. Keep the file readable and unchanged until the transfer finishes, including across restarts. |
| `send_live(peer, name, bytes)` | Send once and wait for a reply. This can dial the peer. It skips the queue, wake-up push and automatic retry. |
| `next_data()` | Wait for the first pending inbox item. Use one consumer. In Kotlin and Swift, call this on a background thread. |
| `pending_data()` | Inspect the inbox without waiting or removing anything. |
| `acknowledge_data(peer, name, id)` | Remove that item locally after saving the result. Use the peer, capability and ID from the received item. |

The engine routes declared names with no typed handler to the inbox.
To handle `battery` there too, include it in `config.receives` and call
`Engine::start_with_inbox(config, &["battery".into()])`. Choosing a handler
leaves the declaration unchanged. Any name can use the inbox, including
`file` and `clipboard_image`. The app then handles their metadata and bytes
itself.

A Kotlin or Swift client using only new names can pass an empty list of
overrides and a null listener to `Selo.startWithInbox`. The
[Swift smoke test](../macos/Tests/EngineSmoke.swift) pairs such a reader.

### Small updates and large transfers

Every inbox capability accepts inline bytes and streams. For example, a
reader can send one annotation with `send_data` or a whole notebook with
`send_data_path` under the same name if both use the same schema.

```rust
let name = "org.example.reader.annotations.v1";
let metadata = serde_json::json!({"title":"Notes"});
let id = reader.send_data_path_with_metadata(
    peer.id, name, std::path::Path::new("notes.json"), metadata,
)?;
```

All three methods have a `_with_metadata` variant. The receiver gets
the JSON value in `ReceivedData.metadata`, or null if omitted. In Kotlin
and Swift, pass an optional `metadataJson` string and read the same field
on the received item. Keep metadata small. The inbox accepts up to
16 KiB of compact JSON per item.

All bodies use raw bytes. Above 256 KiB, the receiver sends a resume offset first.
`send_data` saves a private copy for retries. `send_live` streams once
from memory. `send_data_path` (`sendDataPath` in Kotlin and Swift) reads
the original file in chunks, so the whole file never needs to fit in memory.

On receipt, `ReceivedData.payload` is either `DataBody::Bytes(Vec<u8>)` or
`DataBody::File(PathBuf)` in Rust. Treat the inbox path as read-only.
**Acknowledging the item deletes its file.** Read or copy it to your
own storage first.

On a device that sleeps between transfers, drain the inbox while the
engine is already running. A Kotlin reader can handle either form when
it wakes or comes to the foreground.

```kotlin
for (item in selo.pendingData()) {
    if (item.capability != "org.example.reader.progress.v1") continue
    val input = when (val body = item.payload) {
        is DataBody.Bytes -> body.bytes.inputStream()
        is DataBody.File -> java.io.File(body.path).inputStream()
    }
    input.use { saveReadingProgress(item.deviceId, it) }
    selo.acknowledgeData(item.deviceId, item.capability, item.id)
}
```

Here `saveReadingProgress` is the application's own function. It should
validate the sender and data and return only after saving successfully.

### Delivery and processing

The inbox saves the data before confirming delivery to the sender.
The data survives restarts until the receiving app acknowledges it locally.
To tell the reader that the laptop applied the update, send a separate
receipt under a name the reader accepts.

Make processing safe to repeat. A crash can happen between saving progress
and acknowledging it. A lost reply can also leave the sender unsure about
delivery. The inbox recognizes repeats by peer, capability and message ID
while an item is pending. After removal it keeps up to 256 receipts per
capability and 1,024 in total. At capacity, it evicts the oldest receipt
from the largest group. Independent streams can arrive out of order.

The inbox holds up to 256 items total. Bodies live in private files
outside the settings database. Streams need enough free disk space. When the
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
8 MiB for the JSON header. Its length excludes all body bytes. The
`size` field gives the raw body length as an unsigned integer, including
zero. Any capability may include optional JSON `metadata`.

```json
{"type":"data","capability":"org.example.reader.progress.v1","id":"page-3","size":3,"metadata":{"book":12}}
```

With this header, send exactly three raw bytes after the JSON. Finish
the sending side and wait for a receipt. A body of up to 256 KiB follows
immediately unless the sender sets `"resume":true`. For larger bodies or
when `resume` is true, keep the sending side open and wait for `accept`.

```json
{"type":"data","capability":"org.example.reader.annotations.v1","id":"notes-7","size":524288,"metadata":{"title":"Notes"}}
```

The single offset is how many bytes the receiver already has. After
`{"type":"accept","offsets":[131072]}`, send the remaining 393,216 bytes
starting at offset 131,072, finish the sending side and wait for
`{"type":"done"}`. A retry can receive `done` immediately. Choose a fresh
ID of 1–64 ASCII letters, digits or hyphens. Keep the ID, size, metadata,
framing and contents stable on retries. The inbox cannot detect changed
stream contents of the same length.

Set `"queued":true` for durable sends and `"replay":true` when repeating
state on reconnect. These flags let handlers discard stale actions. A
live ring request works without synchronized device clocks.

Typed handlers define their own schemas and limits. Text and JSON
handlers decode up to 4 MiB in memory. The inbox can stream larger
bodies under those same names. For `text`, the body is UTF-8 text.
For `battery`, it is JSON such as `{"percent":85,"charging":true}`.
`media` carries what plays on the sender, or `null` once that ends, and
`media_control` presses a button of it, such as
`{"player":"spotify","action":"pause"}`. A device that lists `media` shows
the players of others, and one that lists `media_control` has players to
control. Both sides drop what has been paused for ten minutes. Send both live. A queued or replayed control is refused.
The `clipboard_image` handler expects an image description in `metadata`.
The `file` handler expects an array such as
`[{"path":"one","size":3},{"path":"two","size":2}]`. Concatenate the
file contents in that order. The resume offset counts bytes from the
beginning of the whole body, including across file boundaries.

Replies use the same length prefix. The inbox returns `{"type":"ack"}`
after accepting an inline item. The file and text handlers return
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
