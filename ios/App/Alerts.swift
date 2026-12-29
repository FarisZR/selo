import CallKit
import UIKit
import UserNotifications

final class Alerts: NSObject, UNUserNotificationCenterDelegate {
    private static let center = UNUserNotificationCenter.current()
    @MainActor private static var categories: [String: UNNotificationCategory] = [:]

    @MainActor func install() {
        Self.center.delegate = self
        let cancel = UNNotificationAction(identifier: "cancel", title: localized("Cancel transfer"), options: .destructive)
        let retry = UNNotificationAction(identifier: "retry", title: localized("Try again"))
        let copy = UNNotificationAction(identifier: "copy", title: localized("Copy text"), options: .foreground)
        for category in [
            UNNotificationCategory(identifier: "mirror", actions: [], intentIdentifiers: [], options: .customDismissAction),
            UNNotificationCategory(identifier: "waiting", actions: [cancel], intentIdentifiers: []),
            UNNotificationCategory(identifier: "reply", actions: [retry, copy], intentIdentifiers: []),
            UNNotificationCategory(identifier: "button", actions: [retry], intentIdentifiers: []),
        ] {
            Self.categories[category.identifier] = category
        }
        // Notifications from before a restart keep their buttons.
        Self.center.getNotificationCategories { known in
            Task { @MainActor in
                for category in known where category.identifier.hasPrefix("mirror/") {
                    Self.categories[category.identifier] = localizedMirror(category)
                }
                Self.center.setNotificationCategories(Set(Self.categories.values))
            }
        }
    }

    static func remove(_ id: String) {
        center.removePendingNotificationRequests(withIdentifiers: [id])
        center.removeDeliveredNotifications(withIdentifiers: [id])
    }

    static func show(_ id: String, title: String, body: String, category: String = "",
                     info: [String: String] = [:], silent: Bool = false, newCategory: Bool = false) {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = silent ? nil : .default
        content.userInfo = info
        content.categoryIdentifier = category
        let request = UNNotificationRequest(identifier: id, content: content, trigger: nil)
        if newCategory {
            // The answer only comes once the category is in place.
            center.getNotificationCategories { _ in center.add(request) { _ in } }
        } else {
            center.add(request) { _ in }
        }
    }

    @MainActor static func mirror(_ event: NotificationEvent) {
        let item = event.notification
        // iOS takes buttons only as part of a category that it knows beforehand.
        let category = (["mirror"] + item.buttons.map { "\($0.id) \($0.reply) \($0.title)" }).joined(separator: "/")
        let isNew = categories[category] == nil
        if isNew {
            // Some apps put names in their buttons. Older notifications then lose theirs.
            if categories.count > 100 { categories = categories.filter { !$0.key.hasPrefix("mirror/") } }
            let actions: [UNNotificationAction] = item.buttons.map {
                let id = "button/\($0.id)"
                return $0.reply
                    ? UNTextInputNotificationAction(identifier: id, title: $0.title, options: .authenticationRequired,
                                                    textInputButtonTitle: localized("Send"), textInputPlaceholder: "")
                    : UNNotificationAction(identifier: id, title: $0.title, options: .authenticationRequired)
            }
            categories[category] = UNNotificationCategory(identifier: category, actions: actions, intentIdentifiers: [],
                                                          options: .customDismissAction)
            center.setNotificationCategories(Set(categories.values))
        }
        show("\(event.deviceId):\(item.id)", title: "\(item.app) · \(event.deviceName)",
             body: [item.title, item.text].filter { !$0.isEmpty }.joined(separator: "\n"), category: category,
             info: ["peer": event.deviceId, "id": item.dismissId ?? item.id,
                    "title": item.title.isEmpty ? item.app : item.title], newCategory: isNew)
    }

    // Presses a button on the device that the notification came from, and says how that went.
    @MainActor private static func press(_ action: NotificationAction, on peer: String, title: String) async {
        let id = "action:\(action.id)"
        let text = action.text ?? ""
        let info = ["peer": peer, "id": action.notification, "title": title, "button": action.button,
                    "attempt": action.id, "text": text]
        // Shown right away, because iOS may suspend Selo before there is an answer.
        if !text.isEmpty {
            show(id, title: localized("Replying to {0}", title), body: text, category: "reply", info: info, silent: true)
        }
        do {
            let engine = try await Client.shared.session.run { $0 }
            // Waking the other device can take a minute. The session stays free meanwhile.
            try await Task.detached { try engine.actOnNotification(device: peer, action: action) }.value
            if !text.isEmpty { show(id, title: localized("Reply to {0} sent", title), body: text, silent: true) }
            else { remove(id) }
        } catch {
            var problem = error.localizedDescription
            if case let SeloError.Message(reason) = error { problem = reason }
            show(id, title: text.isEmpty ? title : localized("Reply to {0}", title),
                 body: [problem, text].filter { !$0.isEmpty }.joined(separator: "\n"),
                 category: text.isEmpty ? "button" : "reply", info: info)
        }
    }

