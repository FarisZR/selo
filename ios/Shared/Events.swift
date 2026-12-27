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
}
