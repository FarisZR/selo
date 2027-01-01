import AppKit
import CoreAudio
import UserNotifications

@MainActor
final class Alerts: NSObject, UNUserNotificationCenterDelegate {
    private weak var client: Client?
    private let center = UNUserNotificationCenter.current()
    private var pendingResponses: [(action: String, info: [String: String], typed: String?)] = []
    private var calls: [String: Timer] = [:]
    private var categories: [String: UNNotificationCategory] = [:]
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

    func install() {
        center.delegate = self
    }

    func start(_ client: Client) {
        self.client = client
        AudioObjectAddPropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &outputAddress, .main, outputChanged)
        // A previous process cannot know whether the user has since changed mute.
        if UserDefaults.standard.bool(forKey: "mutedDuringCall") {
            client.flash(localized("Selo quit during a call. Check your sound output."))
            rememberMute()
        }
        let copy = UNNotificationAction(identifier: "copy", title: localized("Copy text"))
        let retry = UNNotificationAction(identifier: "retry", title: localized("Try again"))
        for category in [
            mirrorCategory("mirror", []),
            UNNotificationCategory(identifier: "text", actions: [copy], intentIdentifiers: []),
            UNNotificationCategory(identifier: "files",
                actions: [UNNotificationAction(identifier: "reveal", title: localized("Show in Finder"), options: .foreground)],
                intentIdentifiers: []),
            UNNotificationCategory(identifier: "reply", actions: [retry, copy], intentIdentifiers: []),
            UNNotificationCategory(identifier: "button", actions: [retry], intentIdentifiers: [])
        ] {
            categories[category.identifier] = category
        }
        // Notifications from before a restart keep their buttons.
        center.getNotificationCategories { known in
            Task { @MainActor in
                for category in known where category.identifier.hasPrefix("mirror/") {
                    self.categories[category.identifier] = localizedMirror(category)
                }
                self.center.setNotificationCategories(Set(self.categories.values))
            }
        }
        center.requestAuthorization(options: [.alert, .sound]) { _, _ in }
        handleResponses()
    }

    func stop() {
        for key in Array(calls.keys) { end(key) }
        AudioObjectRemovePropertyListenerBlock(AudioObjectID(kAudioObjectSystemObject), &outputAddress, .main, outputChanged)
        checkCalls()
        client = nil
    }

    private func mirrorCategory(_ id: String, _ buttons: [NotificationButton]) -> UNNotificationCategory {
        let remote: [UNNotificationAction] = buttons.map {
            let id = "button/\($0.id)"
            // Whoever finds this Mac locked must not answer from it.
            return $0.reply
                ? UNTextInputNotificationAction(identifier: id, title: $0.title, options: .authenticationRequired,
                                                textInputButtonTitle: localized("Send"), textInputPlaceholder: "")
                : UNNotificationAction(identifier: id, title: $0.title, options: .authenticationRequired)
        }
        let ours = [
            UNNotificationAction(identifier: "dismiss", title: localized("Dismiss on device")),
            UNNotificationAction(identifier: "mute", title: localized("Mute app here"))
        ]
        return UNNotificationCategory(identifier: id, actions: remote + ours, intentIdentifiers: [],
                                      options: .customDismissAction)
    }

    private func post(_ id: String, _ title: String, _ body: String, info: [String: String] = [:],
                      silent: Bool = false, newCategory: Bool = false) {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = String(body.prefix(300))
        content.userInfo = info
        content.categoryIdentifier = info["category"] ?? ""
        content.sound = silent ? nil : .default
        let request = UNNotificationRequest(identifier: id, content: content, trigger: nil)
        if newCategory {
            // The answer only comes once the category is in place.
            center.getNotificationCategories { [center] _ in center.add(request) { _ in } }
        } else {
            center.add(request) { _ in }
        }
    }

    func warning(_ text: String) {
        post("relay", localized("Relay server"), text)
    }

    func transfer(_ item: Transfer) {
        switch item.phase {
        case .waiting where !item.incoming:
            post(item.id, localized("Waiting for {0}", item.deviceName), item.title + " · " + localized("Will resume automatically"))
        case .failed:
            post(item.id, localized("Transfer failed"), item.error ?? item.title)
        case .done where item.incoming:
            post(item.id, localized("Received from {0}", item.deviceName), item.title,
                 info: ["transfer": item.id, "category": item.text == nil ? "files" : "text"])
        case .done:
            post(item.id, localized("Sent to {0}", item.deviceName), item.title)
        case .cancelled:
            center.removeDeliveredNotifications(withIdentifiers: [item.id])
        default: break
        }
    }

    func mirror(_ event: NotificationEvent) {
        let n = event.notification
        // The system takes buttons only as part of a category that it knows beforehand.
        let category = (["mirror"] + n.buttons.map { "\($0.id) \($0.reply) \($0.title)" }).joined(separator: "/")
        let isNew = categories[category] == nil
        if isNew {
            // Some apps put names in their buttons. Older notifications then lose theirs.
            if categories.count > 100 { categories = categories.filter { !$0.key.hasPrefix("mirror/") } }
            categories[category] = mirrorCategory(category, n.buttons)
            center.setNotificationCategories(Set(categories.values))
        }
        post("mirror/\(event.deviceId)/\(n.id)", "\(n.app) · \(event.deviceName)",
             [n.title, n.text].filter { !$0.isEmpty }.joined(separator: "\n"),
             info: ["category": category, "device": event.deviceId, "id": n.dismissId ?? n.id,
                    "app": n.appId, "title": n.title.isEmpty ? n.app : n.title], newCategory: isNew)
    }

    // Presses a button on the device that the notification came from, and says how that went.
    private func press(_ action: NotificationAction, info: [String: String]) {
        guard let client, let device = info["device"] else { return }
        let id = "action/\(action.id)"
        let title = info["title"] ?? ""
        let text = action.text ?? ""
        let name = client.devices.first { $0.id == device }?.name ?? localized("the other device")
        let waiting = Task {
            try? await Task.sleep(for: .seconds(2))
            if !Task.isCancelled { post(id, localized("Waiting for {0}", name), text, silent: true) }
        }
        Task {
            let problem = await client.act(device, action)
            waiting.cancel()
            if let problem {
                post(id, text.isEmpty ? title : localized("Reply to {0}", title),
                     [problem, text].filter { !$0.isEmpty }.joined(separator: "\n"),
                     info: ["category": text.isEmpty ? "button" : "reply", "device": device, "title": title,
                            "id": action.notification, "button": action.button, "attempt": action.id, "text": text])
                return
            }
            if !text.isEmpty {
                post(id, localized("Reply to {0} sent", title), text, silent: true)
                try? await Task.sleep(for: .seconds(5))
            }
            center.removeDeliveredNotifications(withIdentifiers: [id])
        }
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
        let typed = (response as? UNTextInputNotificationResponse)?.userText
        Task { @MainActor in
            pendingResponses.append((action, info, typed))
            handleResponses()
        }
        completion()
    }

    // A click may launch Selo before XPC has returned the devices and transfer history.
    private func handleResponses() {
        guard let client, client.ready else { return }
        let responses = pendingResponses
        pendingResponses.removeAll()
        for (action, info, typed) in responses {
            if action.hasPrefix("button/"), let id = info["id"] {
                if let typed, typed.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { continue }
                press(NotificationAction(id: UUID().uuidString, notification: id,
                                         button: String(action.dropFirst("button/".count)), text: typed), info: info)
            } else if action == "retry", let id = info["id"], let button = info["button"], let attempt = info["attempt"] {
                let text = info["text"].flatMap { $0.isEmpty ? nil : $0 }
                press(NotificationAction(id: attempt, notification: id, button: button, text: text), info: info)
            } else if action == "copy", let text = info["text"] {
                client.copy(text)
            } else if action == "copy", let id = info["transfer"],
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
                post("call/\(key)", call.caller.isEmpty ? localized("Incoming call") : call.caller,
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
                client?.flash(localized("Couldn’t restore sound. Check your audio output."))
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
