import Foundation

enum Event: Codable, Sendable {
    case settings(String, String, Features)
    case cleared
    case devices
    case paired(Device)
    case transfer(Transfer)
    case clipboard(ClipboardEvent)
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
    func onNotification(event: NotificationEvent) { emit(.notification(event)) }
    func onNotificationDismissed(deviceId: String, id: String) { emit(.dismissed(deviceId, id)) }
    // A Mac has no notifications of its own to share, so nobody asks.
    func onNotificationAction(deviceId: String, action: NotificationAction) -> String? { "This Mac can’t do that." }
    func onCall(event: CallEvent) { emit(.call(event)) }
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
