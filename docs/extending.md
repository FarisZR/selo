# Extending Selo

How devices agree on what to send each other, and how to add something new
without breaking the versions and clients that are already out there.

## What a device takes

Devices greet each other on every connection. The greeting lists what the
device takes right now: what its client can use, minus what the user turned off.

```json
{"type": "hello", "device": {"name": "Studio PC", "kind": "desktop",
  "receives": {"file": {}, "text": {}, "clipboard": {}, "org.example.todo": {}}}}
```

- **Send only what is listed.** A name that is missing is not taken.
- The object behind a name is for details, such as the largest image a device
  takes. There are none yet. Ignore the ones you do not know.
- The list is not a permission. What a device is sent is decided under sharing,
  by the owner of the sending device.
- It can change at any time, and a new greeting replaces it. A peer can be
  behind for a moment, so the receiver checks again.
- No list means an older version of Selo, which takes `file`, `text`,
  `clipboard`, `notification` and `call`. The switches in `accepts` are for those
  versions too.

## Names

Lower-case letters, digits, `.`, `_` and `-`, at most 64 characters, and at most
64 names. Selo's own names have no dot. Other clients start theirs with a domain
they own, like `org.example.todo`.

## Everything gets an answer

A message that a device does not know, cannot read or does not take is answered
with a refusal:

```json
{"type": "reject", "code": "not_taken", "reason": "The other device doesn’t accept this. It may need a newer Selo."}
```

`code` is for programs and `reason` for people. A refusal is final: do not try
again and keep the connection. Silence looks like a broken connection. A push
has no answer, so one that is not taken is dropped.

## Adding something new

1. Give it a new name and a message of its own. Older devices drop a field they
   do not know and report success, so a new field may only add something that
   can be missed. A new value for an existing field counts as new content too.
2. Add the name to `content` in `crates/engine/src/proto.rs`, and to
   `Msg::content` and `WakePayload::content`. That makes the engine refuse it
   where it is not taken. Leave `BASIC` alone: it says what older versions take.
3. Decide in `Features::allow` which switch covers it. Without a line there it is
   never sent.
4. Let each client that can use it list it when it starts the engine. Use
   `set_receivable` for a lasting change later on. A server lists nothing that
   needs a screen.
5. Send it with `targets_for`, and show it only for devices that list it
   (`Peer.receives`). On a phone, look at the list before starting the engine for
   something nobody asked for.
6. Test it against a device that does not take it, one where it is turned off,
   and an older version.

## Other clients

A client can build on `crates/engine` and start it with its own list. Names that
only two clients know are already passed on, but the engine has no message yet
that carries their content.
