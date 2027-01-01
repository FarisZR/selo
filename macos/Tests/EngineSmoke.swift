import Foundation

struct Failure: Error {
    let description: String
    init(_ description: String) { self.description = description }
}

func wait(_ what: String, until condition: () -> Bool) throws {
    for _ in 0..<400 {
        if condition() { return }
        Thread.sleep(forTimeInterval: 0.05)
    }
    throw Failure("Timed out waiting for \(what)")
}

@main
enum EngineSmoke {
    // Queue both directions without waiting between sends. All copies share a basename.
    static func burst(_ mac: Selo, _ phone: Selo, in root: URL) throws {
        let session = AgentSession(mac) { _ in }
        defer { session.close() }
        let remote = Remote { try session.reply($0) }
        let toPhone = mac.devices()[0].id, toMac = phone.devices()[0].id
        let filename = "Résumé 📎.bin"
        var expected = Set<Data>()
        for index in 0..<12 {
            let dir = root.appendingPathComponent("source-\(index)")
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let path = dir.appendingPathComponent(filename)
            let data = Data(repeating: UInt8(index), count: index * 65_537)
            try data.write(to: path)
            if index.isMultiple(of: 2) {
                try remote.perform(.send([toPhone], [path.path], "", nil))
            } else {
                _ = try phone.sendPathsMany(devices: [toMac], paths: [path.path])
            }
            expected.insert(data)
        }
        try wait("bidirectional file burst") {
            [mac, phone].allSatisfy { engine in
                let batch = engine.transfers().filter { $0.names == [filename] }
                return batch.count == expected.count && batch.allSatisfy { $0.phase == .done }
            }
        }
        for item in mac.transfers() + phone.transfers() where item.incoming && item.names == [filename] {
            precondition(item.saved.count == 1)
            let copy = try Data(contentsOf: URL(fileURLWithPath: item.saved[0]))
            precondition(expected.remove(copy) != nil)
        }
        precondition(expected.isEmpty)
    }

