import CallKit
import UIKit
import UserNotifications

final class Alerts: NSObject, UNUserNotificationCenterDelegate {
    private static let center = UNUserNotificationCenter.current()

    func install() {
        Self.center.delegate = self
        let cancel = UNNotificationAction(identifier: "cancel", title: "Cancel transfer", options: .destructive)
        Self.center.setNotificationCategories([
            UNNotificationCategory(identifier: "mirror", actions: [], intentIdentifiers: [], options: .customDismissAction),
            UNNotificationCategory(identifier: "waiting", actions: [cancel], intentIdentifiers: []),
        ])
    }

    static func remove(_ id: String) {
        center.removePendingNotificationRequests(withIdentifiers: [id])
        center.removeDeliveredNotifications(withIdentifiers: [id])
    }

    static func show(_ id: String, title: String, body: String, category: String = "",
                     info: [String: String] = [:]) {
        let content = UNMutableNotificationContent()
        content.title = title
        content.body = body
        content.sound = .default
        content.userInfo = info
        content.categoryIdentifier = category
        center.add(UNNotificationRequest(identifier: id, content: content, trigger: nil)) { _ in }
    }

    static func mirror(_ event: NotificationEvent) {
        let item = event.notification
        show("\(event.deviceId):\(item.id)", title: "\(item.app) · \(event.deviceName)",
             body: [item.title, item.text].filter { !$0.isEmpty }.joined(separator: "\n"),
             category: "mirror", info: ["peer": event.deviceId, "id": item.dismissId ?? item.id])
    }

    static func call(_ event: CallEvent) {
        let id = "call:\(event.deviceId):\(event.call.id)"
        if event.call.phase == .ringing {
            show(id, title: "Incoming call on \(event.deviceName)", body: event.call.caller)
        } else { remove(id) }
    }

    @MainActor static func transfer(_ item: Transfer) {
        let id = "transfer:\(item.id)"
        if item.phase == .cancelled || item.phase == .active { remove(id); return }
        if item.phase == .waiting {
            guard UIApplication.shared.applicationState != .active else { return }
            show(id, title: item.detail, body: item.title, category: "waiting", info: ["id": item.id])
        } else if item.phase == .failed {
            show(id, title: "Transfer failed", body: item.detail)
        } else if item.phase == .done {
            let title = item.incoming ? "Received from \(item.deviceName)" : "Sent to \(item.deviceName)"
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
        Task { @MainActor in
            defer { completionHandler() }
            let client = Client.shared
            guard await client.open() else { return }
            let action = response.actionIdentifier
            if let peer = info["peer"] as? String, let id = info["id"] as? String,
               action == UNNotificationDismissActionIdentifier {
                try? await client.session.run { try $0.dismissNotification(device: peer, id: id) }
            } else if action == "cancel", let id = info["id"] as? String {
                try? await client.session.run { $0.cancel(transfer: id) }
            } else if let id = info["transfer"] as? String,
                      let item = client.state.transfers.first(where: { $0.id == id }) {
                client.sheet = .detail(item)
            }
            if action != UNNotificationDefaultActionIdentifier {
                for _ in 0..<20 {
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
