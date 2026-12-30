import ImageIO
import ServiceManagement
import SwiftUI
import UniformTypeIdentifiers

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
    @Published var features = Features(clipboard: true, notifications: true, calls: true, media: true)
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
    private var pendingImage: (id: UUID, device: String)?

    nonisolated private static let autoImageLimit = 16 * 1024 * 1024
    nonisolated private static let maxImageLimit = 64 * 1024 * 1024

    func start() { start(allowRecovery: true) }

    private func start(allowRecovery: Bool) {
        startupFailure = nil
        let agent = SMAppService.agent(plistName: serviceName + ".plist")
        Task {
            do {
                let defaults = UserDefaults.standard
                // Ad hoc peers must reconnect to the new binaries even on a same-version rebuild.
                let version = signingRequirement.isEmpty ? clientRequirement() + agentRequirement() : buildVersion
                let changed = agent.status == .enabled && defaults.string(forKey: "agentVersion") != version
                if changed {
                    try await agent.unregister()
                }
                // On first launch macOS can report .notFound until a registration record exists.
                let status = agent.status
                if status == .notRegistered || status == .notFound { try agent.register() }
                switch agent.status {
                case .enabled: break
                case .requiresApproval:
                    throw Problem(localized("Allow Selo in System Settings → Login Items, then try again."))
                default:
                    throw Problem(localized("Could not reach the Selo background service."))
                }
                connect(version: version, recover: changed && signingRequirement.isEmpty && allowRecovery)
            } catch {
                startupFailure = message(error)
            }
        }
    }

    private func connect(version: String, recover: Bool) {
        let id = UUID()
        connectionID = id
        // Hold events behind the initial snapshot only. Pairing can block the request worker.
        let events = DispatchQueue(label: "Selo.incoming", qos: .userInitiated)
        let recoveryTime = ContinuousClock.now + .seconds(12)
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
                        self.pendingImage = nil
                        self.clipboardTimer?.invalidate()
                        self.clipboardTimer = nil
                        self.alerts.stop()
                        self.start()
                    }
                }
            })
            do {
                let startup = connection.startup(until: .now() + 10)
                guard try startup.call(.version, as: String.self) == buildVersion else {
                    throw Problem(localized("Relaunch Selo to finish updating."))
                }
                let snapshot = try startup.call(.snapshot, as: Snapshot.self)
                let engine = connection.remote
                DispatchQueue.main.async {
                    guard self.connectionID == id, !self.stopping else { return }
                    UserDefaults.standard.set(version, forKey: "agentVersion")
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
                Task { @MainActor in
                    // macOS can keep the previous ad hoc helper's launch constraint
                    // until it invalidates the old record after a failed launch.
                    if recover { try? await Task.sleep(until: recoveryTime, clock: .continuous) }
                    guard self.connectionID == id, !self.stopping else { return }
                    if recover, SMAppService.agent(plistName: serviceName + ".plist").status == .enabled {
                        self.start(allowRecovery: false)
                    } else {
                        self.startupFailure = message(error)
                    }
                }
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
            flash(localized("Paired with {0}", device.name))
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
        case .clipboardImage(let event):
            if allows(event.deviceId, \.clipboard) { copyImage(event) }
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
            if !value.clipboard, pendingImage?.device == device { pendingImage = nil }
        } else {
            features = value
            updateClipboard()
            alerts.checkCalls()
        }
        run { try $0.perform(.features(value.clipboard, value.notifications, value.calls, value.media, device)) }
    }

    func press(_ action: MediaAction, on device: Device) {
        run { try $0.perform(.media(device.id, action)) }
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
        pendingImage = nil
        let board = NSPasteboard.general
        board.clearContents()
        board.setString(text, forType: .string)
        lastCopy = board.changeCount
    }

    private func copyImage(_ event: ClipboardImageEvent) {
        let id = UUID()
        pendingImage = (id, event.deviceId)
        let board = NSPasteboard.general
        let revision = board.changeCount
        let mime = event.mime, path = event.path
        Task {
            let prepared = await Task.detached(priority: .userInitiated) { () -> (Data, Data?)? in
                guard let raw = try? Data(contentsOf: URL(fileURLWithPath: path)) else { return nil }
                let png = mime == "image/jpeg" ? Self.convertToPNG(raw) : nil
                return (raw, png)
            }.value
            guard pendingImage?.id == id else { return }
            pendingImage = nil
            // Another app can copy something while a large image is being decoded.
            guard ready, !stopping, board.changeCount == revision,
                  allows(event.deviceId, \.clipboard), let (raw, png) = prepared else { return }
            board.clearContents()
            if mime == "image/jpeg" {
                let item = NSPasteboardItem()
                if let png { _ = item.setData(png, forType: .png) }
                _ = item.setData(raw, forType: NSPasteboard.PasteboardType(UTType.jpeg.identifier))
                _ = board.writeObjects([item])
            } else {
                _ = board.setData(raw, forType: .png)
            }
            lastCopy = board.changeCount
        }
    }

    nonisolated private static func convertToPNG(_ data: Data) -> Data? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              CGImageSourceGetCount(source) > 0 else { return nil }
        let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
        let width = props?[kCGImagePropertyPixelWidth] as? Int ?? 0
        let height = props?[kCGImagePropertyPixelHeight] as? Int ?? 0
        let cgImage: CGImage?
        if width > 0 && height > 0 {
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceThumbnailMaxPixelSize: max(width, height),
                kCGImageSourceCreateThumbnailWithTransform: true,
            ]
            cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
        } else {
            cgImage = CGImageSourceCreateImageAtIndex(source, 0, nil)
        }
        guard let cgImage else { return nil }
        let out = NSMutableData()
        guard let dest = CGImageDestinationCreateWithData(out as CFMutableData, UTType.png.identifier as CFString, 1, nil) else {
            return nil
        }
        CGImageDestinationAddImage(dest, cgImage, nil)
        guard CGImageDestinationFinalize(dest) else { return nil }
        return out as Data
    }

    nonisolated private static func writeClipboardImageFile(
        data: Data,
        typeIdentifier: String,
        maxBytes: Int
    ) throws -> URL {
        let dir = FileManager.default.temporaryDirectory
        if let mime = clipboardImageMime(data) {
            guard data.count <= maxBytes else {
                throw Problem(localized("This image is too large for the clipboard. Send it as a file."))
            }
            let ext = mime == "image/jpeg" ? "jpg" : "png"
            let url = dir.appendingPathComponent("selo-clip-\(UUID().uuidString).\(ext)")
            try data.write(to: url, options: .atomic)
            return url
        }
        guard let source = CGImageSourceCreateWithData(data as CFData, nil),
              CGImageSourceGetCount(source) > 0 else {
            throw Problem(localized("Couldn’t read that image."))
        }
        let props = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any]
        let width = props?[kCGImagePropertyPixelWidth] as? Int ?? 0
        let height = props?[kCGImagePropertyPixelHeight] as? Int ?? 0
        let cgImage: CGImage?
        if width > 0 && height > 0 {
            let options: [CFString: Any] = [
                kCGImageSourceCreateThumbnailFromImageAlways: true,
                kCGImageSourceThumbnailMaxPixelSize: max(width, height),
                kCGImageSourceCreateThumbnailWithTransform: true,
            ]
            cgImage = CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary)
        } else {
            cgImage = CGImageSourceCreateImageAtIndex(source, 0, nil)
        }
        guard let cgImage else { throw Problem(localized("Couldn’t read that image.")) }
        let ut = UTType(typeIdentifier)
        let isPhoto = ut?.conforms(to: .heic) == true || ut?.conforms(to: .heif) == true
            || typeIdentifier == "public.avif"
        let targetType = (isPhoto ? UTType.jpeg : UTType.png).identifier as CFString
        let ext = isPhoto ? "jpg" : "png"
        let url = dir.appendingPathComponent("selo-clip-\(UUID().uuidString).\(ext)")
        guard let dest = CGImageDestinationCreateWithURL(url as CFURL, targetType, 1, nil) else {
            throw Problem(localized("Couldn’t prepare that image."))
        }
        let destOptions: CFDictionary? = isPhoto
            ? [kCGImageDestinationLossyCompressionQuality: 0.92] as CFDictionary
            : nil
        CGImageDestinationAddImage(dest, cgImage, destOptions)
        guard CGImageDestinationFinalize(dest) else {
            try? FileManager.default.removeItem(at: url)
            throw Problem(localized("Couldn’t prepare that image."))
        }
        let size = (try? url.resourceValues(forKeys: [.fileSizeKey]).fileSize) ?? 0
        guard size > 0 && size <= maxBytes else {
            try? FileManager.default.removeItem(at: url)
            throw Problem(localized("This image is too large for the clipboard. Send it as a file."))
        }
        return url
    }

    private func readImageData(from board: NSPasteboard, types: [NSPasteboard.PasteboardType]) -> (Data, String)? {
        let pngType = NSPasteboard.PasteboardType.png
        if types.contains(pngType), let data = board.data(forType: pngType), !data.isEmpty {
            return (data, UTType.png.identifier)
        }
        let jpegType = NSPasteboard.PasteboardType(UTType.jpeg.identifier)
        if types.contains(jpegType), let data = board.data(forType: jpegType), !data.isEmpty {
            return (data, UTType.jpeg.identifier)
        }
        // Prefer compressed formats over TIFF when an app puts both on the pasteboard.
        let others = types.filter { type in
            type != pngType && type != jpegType && UTType(type.rawValue)?.conforms(to: .image) == true
        }
        for type in others where type != .tiff {
            if let data = board.data(forType: type), !data.isEmpty {
                return (data, type.rawValue)
            }
        }
        if types.contains(.tiff), let data = board.data(forType: .tiff), !data.isEmpty {
            return (data, UTType.tiff.identifier)
        }
        return nil
    }

    func updateClipboard() {
        if let image = pendingImage, !allows(image.device, \.clipboard) { pendingImage = nil }
        let shouldRead = features.clipboard && devices.contains {
            $0.share.clipboard && $0.takesClipboard
        } && UserDefaults.standard.bool(forKey: "autoCopy")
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
        guard let timer = clipboardTimer, lastCopy != revision else { return }
        lastCopy = revision
        let types = board.types ?? []
        let privateTypes = ["org.nspasteboard.ConcealedType", "org.nspasteboard.TransientType",
                            "org.nspasteboard.AutoGeneratedType", "com.agilebits.onepassword"]
        guard !privateTypes.contains(where: { types.contains(.init($0)) }) else { return }
        let text = board.string(forType: .string)
        let wantsText = devices.contains { $0.share.clipboard && $0.receives.contains("clipboard") }
        if wantsText, let text, board.changeCount == revision, canSync(text) {
            run { try $0.perform(.clipboard(text, nil, explicit: false)) }
        }
        let wantsImages = devices.contains { $0.share.clipboard && $0.receives.contains("clipboard_image") }
        guard wantsImages, !types.contains(.fileURL) else { return }
        if let text, !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, !isImageAddress(text) {
            return
        }
        guard let raw = readImageData(from: board, types: types), board.changeCount == revision else { return }
        // A failed incoming decode leaves the local pasteboard revision valid.
        let currentEngine = { @MainActor in
            self.clipboardTimer === timer && board.changeCount == revision ? self.engine : nil
        }
        Task.detached(priority: .utility) { [worker] in
            guard let url = try? Self.writeClipboardImageFile(
                data: raw.0, typeIdentifier: raw.1, maxBytes: Self.autoImageLimit
            ) else { return }
            worker.async {
                defer { try? FileManager.default.removeItem(at: url) }
                // Pairing can block this queue long after the image is ready.
                guard let engine = DispatchQueue.main.sync(execute: currentEngine) else { return }
                try? engine.perform(.clipboardImage(url.path, nil, explicit: false))
            }
        }
    }

    // Returns what went wrong. Waking a phone can take a minute, so other requests go on meanwhile.
    func act(_ device: String, _ action: NotificationAction) async -> String? {
        guard let engine else { return localized("Not sent. Selo is not ready.") }
        do {
            try await Task.detached { try engine.perform(.act(device, action)) }.value
            return nil
        } catch { return message(error) }
    }

    func sendClipboard(to device: Device? = nil) {
        guard let engine else { return }
        let board = NSPasteboard.general
        let types = board.types ?? []
        let text = board.string(forType: .string)
        let validText = text.flatMap { canSync($0) ? $0 : nil }
        let targets = device.map { [$0] } ?? devices
        let textCount = targets.filter { $0.receives.contains("clipboard") }.count
        let imageCount = targets.filter { $0.receives.contains("clipboard_image") }.count
        let image = !types.contains(.fileURL) ? readImageData(from: board, types: types) : nil
        let hasText = text.map { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty } ?? false
        let wantsImage = image != nil && (!hasText || isImageAddress(text ?? ""))
        if validText == nil && !wantsImage {
            if imageCount == 0 {
                error(localized("Copy some text first. Selo skips invitations and text over 256 KB."))
            } else {
                error(localized("Copy some text or an image first. Selo skips invitations and text over 256 KB."))
            }
            return
        }
        if validText == nil && wantsImage && imageCount == 0 {
            if let one = targets.first, targets.count == 1 {
                error(localized("{0} doesn’t accept copied images right now", one.name))
            } else {
                error(localized("None of your devices can receive copied images right now"))
            }
            return
        }
        let sendImage = wantsImage && imageCount > 0
        if !sendImage && textCount == 0 {
            error(targets.count == 1
                ? localized("{0} doesn’t accept this right now", targets[0].name)
                : localized("Couldn’t deliver the clipboard."))
            return
        }
        let ids = device.map { [$0.id] }
        let expected = sendImage ? imageCount : textCount
        flash(localized("Sending clipboard…"))
        // Waiting for offline devices must not block cancellation or incoming events.
        Task {
            do {
                var count: UInt32 = 0
                if let validText, textCount > 0 {
                    count = try await Task.detached {
                        try engine.call(.clipboard(validText, ids, explicit: true), as: UInt32.self)
                    }.value
                }
                if sendImage, let image {
                    count = try await Task.detached(priority: .userInitiated) {
                        let url = try Self.writeClipboardImageFile(
                            data: image.0,
                            typeIdentifier: image.1,
                            maxBytes: Self.maxImageLimit
                        )
                        defer { try? FileManager.default.removeItem(at: url) }
                        return try engine.call(.clipboardImage(url.path, ids, explicit: true), as: UInt32.self)
                    }.value
                }
                flash(count == expected ? localized("Clipboard sent") : localized("Clipboard sent to {0} of {1} devices", count, expected))
            } catch { self.error(message(error)) }
        }
    }
}

@MainActor
func pickFiles() -> [URL]? {
    let picker = NSOpenPanel()
    picker.canChooseDirectories = true
    picker.allowsMultipleSelection = true
    picker.prompt = localized("Choose")
    return picker.runModal() == .OK ? picker.urls : nil
}
