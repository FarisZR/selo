import Foundation

struct Problem: LocalizedError {
    let errorDescription: String?
    init(_ text: String) { errorDescription = text }
}

struct Destination: Codable, Identifiable {
    let id: String
    let name: String
    let symbol: String
    let receives: [String]?

    init(_ device: Device) {
        id = device.id
        name = device.name
        receives = device.receives
        switch device.kind {
        case .phone: symbol = "iphone"
        case .tablet: symbol = "ipad"
        case .laptop: symbol = "laptopcomputer"
        case .desktop: symbol = "desktopcomputer"
        }
    }
}

// The share extension may be dismissed as soon as its item providers return.
// Publish the request only after every file is safely inside the App Group.
struct Outbox {
    let folder: URL
    private let writer: FileHandle?

    init(root: URL) throws {
        folder = root.appendingPathComponent("Outbox").appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        guard let lock = Self.lock(folder, create: true) else { throw Problem(localized("Couldn’t prepare this share.")) }
        writer = lock
    }

    private static func lock(_ folder: URL, create: Bool) -> FileHandle? {
        let path = folder.appendingPathComponent(".importing").path
        let fd = open(path, create ? O_CREAT | O_RDWR : O_RDWR, 0o600)
        guard fd >= 0 else { return nil }
        guard flock(fd, LOCK_EX | LOCK_NB) == 0, FileManager.default.fileExists(atPath: path) else {
            close(fd)
            return nil
        }
        return FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    }

    // A killed extension releases its lock even when it never gets to discard.
    static func removeAbandoned(in root: URL) {
        let fm = FileManager.default
        let base = root.appendingPathComponent("Outbox")
        guard let folders = try? fm.contentsOfDirectory(at: base, includingPropertiesForKeys: nil) else { return }
        for dir in folders where UUID(uuidString: dir.lastPathComponent) != nil {
            guard let lock = lock(dir, create: false) else { continue }
            defer { try? lock.close() }
            if !fm.fileExists(atPath: dir.appendingPathComponent("request.json").path) {
                try? fm.removeItem(at: dir)
            }
        }
    }

    func copy(_ url: URL, name: String? = nil) throws {
        let attributes = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
        guard attributes.isRegularFile == true, attributes.isSymbolicLink != true else {
            throw Problem(localized("Choose a file to send."))
        }
        var filename = url.lastPathComponent
        if let name, !name.isEmpty, !name.contains("/"), name != ".", name != ".." {
            filename = name
            if (name as NSString).pathExtension.isEmpty && !url.pathExtension.isEmpty {
                filename += "." + url.pathExtension
            }
        }
        let dir = folder.appendingPathComponent(UUID().uuidString)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        try FileManager.default.copyItem(at: url, to: dir.appendingPathComponent(filename))
    }

    func files() throws -> [String] {
        let fm = FileManager.default
        return try fm.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
            .filter { UUID(uuidString: $0.lastPathComponent) != nil }
            .flatMap { try fm.contentsOfDirectory(at: $0, includingPropertiesForKeys: nil) }
            .map(\.path)
    }

    func discard() { try? FileManager.default.removeItem(at: folder) }

    struct Request: Codable {
        let devices: [String]
        let text: String?

        var capability: String { text == nil ? "file" : "text" }
    }

    func publish(to devices: [String], text: String?) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let data = try JSONEncoder().encode(Request(devices: devices, text: text))
        try data.write(to: folder.appendingPathComponent("request.json"), options: .atomic)
    }

    private init(folder: URL) { self.folder = folder; writer = nil }

    static func pending(in root: URL) throws -> [(Outbox, Request)] {
        let fm = FileManager.default
        let base = root.appendingPathComponent("Outbox")
        guard fm.fileExists(atPath: base.path) else { return [] }
        return try fm.contentsOfDirectory(at: base, includingPropertiesForKeys: nil).compactMap { dir in
            let url = dir.appendingPathComponent("request.json")
            guard fm.fileExists(atPath: url.path) else { return nil }
            return (Outbox(folder: dir), try JSONDecoder().decode(Request.self, from: Data(contentsOf: url)))
        }
    }
}
