import Foundation

enum Event: Codable, Sendable {
    case settings(String, String, Features)
    case cleared
    case devices
    case paired(Device)
    case transfer(Transfer)
    case clipboard(ClipboardEvent)
    case clipboardImage(ClipboardImageEvent)
    case notification(NotificationEvent)
    case dismissed(String, String)
    case call(CallEvent)
    case warning(String)
}

final class Events: Listener {
    private let emit: @Sendable (Event) -> Void

    init(_ emit: @escaping @Sendable (Event) -> Void) { self.emit = emit }

    func onDevicesChanged() { emit(.devices) }
    func onPaired(device: Device) { emit(.paired(device)) }
    func onRelayWarning(message: String) { emit(.warning(message)) }
    func onTransfer(transfer: Transfer) { emit(.transfer(transfer)) }
    func onClipboard(event: ClipboardEvent) { emit(.clipboard(event)) }
    func onClipboardImage(event: ClipboardImageEvent) { emit(.clipboardImage(event)) }
    func onNotification(event: NotificationEvent) { emit(.notification(event)) }
    func onNotificationDismissed(deviceId: String, id: String) { emit(.dismissed(deviceId, id)) }
    // A Mac has no notifications of its own to share, so nobody asks.
    func onNotificationAction(deviceId: String, action: NotificationAction) -> String? { "This Mac can’t do that." }
    func onCall(event: CallEvent) { emit(.call(event)) }
    func onRing(event: RingEvent) {} // Computers only ask others to ring.
    func onFeaturesChanged(features: Features) {}
    func onWakeKeyChanged() {}
}

extension Transfer {
    var inProgress: Bool { phase == .active || phase == .connecting }

    var finished: Bool {
        phase == .done || phase == .cancelled || phase == .failed
    }

    var title: String {
        if let text { return text }
        if fileCount > 1 { return "\(fileCount) files" }
        return names.first ?? "File"
    }
}

func canSync(_ text: String) -> Bool {
    let value = text.trimmingCharacters(in: .whitespacesAndNewlines)
    return !value.isEmpty && text.utf8.count <= 256 * 1024
        && !value.contains("selo://pair/") && !value.contains("selo://receive/")
}

func clipboardText(_ text: String?, sendingImage: Bool, to devices: [Device]) -> String? {
    guard let text, canSync(text) else { return nil }
    // Some apps copy an image and its URL. An image-only device would reject the URL first.
    if sendingImage && !devices.contains(where: { $0.receives.contains("clipboard") }) { return nil }
    return text
}

func isImageAddress(_ text: String) -> Bool {
    let trimmed = text.trimmingCharacters(in: .whitespacesAndNewlines)
    let prefixes = ["http://", "https://", "file://", "data:"]
    return prefixes.contains(where: { trimmed.hasPrefix($0) })
        && !trimmed.contains(where: \.isWhitespace)
}

func clipboardImageMime(_ data: Data) -> String? {
    let png: [UInt8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
    let jpeg: [UInt8] = [0xFF, 0xD8, 0xFF]
    if data.starts(with: png) { return "image/png" }
    if data.starts(with: jpeg) { return "image/jpeg" }
    return nil
}
