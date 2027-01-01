import Foundation

// Build with the real generated Swift and the host Rust archive (see README).
@main
struct EngineSmoke {
    static func main() async throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? fm.removeItem(at: root) }

        let received = DispatchSemaphore(value: 0)
        let copied = DispatchSemaphore(value: 0)
        let copiedImage = DispatchSemaphore(value: 0)
        precondition(isImageAddress("https://example.com/photo.jpg"))
        precondition(isImageAddress("data:image/png;base64,abc"))
        precondition(!isImageAddress("hello world"))
        precondition(!isImageAddress("https://example.com two words"))
        let samplePng = Data([0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4])
        precondition(clipboardImageMime(samplePng) == "image/png")
        precondition(clipboardImageMime(Data([0xFF, 0xD8, 0xFF, 0xE0])) == "image/jpeg")
        precondition(clipboardImageMime(Data("GIF89a".utf8)) == nil)
        let app = Session(exporting: true)
        let share = Session(exporting: false)
        let home = root.appendingPathComponent("a")
        let documents = root.appendingPathComponent("Documents")
        try fm.createDirectory(at: home, withIntermediateDirectories: true)
        try fm.createDirectory(at: documents, withIntermediateDirectories: true)
        func start(_ session: Session) async throws -> Bool {
            try await session.start(root: home, documents: documents, tablet: false, events: Events { _ in })
        }
        let opened = try await start(app)
        let competing = try await start(share)
        precondition(opened && !competing)
        let b = try Selo.start(dataDir: root.appendingPathComponent("b").path,
                               downloadDir: root.appendingPathComponent("b/downloads").path,
                               defaultName: "Desktop", kind: .desktop,
                               receives: ["file", "text", "clipboard", "clipboard_image", "notification", "notification_dismiss", "call", "ringing"],
                               listener: Events { update in
            switch update {
            case .transfer(let item) where item.incoming && item.phase == .done: received.signal()
            case .clipboard(let item) where item.text == "clipboard": copied.signal()
            case .clipboardImage(let item) where item.mime == "image/png":
                if (try? Data(contentsOf: URL(fileURLWithPath: item.path))) == samplePng {
                    copiedImage.signal()
                }
            default: break
            }
        })
        defer { b.stop() }
        let link = try b.startPairing()
        let peer = try await app.run { try $0.pair(link: link) }
        precondition(peer.name == "Desktop")
        let sharing = Features(clipboard: true, notifications: false, calls: true, media: true)
        try await app.run { client in
            client.setName(name: "Phone")
            client.setFeatures(features: sharing)
            try client.setDeviceFeatures(device: peer.id, features: sharing)
        }
        let state = try await app.snapshot()
        precondition(state.features == sharing && state.devices.first?.share == sharing)
        precondition(peer.lastSeenMs != nil)
        func lastSeen(_ connected: Bool, _ seen: UInt64?) -> String? {
            Device(id: peer.id, name: peer.name, kind: peer.kind, connected: connected, versionNote: "",
                   share: sharing, receives: [], lastSeenMs: seen).lastSeen
        }
        precondition(lastSeen(false, nil) == nil && lastSeen(true, peer.lastSeenMs) == nil)
        precondition(lastSeen(false, peer.lastSeenMs) != nil)
        func note(_ phase: Phase, _ seconds: UInt64?) -> String? {
            Transfer(id: "test", deviceId: peer.id, deviceName: peer.name, incoming: false, phase: phase,
                     names: ["file"], fileCount: 1, text: nil, bytesDone: 1, bytesTotal: 20_000_000,
                     direct: true, saved: [], error: nil, bytesPerSecond: 1000, secondsRemaining: seconds).progressNote
        }
        precondition(note(.active, nil) == nil && note(.done, 30) == nil)
        precondition(note(.waiting, 30) == localized("Will resume automatically"))
        let minute = Duration.seconds(61).formatted(.time(pattern: .minuteSecond))
        let hour = Duration.seconds(3661).formatted(.time(pattern: .hourMinuteSecond))
        precondition(note(.active, 61)?.contains(minute) == true)
        precondition(note(.active, 3661)?.contains(hour) == true)

        var apps = IncomingApps()
        apps.set(nil, allowed: false)
        apps.remember(RemoteNotification(id: "1", dismissId: nil, appId: "org.chat", app: "Chat",
                                         title: "Private", text: "Private", timestampMs: 0))
        precondition(!apps.allows("org.chat") && apps.names["org.chat"] == "Chat")
        apps.set("org.chat", allowed: true)
        let saved = try JSONEncoder().encode(apps)
        precondition(!String(decoding: saved, as: UTF8.self).contains("Private"))
        let loaded = try JSONDecoder().decode(IncomingApps.self, from: saved)
        precondition(loaded.allows("org.chat") && !loaded.allows("org.new"))

        let box = try Outbox(root: home)
        let abandoned = try Outbox(root: home).folder
        Outbox.removeAbandoned(in: home)
        precondition(!fm.fileExists(atPath: abandoned.path) && fm.fileExists(atPath: box.folder.path))
        let source = root.appendingPathComponent("example.txt")
        try "sample".write(to: source, atomically: true, encoding: .utf8)
        try box.copy(source)
        try fm.removeItem(at: source)
        let before = try Outbox.pending(in: home)
        precondition(before.isEmpty)
        _ = await app.stop()
        // A document provider returns after background time expires.
        let ids = try await app.sendImport(box, devices: [peer.id])
        let pending = try Outbox.pending(in: home)
        precondition(ids.isEmpty && pending.count == 1)
        let handedOff = try await start(share)
        precondition(handedOff)
        let stale = try Outbox(root: home)
        try stale.publish(to: ["removed"], text: "Resend me")
        do {
            try await share.drain()
            preconditionFailure("A removed device must need a new recipient")
        } catch is SeloError {}
        let remaining = try Outbox.pending(in: home)
        precondition(remaining.count == 1 && remaining[0].1.devices.isEmpty)
        precondition(received.wait(timeout: .now() + 20) == .success)
        let retry = try await share.snapshot()
        precondition(retry.pendingContent == ["text"])
        let reader = Device(id: "reader", name: "Reader", kind: .tablet, connected: true,
                            versionNote: "", share: sharing, receives: ["org.example.reader.progress.v1"])
        try await share.drain(to: [reader])
        let skipped = try Outbox.pending(in: home)
        precondition(skipped.count == 1 && skipped[0].1.text == "Resend me")
        try await share.drain(to: [reader, peer])
        let drained = try Outbox.pending(in: home)
        precondition(drained.isEmpty)
        precondition(received.wait(timeout: .now() + 20) == .success)
        let contents = try String(contentsOf: root.appendingPathComponent("b/downloads/example.txt"), encoding: .utf8)
        precondition(contents == "sample")
        var history = History(root: root, documents: documents)
        try fm.moveItem(at: root.appendingPathComponent("b/downloads"), to: history.inbox)
        try "keep".write(to: documents.appendingPathComponent("example.txt"), atomically: true, encoding: .utf8)
        _ = try history.update(b.transfers().filter { $0.text == nil }, export: false)
        history = History(root: root, documents: documents)
        try history.recover()
        let restored = try history.update([], export: true)
        precondition(restored.first?.saved.first?.hasSuffix("/example (2).txt") == true)
        try history.clear()
        precondition(fm.fileExists(atPath: documents.appendingPathComponent("example (2).txt").path))
        try fm.createDirectory(at: root.appendingPathComponent("b/downloads"), withIntermediateDirectories: true)
        _ = try await share.run { try $0.sendTextMany(devices: [peer.id], text: "A link") }
        precondition(received.wait(timeout: .now() + 20) == .success)
        let count = try await share.run {
            try $0.pushClipboardNow(text: "clipboard", devices: [peer.id], explicit: true)
        }
        precondition(count == 1 && copied.wait(timeout: .now() + 10) == .success)
        let imageFile = root.appendingPathComponent("clip.png")
        try samplePng.write(to: imageFile)
        let imageCount = try await share.run {
            try $0.pushClipboardImageNow(path: imageFile.path, devices: [peer.id], explicit: true)
        }
        precondition(imageCount == 1 && copiedImage.wait(timeout: .now() + 10) == .success)
        try await share.run { try $0.unpair(device: peer.id) }
        let final = try await share.snapshot()
        precondition(final.devices.isEmpty)
        let ticket = try b.startReceiving()
        try "guest".write(to: source, atomically: true, encoding: .utf8)
        _ = try await share.sendOnce(link: ticket.link, files: [source], text: nil)
        try fm.removeItem(at: source)
        precondition(received.wait(timeout: .now() + 20) == .success)
        let guest = try String(contentsOf: root.appendingPathComponent("b/downloads/example.txt"), encoding: .utf8)
        precondition(guest == "guest" && b.devices().isEmpty)
        let code = try b.startReceiving()
        _ = try await share.sendOnce(link: code.link, files: [], text: "Just once")
        precondition(received.wait(timeout: .now() + 20) == .success)
        precondition(b.transfers().contains { $0.id == code.id && $0.text == "Just once" })
        let unpaired = try await share.snapshot()
        precondition(unpaired.devices.isEmpty && unpaired.relay.isEmpty)
        _ = await share.stop()
        print("Pairing, preferences, session handoff, file import, text, clipboard, removal and one-time transfers passed")
    }
}
