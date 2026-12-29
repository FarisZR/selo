# Capability audit

An e-ink reader should be able to pair, declare just
`org.example.reader.progress.v1`, and exchange reading progress without
a change to Selo. The [runnable example](../crates/engine/examples/reading_progress.rs)
uses two clients with that one capability. The [client guide](extending.md)
covers the API and wire format.

## Findings and changes

| What blocked independent clients | Resolution |
| --- | --- |
| The old engine could advertise a new name but had no way to deliver its bytes. The message enum determined what could arrive. | Every paired delivery uses a [data frame](../crates/engine/src/proto.rs) with a name and ID. Any declared [inbox](../crates/engine/src/data.rs) capability can carry inline bytes or a resumable stream. |
| A missing list implied support for files, text, clipboard, notifications and calls. The parser favored certain names when space ran out. | Only explicit entries count. Invalid entries are skipped. A missing or unreadable list is empty. All names share one limit and grammar. Invalid local updates fail as a unit. |
| Some content traveled as part of the greeting or as an implied reply. A targeted copy required a second compatibility flag. | A [greeting](../crates/engine/src/engine.rs) establishes the current declaration before a link is used. Clipboard replay travels separately. Notification dismissals and ring status have their own names. Targeted copies stay with their intended recipients. |
| A phone or desktop could present a reader as a destination for an unsupported action. | Clients list their own handlers and use the advertised names to filter destinations. The engine rechecks before writing and on receipt, including after reconnects. |
| An application using the native bindings would have to modify the engine to receive a new event type. | [Rust](../crates/engine/src/data.rs) and [UniFFI](../crates/ffi/src/lib.rs) expose queued sends, live sends and a persistent inbox. A client using only the inbox can start without implementing a typed listener. |

## Where the boundary belongs

Pairing, device identity, address exchange, mesh membership, waking,
framing and delivery receipts are shared protocol operations. A device
with an empty receive list can use them and can send to others.

A capability names a contract between clients. A JSON battery reading,
a UTF-8 note and an arbitrary binary reading position all use the same
declaration. No prefix, publisher, platform or version string grants a
capability. Clients can use a typed handler or interpret inbox data
themselves. Both small and large messages work under one name. The engine
handles stream lengths, resume offsets and storage. Clients still agree
on the schema. For example, the file and clipboard image handlers each
expect specific metadata alongside the stream.

The earlier extension proposal would have added a separate marker and message
for third-party content. That would have left two ways to introduce a
feature. The pre-launch protocol uses one rule for any publisher. A new
incompatible schema gets a fresh name. The two sides can offer both
names while they transition. An older client can keep using the names
it understands.

## What negotiation costs

The initial list travels inside the pairing and greeting messages that
already establish a link. No per-capability request, probe, keepalive,
timer or worker is needed. A nonempty compact list costs the bytes of its
names plus six JSON punctuation bytes per entry and one more byte for
the object, excluding the field name. For example, the value
`{"file":{},"text":{},"clipboard":{}}` occupies 36 bytes.

For an Android example, enable clipboard, notifications and calls and
leave ring requests and notification actions off. Serializing only the
capability fields as a compact JSON object took 199 bytes before this
change and takes 150 now. The old object repeated settings in `accepts`
and included `private_clipboard`. The new object has nine explicit names,
including `notification_dismiss` and `ringing`. If a wake target is
present, `"inline":true` adds 14 bytes including the comma, for a net
saving of 35 bytes in that greeting with all other fields held equal.

On a running connection, a change to the effective list sends one updated
greeting and gets one reply. That exchange omits the mesh and does not
replay a clipboard. Reapplying the same settings sends nothing. A peer
that is offline learns about changes on the next normal connection.
The cost of avoiding wake-ups is that offline device pickers can briefly
show a stale choice or miss a new one. A stale choice cannot bypass the
receiver's check.

Active links still carry the names and parse them. Delivery has its own
cost. All paired bodies follow the JSON header as raw bytes. Any name can
include JSON metadata. Up to 256 KiB can arrive with the header. Larger
bodies and path sends wait for a single resume offset, even when the
receiver splits the body into several files. Queued bytes need a private
copy for retries. `send_data_path` reads an existing file in chunks and requires
it to remain unchanged until completion. Opening a link to deliver a
clipboard copy suppresses replay of that copy to the same peer while
delivery is in progress.