    static func call(_ event: CallEvent) {
        let id = "call:\(event.deviceId):\(event.call.id)"
        if event.call.phase == .ringing {
            show(id, title: localized("Incoming call on {0}", event.deviceName), body: event.call.caller)
        } else { remove(id) }
    }

    @MainActor static func transfer(_ item: Transfer) {
        let id = "transfer:\(item.id)"
        if item.phase == .cancelled || item.phase == .active { remove(id); return }
        if item.phase == .waiting {
            guard UIApplication.shared.applicationState != .active else { return }
            show(id, title: item.detail, body: item.title, category: "waiting", info: ["id": item.id])
        } else if item.phase == .failed {
            show(id, title: localized("Transfer failed"), body: item.detail)
        } else if item.phase == .done {
            let title = item.incoming ? localized("Received from {0}", item.deviceName) : localized("Sent to {0}", item.deviceName)
            show(id, title: title, body: item.title, info: ["transfer": item.id])
        }
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                                withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
        completionHandler([.banner, .list])
    }

    func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                                withCompletionHandler completionHandler: @escaping () -> Void) {
        let info = response.notification.request.content.userInfo
        let typed = (response as? UNTextInputNotificationResponse)?.userText
        Task { @MainActor in
            defer { completionHandler() }
            let client = Client.shared
            let action = response.actionIdentifier
            if action == "copy", let text = info["text"] as? String {
                client.copy(text)
                return
            }
            // A reply goes on without an engine, to say that it was not sent.
            let pressed = action == "retry" || action.hasPrefix("button/")
            guard await client.open() || pressed else { return }
            // In quarters of a second. iOS gives an action about 30 seconds.
            var patience = 20
            if pressed, let peer = info["peer"] as? String, let id = info["id"] as? String {
                let earlier = (info["text"] as? String).flatMap { $0.isEmpty ? nil : $0 }
                let text = typed ?? earlier
                if let text, text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return }
                let button = info["button"] as? String ?? String(action.dropFirst("button/".count))
                let press = NotificationAction(id: info["attempt"] as? String ?? UUID().uuidString,
                                               notification: id, button: button, text: text)
                Task { await Self.press(press, on: peer, title: info["title"] as? String ?? "") }
                patience = 100
                try? await Task.sleep(for: .milliseconds(250))
            } else if let peer = info["peer"] as? String, let id = info["id"] as? String,
               action == UNNotificationDismissActionIdentifier {
                try? await client.session.run { try $0.dismissNotification(device: peer, id: id) }
            } else if action == "cancel", let id = info["id"] as? String {
                try? await client.session.run { $0.cancel(transfer: id) }
            } else if let id = info["transfer"] as? String,
                      let item = client.state.transfers.first(where: { $0.id == id }) {
                client.sheet = .detail(item)
            }
            if action != UNNotificationDefaultActionIdentifier {
                for _ in 0..<patience {
                    if !(await client.session.busy()) { break }
                    try? await Task.sleep(for: .milliseconds(250))
                }
                await client.stop()
            }
        }
    }
}

@MainActor
final class PhoneCalls: NSObject, CXCallObserverDelegate {
    private var observer: CXCallObserver?
    private var active: [UUID: String] = [:]
    var alerts: [String] { Array(active.values) }

    func observe(_ enabled: Bool) {
        if enabled && observer == nil {
            let watcher = CXCallObserver()
            observer = watcher
            watcher.setDelegate(self, queue: .main)
            for call in watcher.calls { update(call) }
        } else if !enabled {
            observer?.setDelegate(nil, queue: nil)
            observer = nil
            for id in alerts { send(id, .ended) }
            active.removeAll()
        }
    }

    nonisolated func callObserver(_ callObserver: CXCallObserver, callChanged call: CXCall) {
        Task { @MainActor in if observer != nil { update(call) } }
    }

    private func update(_ call: CXCall) {
        if call.hasEnded {
            if let id = active.removeValue(forKey: call.uuid) { send(id, .ended) }
        } else {
            // Peers ignore late ringing after an ended alert. Resuming
            // observation of the same phone call needs a fresh alert ID.
            let id = active[call.uuid] ?? UUID().uuidString
            active[call.uuid] = id
            send(id, call.isOutgoing || call.hasConnected ? .talking : .ringing)
        }
    }

    private func send(_ id: String, _ phase: CallPhase) {
        let state = CallAlert(id: id, caller: "", app: "Phone", phase: phase,
                              timestampMs: UInt64(Date.now.timeIntervalSince1970 * 1000))
        Task { try? await Client.shared.session.run { $0.pushCall(call: state) } }
    }
}
