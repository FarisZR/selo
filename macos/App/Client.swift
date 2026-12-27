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
        run { $0.clearFinished() }
    }

    let downloads = URL.downloadsDirectory.appending(path: "Selo")
    let alerts = Alerts()
    var showWindow: () -> Void = {}
    private let worker = DispatchQueue(label: "Selo.engine", qos: .userInitiated)
    private var engine: Selo?
    private var stopping = false
    private var statusTask: Task<Void, Never>?
    private var clipboardTimer: Timer?
    private var lastCopy = 0

    func start() {
        startupFailure = nil
        let data = URL.applicationSupportDirectory.appending(path: "Selo")
        let downloads = downloads
        // Deliver callbacks after the startup snapshot on the same serial queue.
        let events = Events { [weak self, worker] event in
            worker.async { [weak self] in
                DispatchQueue.main.async { self?.handle(event) }
            }
        }
        worker.async {
            do {
                let engine = try Selo.start(dataDir: data.path, downloadDir: downloads.path,
                    defaultName: Host.current().localizedName ?? "Mac", kind: .laptop, listener: events)
                let name = engine.name(), relay = engine.relayUrl(), features = engine.features()
                let devices = engine.devices(), transfers = engine.transfers()
                DispatchQueue.main.async {
                    guard !self.stopping else { return }
                    self.engine = engine
                    self.name = name
                    self.relay = relay
                    self.features = features
                    self.devices = devices
                    self.transfers = transfers.reversed()
                    self.ready = true
                    print("Selo engine ready")
                    fflush(stdout)
                    self.updateClipboard()
                    self.alerts.start(self)
                }
                engine.announceReady()
                engine.sync()
                engine.probe()
            } catch {
                DispatchQueue.main.async { self.startupFailure = Self.message(error) }
            }
        }
    }

    func stop(_ done: @escaping () -> Void) {
        stopping = true
        clipboardTimer?.invalidate()
        alerts.stop()
        let engine = engine
        self.engine = nil
        worker.async {
            engine?.stop()
            DispatchQueue.main.async { done() }
        }
    }

    func run<T>(_ work: @escaping (Selo) throws -> T, then finish: @escaping (T) -> Void = { _ in },
                failed: @escaping () -> Void = {}) {
        guard let engine else { return }
        worker.async {
            do {
                let value = try work(engine)
                DispatchQueue.main.async { finish(value) }
            } catch {
                DispatchQueue.main.async {
                    failed()
                    self.error(Self.message(error))
                }
            }
        }
    }

    private static func message(_ error: Error) -> String {
        if case SeloError.Message(let message) = error { return message }
        return error.localizedDescription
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
        case .devices:
            run({ $0.devices() }, then: { devices in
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
            if item.finished || item.phase == .waiting { alerts.transfer(item) }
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
        if let device {
            run { try $0.setDeviceFeatures(device: device, features: value) }
        } else {
            features = value
            updateClipboard()
            alerts.checkCalls()
            run { $0.setFeatures(features: value) }
        }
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
        run({ engine in
            if let once {
                if paths.isEmpty { _ = try engine.sendOnce(code: once, files: [], text: text) }
                else { _ = try engine.sendPathsOnce(code: once, paths: paths) }
            } else if paths.isEmpty {
                _ = try engine.sendTextMany(devices: ids, text: text)
            } else {
                _ = try engine.sendPathsMany(devices: ids, paths: paths)
            }
        }, then: {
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
        let shouldRead = features.clipboard && devices.contains { $0.share.clipboard }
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
        run { try $0.setClipboard(text: text, devices: nil, explicit: false) }
    }

    func sendClipboard(to ids: [String]) {
        guard let text = NSPasteboard.general.string(forType: .string), canSync(text) else {
            error("Copy some text first. Selo skips invitations and text over 256 KB.")
            return
        }
        guard let engine else { return }
        flash("Sending clipboard…")
        // Waiting for offline devices must not block cancellation or incoming events.
        Task {
            do {
                let count = try await Task.detached {
                    try engine.pushClipboardNow(text: text, devices: ids, explicit: true)
                }.value
                flash(count == ids.count ? "Clipboard sent" : "Clipboard sent to \(count) of \(ids.count) devices")
            } catch { self.error(Self.message(error)) }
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
