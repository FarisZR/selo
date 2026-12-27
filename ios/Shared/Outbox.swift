import Foundation

enum Storage {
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

struct Problem: LocalizedError {
    let errorDescription: String?
    init(_ text: String) { errorDescription = text }
}

struct Destination: Codable, Identifiable {
    let id: String
    let name: String
    let symbol: String

    init(_ device: Device) {
        id = device.id
        name = device.name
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

    init(root: URL) {
        folder = root.appendingPathComponent("Outbox").appendingPathComponent(UUID().uuidString)
    }

    func copy(_ url: URL, name: String? = nil) throws {
        let attributes = try url.resourceValues(forKeys: [.isRegularFileKey, .isSymbolicLinkKey])
        guard attributes.isRegularFile == true, attributes.isSymbolicLink != true else {
            throw Problem("Choose a file to send.")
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
    }

    func publish(to devices: [String], text: String?) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let data = try JSONEncoder().encode(Request(devices: devices, text: text))
        try data.write(to: folder.appendingPathComponent("request.json"), options: .atomic)
    }

    private init(folder: URL) { self.folder = folder }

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
