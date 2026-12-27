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
                               defaultName: "Desktop", kind: .desktop, listener: Events { update in
            switch update {
            case .transfer(let item) where item.incoming && item.phase == .done: received.signal()
            case .clipboard(let item) where item.text == "clipboard": copied.signal()
            default: break
            }
        })
        defer { b.stop() }
        let link = try b.startPairing()
        let peer = try await app.run { try $0.pair(link: link) }
        precondition(peer.name == "Desktop")
        let sharing = Features(clipboard: true, notifications: false, calls: true)
        try await app.run { client in
            client.setName(name: "Phone")
            client.setFeatures(features: sharing)
            try client.setDeviceFeatures(device: peer.id, features: sharing)
        }
        let state = try await app.snapshot()
        precondition(state.features == sharing && state.devices.first?.share == sharing)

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
        try await share.drain(to: [peer.id])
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
        try await share.run { try $0.unpair(device: peer.id) }
        let final = try await share.snapshot()
        precondition(final.devices.isEmpty)
        _ = await share.stop()
        print("Pairing, preferences, session handoff, file import, text, clipboard and removal passed")
    }
}
