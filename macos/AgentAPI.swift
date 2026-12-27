import Foundation

struct Problem: LocalizedError {
    let message: String
    init(_ message: String) { self.message = message }
    var errorDescription: String? { message }
}

func message(_ error: Error) -> String {
    if case SeloError.Message(let text) = error { return text }
    return error.localizedDescription
}

struct Snapshot: Codable {
    let name: String
    let relay: String
    let features: Features
    let devices: [Device]
    let transfers: [Transfer]
}

enum Request: Codable {
    case version, snapshot, devices, transfers, clear, wake
    case send([String], [String], String, String?)
    case cancel(String)
    case name(String), relay(String), features(Features, String?)
    case clipboard(String, [String]?), latestClipboard
    case pair(String), unpair(String), startPairing, stopPairing
    case receive, stopReceiving(String)
    case apps(String), filter(String, String?, Bool), dismiss(String, String)
}

// Both clients use this protocol. The agent alone opens the identity and queue.
struct Remote: Sendable {
    let exchange: @Sendable (Data) throws -> Data

    func call<T: Decodable>(_ request: Request, as: T.Type) throws -> T {
        let data = try exchange(JSONEncoder().encode(request))
        return try JSONDecoder().decode(T.self, from: data)
    }

    func perform(_ request: Request) throws {
        _ = try exchange(JSONEncoder().encode(request))
    }
}

// The engine accepts one pairing secret at a time. Closing a CLI session
// must never invalidate the code in another window.
final class Pairing: @unchecked Sendable {
    private let lock = NSLock()
    private var owner: UUID?

    func start(_ engine: Selo, for session: UUID) throws -> ReceiveCode {
        try lock.withLock {
            guard owner == nil || owner == session else { throw Problem("Close the other pairing code first.") }
            let link = try engine.startPairing()
            owner = session
            return ReceiveCode(link: link, id: "")
        }
    }

    func stop(_ engine: Selo, for session: UUID) {
        lock.withLock {
            guard session == owner else { return }
            engine.stopPairing()
            owner = nil
        }
    }
}

final class AgentSession: @unchecked Sendable {
    private let engine: Selo
    private let emit: @Sendable (Event) -> Void
    private var receiving: String?
    private let pairing: Pairing
    private let id = UUID()
    private let version: String
    private let lock = NSLock()

    init(_ engine: Selo, version: String = "", pairing: Pairing = Pairing(), emit: @escaping @Sendable (Event) -> Void) {
        self.engine = engine
        self.version = version
        self.pairing = pairing
        self.emit = emit
    }

    func close() {
        lock.withLock {
            pairing.stop(engine, for: id)
            if let receiving { engine.stopReceiving(id: receiving); self.receiving = nil }
        }
    }

    func reply(_ data: Data) throws -> Data {
        let request = try JSONDecoder().decode(Request.self, from: data)
        let encoder = JSONEncoder()
        switch request {
        case .version: return try encoder.encode(version)
        case .snapshot:
            return try encoder.encode(Snapshot(name: engine.name(), relay: engine.relayUrl(), features: engine.features(),
                                               devices: engine.devices(), transfers: engine.transfers()))
        case .devices: return try encoder.encode(engine.devices())
        case .transfers: return try encoder.encode(engine.transfers())
        case .clear: engine.clearFinished(); emit(.cleared)
        case .wake: engine.networkChanged(); engine.announceReady()
        case .send(let ids, let paths, let text, let code):
            if let code {
                let id = try paths.isEmpty ? engine.sendOnce(code: code, files: [], text: text)
                    : engine.sendPathsOnce(code: code, paths: paths)
                return try encoder.encode([id])
            }
            guard !ids.isEmpty else { throw Problem("Choose a device.") }
            return try encoder.encode(paths.isEmpty ? engine.sendTextMany(devices: ids, text: text)
                : engine.sendPathsMany(devices: ids, paths: paths))
        case .cancel(let id):
            guard engine.transfers().contains(where: { $0.id == id && !$0.finished }) else {
                throw Problem("No pending transfer with that ID.")
            }
            engine.cancel(transfer: id)
        case .name(let name):
            engine.setName(name: name)
            emit(.settings(engine.name(), engine.relayUrl(), engine.features()))
            return try encoder.encode(engine.name())
        case .relay(let url):
            try engine.setRelayUrl(url: url)
            emit(.settings(engine.name(), engine.relayUrl(), engine.features()))
            return try encoder.encode(engine.relayUrl())
        case .features(let value, let device):
            if let device { try engine.setDeviceFeatures(device: device, features: value) }
            else { engine.setFeatures(features: value); emit(.settings(engine.name(), engine.relayUrl(), value)) }
        case .clipboard(let text, let ids):
            guard canSync(text) else { throw Problem("Choose text under 256 KB without Selo invitations.") }
            if let ids {
                return try encoder.encode(engine.pushClipboardNow(text: text, devices: ids, explicit: true))
            }
            try engine.setClipboard(text: text, devices: nil, explicit: false)
        case .latestClipboard: return try encoder.encode(engine.latestClipboard()?.text)
        case .pair(let link): return try encoder.encode(engine.pair(link: link))
        case .unpair(let device): try engine.unpair(device: device)
        case .startPairing: return try encoder.encode(pairing.start(engine, for: id))
        case .stopPairing: pairing.stop(engine, for: id)
        case .receive:
            return try lock.withLock {
                let code = try engine.startReceiving()
                receiving = code.id
                return try encoder.encode(code)
            }
        case .stopReceiving(let id):
            lock.withLock {
                engine.stopReceiving(id: id)
                if receiving == id { receiving = nil }
            }
        case .apps(let id): return try encoder.encode(engine.notificationApps(device: id))
        case .filter(let device, let app, let enabled):
            try engine.setNotificationApp(device: device, app: app, enabled: enabled)
        case .dismiss(let device, let id): try engine.dismissNotification(device: device, id: id)
        }
        return try encoder.encode(true)
    }
}
