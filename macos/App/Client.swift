import ServiceManagement
import SwiftUI

enum Panel: Identifiable {
    case pair(String = "", UUID = UUID())
    case once(String = "", [URL] = [], String = "", UUID = UUID())
    case send([URL], String = "", String? = nil, UUID = UUID())
    case sharing(Device)
    case text(String)

    var id: String {
        switch self {
        case .pair(_, let id), .once(_, _, _, let id), .send(_, _, _, let id): id.uuidString
        case .sharing(let device): device.id
        case .text: "text"
        }
    }
}

@MainActor
final class Client: ObservableObject {
    @Published var devices: [Device] = []
    @Published var transfers: [Transfer] = []
    @Published var name = ""
    @Published var relay = ""
    @Published var features = Features(clipboard: true, notifications: true, calls: true)
    @Published var panel: Panel?
    @Published var status: String?
    @Published var ready = false
    @Published var startupFailure: String?
    @Published var filter = Filter.all

    var selectedDevice: Device? {
        guard case .device(let id) = filter else { return nil }
        return devices.first { $0.id == id }
    }

    var targets: [String] { selectedDevice.map { [$0.id] } ?? [] }

    func clearFinished() {
        transfers.removeAll(where: \.finished)
        run { try $0.perform(.clear) }
    }

    let downloads = URL.downloadsDirectory.appending(path: "Selo")
    let alerts = Alerts()
    #if SPARKLE
    let updates = Updates()
    #endif
    var showWindow: () -> Void = {}
    private let worker = DispatchQueue(label: "Selo.engine", qos: .userInitiated)
    private var engine: Remote?
    private var connectionID = UUID()
    private var stopping = false
    private var statusTask: Task<Void, Never>?
    private var clipboardTimer: Timer?
    private var lastCopy = 0

    func start() {
        startupFailure = nil
        let agent = SMAppService.agent(plistName: serviceName + ".plist")
        Task {
            do {
                let defaults = UserDefaults.standard
                let version = buildVersion
                if agent.status == .enabled, defaults.string(forKey: "agentVersion") != version {
                    // Replace the running helper when Sparkle or Homebrew replaced the bundle.
                    try await agent.unregister()
                }
                if agent.status == .notRegistered { try agent.register() }
                guard agent.status == .enabled else {
                    throw Problem("Allow Selo in System Settings → Login Items, then try again.")
                }
                defaults.set(version, forKey: "agentVersion")
                connect()
            } catch {
                startupFailure = message(error)
            }
        }
    }

    private func connect() {
        let id = UUID()
        connectionID = id
        // Hold events behind the initial snapshot only. Pairing can block the request worker.
        let events = DispatchQueue(label: "Selo.incoming", qos: .userInitiated)
        events.async {
            let connection = AgentConnection(events: { [weak self] event in
                events.async { [weak self] in
                    DispatchQueue.main.async {
                        guard let self, self.connectionID == id, self.ready else { return }
                        self.handle(event)
                    }
                }
            }, disconnected: { [weak self] in
                events.async { [weak self] in
                    DispatchQueue.main.async {
                        guard let self, self.connectionID == id, self.ready, !self.stopping else { return }
                        self.ready = false
                        self.engine = nil
                        self.clipboardTimer?.invalidate()
                        self.clipboardTimer = nil
                        self.alerts.stop()
                        self.start()
                    }
                }
            })
            do {
                let engine = connection.remote
                guard try engine.call(.version, as: String.self) == buildVersion else {
                    throw Problem("Relaunch Selo to finish updating.")
                }
                let snapshot = try engine.call(.snapshot, as: Snapshot.self)
                DispatchQueue.main.async {
                    guard self.connectionID == id, !self.stopping else { return }
                    self.engine = engine
                    self.name = snapshot.name
                    self.relay = snapshot.relay
                    self.features = snapshot.features
                    self.devices = snapshot.devices
                    self.transfers = snapshot.transfers.reversed()
                    self.ready = true
                    print("Selo engine ready")
                    fflush(stdout)
                    self.updateClipboard()
                    self.alerts.start(self)
                    #if SPARKLE
                    self.updates.resumeIfIdle()
                    #endif
                }
            } catch {
                DispatchQueue.main.async { self.startupFailure = message(error) }
            }
        }
    }

    func stop(_ done: @escaping () -> Void) {
        stopping = true
        clipboardTimer?.invalidate()
        alerts.stop()
        self.engine = nil
        worker.async {
            DispatchQueue.main.async { done() }
        }
    }

    func run<T>(_ work: @escaping (Remote) throws -> T, then finish: @escaping (T) -> Void = { _ in },
                failed: @escaping () -> Void = {}) {
        guard let engine else { failed(); return }
        worker.async {
            do {
                let value = try work(engine)
                DispatchQueue.main.async { finish(value) }
            } catch {
                DispatchQueue.main.async {
                    failed()
                    self.error(message(error))
                }
            }
        }
    }

    func error(_ message: String) {
        showWindow()
        let alert = NSAlert()
        alert.messageText = message
        if let window = NSApp.keyWindow {
            alert.beginSheetModal(for: window)
        } else {
            alert.runModal()
        }
    }

    func flash(_ message: String) {
        statusTask?.cancel()
        status = message
        statusTask = Task {
            try? await Task.sleep(for: .seconds(5))
            if !Task.isCancelled { status = nil }
        }
    }

