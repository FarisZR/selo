import AppIntents
import BackgroundTasks
import SwiftUI
import UserNotifications

@main
struct SeloApp: App {
    @UIApplicationDelegateAdaptor(AppDelegate.self) var delegate
    @Environment(\.scenePhase) private var phase
    @StateObject private var client = Client.shared
    @AppStorage("keepScreenOn") private var keepScreenOn = false

    private var preventAutoLock: Bool {
        guard phase == .active, client.ready, !client.preview else { return false }
        return (client.sheet?.id == "pairing" && client.code != nil) || client.receiving != nil
            || client.state.transfers.contains { $0.phase == .active }
            || (keepScreenOn && !client.state.devices.isEmpty)
    }

    var body: some Scene {
        WindowGroup {
            HomeView(client: client)
                .onOpenURL { url in
                    // External links grant ongoing access. Always show the decision in Selo.
                    if url.absoluteString.hasPrefix("selo://pair/") { client.invitation = url.absoluteString }
                    if url.absoluteString.hasPrefix("selo://receive/"), client.sheet == nil {
                        client.sheet = .oneTime(url.absoluteString)
                    }
                }
                .onReceive(NotificationCenter.default.publisher(for: UIPasteboard.changedNotification)) { _ in
                    if phase == .active { client.shareOnFocus() }
                }
                .onReceive(NotificationCenter.default.publisher(for: UIDevice.batteryLevelDidChangeNotification)) { _ in
                    client.sendBattery()
                }
                .onReceive(NotificationCenter.default.publisher(for: UIDevice.batteryStateDidChangeNotification)) { _ in
                    client.sendBattery()
                }
        }
        .onChange(of: phase, initial: true) {
            if phase == .active { client.activate() }
            if phase == .background { client.deactivate() }
        }
        .onChange(of: preventAutoLock, initial: true) {
            UIApplication.shared.isIdleTimerDisabled = preventAutoLock
        }
    }
}

final class AppDelegate: NSObject, UIApplicationDelegate {
    private let alerts = Alerts()

    func application(_ application: UIApplication,
                     didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]?) -> Bool {
        #if SELO_CRASH_REPORTS
        CrashReports.start()
        #endif
        #if DEBUG && targetEnvironment(simulator)
        if Gallery.configure(Client.shared) { return true }
        #endif
        alerts.install()
        if !Storage.privateStorage {
            // A share can arrive while this process still owns the engine.
            CFNotificationCenterAddObserver(CFNotificationCenterGetDarwinNotifyCenter(), nil, { _, _, _, _, _ in
                Task { @MainActor in
                    let client = Client.shared
                    if client.ready { await client.readShares() }
                }
            }, Storage.shareNotice, nil, .deliverImmediately)
        }
        Client.shared.sendTime.register()
        BGTaskScheduler.shared.register(forTaskWithIdentifier: Storage.retryID, using: .main) { task in
            Task { @MainActor in Client.shared.retry(task) }
        }
        return true
    }

    func application(_ application: UIApplication, configurationForConnecting session: UISceneSession,
                     options: UIScene.ConnectionOptions) -> UISceneConfiguration {
        if let shortcut = options.shortcutItem { Client.shared.handleShortcut(shortcut.type) }
        let config = UISceneConfiguration(name: nil, sessionRole: session.role)
        config.delegateClass = ShortcutDelegate.self
        return config
    }
}

final class ShortcutDelegate: NSObject, UIWindowSceneDelegate {
    func windowScene(_ windowScene: UIWindowScene, performActionFor shortcutItem: UIApplicationShortcutItem,
                     completionHandler: @escaping (Bool) -> Void) {
        Client.shared.handleShortcut(shortcutItem.type)
        completionHandler(true)
    }
}

struct SendClipboard: AppIntent {
    static let title: LocalizedStringResource = "Send clipboard to all devices"
    static let openAppWhenRun = true

    @MainActor func perform() async throws -> some IntentResult {
        Client.shared.handleShortcut("clipboard")
        return .result()
    }
}

struct SeloShortcuts: AppShortcutsProvider {
    static var appShortcuts: [AppShortcut] {
        AppShortcut(intent: SendClipboard(), phrases: ["Send my clipboard with \(.applicationName)"],
                    shortTitle: "Send clipboard", systemImageName: "doc.on.clipboard")
    }
}
