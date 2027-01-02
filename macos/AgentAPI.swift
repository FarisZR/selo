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
    case cancel(String), ring(String, Bool), media(String, MediaAction)
    case name(String), relay(String), features(Bool?, Bool?, Bool?, Bool?, String?)
    case clipboard(String, [String]?, explicit: Bool), latestClipboard
    case clipboardImage(String, [String]?, explicit: Bool)
    case pair(String), unpair(String), leave(anyway: Bool), startPairing, stopPairing
    case receive, stopReceiving(String)
    case apps(String), filter(String, String?, Bool), dismiss(String, String), act(String, NotificationAction)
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

// Each kind of code has one slot in the engine, shared by the window and CLI.
final class Invitations: @unchecked Sendable {
    private let lock = NSLock()
    private var owner: UUID?
    private var receiving: (session: UUID, id: String, expires: ContinuousClock.Instant)?

    func receive(_ engine: Selo, for session: UUID) throws -> ReceiveCode {
        try lock.withLock {
            if let current = receiving, current.session != session, current.expires > .now,
               !engine.transfers().contains(where: { $0.id == current.id }) {
                throw Problem("Close the other one-time code first.")
            }
            let code = try engine.startReceiving()
            receiving = (session, code.id, .now + .seconds(600))
            return code
        }
    }

    func stopReceiving(_ engine: Selo, for session: UUID, id: String? = nil) {
        lock.withLock {
            guard let current = receiving, current.session == session, id == nil || current.id == id else { return }
            engine.stopReceiving(id: current.id)
            receiving = nil
        }
    }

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
    private static let featureLock = NSLock()
    private let engine: Selo
    private let emit: @Sendable (Event) -> Void
    private let invitations: Invitations
    private let id = UUID()
    private let codeLock = NSLock()
    private var closed = false
    private let version: String

    init(_ engine: Selo, version: String = "", invitations: Invitations = Invitations(), emit: @escaping @Sendable (Event) -> Void) {
        self.engine = engine
        self.version = version
        self.invitations = invitations
        self.emit = emit
    }

    func close() {
        codeLock.withLock {
            closed = true
            invitations.stop(engine, for: id)
            invitations.stopReceiving(engine, for: id)
        }
    }

    // XPC can disconnect before the worker starts. Never reserve a code for a departed client.
    private func startCode(pairing: Bool) throws -> ReceiveCode {
        try codeLock.withLock {
            guard !closed else { throw Problem("The Selo connection closed.") }
            return try pairing ? invitations.start(engine, for: id) : invitations.receive(engine, for: id)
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
        case .ring(let device, let on): try engine.ring(device: device, on: on)
        case .media(let device, let action): try engine.controlMedia(device: device, action: action)
        case .name(let name):
            engine.setName(name: name)
            emit(.settings(engine.name(), engine.relayUrl(), engine.features()))
            return try encoder.encode(engine.name())
        case .relay(let url):
            try engine.setRelayUrl(url: url)
            emit(.settings(engine.name(), engine.relayUrl(), engine.features()))
            return try encoder.encode(engine.relayUrl())
        case .features(let clipboard, let notifications, let calls, let media, let device):
            try Self.featureLock.withLock {
                var value = engine.features()
                if let device {
                    guard let peer = engine.devices().first(where: { $0.id == device }) else {
                        throw Problem("Device no longer paired.")
                    }
                    value = peer.share
                }
                if let clipboard { value.clipboard = clipboard }
                if let notifications { value.notifications = notifications }
                if let calls { value.calls = calls }
                if let media { value.media = media }
                if let device { try engine.setDeviceFeatures(device: device, features: value) }
                else { engine.setFeatures(features: value); emit(.settings(engine.name(), engine.relayUrl(), value)) }
            }
        case .clipboard(let text, let ids, let explicit):
            guard canSync(text) else { throw Problem("Choose text under 256 KB without Selo invitations.") }
            if explicit {
                return try encoder.encode(engine.pushClipboardNow(text: text, devices: ids, explicit: true))
            }
            try engine.setClipboard(text: text, devices: nil, explicit: false)
        case .clipboardImage(let path, let ids, let explicit):
            if explicit {
                return try encoder.encode(engine.pushClipboardImageNow(path: path, devices: ids, explicit: true))
            }
            try engine.setClipboardImage(path: path, devices: nil, explicit: false)
        case .latestClipboard: return try encoder.encode(engine.latestClipboard()?.text)
        case .pair(let link): return try encoder.encode(engine.pair(link: link))
        case .unpair(let device): try engine.unpair(device: device)
        case .leave(let anyway): return try encoder.encode(engine.leave(anyway: anyway))
        case .startPairing: return try encoder.encode(startCode(pairing: true))
        case .stopPairing: invitations.stop(engine, for: id)
        case .receive: return try encoder.encode(startCode(pairing: false))
        case .stopReceiving(let code): invitations.stopReceiving(engine, for: id, id: code)
        case .apps(let id): return try encoder.encode(engine.notificationApps(device: id))
        case .filter(let device, let app, let enabled):
            try engine.setNotificationApp(device: device, app: app, enabled: enabled)
        case .dismiss(let device, let id): try engine.dismissNotification(device: device, id: id)
        case .act(let device, let action): try engine.actOnNotification(device: device, action: action)
        }
        return try encoder.encode(true)
    }
}
