enum Update: Sendable {
    case devices
    case warning(String)
    case paired(Device)
    case transfer(Transfer)
    case clipboard(ClipboardEvent)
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
    func onNotification(event: NotificationEvent) { emit(.notification(event)) }
    func onNotificationDismissed(deviceId: String, id: String) { emit(.dismissed(deviceId, id)) }
    func onCall(event: CallEvent) { emit(.call(event)) }
    // iOS gives apps no way to ring from the background, so this one only asks others.
    func onRing(event: RingEvent) {}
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
