import AppKit
import CoreAudio
import UserNotifications

@MainActor
final class Alerts: NSObject, UNUserNotificationCenterDelegate {
    private weak var client: Client?
    private let center = UNUserNotificationCenter.current()
    private var calls: [String: Timer] = [:]
    private var output: AudioDeviceID?
    private var muted = Set<AudioDeviceID>()
    private var outputAddress = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultOutputDevice,
        mScope: kAudioObjectPropertyScopeGlobal, mElement: kAudioObjectPropertyElementMain)
    private var muteAddress = AudioObjectPropertyAddress(mSelector: kAudioDevicePropertyMute,
        mScope: kAudioDevicePropertyScopeOutput, mElement: kAudioObjectPropertyElementMain)
    private lazy var outputChanged: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
        Task { @MainActor in self?.checkCalls() }
    }
    private lazy var muteChanged: AudioObjectPropertyListenerBlock = { [weak self] _, _ in
        Task { @MainActor in
            guard let self, let device = self.output, self.isMuted(device) == false else { return }
            // The user took control. Do not mute this output again during the same call.
            self.muted.remove(device)
            self.rememberMute()
        }
    }

    func start(_ client: Client) {
        self.client = client
        center.delegate = self
        AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &outputAddress, .main, outputChanged)
        // A previous process cannot know whether the user has since changed mute.
        if UserDefaults.standard.bool(forKey: "mutedDuringCall") {
            client.flash("Selo quit during a call. Check your sound output.")
            rememberMute()
        }
        let actions = [
            UNNotificationAction(identifier: "dismiss", title: "Dismiss on device"),
            UNNotificationAction(identifier: "mute", title: "Mute app here")
        ]
        center.setNotificationCategories([
            UNNotificationCategory(identifier: "mirror", actions: actions, intentIdentifiers: [],
                                   options: .customDismissAction),
            UNNotificationCategory(identifier: "text",
                actions: [UNNotificationAction(identifier: "copy", title: "Copy text")], intentIdentifiers: []),
            UNNotificationCategory(identifier: "files",
                actions: [UNNotificationAction(identifier: "reveal", title: "Show in Finder", options: .foreground)],
                intentIdentifiers: [])
        ])
        center.requestAuthorization(options: [.alert, .sound]) { _, _ in }
    }

    func stop() {
        for key in Array(calls.keys) { end(key) }
        AudioObjectRemovePropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &outputAddress, .main, outputChanged)
        checkCalls()
    }

    private func post(_ id: String, _ title: String, _ body: String, info: [String: String] = [:]) {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = String(body.prefix(300))
        content.userInfo = info
        content.categoryIdentifier = info["category"] ?? ""
        content.sound = .default
        center.add(UNNotificationRequest(identifier: id, content: content, trigger: nil)) { _ in }
    }

    func warning(_ text: String) {
        post("relay", "Relay server", text)
    }

    func transfer(_ item: Transfer) {
        switch item.phase {
        case .waiting where !item.incoming:
            post(item.id, "Waiting for \(item.deviceName)", item.title)
        case .failed:
            post(item.id, "Transfer failed", item.error ?? item.title)
        case .done where item.incoming:
            post(item.id, "Received from \(item.deviceName)", item.title,
                 info: ["transfer": item.id, "category": item.text == nil ? "files" : "text"])
        case .done:
            post(item.id, "Sent to \(item.deviceName)", item.title)
        case .cancelled:
            center.removeDeliveredNotifications(withIdentifiers: [item.id])
        default: break
        }
    }

    func mirror(_ event: NotificationEvent) {
        let n = event.notification
        post("mirror/\(event.deviceId)/\(n.id)", "\(n.app) · \(event.deviceName)",
             [n.title, n.text].filter { !$0.isEmpty }.joined(separator: "\n"),
             info: ["category": "mirror", "device": event.deviceId, "id": n.dismissId ?? n.id, "app": n.appId])
    }

    func remove(_ device: String, _ id: String) {
        center.removeDeliveredNotifications(withIdentifiers: ["mirror/\(device)/\(id)"])
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
        withCompletionHandler completion: @escaping (UNNotificationPresentationOptions) -> Void) {
        completion([.banner, .sound, .list])
    }

    nonisolated func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
        withCompletionHandler completion: @escaping () -> Void) {
        let info = response.notification.request.content.userInfo as? [String: String] ?? [:]
        let action = response.actionIdentifier
        Task { @MainActor in
            defer { completion() }
            guard let client else { return }
            if action == "copy", let id = info["transfer"],
               let text = client.transfers.first(where: { $0.id == id })?.text {
                client.copy(text)
            } else if action == UNNotificationDefaultActionIdentifier || action == "reveal" {
                client.showWindow()
                if let id = info["transfer"], let transfer = client.transfers.first(where: { $0.id == id }) {
                    if let text = transfer.text { client.panel = .text(text) }
                    else { NSWorkspace.shared.activateFileViewerSelecting(transfer.saved.map { URL(fileURLWithPath: $0) }) }
                }
            } else if let device = info["device"], let id = info["id"] {
                if action == "mute", let app = info["app"] {
                    client.run { try $0.perform(.filter(device, app, false)) }
                } else if action == "dismiss" || action == UNNotificationDismissActionIdentifier {
                    client.run { try $0.perform(.dismiss(device, id)) }
                }
            }
        }
    }

    func call(_ event: CallEvent) {
        let call = event.call
        let key = "\(event.deviceId)/\(call.id)"
        calls[key]?.invalidate()
        if call.phase == .ended || client?.allows(event.deviceId, \.calls) != true {
            end(key)
        } else {
            let ringing = call.phase == .ringing
            if ringing {
                post("call/\(key)", call.caller.isEmpty ? "Incoming call" : call.caller,
                     [call.app, event.deviceName].filter { !$0.isEmpty }.joined(separator: " · "))
            } else { center.removeDeliveredNotifications(withIdentifiers: ["call/\(key)"]) }
            // A missing end event must not leave the Mac silent.
            calls[key] = Timer.scheduledTimer(withTimeInterval: ringing ? 90 : 7200, repeats: false) { [weak self] _ in
                Task { @MainActor in self?.end(key); self?.checkCalls() }
            }
        }
        checkCalls()
    }

    private func end(_ key: String) {
        calls.removeValue(forKey: key)?.invalidate()
        center.removeDeliveredNotifications(withIdentifiers: ["call/\(key)"])
    }

    func checkCalls() {
        for key in Array(calls.keys) {
            let device = String(key.prefix { $0 != "/" })
            if client?.allows(device, \.calls) != true { end(key) }
        }
        let enabled = !calls.isEmpty && UserDefaults.standard.bool(forKey: "mute")
        let next = enabled ? defaultOutput() : nil
        if output != next {
            if let output {
                AudioObjectRemovePropertyListenerBlock(output, &muteAddress, .main, muteChanged)
            }
            output = nil
            if let next, let alreadyMuted = isMuted(next) {
                if alreadyMuted {
                    output = next
                } else if setMuted(next, true) {
                    output = next
                    muted.insert(next)
                    AudioObjectAddPropertyListenerBlock(next, &muteAddress, .main, muteChanged)
                }
            }
        }
        for device in muted where device != next {
            if isMuted(device) == false || setMuted(device, false) {
                muted.remove(device)
            } else {
                client?.flash("Couldn’t restore sound. Check your audio output.")
            }
        }
        rememberMute()
    }

    private func rememberMute() {
        UserDefaults.standard.set(!muted.isEmpty, forKey: "mutedDuringCall")
    }

    private func defaultOutput() -> AudioDeviceID? {
        var id = AudioDeviceID(0)
        var size = UInt32(MemoryLayout.size(ofValue: id))
        let result = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &outputAddress, 0, nil, &size, &id)
        return result == noErr ? id : nil
    }

    private func isMuted(_ device: AudioDeviceID) -> Bool? {
        var value: UInt32 = 0
        var size = UInt32(MemoryLayout.size(ofValue: value))
        let result = AudioObjectGetPropertyData(device, &muteAddress, 0, nil, &size, &value)
        return result == noErr ? value != 0 : nil
    }

    private func setMuted(_ device: AudioDeviceID, _ mute: Bool) -> Bool {
        var value: UInt32 = mute ? 1 : 0
        return AudioObjectSetPropertyData(device, &muteAddress, 0, nil, UInt32(MemoryLayout<UInt32>.size), &value) == noErr
    }
}