No hardware power measurement is implied. Android's
[network access guidance](https://developer.android.com/develop/connectivity/network-ops/network-access-optimization)
explains why creating an extra radio session for a small update is
particularly expensive.

## Design guidance

- [RFC 6709, section 3](https://www.rfc-editor.org/rfc/rfc6709.html#section-3)
  recommends keeping extension mechanisms proportionate to known needs.
  Selo has one way to add application data. Clients need no registry,
  schema download or range of protocol versions for each name.
- [RFC 9170](https://www.rfc-editor.org/rfc/rfc9170.html#section-3)
  explains why extension mechanisms need regular use. Everyday files and
  clipboard traffic exercise the same declaration and delivery path a
  reader uses.
- [RFC 9413](https://www.rfc-editor.org/rfc/rfc9413.html#section-4)
  calls for predictable handling of unknown input. The client guide
  specifies what to ignore, what to refuse and when a retry makes sense.
- The [CloudEvents identity rule](https://github.com/cloudevents/spec/blob/v1.0.2/cloudevents/spec.md#id)
  and [AWS guidance on safe retries](https://aws.amazon.com/builders-library/making-retries-safe-with-idempotent-APIs/)
  informed the inbox design. Selo scopes IDs to the authenticated peer and
  capability. The inbox checks size and metadata on retries, and checks
  the bytes of inline bodies by fingerprint. Stream retries must use
  the original bytes because equal lengths alone cannot detect a change.

## Trust and delivery

- Declaring a name means accepting it from paired peers. Pairing is the
  trust boundary, including membership acquired through the mesh. The
  sender chooses the recipient. The native clients' sharing preferences
  further restrict automatic sends. Applications that need narrower
  access must check the authenticated peer and validate their payloads
  before taking action. Incoming names cannot install code.
- Durable sends keep the same ID across retries. The inbox commits the
  message before sending a receipt. The application gets inline bytes or
  a private file path. Acknowledging the item locally also deletes its file.
  The inbox holds up to 256 items. Each body has a private file, so a
  settings change never rewrites those bytes. Startup removes unreferenced
  inbox files left behind by a crash. A full inbox delays a
  queued send. A live send has one attempt and can have an uncertain
  outcome if its reply disappears.
- Treat retries as possible. Pending inbox items are deduplicated and
  the store remembers up to 256 receipts per capability and 1,024 total.
  At capacity, it evicts the oldest receipt from the largest group. A
  receipt cannot promise that an independent application has applied a
  change. Applications own conflict resolution, ordering and side effects.
- A push can wake a sleeping peer to establish a link. Platforms that
  handle small events while the engine is stopped can send the same
  capability name and JSON body directly in the push. The generic inbox
  receives its bytes over the paired link. A guest code authorizes one
  file or text transfer and cannot write to the inbox.

## Upgrade and verification

This is a pre-launch wire break. Upgrade both ends of a pairing to the
new paired protocols. Existing identities, pair records, partial files
and file or text queues remain readable. A saved declaration can guide
pickers and automatic sends. An explicit application send can reconnect
even if the cached list lacks its name. The fresh greeting controls delivery.
No future protocol bump is needed just to publish a capability.

Upgrade the Linux daemon and its desktop components together. Each
`ListDevices` row now includes the receive list as its fifth field.
This replaces the separate `DeviceReceives` call and keeps the picker
and its filter on the same snapshot. The CLI exposes the names through
`selo devices --json`.

- [Independent client and mesh tests](../crates/engine/tests/mesh.rs)
  exercise a reader speaking framed JSON, exact names, a client with no
  file support, typed and byte handlers for the same name, withdrawal,
  retries, both endpoints restarting and a refusal on a working link.
- [Transfer tests](../crates/engine/tests/transfers.rs) cover full inboxes,
  permanent refusals, previous queue records and interrupted transfers.
- [Engine tests](../crates/engine/src/engine.rs) cover missing and malformed
  lists, oversubscribed lists, version mismatch and private clipboard replay.
