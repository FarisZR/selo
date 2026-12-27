import Foundation

// Build with the real generated Swift and the host Rust archive (see README).
@main
struct EngineSmoke {
    static func main() throws {
        let fm = FileManager.default
        let root = fm.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? fm.removeItem(at: root) }

        let received = DispatchSemaphore(value: 0)
        let copied = DispatchSemaphore(value: 0)
        let a = try Selo.start(dataDir: root.appendingPathComponent("a").path,
                               downloadDir: root.appendingPathComponent("a/downloads").path,
                               defaultName: "iPhone", kind: .phone, listener: Events { _ in })
        defer { a.stop() }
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
        let peer = try a.pair(link: b.startPairing())
        precondition(peer.name == "Desktop")
        a.setName(name: "Phone")
        let sharing = Features(clipboard: true, notifications: false, calls: true)
        a.setFeatures(features: sharing)
        try a.setDeviceFeatures(device: peer.id, features: sharing)
        precondition(a.features() == sharing && a.devices().first?.share == sharing)

        let box = Outbox(root: root)
        let source = root.appendingPathComponent("example.txt")
        try "sample".write(to: source, atomically: true, encoding: .utf8)
        try box.copy(source)
        try fm.removeItem(at: source)
        let before = try Outbox.pending(in: root)
        precondition(before.isEmpty)
        try box.publish(to: [peer.id], text: nil)
        let pending = try Outbox.pending(in: root)
        precondition(pending.count == 1)
        _ = try a.sendStagedMany(devices: pending[0].1.devices, paths: pending[0].0.files())
        box.discard()
        precondition(received.wait(timeout: .now() + 20) == .success)
        let contents = try String(contentsOf: root.appendingPathComponent("b/downloads/example.txt"), encoding: .utf8)
        precondition(contents == "sample")
        _ = try a.sendTextMany(devices: [peer.id], text: "A link")
        precondition(received.wait(timeout: .now() + 20) == .success)
        let count = try a.pushClipboardNow(text: "clipboard", devices: [peer.id], explicit: true)
        precondition(count == 1 && copied.wait(timeout: .now() + 10) == .success)
        try a.unpair(device: peer.id)
        precondition(a.devices().isEmpty)
        print("Pairing, sharing preferences, file import, text, clipboard and removal passed")
    }
}
