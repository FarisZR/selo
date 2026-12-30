---
name: selo
description: Use the Selo CLI on Linux or macOS to send files, folders, text or links to the user’s paired devices and check delivery.
---

Run `selo devices --json` and match the requested device by name or ID. Ask if
the target is unclear. Paired devices accept files automatically. Use `--all`
only for an explicit broadcast.

- Files or folders — `selo send --json --background -d "$device" -- "$path"`
- Text or a link — `selo text --json --background -d "$device" -- "$text"`

Report `queued` as pending. Keep the source in place and check the returned
IDs in `selo transfers --json` before claiming delivery or retrying.
