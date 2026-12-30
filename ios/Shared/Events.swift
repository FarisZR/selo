import Foundation

enum Update: Sendable {
    case devices
    case warning(String)
    case paired(Device)
    case transfer(Transfer)
    case clipboard(ClipboardEvent)
    case clipboardImage(ClipboardImageEvent)
    case notification(NotificationEvent)
    case dismissed(String, String)
    case call(CallEvent)
}

final class Events: Listener {
    let emit: @Sendable (Update) -> Void
    init(_ emit: @escaping @Sendable (Update) -> Void) { self.emit = emit }
    func onRelayWarning(message: String) { emit(.warning(message)) }
    func onDevicesChanged() { emit(.devices) }
    func onPaired(device: Device) { emit(.paired(device)) }
    func onFeaturesChanged(features: Features) { emit(.devices) }
    func onWakeKeyChanged() {}
    func onTransfer(transfer: Transfer) { emit(.transfer(transfer)) }
    func onClipboard(event: ClipboardEvent) { emit(.clipboard(event)) }
    func onClipboardImage(event: ClipboardImageEvent) { emit(.clipboardImage(event)) }
    func onNotification(event: NotificationEvent) { emit(.notification(event)) }
    func onNotificationDismissed(deviceId: String, id: String) { emit(.dismissed(deviceId, id)) }
    // Notifications of other apps are out of reach on iOS, so nobody asks.
    func onNotificationAction(deviceId: String, action: NotificationAction) -> String? { localized("This device can’t do that.") }
    func onCall(event: CallEvent) { emit(.call(event)) }
    // iOS gives apps no way to ring from the background, so this one only asks others.
    func onRing(event: RingEvent) {}
    // iOS keeps the players of other apps to itself, so this one only controls others.
    func onMediaControl(player: String, action: MediaAction) {}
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

// Like Android, the mobile client keeps only app names and choices, never alert contents.
struct IncomingApps: Codable {
    var allowNew = true
    var names: [String: String] = [:]
    var exceptions: Set<String> = []

    func allows(_ id: String) -> Bool { allowNew != exceptions.contains(id) }

    mutating func remember(_ notification: RemoteNotification) {
        let id = notification.appId
        guard !id.isEmpty, names[id] != nil || names.count < 4096 else { return }
        names[id] = notification.app.isEmpty ? id : notification.app
    }

    mutating func set(_ id: String?, allowed: Bool) {
        if let id {
            if allowed == allowNew { exceptions.remove(id) }
            else { exceptions.insert(id) }
        } else {
            allowNew = allowed
            exceptions.removeAll()
        }
    }
}
