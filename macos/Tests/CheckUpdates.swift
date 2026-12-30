import AppKit
import Combine

// Compile alongside App/Updates.swift. These doubles never start Sparkle or the app.
@MainActor let NSApp = Activity()
@MainActor final class Activity { var isActive = false }
protocol SPUUpdaterDelegate {}
final class SUAppcastItem {}
final class SPUUpdater: NSObject {
    @objc dynamic var canCheckForUpdates = true
    @objc dynamic var automaticallyChecksForUpdates = true
    @objc dynamic var automaticallyDownloadsUpdates = true
}
final class SPUStandardUpdaterController {
    let updater = SPUUpdater()
    init(startingUpdater: Bool, updaterDelegate: SPUUpdaterDelegate, userDriverDelegate: Any?) {}
    func checkForUpdates(_ sender: Any?) { fatalError("Unexpected update check") }
}

func localized(_ text: String) -> String { text }
struct Transfer { let inProgress: Bool }
enum Request { case transfers }
struct Remote {
    let items: [Transfer]
    func call(_ query: Request, as type: [Transfer].Type) throws -> [Transfer] { items }
}
@MainActor final class Client {
    @Published var panel: String?
    @Published var startupFailure: String?
    var ready = true
    var transfers: [Transfer] = []
    var agent: [Transfer] = []
    var replies: [() -> Void] = []
    func flash(_ message: String) {}
    func run(_ work: @escaping (Remote) throws -> [Transfer], then finish: @escaping ([Transfer]) -> Void) {
        let items = try! work(Remote(items: agent))
        replies.append { finish(items) }
    }
    func flush() async {
        // Allow Combine to publish the new panel or startup state before checking the replies.
        await withCheckedContinuation { continuation in DispatchQueue.main.async { continuation.resume() } }
        let queued = replies
        replies.removeAll()
        for reply in queued { reply() }
    }
}

@main @MainActor enum CheckUpdates {
    static func main() async {
        let client = Client(), updates = Updates(), item = SUAppcastItem()
        updates.start(client)
        let updater = updates.updater
        let settings = UpdateSettings(updates: updates)
        precondition(settings.automatic.wrappedValue && settings.install.wrappedValue)
        updater.automaticallyDownloadsUpdates = false
        precondition(!settings.install.wrappedValue, "Sparkle changed the download preference")
        updater.automaticallyChecksForUpdates = false
        precondition(!settings.automatic.wrappedValue)
        settings.automatic.wrappedValue = true
        settings.install.wrappedValue = true
        precondition(updater.automaticallyChecksForUpdates && updater.automaticallyDownloadsUpdates)

        var installs = 0
        func request() {
            precondition(updates.updater(updater, shouldPostponeRelaunchForUpdate: item) { installs += 1 })
        }

        precondition(updates.updater(updater, willInstallUpdateOnQuit: item, immediateInstallationBlock: request))
        client.panel = "Unsent message"
        await client.flush()
        precondition(installs == 0, "Relaunched over a draft written during the agent query")
        NSApp.isActive = true
        client.panel = nil
        await client.flush()
        precondition(installs == 0)
        NSApp.isActive = false
        NotificationCenter.default.post(name: NSApplication.didResignActiveNotification, object: nil)
        await client.flush()
        precondition(installs == 1, "Did not resume when idle")

        NSApp.isActive = true
        client.agent = [Transfer(inProgress: true)]
        request()
        await client.flush()
        precondition(installs == 1, "Ignored a transfer started from the CLI")
        client.agent = []
        updates.resumeIfIdle()
        updates.resumeIfIdle()
        await client.flush()
        precondition(installs == 2, "Manual update should resume exactly once")

        client.ready = false
        request()
        client.startupFailure = "Agent unavailable"
        await client.flush()
        precondition(installs == 3, "Manual update stalled after startup failed")
    }
}
