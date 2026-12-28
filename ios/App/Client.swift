import SwiftUI
import Network
import BackgroundTasks

enum Sheet: Identifiable {
    case pairing, oneTime(String?), settings, setup, photos([Device])
    case text([Device]), sharing(Device), detail(Transfer)
    var id: String {
        switch self {
        case .pairing: "pairing"
        case .oneTime: "oneTime"
        case .photos: "photos"
        case .settings: "settings"
        case .setup: "setup"
        case .text: "text"
        case .sharing(let device): device.id
        case .detail(let item): item.id
        }
    }
}

@MainActor
final class Client: ObservableObject {
    static let shared = Client()
    let session = Session(exporting: true)
    @Published var state = Snapshot()
    @Published var ready = false
    @Published var sheet: Sheet?
    @Published var picker: [Device] = []
    @Published var error: String?
    @Published var notice: String?
    @Published var invitation: String?
    @Published var code: String?
    @Published var receiving: ReceiveCode?
    @Published var pairing = false
    @Published var sendingClipboard = false
    @Published var importing = false
    @Published var remove: Device?
    @Published var incomingApps = (try? JSONDecoder().decode([String: IncomingApps].self,
        from: UserDefaults.standard.object(forKey: "incomingApps") as? Data ?? Data())) ?? [:] {
        didSet {
            if let data = try? JSONEncoder().encode(incomingApps) {
                UserDefaults.standard.set(data, forKey: "incomingApps")
            }
        }
    }
    var preview = false

    private var foreground = false
    private var shutdown: Task<Void, Never>?
    private var toast: Task<Void, Never>?
    private var background = UIBackgroundTaskIdentifier.invalid
    private var monitor: NWPathMonitor?
    private var opening: Task<Bool, Never>?
    private var pendingShortcut: String?
    let sendTime = BackgroundSend()
    private let calls = PhoneCalls()
    private var lastChange: Int {
        get { UserDefaults.standard.integer(forKey: "lastChange") }
        set { UserDefaults.standard.set(newValue, forKey: "lastChange") }
    }

    func message(_ text: String) {
        toast?.cancel()
        withAnimation { notice = text }
        UIAccessibility.post(notification: .announcement, argument: text)
        toast = Task {
            try? await Task.sleep(for: .seconds(3))
            if !Task.isCancelled { withAnimation { notice = nil } }
        }
    }

    func report(_ failure: Error) {
        if failure is CancellationError { return }
        if case let SeloError.Message(text) = failure { error = text }
        else { error = failure.localizedDescription }
    }

    @discardableResult
    func open() async -> Bool {
        if preview { return false }
        if let opening { return await opening.value }
        let task = Task { () -> Bool in
            do {
                let listener = Events { [weak self] update in
                    Task { @MainActor in self?.receive(update) }
                }
                let tablet = UIDevice.current.userInterfaceIdiom == .pad
                for _ in 0..<60 {
                    try Task.checkCancellation()
                    if try await session.start(tablet: tablet, events: listener) {
                        try Task.checkCancellation()
                        do { try await session.drain() } catch { report(error) }
                        try await refresh()
                        try Task.checkCancellation()
                        ready = true
                        return true
                    }
                    try await Task.sleep(for: .milliseconds(250))
                }
                throw Problem("Finish sharing and try again.")
            } catch is CancellationError { return false }
            catch { report(error); return false }
        }
        opening = task
        defer { if !task.isCancelled { opening = nil } }
        return await task.value
    }

