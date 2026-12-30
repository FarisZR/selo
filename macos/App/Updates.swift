#if SPARKLE
import Combine
import Sparkle
import SwiftUI

@MainActor
final class Updates: NSObject, ObservableObject, SPUUpdaterDelegate {
    @Published private(set) var canCheck = false
    @Published private(set) var automaticChecks = false
    @Published private(set) var automaticDownloads = false
    private weak var client: Client?
    private var deferred: (() -> Void)?
    private var automatic = false
    private var retry: AnyCancellable?
    private lazy var controller = SPUStandardUpdaterController(
        startingUpdater: true, updaterDelegate: self, userDriverDelegate: nil)

    var updater: SPUUpdater { controller.updater }

    func start(_ client: Client) {
        self.client = client
        updater.publisher(for: \.canCheckForUpdates).assign(to: &$canCheck)
        updater.publisher(for: \.automaticallyChecksForUpdates).assign(to: &$automaticChecks)
        updater.publisher(for: \.automaticallyDownloadsUpdates).assign(to: &$automaticDownloads)
        let inactive = NotificationCenter.default.publisher(for: NSApplication.didResignActiveNotification)
        retry = inactive.map { _ in () }
            .merge(with: client.$panel.dropFirst().filter { $0 == nil }.map { _ in () },
                   client.$startupFailure.filter { $0 != nil }.map { _ in () })
            .receive(on: DispatchQueue.main)
            .sink { [weak self] in self?.resumeIfIdle() }
    }

    func check() { controller.checkForUpdates(nil) }

    func updater(_ updater: SPUUpdater, willInstallUpdateOnQuit item: SUAppcastItem,
                 immediateInstallationBlock install: @escaping () -> Void) -> Bool {
        // A menu bar app can stay open for weeks. Keep Sparkle's install-on-quit
        // behavior while the user is working or has an unfinished draft.
        guard let client, client.ready, !NSApp.isActive, client.panel == nil,
              !client.transfers.contains(where: { $0.inProgress }) else { return false }
        automatic = true
        install()
        return true
    }

    func updater(_ updater: SPUUpdater, shouldPostponeRelaunchForUpdate item: SUAppcastItem,
                 untilInvokingBlock installHandler: @escaping () -> Void) -> Bool {
        if client?.startupFailure != nil && !userBusy {
            automatic = false
            return false
        }
        deferred = installHandler
        resumeIfIdle()
        return true
    }

    func updater(_ updater: SPUUpdater, didAbortWithError error: Error) {
        deferred = nil
        automatic = false
    }

    private var userBusy: Bool {
        automatic && (NSApp.isActive || client?.panel != nil)
    }

    private func resume() {
        let install = deferred
        deferred = nil
        automatic = false
        install?()
    }

    func resumeIfIdle() {
        guard deferred != nil, let client, !userBusy else { return }
        // Match the fallback above if startup fails after Sparkle asked us to wait.
        if client.startupFailure != nil { resume(); return }
        guard client.ready else { return }
        if client.transfers.contains(where: { $0.inProgress }) {
            client.flash(localized("Selo will update when transfers finish."))
            return
        }
        // A CLI transfer can already be running before its event reaches this window.
        client.run({ try $0.call(.transfers, as: [Transfer].self) }, then: { [weak self] transfers in
            // The user may have returned or opened a draft while XPC was busy.
            guard let self, self.deferred != nil, client.ready, !self.userBusy,
                  !transfers.contains(where: { $0.inProgress }),
                  !client.transfers.contains(where: { $0.inProgress }) else { return }
            self.resume()
        })
    }
}

struct UpdateButton: View {
    @ObservedObject var updates: Updates
    var body: some View {
        Button("Check for Updates…") { updates.check() }.disabled(!updates.canCheck)
    }
}

struct UpdateSettings: View {
    @ObservedObject var updates: Updates

    var automatic: Binding<Bool> {
        Binding(get: { updates.automaticChecks }, set: { updates.updater.automaticallyChecksForUpdates = $0 })
    }

    var install: Binding<Bool> {
        Binding(get: { updates.automaticDownloads }, set: { updates.updater.automaticallyDownloadsUpdates = $0 })
    }

    var body: some View {
        Form {
            Toggle("Automatically check for updates", isOn: automatic)
            Toggle("Download and install updates automatically", isOn: install)
                .disabled(!updates.automaticChecks)
            UpdateButton(updates: updates)
        }
    }
}
#endif
