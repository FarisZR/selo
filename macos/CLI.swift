import Foundation

// clap validates the options before any connection to the user's agent.
struct CLI {
    private let options: [String: Any]
    private let json: Bool
    private let write: (String) -> Void
    let help: String?

    init(_ arguments: [String], write: @escaping (String) -> Void = { print($0) }) throws {
        let parsed = try parseCli(arguments: ["selo"] + arguments)
        guard let args = try JSONSerialization.jsonObject(with: Data(parsed.utf8)) as? [String: Any] else {
            throw Problem("Cannot read the command.")
        }
        help = args["help"] as? String
        options = args["command"] as? [String: Any] ?? [:]
        json = args["json"] as? Bool ?? false
        self.write = write
    }

    private func string(_ key: String) -> String? { options[key] as? String }
    private func flag(_ key: String) -> Bool { options[key] as? Bool == true }
    private func on(_ value: Bool) -> String { value ? "on" : "off" }

    private func output(_ value: Any) throws {
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        write(String(decoding: data, as: UTF8.self))
    }

    private func input() throws -> String {
        if let text = string("text") { return text }
        guard isatty(STDIN_FILENO) == 0,
              let text = String(data: FileHandle.standardInput.readDataToEndOfFile(), encoding: .utf8),
              !text.isEmpty else { throw Problem("Enter text or pipe it on standard input.") }
        return text
    }

    private func pick(_ devices: [Device], _ label: String?) throws -> Device {
        guard !devices.isEmpty else { throw Problem("No devices yet. Run 'selo pair' to add one.") }
        var matches = devices
        if let label {
            matches = devices.filter { $0.id == label || $0.name.lowercased() == label.lowercased() }
            if matches.isEmpty { matches = devices.filter { $0.name.lowercased().contains(label.lowercased()) } }
        }
        guard let first = matches.first else { throw Problem("No device has that name.") }
        guard matches.count == 1 else {
            throw Problem("Choose one device with --device. See 'selo devices --json' for IDs.")
        }
        return first
    }

    private func targets(_ remote: Remote, clip: Bool = false) throws -> [String] {
        let devices = try remote.call(.devices, as: [Device].self)
        let labels = options["device"] as? [String] ?? []
        if labels.isEmpty {
            if !devices.isEmpty && (flag("all") || clip) { return devices.map(\.id) }
            return [try pick(devices, nil).id]
        }
        var result: [String] = []
        for name in labels {
            let id = try pick(devices, name).id
            if !result.contains(id) { result.append(id) }
        }
        return result
    }