    func activate() {
        guard !preview else { return }
        foreground = true
        shutdown?.cancel()
        endBackgroundTime()
        Task {
            guard await open(), foreground else { return }
            if monitor == nil {
                // A brief trip to the background can leave the same engine running.
                try? await session.run {
                    $0.setPeerWatch(enabled: true, persistent: false)
                    $0.announceReady()
                }
                guard foreground else { return }
                let watcher = NWPathMonitor()
                watcher.pathUpdateHandler = { [session] _ in
                    Task { try? await session.run { $0.networkChanged() } }
                }
                watcher.start(queue: .global(qos: .utility))
                monitor = watcher
            }
            calls.observe(state.features.calls && !state.devices.isEmpty)
            if sheet?.id == "pairing" && code == nil { newCode() }
            if let shortcut = pendingShortcut { handleShortcut(shortcut) }
            else { shareOnFocus() }
            if !state.devices.isEmpty && !UserDefaults.standard.bool(forKey: "guideSeen") && sheet == nil {
                sheet = .setup
            }
        }
    }

    func deactivate() {
        guard !preview else { return }
        foreground = false
        calls.observe(false)
        monitor?.cancel()
        monitor = nil
        code = nil
        if background == .invalid {
            background = UIApplication.shared.beginBackgroundTask(withName: "Finish transfers") { [weak self] in
                self?.shutdown?.cancel()
                Task { await self?.stop() }
            }
        }
        shutdown?.cancel()
        shutdown = Task {
            _ = await opening?.value
            guard !foreground else { return }
            try? await session.run {
                $0.setPeerWatch(enabled: false, persistent: false)
                $0.stopPairing()
            }
            for _ in 0..<40 {
                guard !Task.isCancelled && !foreground else { return }
                if !importing, !(await session.busy()) { break }
                try? await Task.sleep(for: .milliseconds(500))
            }
            if !Task.isCancelled { await stop() }
        }
    }

    private func endBackgroundTime() {
        if background != .invalid {
            UIApplication.shared.endBackgroundTask(background)
            background = .invalid
        }
    }

