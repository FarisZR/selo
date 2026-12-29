import Foundation

extension Transfer {
    var finished: Bool { phase == .done || phase == .failed || phase == .cancelled }

    var title: String {
        if let text { return String(text.trimmingCharacters(in: .whitespacesAndNewlines).prefix(100)) }
        if names.count == 1 { return names[0] }
        return localized("{0} files", fileCount)
    }

    var webURL: URL? {
        guard let text, let url = URL(string: text.trimmingCharacters(in: .whitespacesAndNewlines)),
              let scheme = url.scheme?.lowercased(), ["http", "https"].contains(scheme),
              url.host != nil else { return nil }
        return url
    }

    var detail: String {
        let peer = incoming ? localized("From {0}", deviceName) : localized("To {0}", deviceName)
        func size(_ value: UInt64) -> String {
            ByteCountFormatter.string(fromByteCount: Int64(clamping: value), countStyle: .file)
        }
        switch phase {
        case .connecting: return localized("{0} · Connecting", peer)
        case .waiting: return localized("Waiting for {0}", deviceName)
        case .active: return localized("{0} · {1} of {2}", peer, size(bytesDone), size(bytesTotal))
        case .done: return bytesTotal == 0 ? peer : "\(peer) · \(size(bytesTotal))"
        case .failed: return error ?? localized("{0} · Failed", peer)
        case .cancelled: return localized("{0} · Cancelled", peer)
        }
    }
}

// The Rust engine remembers unfinished jobs. Keep completed items (including
// received text) across the short sessions iOS permits in the background.
struct Receipt: Codable {
    let id, peer, name: String
    let incoming: Bool
    let names: [String]
    let count: UInt32
    let text: String?
    let bytes: UInt64
    var files: [String]
    var sources: [String]?

    init(_ item: Transfer) {
        id = item.id
        peer = item.deviceId
        name = item.deviceName
        incoming = item.incoming
        names = item.names
        count = item.fileCount
        text = item.text
        bytes = item.bytesTotal
        files = item.saved.map { URL(fileURLWithPath: $0).lastPathComponent }
        sources = files.isEmpty ? nil : files
    }

    func transfer(in inbox: URL, documents: URL) -> Transfer {
        let location = sources == nil ? documents : inbox
        let paths = sources ?? files
        return Transfer(id: id, deviceId: peer, deviceName: name, incoming: incoming, phase: .done,
                        names: names, fileCount: count, text: text, bytesDone: bytes, bytesTotal: bytes,
                        direct: false, saved: paths.map { location.appendingPathComponent($0).path }, error: nil)
    }
}

struct History {
    let root: URL
    let documents: URL
    var inbox: URL { root.appendingPathComponent("Received") }
    private var path: URL { root.appendingPathComponent("Recent.json") }
    private var items: [Receipt] = []

    init(root: URL, documents: URL) {
        self.root = root
        self.documents = documents
        items = (try? JSONDecoder().decode([Receipt].self, from: Data(contentsOf: path))) ?? []
    }

    private func destination(for source: URL) -> URL {
        let fm = FileManager.default
        var target = documents.appendingPathComponent(source.lastPathComponent)
        var n = 2
        while fm.fileExists(atPath: target.path) {
            let ext = source.pathExtension
            let base = source.deletingPathExtension().lastPathComponent
            let name = "\(base) (\(n))" + (ext.isEmpty ? "" : ".\(ext)")
            target = documents.appendingPathComponent(name)
            n += 1
        }
        return target
    }

    // A process can be killed after the engine commits a file and before its
    // callback is handled. Rescue those downloads before accepting new ones.
    mutating func recover() throws {
        _ = try update([], export: true)
        let fm = FileManager.default
        guard fm.fileExists(atPath: inbox.path) else { return }
        for url in try fm.contentsOfDirectory(at: inbox, includingPropertiesForKeys: nil)
            where url.lastPathComponent != ".selo-partial" {
            try fm.moveItem(at: url, to: destination(for: url))
        }
    }

    mutating func update(_ transfers: [Transfer], export: Bool) throws -> [Transfer] {
        var changed = false
        for item in transfers where item.phase == .done && !items.contains(where: { $0.id == item.id }) {
            items.insert(Receipt(item), at: 0)
            changed = true
        }
        if items.count > 50 { items.removeLast(items.count - 50) }
        if export {
            // Only the containing app can put downloads in its Files folder.
            let fm = FileManager.default
            for index in items.indices {
                guard let sources = items[index].sources else { continue }
                for (i, name) in sources.enumerated() {
                    let source = inbox.appendingPathComponent(name)
                    guard fm.fileExists(atPath: source.path) else { continue }
                    let target = destination(for: source)
                    items[index].files[i] = target.lastPathComponent
                    // Save the chosen name before the move. If iOS stops us
                    // here, recovery can distinguish the two same-name files.
                    try JSONEncoder().encode(items).write(to: path, options: .atomic)
                    try fm.moveItem(at: source, to: target)
                }
                items[index].sources = nil
                changed = true
            }
        }
        if changed { try JSONEncoder().encode(items).write(to: path, options: .atomic) }
        return transfers.reversed().filter { $0.phase != .done } + items.map { $0.transfer(in: inbox, documents: documents) }
    }

    mutating func clear() throws {
        try JSONEncoder().encode([Receipt]()).write(to: path, options: .atomic)
        items.removeAll()
    }
}
