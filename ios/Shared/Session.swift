import Foundation
import Darwin
import BackgroundTasks

enum Storage {
    static var shareNotice: CFString { (retryID + ".share") as CFString }

    static var retryID: String {
        let group = Bundle.main.object(forInfoDictionaryKey: "SeloGroup") as! String
        return String(group.dropFirst("group.".count)) + ".retry"
    }

    static func scheduleRetry() {
        let job = BGProcessingTaskRequest(identifier: retryID)
        job.requiresNetworkConnectivity = true
        try? BGTaskScheduler.shared.submit(job)
    }

    static func directory() throws -> URL {
        let group = Bundle.main.object(forInfoDictionaryKey: "SeloGroup") as? String
        var base = group.flatMap { FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: $0) }
        #if targetEnvironment(simulator)
        // Unsigned simulator builds don't have an App Group entitlement.
        if base == nil { base = .applicationSupportDirectory }
        #endif
        guard var root = base?.appendingPathComponent("Selo") else {
            throw Problem("Check the Selo App Group in Xcode.")
        }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try root.setResourceValues(values)
        return root
    }
}

struct Snapshot {
    var name = ""
    var devices: [Device] = []
    var transfers: [Transfer] = []
    var features = Features(clipboard: true, notifications: true, calls: true)
    var pendingShare = false
}

// UniFFI calls block. One actor serializes them off the main thread, and a
// nonblocking lock keeps the app and share extension from running two identities.
actor Session {
    private var lock: Int32 = -1
    private var engine: Selo?
    private var history: History?
    private let exporting: Bool

    init(exporting: Bool) { self.exporting = exporting }

    func start(tablet: Bool, events: Events) throws -> Bool {
        if engine != nil { return true }
        let root = try Storage.directory()
        let fd = open(root.appendingPathComponent("session.lock").path, O_CREAT | O_RDWR, 0o600)
        guard fd >= 0 else { throw Problem("Couldn’t open Selo’s storage.") }
        guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
            close(fd)
            return false
        }
        do {
            var log = History(root: root, documents: .documentsDirectory)
            if exporting { try log.recover() }
            let client = try Selo.start(dataDir: root.path, downloadDir: log.inbox.path,
                                        defaultName: tablet ? "iPad" : "iPhone",
                                        kind: tablet ? .tablet : .phone, listener: events)
            lock = fd
            engine = client
            history = log
            client.sync()
            if exporting { client.probe() }
            return true
        } catch {
            close(fd)
            throw error
        }
    }

    func run<T>(_ operation: @Sendable (Selo) throws -> T) throws -> T {
        guard let engine else { throw Problem("Open Selo and try again.") }
        return try operation(engine)
    }

    func snapshot() throws -> Snapshot {
        guard let engine, let root = history?.root else { return Snapshot() }
        let devices = engine.devices()
        let cache = root.appendingPathComponent("Devices.json")
        let data = try JSONEncoder().encode(devices.map(Destination.init))
        if (try? Data(contentsOf: cache)) != data { try data.write(to: cache, options: .atomic) }
        return Snapshot(name: engine.name(), devices: devices, transfers: try transfers(),
                        features: engine.features(), pendingShare: try !Outbox.pending(in: root).isEmpty)
    }

    func transfers() throws -> [Transfer] {
        guard let engine else { return [] }
        return try history?.update(engine.transfers(), export: exporting) ?? []
    }

    func clear() throws {
        try history?.clear()
        engine?.clearFinished()
    }

    @discardableResult
    func submit(_ box: Outbox, devices: [String], text: String?) throws -> [String] {
        let ids = try run { client in
            let paths = try box.files()
            if !paths.isEmpty {
                return try client.sendStagedMany(devices: devices, paths: paths)
            } else if let text, !text.isEmpty {
                return try client.sendTextMany(devices: devices, text: text)
            } else {
                throw Problem("Choose something to send.")
            }
        }
        box.discard()
        return ids
    }

    func drain(to chosen: [String]? = nil) throws {
        guard let root = history?.root else { return }
        for (box, request) in try Outbox.pending(in: root) {
            let targets = request.devices.isEmpty ? (chosen ?? []) : request.devices
            guard !targets.isEmpty else { continue }
            try submit(box, devices: targets, text: request.text)
        }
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