    static func main() throws {
        precondition(!canSync("Copy selo://pair/secret"))
        precondition(!canSync("selo://receive/secret"))
        precondition(!canSync(String(repeating: "é", count: 140_000)))
        precondition(canSync("مساء الخير"))
        precondition(isImageAddress("https://example.com/photo.jpg"))
        precondition(isImageAddress("file:///tmp/pic.png"))
        precondition(!isImageAddress("hello world"))
        let samplePng = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 9, 8, 7, 6])
        precondition(clipboardImageMime(samplePng) == "image/png")
        precondition(clipboardImageMime(Data([0xFF, 0xD8, 0xFF, 0xE0])) == "image/jpeg")
        precondition(clipboardImageMime(Data("GIF89a".utf8)) == nil)

        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? files.removeItem(at: root) }
        func start(_ name: String, _ events: Events = Events { _ in }) throws -> Selo {
            let data = root.appendingPathComponent(name)
            return try Selo.start(dataDir: data.path, downloadDir: data.appendingPathComponent("Downloads").path,
                                  defaultName: name, kind: .laptop,
                                  receives: ["file", "text", "clipboard", "clipboard_image", "notification", "notification_dismiss", "call", "ringing", "notification_action", "media"],
                                  listener: events)
        }
        let notified = DispatchSemaphore(value: 0)
        let called = DispatchSemaphore(value: 0)
        let dismissed = DispatchSemaphore(value: 0)
        let copiedImage = DispatchSemaphore(value: 0)
        let macEvents = CommandEvents(), phoneEvents = CommandEvents()
        var mac = try start("Mac", Events {
            macEvents.accept($0)
            switch $0 {
            case .notification(let event) where event.notification.title == "Hello":
                precondition(event.notification.id == "test" && event.notification.dismissId == "message-1")
                precondition(event.notification.buttons.map(\.title) == ["Reply"])
                notified.signal()
            case .call(let event) where event.call.phase == .ringing: called.signal()
            default: break
            }
        })
        defer { mac.stop() }
        var phone = try start("Phone", Events {
            phoneEvents.accept($0)
            switch $0 {
            case .dismissed(_, "message-1"): dismissed.signal()
            case .clipboardImage(let event) where event.mime == "image/png":
                if (try? Data(contentsOf: URL(fileURLWithPath: event.path))) == samplePng {
                    copiedImage.signal()
                }
            default: break
            }
        })
        defer { phone.stop() }
        func cli(_ arguments: String...) throws -> String {
            let session = AgentSession(mac) { _ in }
            defer { session.close() }
            let client = CLI { (Remote { try session.reply($0) }, macEvents) }
            return try runCli(arguments: arguments, client: client)
        }
        let offline = CLI { throw Failure("Unexpected connection for help or invalid command") }
        let help = try runCli(arguments: ["--help"], client: offline)
        do {
            _ = try runCli(arguments: ["config", "--json"], client: offline)
            throw Failure("Unsupported JSON command was accepted")
        } catch CliError.Message(let reason) { precondition(reason.contains("--json supports")) }
        precondition(help.contains("send-once") && help.contains("--json"))
        let empty = try cli("devices", "--json")
        precondition(empty == "[]")
        let invitations = Invitations()
        let first = AgentSession(mac, version: "1.0.0", invitations: invitations) { _ in }
        let second = AgentSession(mac, invitations: invitations) { _ in }
        let window = Remote { try first.reply($0) }
        let terminal = Remote { try second.reply($0) }
        let version = try window.call(.version, as: String.self)
        precondition(version == "1.0.0")
        let snapshot = try window.call(.snapshot, as: Snapshot.self)
        precondition(snapshot.name == mac.name() && snapshot.devices.isEmpty)
        let invite = try window.call(.startPairing, as: ReceiveCode.self)
        precondition(invite.link.hasPrefix("selo://pair/"))
        do {
            try terminal.perform(.startPairing)
            throw Failure("Replaced another session's pairing code")
        } catch is Problem {}
        let oneTime = try window.call(.receive, as: ReceiveCode.self)
        try terminal.perform(.stopReceiving(oneTime.id))
        do {
            try terminal.perform(.receive)
            throw Failure("Replaced another session's one-time code")
        } catch is Problem {}
        first.close()
        // A request already queued on the agent may run after the connection closed.
        for request in [Request.startPairing, .receive] {
            do {
                try window.perform(request)
                throw Failure("A closed session reserved a code")
            } catch is Problem {}
        }
        _ = try terminal.call(.receive, as: ReceiveCode.self)
        try terminal.perform(.startPairing)
        second.close()
        _ = try cli("pair", phone.startPairing())
        let peer = mac.devices()[0]
        let devices = try cli("devices", "--json")
        precondition(devices.contains(peer.id) && devices.contains("Phone") && devices.contains("lastSeenMs"))
        _ = try cli("config", "--notifications", "off")
        let config = try cli("config", "--calls", "off")
        precondition(!mac.features().notifications && mac.features().clipboard)
        _ = try cli("config", "--notifications", "on")
        precondition(config.contains("Calls: off") && !mac.features().calls)
        _ = try cli("config", "--calls", "on")
        do {
            _ = try cli("text", "-d", "Unknown", "must not send")
            throw Failure("Sent to an unknown device")
        } catch CliError.Message(let reason) { precondition(reason.contains("No device")) }
        let sent = try cli("text", "--json", "-d", "ph", "-d", peer.id, "Private message")
        precondition(sent.contains("done"))
        let rows = try cli("transfers", "--json")
        precondition(!rows.contains("Private message") && rows.contains("Text") && mac.transfers().count == 1)
        phone.clearFinished()
        let id = phone.devices()[0].id
        precondition(mac.meshId() == phone.meshId())
        let sharing = try cli("config", "-d", peer.id, "--calls", "off")
        precondition(sharing.contains("Calls: off") && mac.features().calls)
        _ = try cli("config", "-d", "Phone", "--calls", "on")
        mac.setFeatures(features: mac.features())
        let folder = root.appendingPathComponent("Photos")
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        let data = Data(repeating: 7, count: 42_000)
        try data.write(to: folder.appendingPathComponent("image.png"))
        _ = try cli("send", "--background", "-d", "Phone", folder.path)
        try wait("folder") { phone.transfers().contains { !$0.saved.isEmpty && $0.phase == .done } }
        let copy = try Data(contentsOf: URL(fileURLWithPath: phone.transfers().first { !$0.saved.isEmpty }!.saved[0]).appendingPathComponent("image.png"))
        precondition(copy == data)
        try burst(mac, phone, in: root)

        _ = try phone.pushClipboardNow(text: "Clipboard", devices: [id], explicit: true)
        try wait("clipboard") { mac.latestClipboard()?.text == "Clipboard" }
        let imageFile = root.appendingPathComponent("clip.png")
        try samplePng.write(to: imageFile)
        let imageSession = AgentSession(mac) { _ in }
        let imageRemote = Remote { try imageSession.reply($0) }
        let imageCount = try imageRemote.call(.clipboardImage(imageFile.path, [peer.id], explicit: true), as: UInt32.self)
        imageSession.close()
        precondition(imageCount == 1 && copiedImage.wait(timeout: .now() + 10) == .success)
        _ = try cli("notifications", "-d", "Phone", "--all", "off")
        let filter = try cli("notifications", "--app", "chat", "on")
        precondition(filter.contains("New apps: off") && filter.contains("on  chat"))
        let apps = try mac.notificationApps(device: peer.id)
        precondition(apps.blockNew && apps.apps.first?.enabled == true)
        let message = RemoteNotification(id: "test", dismissId: "message-1", appId: "chat", app: "Chat",
                                         title: "Hello", text: "Message", timestampMs: 1,
                                         buttons: [NotificationButton(id: "0", title: "Reply", reply: true)])
        try phone.pushNotification(notification: message, devices: [id])
        precondition(notified.wait(timeout: .now() + 10) == .success)
        let app = AgentSession(mac) { _ in }
        do {
            let reply = NotificationAction(id: "1", notification: "message-1", button: "0", text: "Hi")
            _ = try app.reply(JSONEncoder().encode(Request.act(peer.id, reply)))
            throw Failure("A phone without notifications sent a reply")
        } catch SeloError.Message(let reason) { precondition(reason.hasPrefix("Not sent.")) }
        try mac.dismissNotification(device: peer.id, id: message.dismissId ?? message.id)
        precondition(dismissed.wait(timeout: .now() + 10) == .success)
        phone.setMedia(media: Media(player: "1", app: "Music", title: "Low Tide", artist: "", playing: true, positionMs: 1_000,
                                    durationMs: nil, rate: 1, canToggle: true, canNext: false, canPrevious: false, canSeek: true))
        try wait("media") { mac.devices()[0].media?.title == "Low Tide" }
        do {
            _ = try app.reply(JSONEncoder().encode(Request.media(peer.id, .seek(positionMs: 5_000))))
            throw Failure("Controlled a device that takes no media controls")
        } catch SeloError.Message(let reason) { precondition(reason.contains("accept this")) }
        phone.setMedia(media: nil)
        try wait("media end") { mac.devices()[0].media == nil }
        phone.pushCall(call: CallAlert(id: "call", caller: "Dana", app: "Phone", phase: .ringing, timestampMs: 1))
        precondition(called.wait(timeout: .now() + 10) == .success)

        let code = try mac.startReceiving()
        _ = try phone.sendPathsOnce(code: code.link, paths: [folder.path])
        try wait("guest file") { mac.transfers().contains { $0.id == code.id && $0.phase == .done } }
        let text = try mac.startReceiving()
        let guest = AgentSession(phone) { _ in }
        let guestClient = CLI { (Remote { try guest.reply($0) }, phoneEvents) }
        let output = try runCli(arguments: ["send-once", text.link, "--text", "https://example.com/guest", "--json"], client: guestClient)
        precondition(output.contains("done"))
        guest.close()
        try wait("guest text") { mac.transfers().contains { $0.id == text.id && $0.text == "https://example.com/guest" && $0.phase == .done } }
        precondition(mac.transfers().allSatisfy { $0.link == nil })
        _ = try phone.sendText(device: id, text: "https://example.com")
        try wait("shared link") { mac.transfers().contains { $0.link == "https://example.com/" } }
        mac.clearFinished()
        try wait("finished transfers") { mac.transfers().isEmpty }

        phone.stop()
        _ = try cli("text", "--all", "-b", "Withdrawn")
        let cancelled = mac.transfers().first { $0.text == "Withdrawn" }!.id
        let confirmation = try cli("cancel", cancelled, "--json")
        precondition(confirmation.contains(cancelled))
        let receipt = try cli("text", "--background", "--json", "Queued")
        precondition(receipt.contains("queued") && receipt.contains("ids"))
        let queued = try mac.sendPathsMany(devices: [peer.id], paths: [folder.path])[0]
        mac.stop()
        mac = try start("Mac")
        // Match the agent. Both ports changed and the Linux host needs a local advertiser.
        mac.setPeerWatch(enabled: true, persistent: true)
        precondition(mac.transfers().contains { $0.id == queued && !$0.finished })
        let restored = try mac.notificationApps(device: peer.id)
        precondition(restored.blockNew && restored.apps.first?.enabled == true)
        phone = try start("Phone")
        phone.probe()
        try wait("delivery after restart") { phone.transfers().contains { $0.text == "Queued" } }
        try wait("resumed files") { mac.transfers().contains { $0.id == queued && $0.phase == .done } }
        try mac.unpair(device: peer.id)
        precondition(mac.devices().isEmpty)
        let progress = "org.example.reader.progress.v1"
        let reader = try Selo.startWithInbox(
            dataDir: root.appendingPathComponent("Reader").path,
            downloadDir: root.appendingPathComponent("Reader/Downloads").path,
            defaultName: "Reader", kind: .tablet, receives: [progress], inbox: [], listener: nil)
        defer { reader.stop() }
        let pairedReader = try mac.pair(link: reader.startPairing())
        precondition(pairedReader.receives == [progress])
        let bytes = Data([0, 255, 16])
        let metadata = #"{"book":"chapter-3"}"#
        do {
            try mac.sendLive(device: pairedReader.id, capability: progress, payload: bytes, metadataJson: "{")
            throw Failure("Invalid metadata was accepted")
        } catch SeloError.Message(let reason) { precondition(reason.contains("metadata")) }
        try mac.sendLive(device: pairedReader.id, capability: progress, payload: bytes, metadataJson: metadata)
        let item = reader.pendingData().first!
        guard case .bytes(let received) = item.payload else { throw Failure("Expected inline bytes") }
        precondition(received == bytes && item.capability == progress && item.metadataJson == metadata)
        try reader.acknowledgeData(device: item.deviceId, capability: item.capability, id: item.id)
        precondition(reader.pendingData().isEmpty)

        let plain = try mac.sendData(device: pairedReader.id, capability: progress, payload: bytes)
        try wait("queued progress") { mac.transfers().contains { $0.id == plain && $0.phase == .done } }
        let queuedItem = reader.pendingData().first!
        precondition(queuedItem.id == plain && queuedItem.metadataJson == nil)
        try reader.acknowledgeData(device: queuedItem.deviceId, capability: progress, id: plain)

        let source = root.appendingPathComponent("progress.bin")
        try bytes.write(to: source)
        let stream = try mac.sendDataPath(device: pairedReader.id, capability: progress, path: source.path,
                                          metadataJson: metadata)
        try wait("streamed progress") { mac.transfers().contains { $0.id == stream && $0.phase == .done } }
        guard let delivery = reader.pendingData().first, case .file(let path) = delivery.payload else {
            throw Failure("Expected an inbox file")
        }
        let stored = try Data(contentsOf: URL(fileURLWithPath: path))
        precondition(stored == bytes && delivery.capability == progress && delivery.metadataJson == metadata)
        try reader.acknowledgeData(device: delivery.deviceId, capability: delivery.capability, id: delivery.id)
        precondition(reader.pendingData().isEmpty && !files.fileExists(atPath: path))
        precondition(files.fileExists(atPath: source.path))
        print("Swift engine smoke test passed")
    }
}