    func run(_ remote: Remote, paired: DispatchSemaphore = DispatchSemaphore(value: 0),
             changes: DispatchSemaphore? = nil) throws {
        let command = string("command") ?? ""
        if json && !["devices", "transfers", "cancel", "send", "text", "send-once"].contains(command) {
            throw Problem("--json supports devices, transfers, cancel, send, text and send-once")
        }
        switch command {
        case "devices":
            let devices = try remote.call(.devices, as: [Device].self)
            if json {
                try output(devices.map { d -> [String: Any] in
                    ["id": d.id, "name": d.name, "connected": d.connected, "kind": d.kind.rawValue]
                })
            } else {
                for d in devices { write("\(d.name)  \(d.kind.rawValue)  \(d.connected ? "connected" : "offline")") }
                if devices.isEmpty { write("No devices yet. Run 'selo pair' to add one.") }
            }
        case "transfers":
            let rows = try remote.call(.transfers, as: [Transfer].self)
            if json {
                try output(rows.map { t -> [String: Any] in
                    ["id": t.id, "phase": t.phase.rawValue, "deviceId": t.deviceId, "deviceName": t.deviceName,
                     "bytesDone": t.bytesDone, "bytesTotal": t.bytesTotal, "incoming": t.incoming,
                     "title": t.text == nil ? t.title : "Text", "error": t.error ?? ""]
                })
            } else {
                for t in rows { write("\(t.id)  \(t.phase.rawValue)  \(t.deviceName)  \(t.text == nil ? t.title : "Text")") }
            }
        case "cancel":
            guard let id = string("id") else { throw Problem("Choose a transfer.") }
            try remote.perform(.cancel(id))
            if json { try output(["id": id]) } else { write("Cancelled \(id)") }
        case "send", "text", "send-once":
            let devices = try command == "send-once" ? [] : targets(remote)
            let files = try (options["files"] as? [String] ?? []).map { path in
                let absolute = URL(fileURLWithPath: path).standardizedFileURL.path
                guard FileManager.default.isReadableFile(atPath: absolute) else { throw Problem("Cannot read \(path).") }
                return absolute
            }
            let text = try files.isEmpty ? input() : ""
            let ids = try remote.call(.send(devices, files, text, string("link")), as: [String].self)
            let background = flag("background")
            if !background { try follow(ids, remote, changes) }
            let status = background ? "queued" : "done"
            if json { try output(["ids": ids, "status": status]) }
            else { write("\(status.capitalized) \(ids.joined(separator: ", "))") }
        case "clip":
            if string("text") == nil && isatty(STDIN_FILENO) != 0 {
                guard !flag("all"), (options["device"] as? [String])?.isEmpty == true else {
                    throw Problem("Enter text to send.")
                }
                write(try remote.call(.latestClipboard, as: String?.self) ?? "No clipboard received yet")
            } else {
                let ids = try targets(remote, clip: true)
                let count = try remote.call(.clipboard(input(), ids), as: UInt32.self)
                guard count == ids.count else { throw Problem("Sent to \(count) of \(ids.count) devices.") }
                write("Clipboard sent")
            }
        case "pair", "receive":
            if let link = string("link") {
                let device = try remote.call(.pair(link), as: Device.self)
                write("Paired with \(device.name)")
                return
            }
            let pairing = command == "pair"
            let code = try remote.call(pairing ? .startPairing : .receive, as: ReceiveCode.self)
            defer { try? remote.perform(pairing ? .stopPairing : .stopReceiving(code.id)) }
            if isatty(STDOUT_FILENO) != 0, let qr = try? terminalQr(link: code.link) {
                write("\u{1B}[30;107m" + qr + "\u{1B}[0m")
            }
            write(code.link)
            fflush(stdout)
            if pairing {
                while paired.wait(timeout: .now() + 5) == .timedOut { try remote.perform(.devices) }
                write("Paired")
            } else {
                try follow([code.id], remote, changes, receiving: true)
                write("Received")
            }
        case "unpair":
            let device = try pick(remote.call(.devices, as: [Device].self), string("device"))
            try remote.perform(.unpair(device.id))
            write("Removed \(device.name)")
        case "config":
            let state = try remote.call(.snapshot, as: Snapshot.self)
            let device = try string("device").map { try pick(state.devices, $0) }
            if let device {
                guard string("name") == nil else { throw Problem("--name applies to this Mac.") }
                write("Sharing with \(device.name)")
            } else {
                let name = try string("name").map { try remote.call(.name($0), as: String.self) } ?? state.name
                let relay = try string("relay").map { try remote.call(.relay($0 == "default" ? "" : $0), as: String.self) } ?? state.relay
                write("Name: \(name)\nRelay: \(relay.isEmpty ? "default" : relay)")
            }
            let old = device?.share ?? state.features
            var value = old
            if let s = string("clipboard") { value.clipboard = s == "on" }
            if let s = string("notifications") { value.notifications = s == "on" }
            if let s = string("calls") { value.calls = s == "on" }
            if value != old { try remote.perform(.features(value, device?.id)) }
            write("Clipboard: \(on(value.clipboard))\nNotifications: \(on(value.notifications))\nCalls: \(on(value.calls))")
        case "notifications":
            let device = try pick(remote.call(.devices, as: [Device].self), string("device"))
            if let state = string("state") {
                guard flag("all") || string("app")?.isEmpty == false else { throw Problem("Choose --app or --all.") }
                try remote.perform(.filter(device.id, string("app"), state == "on"))
            }
            let apps = try remote.call(.apps(device.id), as: NotificationApps.self)
            write("New apps: \(on(!apps.blockNew))")
            for app in apps.apps { write("\(on(app.enabled))  \(app.id)  \(app.name)") }
        default: throw Problem("Unknown command.")
        }
    }

    private func follow(_ ids: [String], _ remote: Remote, _ changes: DispatchSemaphore?, receiving: Bool = false) throws {
        let deadline = Date().addingTimeInterval(600)
        var remaining = Set(ids)
        var waiting = Set<String>()
        var failures: [String] = []
        var started = !receiving
        while !remaining.isEmpty {
            let rows = try remote.call(.transfers, as: [Transfer].self)
            for id in remaining {
                guard let row = rows.first(where: { $0.id == id }) else {
                    if !started && Date() < deadline { continue }
                    throw Problem(started ? "Transfer \(id) is no longer in history." : "The invitation expired.")
                }
                started = true
                if row.phase == .waiting && waiting.insert(id).inserted {
                    let notice = "Waiting for \(row.deviceName). Ctrl+C leaves it queued.\n"
                    FileHandle.standardError.write(Data(notice.utf8))
                }
                if row.finished {
                    remaining.remove(id)
                    if row.phase != .done { failures.append(row.error ?? row.phase.rawValue) }
                }
            }
            if remaining.isEmpty { break }
            // Events wake the foreground command. Recheck if the agent goes away.
            if let changes { _ = changes.wait(timeout: .now() + 10) }
            else { Thread.sleep(forTimeInterval: 0.1) }
        }
        if !failures.isEmpty { throw Problem(failures.joined(separator: "\n")) }
    }
}