    func stop() async {
        guard !foreground else { return }
        if sendTime.running {
            endBackgroundTime()
            return
        }
        sendTime.finish(false)
        opening?.cancel()
        opening = nil
        ready = false
        calls.observe(false)
        followBattery(false)
        if await session.stop() { Storage.scheduleRetry() }
        else { BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: Storage.retryID) }
        endBackgroundTime()
    }

    func retry(_ job: BGTask) {
        let work = Task {
            let opened = await open()
            if opened {
                while !foreground && !Task.isCancelled {
                    if !(await session.busy()) { break }
                    try? await Task.sleep(for: .seconds(1))
                }
            }
            await stop()
            job.setTaskCompleted(success: opened && !Task.isCancelled)
        }
        job.expirationHandler = { work.cancel() }
    }

    // iOS only reports the level while this is on.
    private func followBattery(_ wanted: Bool) {
        guard UIDevice.current.isBatteryMonitoringEnabled != wanted else { return }
        UIDevice.current.isBatteryMonitoringEnabled = wanted
        sendBattery()
    }

    func sendBattery() {
        // Negative while the level is unknown, as in the simulator.
        let level = UIDevice.current.batteryLevel
        let battery = level < 0 ? nil : Battery(percent: UInt8(min(max(Int((level * 100).rounded()), 0), 100)),
                                                charging: UIDevice.current.batteryState == .charging)
        Task { try? await session.run { $0.setBattery(battery: battery) } }
    }

    func refresh() async throws {
        let snapshot = try await session.snapshot()
        try Task.checkCancellation()
        state = snapshot
        followBattery(snapshot.batteryWanted)
        let paired = Set(snapshot.devices.map(\.id))
        for id in incomingApps.keys where !paired.contains(id) { incomingApps.removeValue(forKey: id) }
        UIApplication.shared.shortcutItems = snapshot.devices.prefix(4).map {
            UIApplicationShortcutItem(type: $0.id, localizedTitle: "Send to \($0.name)",
                                      localizedSubtitle: nil, icon: .init(systemImageName: Destination($0).symbol))
        }
    }

    func perform(_ block: @escaping @Sendable (Selo) throws -> Void) {
        Task {
            do { try await session.run(block); try await refresh() } catch { report(error) }
        }
    }

    func handleShortcut(_ id: String) {
        pendingShortcut = id
        guard foreground, ready else { return }
        pendingShortcut = nil
        if id == "clipboard" { sendClipboard() }
        else if let target = state.devices.first(where: { $0.id == id }) { picker = [target] }
    }

    private func receive(_ event: Update) {
        switch event {
        case .warning(let warning): message(warning)
        case .devices:
            Task { if ready { do { try await refresh() } catch { report(error) } } }
        case .paired(let device):
            didPair(device)
        case .transfer(let item):
            Alerts.transfer(item)
            Task {
                do {
                    let list = try await session.transfers()
                    if ready {
                        state.transfers = list
                        let continued = sendTime.running
                        sendTime.update(list)
                        if continued && !sendTime.running && !foreground { await stop() }
                    }
                } catch { report(error) }
            }
        case .clipboard(let item):
            guard foreground, state.features.clipboard,
                  state.devices.first(where: { $0.id == item.deviceId })?.share.clipboard == true else { return }
            let defaults = UserDefaults.standard
            // A reconnect must not replace something copied in another app.
            // A live send still works if the sender's clock runs slow.
            guard item.id != defaults.string(forKey: "clipID") else { return }
            if item.fromGreeting {
                guard lastChange == UIPasteboard.general.changeCount,
                      item.timestampMs > UInt64(defaults.double(forKey: "clipTime")) else { return }
            }
            defaults.set(item.id, forKey: "clipID")
            copy(item.text)
            message("Copied from \(item.deviceName)")
        case .notification(let event):
            let id = event.deviceId, item = event.notification
            guard let device = state.devices.first(where: { $0.id == id }) else { return }
            if incomingApps[id]?.names[item.appId] != item.app {
                incomingApps[id, default: IncomingApps()].remember(item)
            }
            if device.share.notifications && incomingApps[id]?.allows(item.appId) != false {
                Alerts.mirror(event)
            }
        case .dismissed(let device, let id): Alerts.remove("\(device):\(id)")
        case .call(let event):
            if state.devices.first(where: { $0.id == event.deviceId })?.share.calls == true {
                Alerts.call(event)
            }
        }
    }

    func newCode() {
        code = nil
        Task {
            do { code = try await session.run { try $0.startPairing() } }
            catch { report(error) }
        }
    }

    func endPairing() {
        code = nil
        Task { try? await session.run { $0.stopPairing() } }
    }

    func pair(_ link: String) {
        guard !pairing else { return }
        pairing = true
        let value = link.trimmingCharacters(in: .whitespacesAndNewlines)
        Task {
            defer { pairing = false }
            guard await open() else { return }
            do {
                _ = try await session.run { try $0.pair(link: value) }
            } catch { report(error) }
        }
    }

    private func didPair(_ device: Device) {
        if code != nil { endPairing() }
        sheet = nil
        message("Paired with \(device.name)")
        Task {
            do {
                try await refresh()
                calls.observe(state.features.calls)
                if !UserDefaults.standard.bool(forKey: "guideSeen") {
                    try await Task.sleep(for: .milliseconds(450))
                    if sheet == nil { sheet = .setup }
                }
            } catch { report(error) }
        }
    }

    func setFeatures(_ features: Features, device: Device?) {
        if let device {
            let ending = features.calls ? [] : calls.alerts
            perform { client in
                for id in ending { try client.endCallOn(device: device.id, id: id) }
                try client.setDeviceFeatures(device: device.id, features: features)
            }
        } else {
            state.features = features
            calls.observe(features.calls && !state.devices.isEmpty)
            perform { $0.setFeatures(features: features) }
        }
    }

    func pick(_ targets: [Device]) {
        if state.pendingShare {
            Task {
                do { try await session.drain(to: targets.map(\.id)); try await refresh() }
                catch { report(error) }
            }
        } else { picker = targets }
    }

    func sendPhotos(_ providers: [NSItemProvider], to targets: [Device]) {
        sheet = nil
        guard !providers.isEmpty else { return }
        prepare(targets) { box in
            for provider in providers {
                guard try await box.importItem(provider) == nil else { throw Problem("Choose a photo or video.") }
            }
        }
    }

    func sendFiles(_ urls: [URL], to targets: [Device]) {
        guard !urls.isEmpty else { return }
        prepare(targets) { box in
            try await Task.detached(priority: .userInitiated) {
                for url in urls {
                    let scoped = url.startAccessingSecurityScopedResource()
                    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
                    var failure: NSError?
                    var copyError: Error?
                    NSFileCoordinator().coordinate(readingItemAt: url, options: .withoutChanges,
                                                   error: &failure) { item in
                        do { try box.copy(item) } catch { copyError = error }
                    }
                    if let failure { throw failure }
                    if let copyError { throw copyError }
                }
            }.value
        }
    }

    private func prepare(_ targets: [Device], load: @escaping (Outbox) async throws -> Void) {
        guard !targets.isEmpty else { return }
        importing = true
        Task {
            defer { importing = false }
            do {
                let box = try Outbox(root: Storage.directory())
                let ids: [String]
                do {
                    try await load(box)
                    ids = try await session.sendImport(box, devices: targets.map(\.id))
                } catch { box.discard(); throw error }
                Storage.scheduleRetry()
                guard ready else { return }
                state.transfers = try await session.transfers()
                if foreground { sendTime.track(state.transfers, new: ids) }
            } catch { report(error) }
        }
    }

    func readShares() async {
        do { try await session.drain() } catch { report(error) }
        do { try await refresh() } catch { report(error) }
    }

    func discardPending() {
        Task {
            do {
                for (box, request) in try Outbox.pending(in: Storage.directory()) where request.devices.isEmpty {
                    box.discard()
                }
                try await refresh()
            } catch { report(error) }
        }
    }

    func clear() {
        Task {
            do { try await session.clear(); try await refresh() } catch { report(error) }
        }
    }

    func copy(_ text: String) {
        UIPasteboard.general.string = text
        noteCopy()
    }

    private func noteCopy() {
        lastChange = UIPasteboard.general.changeCount
        UserDefaults.standard.set(Date.now.timeIntervalSince1970 * 1000, forKey: "clipTime")
    }

    func shareOnFocus() {
        let board = UIPasteboard.general
        guard foreground, ready, lastChange != board.changeCount else { return }
        noteCopy()
        guard state.features.clipboard, state.devices.contains(where: { $0.share.clipboard && $0.receives.contains("clipboard") }),
              UserDefaults.standard.bool(forKey: "automaticClipboard"), board.hasStrings,
              !board.contains(pasteboardTypes: ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType"]),
              let text = board.string, !text.contains("selo://pair/"), !text.contains("selo://receive/"),
              text.utf8.count <= 262144 else { return }
        perform { try $0.setClipboard(text: text, devices: nil, explicit: false) }
    }

    func sendClipboard(to targets: [Device]? = nil) {
        let expected = targets?.count ?? state.devices.count
        guard expected > 0 else { error = "Pair a device first."; return }
        guard let text = UIPasteboard.general.string, !text.isEmpty else { error = "Copy some text first."; return }
        guard text.utf8.count <= 262144 else { error = "Clipboard text is too long."; return }
        noteCopy()
        sendingClipboard = true
        message("Sending clipboard…")
        Task {
            defer { sendingClipboard = false }
            do {
                let count = try await session.run {
                    try $0.pushClipboardNow(text: text, devices: targets?.map(\.id), explicit: true)
                }
                if count == 0 { error = "Couldn’t deliver the clipboard." }
                else if Int(count) < expected { message("Sent to \(count) of \(expected) devices") }
                else { message("Clipboard sent") }
            } catch { report(error) }
        }
    }
}