    private func handle(_ event: Event) {
        guard !stopping else { return }
        switch event {
        case .settings(let name, let relay, let features):
            self.name = name
            self.relay = relay
            self.features = features
            updateClipboard()
            alerts.checkCalls()
        case .cleared:
            transfers.removeAll(where: \.finished)
        case .devices:
            run({ try $0.call(.devices, as: [Device].self) }, then: { devices in
                self.devices = devices
                if case .device = self.filter, self.selectedDevice == nil { self.filter = .all }
                self.updateClipboard()
                self.alerts.checkCalls()
            })
        case .paired(let device):
            if case .pair = panel { panel = nil }
            flash("Paired with \(device.name)")
        case .transfer(let item):
            if let index = transfers.firstIndex(where: { $0.id == item.id }) {
                transfers[index] = item
            } else {
                transfers.insert(item, at: 0)
                if transfers.count > 50, let i = transfers.lastIndex(where: \.finished) {
                    transfers.remove(at: i)
                }
            }
            if item.finished || item.phase == .waiting {
                alerts.transfer(item)
                #if SPARKLE
                updates.resumeIfIdle()
                #endif
            }
        case .clipboard(let event):
            if allows(event.deviceId, \.clipboard), canSync(event.text) { copy(event.text) }
        case .notification(let event):
            if allows(event.deviceId, \.notifications) { alerts.mirror(event) }
        case .dismissed(let device, let id):
            alerts.remove(device, id)
        case .call(let event):
            alerts.call(event)
        case .warning(let warning):
            flash(warning)
            alerts.warning(warning)
        }
    }

    func allows(_ id: String, _ feature: KeyPath<Features, Bool>) -> Bool {
        features[keyPath: feature] && devices.contains { $0.id == id && $0.share[keyPath: feature] }
    }

    func save(_ value: Features, device: String?) {
        if device == nil {
            features = value
            updateClipboard()
            alerts.checkCalls()
        }
        run { try $0.perform(.features(value.clipboard, value.notifications, value.calls, device)) }
    }

    func chooseFiles(for ids: [String] = []) {
        showWindow()
        if let files = pickFiles() {
            if ids.isEmpty { panel = .send(files) }
            else { send(files, to: ids) }
        }
    }

    func send(_ files: [URL], text: String = "", to ids: [String], once: String? = nil,
              failed: @escaping () -> Void = {}) {
        let paths = files.map(\.path)
        run({ try $0.perform(.send(ids, paths, text, once)) }, then: {
            self.panel = nil
            if self.targets != ids || ids.isEmpty { self.filter = .all }
        }, failed: failed)
    }

    func copy(_ text: String) {
        let board = NSPasteboard.general
        board.clearContents()
        board.setString(text, forType: .string)
        lastCopy = board.changeCount
    }

    func updateClipboard() {
        let shouldRead = features.clipboard && devices.contains { $0.share.clipboard && $0.receives.contains("clipboard") }
            && UserDefaults.standard.bool(forKey: "autoCopy")
        guard shouldRead else {
            clipboardTimer?.invalidate()
            clipboardTimer = nil
            return
        }
        guard clipboardTimer == nil else { return }
        lastCopy = NSPasteboard.general.changeCount
        clipboardTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] _ in
            Task { @MainActor in self?.readClipboard() }
        }
        clipboardTimer?.tolerance = 0.25
    }

    private func readClipboard() {
        let board = NSPasteboard.general
        let revision = board.changeCount
        guard lastCopy != revision else { return }
        lastCopy = revision
        let privateTypes = ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType",
                            "org.nspasteboard.AutoGeneratedType", "com.agilebits.onepassword"]
        guard !privateTypes.contains(where: { board.types?.contains(.init($0)) == true }),
              let text = board.string(forType: .string), board.changeCount == revision, canSync(text) else { return }
        run { try $0.perform(.clipboard(text, nil, explicit: false)) }
    }

    // Returns what went wrong. Waking a phone can take a minute, so other requests go on meanwhile.
    func act(_ device: String, _ action: NotificationAction) async -> String? {
        guard let engine else { return "Not sent. Selo is not ready." }
        do {
            try await Task.detached { try engine.perform(.act(device, action)) }.value
            return nil
        } catch { return message(error) }
    }

    func sendClipboard(to ids: [String]? = nil) {
        guard let text = NSPasteboard.general.string(forType: .string), canSync(text) else {
            error("Copy some text first. Selo skips invitations and text over 256 KB.")
            return
        }
        guard let engine else { return }
        let expected = ids?.count ?? devices.count
        flash("Sending clipboard…")
        // Waiting for offline devices must not block cancellation or incoming events.
        Task {
            do {
                let count = try await Task.detached {
                    try engine.call(.clipboard(text, ids, explicit: true), as: UInt32.self)
                }.value
                flash(count == expected ? "Clipboard sent" : "Clipboard sent to \(count) of \(expected) devices")
            } catch { self.error(message(error)) }
        }
    }
}

@MainActor
func pickFiles() -> [URL]? {
    let picker = NSOpenPanel()
    picker.canChooseDirectories = true
    picker.allowsMultipleSelection = true
    picker.prompt = "Choose"
    return picker.runModal() == .OK ? picker.urls : nil
}
