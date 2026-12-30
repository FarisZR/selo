import Foundation

struct Snapshot {
    var name = ""
    var relay = ""
    var devices: [Device] = []
    var transfers: [Transfer] = []
    var features = Features(clipboard: true, notifications: true, calls: true, media: true)
    var pendingContent: Set<String> = []
    var pendingShare: Bool { !pendingContent.isEmpty }
    var batteryWanted = false
}

// UniFFI calls block. One actor serializes them off the main thread, and a
// nonblocking lock keeps the app and share extension from running two identities.
actor Session {
    private var lock: Int32 = -1
    private var engine: Selo?
    private var history: History?
    private let exporting: Bool

    init(exporting: Bool) { self.exporting = exporting }

    func start(root: URL, documents: URL, tablet: Bool, events: Events) throws -> Bool {
        try Task.checkCancellation()
        if engine != nil { return true }
        let fd = open(root.appendingPathComponent("session.lock").path, O_CREAT | O_RDWR, 0o600)
        guard fd >= 0 else { throw Problem(localized("Couldn’t open Selo’s storage.")) }
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            close(fd)
            return false
        }
        do {
            Outbox.removeAbandoned(in: root)
            var log = History(root: root, documents: documents)
            if exporting { try log.recover() }
            let client = try Selo.start(dataDir: root.path, downloadDir: log.inbox.path,
                                        defaultName: tablet ? "iPad" : "iPhone",
                                        kind: tablet ? .tablet : .phone,
                                        receives: ["file", "text", "clipboard", "clipboard_image", "notification", "notification_dismiss", "call", "ringing", "battery", "media"],
                                        listener: events)
            lock = fd
            engine = client
            history = log
            client.sync()
            return true
        } catch {
            close(fd)
            throw error
        }
    }

    func run<T>(_ operation: @Sendable (Selo) throws -> T) throws -> T {
        guard let engine else { throw Problem(localized("Open Selo and try again.")) }
        return try operation(engine)
    }

    func snapshot() throws -> Snapshot {
        guard let engine, let root = history?.root else { throw CancellationError() }
        let devices = engine.devices()
        let cache = root.appendingPathComponent("Devices.json")
        let data = try JSONEncoder().encode(devices.map(Destination.init))
        if (try? Data(contentsOf: cache)) != data { try data.write(to: cache, options: .atomic) }
        let unaddressed = try Outbox.pending(in: root).compactMap { _, request in
            request.devices.isEmpty ? request.capability : nil
        }
        return Snapshot(name: engine.name(), relay: engine.relayUrl(), devices: devices, transfers: try transfers(),
                        features: engine.features(), pendingContent: Set(unaddressed), batteryWanted: engine.batteryWanted())
    }

    func transfers() throws -> [Transfer] {
        guard let engine else { return [] }
        return try history?.update(engine.transfers(), export: exporting) ?? []
    }

    func clear() throws {
        try history?.clear()
        engine?.clearFinished()
    }

    func sendOnce(link: String, files: [URL], text: String?) throws -> String {
        guard let engine else { throw Problem(localized("Open Selo and try again.")) }
        var opened: [OpenFile] = []
        #if os(iOS)
        let scoped = files.filter { $0.startAccessingSecurityScopedResource() }
        defer { for url in scoped { url.stopAccessingSecurityScopedResource() } }
        #endif
        do {
            for url in files {
                var fd: Int32 = -1
                #if os(iOS)
                var failure: NSError?
                NSFileCoordinator().coordinate(readingItemAt: url, options: .withoutChanges, error: &failure) {
                    fd = Darwin.open($0.path, O_RDONLY | O_NOFOLLOW)
                }
                if let failure { throw failure }
                #else
                fd = open(url.path, O_RDONLY | O_NOFOLLOW)
                #endif
                guard fd >= 0 else { throw Problem(localized("Couldn’t open {0}.", url.lastPathComponent)) }
                opened.append(OpenFile(fd: fd, name: url.lastPathComponent))
            }
        } catch {
            for file in opened { close(file.fd) }
            throw error
        }
        // Rust takes every descriptor, even on error. Keep a durable copy
        // of any unfinished send before releasing the document provider.
        let id = try engine.sendOnce(code: link, files: opened, text: text)
        if !opened.isEmpty { engine.park() }
        return id
    }

    func sendImport(_ box: Outbox, devices: [String]) throws -> [String] {
        // An iCloud download can outlast the app's background time.
        guard engine != nil else {
            try box.publish(to: devices, text: nil)
            return []
        }
        return try submit(box, devices: devices, text: nil)
    }

    @discardableResult
    private func submit(_ box: Outbox, devices: [String], text: String?) throws -> [String] {
        let ids = try run { client in
            let paths = try box.files()
            if !paths.isEmpty {
                return try client.sendStagedMany(devices: devices, paths: paths)
            } else if let text, !text.isEmpty {
                return try client.sendTextMany(devices: devices, text: text)
            } else {
                throw Problem(localized("Choose something to send."))
            }
        }
        box.discard()
        return ids
    }

    func drain(to chosen: [Device] = []) throws {
        guard let root = history?.root else { return }
        var firstError: Error?
        for (box, request) in try Outbox.pending(in: root) {
            // Deferred shares may contain several different kinds of content.
            let targets = request.devices.isEmpty
                ? chosen.filter { $0.receives.contains(request.capability) }.map(\.id)
                : request.devices
            guard !targets.isEmpty else { continue }
            do { try submit(box, devices: targets, text: request.text) }
            catch {
                // A recipient may have been removed since the extension ran.
                // Keep this share for the picker and send the independent ones.
                if !request.devices.isEmpty { try? box.publish(to: [], text: request.text) }
                if firstError == nil { firstError = error }
            }
        }
        if let firstError { throw firstError }
    }

    func busy() -> Bool { engine?.isBusy() ?? false }

    func stop() -> Bool {
        guard engine != nil, let root = history?.root else { return false }
        engine?.stopPairing()
        engine?.park()
        engine?.stop()
        _ = try? transfers()
        engine = nil
        history = nil
        let pending = (try? Outbox.pending(in: root)) ?? []
        let retry = needsSync(dataDir: root.path) || pending.contains { !$0.1.devices.isEmpty }
        close(lock)
        lock = -1
        return retry
    }
}
