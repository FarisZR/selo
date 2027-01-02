import Dispatch
import Foundation

private extension Transfer {
    var cli: CliTransfer {
        CliTransfer(id: id, deviceId: deviceId, deviceName: deviceName, incoming: incoming,
                    phase: phase.rawValue, bytesDone: bytesDone, bytesTotal: bytesTotal,
                    title: text == nil ? title : "Text", error: error ?? "", text: text,
                    bytesPerSecond: bytesPerSecond, secondsRemaining: secondsRemaining)
    }
}

// XPC may deliver completion before it returns the transfer ID to the caller.
final class CommandEvents: @unchecked Sendable {
    private let condition = NSCondition()
    private var pending: [CliEvent] = []
    private var disconnected = false

    func accept(_ event: Event) {
        condition.lock()
        defer { condition.unlock() }
        switch event {
        case .paired(let device): pending.append(.paired(device.name))
        case .devices: pending.append(.devices)
        case .transfer(let item):
            if case .transfer(let previous) = pending.last, previous.id == item.id, previous.phase == "active" {
                pending.removeLast()
            }
            pending.append(.transfer(item.cli))
        default: return
        }
        condition.signal()
    }

    func disconnect() {
        condition.lock()
        disconnected = true
        condition.signal()
        condition.unlock()
    }

    func interrupt() {
        condition.lock()
        pending.append(.interrupted)
        condition.signal()
        condition.unlock()
    }

    func next(_ timeout: UInt64?) throws -> CliEvent {
        let deadline = timeout.map { Date().addingTimeInterval(Double($0) / 1000) }
        condition.lock()
        defer { condition.unlock() }
        while pending.isEmpty {
            if disconnected { throw CliError.Message("The Selo agent stopped.") }
            if let deadline {
                if !condition.wait(until: deadline) { return .timeout }
            } else {
                condition.wait()
            }
        }
        return pending.removeFirst()
    }
}

// Rust owns the CLI. Only the connection and XPC record conversions live here.
final class CLI: CliClient, @unchecked Sendable {
    private let connect: () throws -> (Remote, CommandEvents)
    private let handleInterrupt: Bool
    private var connection: (Remote, CommandEvents)?
    private var sigint: DispatchSourceSignal?

    init(handleInterrupt: Bool = false, connect: @escaping () throws -> (Remote, CommandEvents)) {
        self.handleInterrupt = handleInterrupt
        self.connect = connect
    }

    deinit { sigint?.cancel() }

    // Command callbacks are serial. Help and invalid arguments never open the app.
    private func request<T>(_ body: (Remote) throws -> T) throws -> T {
        do {
            if let connection { return try body(connection.0) }
            let service = try connect()
            connection = service
            return try body(service.0)
        } catch { throw CliError.Message(message(error)) }
    }

    func devices() throws -> [CliDevice] {
        try request { try $0.call(.devices, as: [Device].self) }.map {
            CliDevice(id: $0.id, name: $0.name, kind: $0.kind.rawValue, connected: $0.connected, versionNote: $0.versionNote,
                      receives: $0.receives,
                      battery: $0.battery.map { CliBattery(percent: $0.percent, charging: $0.charging) },
                      ring: $0.ring.map { CliRing(on: $0.on, failed: $0.failed, note: $0.note) },
                      lastSeenMs: $0.lastSeenMs)
        }
    }

    func transfers() throws -> [CliTransfer] {
        try request { try $0.call(.transfers, as: [Transfer].self) }.map(\.cli)
    }

    func send(ids: [String], paths: [String], text: String, link: String?) throws -> [String] {
        try request { try $0.call(.send(ids, paths, text, link), as: [String].self) }
    }

    func cancel(id: String) throws { try request { try $0.perform(.cancel(id)) } }
    func ring(id: String, on: Bool) throws { try request { try $0.perform(.ring(id, on)) } }

    func clipboard() throws -> String? {
        try request { try $0.call(.latestClipboard, as: String?.self) }
    }

    func pushClipboard(text: String, ids: [String], everyone: Bool) throws {
        let count = try request { try $0.call(.clipboard(text, everyone ? nil : ids, explicit: true), as: UInt32.self) }
        guard count == ids.count else { throw CliError.Message("Sent to \(count) of \(ids.count) devices.") }
    }

    func settings(device: String?) throws -> CliSettings {
        let state = try request { try $0.call(.snapshot, as: Snapshot.self) }
        let peer = state.devices.first { $0.id == device }
        if device != nil && peer == nil { throw CliError.Message("Device no longer paired.") }
        let f = peer?.share ?? state.features
        // No player of this Mac is shared, so one device has nothing to switch.
        let features = CliFeatures(clipboard: f.clipboard, notifications: f.notifications, calls: f.calls,
                                   media: peer == nil ? f.media : nil)
        let downloads = FileManager.default.urls(for: .downloadsDirectory, in: .userDomainMask).first
        return CliSettings(name: peer?.name ?? state.name, relay: state.relay,
                           folder: downloads?.appending(path: "Selo").path ?? "",
                           features: features, muteOnCall: nil)
    }

    func configure(device: String?, name: String?, relay: String?, features: CliChanges?, mute: Bool?) throws {
        if device != nil && features?.media != nil {
            throw CliError.Message("On a Mac, --media applies to all devices. Leave out --device.")
        }
        try request { service in
            if let relay { try service.perform(.relay(relay)) }
            if let name { try service.perform(.name(name)) }
            if let f = features {
                try service.perform(.features(f.clipboard, f.notifications, f.calls, f.media, device))
            }
        }
    }

    func apps(id: String) throws -> CliApps {
        let result = try request { try $0.call(.apps(id), as: NotificationApps.self) }
        return CliApps(allowNew: !result.blockNew, apps: result.apps.map {
            CliApp(id: $0.id, name: $0.name, enabled: $0.enabled)
        })
    }

    func filter(id: String, app: String?, enabled: Bool) throws {
        try request { try $0.perform(.filter(id, app, enabled)) }
    }

    func pair(link: String) throws -> String { try request { try $0.call(.pair(link), as: Device.self).name } }
    func unpair(id: String) throws { try request { try $0.perform(.unpair(id)) } }
    func leave(anyway: Bool) throws -> Bool { try request { try $0.call(.leave(anyway: anyway), as: Bool.self) } }
    func startPairing() throws -> String { try request { try $0.call(.startPairing, as: ReceiveCode.self).link } }
    func stopPairing() throws { try request { try $0.perform(.stopPairing) } }

    func receive() throws -> Invitation {
        let code = try request { try $0.call(.receive, as: ReceiveCode.self) }
        return Invitation(link: code.link, id: code.id)
    }

    func stopReceiving(id: String) throws { try request { try $0.perform(.stopReceiving(id)) } }
    func nextEvent(timeoutMs: UInt64?) throws -> CliEvent {
        guard let connection else { throw CliError.Message("The Selo agent stopped.") }
        if handleInterrupt && sigint == nil {
            signal(SIGINT, SIG_IGN)
            let source = DispatchSource.makeSignalSource(signal: SIGINT, queue: .global())
            source.setEventHandler { connection.1.interrupt() }
            source.resume()
            sigint = source
        }
        return try connection.1.next(timeoutMs)
    }
}
