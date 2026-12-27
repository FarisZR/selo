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
    static func main() throws {
        precondition(!canSync("Copy selo://pair/secret"))
        precondition(!canSync("selo://receive/secret"))
        precondition(!canSync(String(repeating: "é", count: 140_000)))
        precondition(canSync("مساء الخير"))

        let files = FileManager.default
        let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
        defer { try? files.removeItem(at: root) }
        func start(_ name: String, _ events: Events = Events { _ in }) throws -> Selo {
            let data = root.appendingPathComponent(name)
            return try Selo.start(dataDir: data.path, downloadDir: data.appendingPathComponent("Downloads").path,
                                  defaultName: name, kind: .laptop, listener: events)
        }
        let notified = DispatchSemaphore(value: 0)
        let called = DispatchSemaphore(value: 0)
        let dismissed = DispatchSemaphore(value: 0)
        var mac = try start("Mac", Events {
            switch $0 {
            case .notification(let event) where event.notification.title == "Hello": notified.signal()
            case .call(let event) where event.call.phase == .ringing: called.signal()
            default: break
            }
        })
        defer { mac.stop() }
        var phone = try start("Phone", Events {
            if case .dismissed(_, "test") = $0 { dismissed.signal() }
        })
        defer { phone.stop() }
        let peer = try mac.pair(link: phone.startPairing())
        let id = phone.devices()[0].id
        precondition(mac.meshId() == phone.meshId())
        try mac.setDeviceFeatures(device: peer.id, features: mac.features())
        mac.setFeatures(features: mac.features())
        let folder = root.appendingPathComponent("Photos")
        try files.createDirectory(at: folder, withIntermediateDirectories: true)
        let data = Data(repeating: 7, count: 42_000)
        try data.write(to: folder.appendingPathComponent("image.png"))
        _ = try mac.sendPathsMany(devices: [peer.id], paths: [folder.path])
        try wait("folder") { phone.transfers().contains { $0.phase == .done } }
        let copy = try Data(contentsOf: URL(fileURLWithPath: phone.transfers()[0].saved[0]).appendingPathComponent("image.png"))
        precondition(copy == data)

        _ = try phone.pushClipboardNow(text: "Clipboard", devices: [id], explicit: true)
        try wait("clipboard") { mac.latestClipboard()?.text == "Clipboard" }
        try mac.setNotificationApp(device: peer.id, app: nil, enabled: false)
        try mac.setNotificationApp(device: peer.id, app: "chat", enabled: true)
        let apps = try mac.notificationApps(device: peer.id)
        precondition(apps.blockNew && apps.apps.first?.enabled == true)
        let message = RemoteNotification(id: "test", appId: "chat", app: "Chat",
                                         title: "Hello", text: "Message", timestampMs: 1)
        try phone.pushNotification(notification: message, devices: [id])
        precondition(notified.wait(timeout: .now() + 10) == .success)
        try mac.dismissNotification(device: peer.id, id: "test")
        precondition(dismissed.wait(timeout: .now() + 10) == .success)
        phone.pushCall(call: CallAlert(id: "call", caller: "Dana", app: "Phone", phase: .ringing, timestampMs: 1))
        precondition(called.wait(timeout: .now() + 10) == .success)

        let code = try mac.startReceiving()
        _ = try phone.sendPathsOnce(code: code.link, paths: [folder.path])
        try wait("guest file") { mac.transfers().contains { $0.id == code.id && $0.phase == .done } }
        let text = try mac.startReceiving()
        _ = try phone.sendOnce(code: text.link, files: [], text: "Guest")
        try wait("guest text") { mac.transfers().contains { $0.id == text.id && $0.text == "Guest" && $0.phase == .done } }
        mac.clearFinished()
        try wait("finished transfers") { mac.transfers().isEmpty }

        phone.stop()
        _ = try mac.sendTextMany(devices: [peer.id], text: "Queued")
        let queued = try mac.sendPathsMany(devices: [peer.id], paths: [folder.path])[0]
        mac.stop()
        mac = try start("Mac")
        precondition(mac.transfers().contains { $0.id == queued && !$0.finished })
        let restored = try mac.notificationApps(device: peer.id)
        precondition(restored.blockNew && restored.apps.first?.enabled == true)
        phone = try start("Phone")
        phone.probe()
        try wait("delivery after restart") { phone.transfers().contains { $0.text == "Queued" } }
        try wait("resumed files") { mac.transfers().contains { $0.id == queued && $0.phase == .done } }
        try mac.unpair(device: peer.id)
        precondition(mac.devices().isEmpty)
        print("Swift engine smoke test passed")
    }
}
