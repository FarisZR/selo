#if SPARKLE
import Sparkle
import SwiftUI

@MainActor
final class Updates: NSObject, ObservableObject, SPUUpdaterDelegate {
    @Published private(set) var canCheck = false
    private weak var client: Client?
    private var deferred: (() -> Void)?
    private lazy var controller = SPUStandardUpdaterController(
        startingUpdater: true, updaterDelegate: self, userDriverDelegate: nil)

    var updater: SPUUpdater { controller.updater }

    func start(_ client: Client) {
        self.client = client
        updater.publisher(for: \.canCheckForUpdates).assign(to: &$canCheck)
    }

    func check() { controller.checkForUpdates(nil) }

    func updater(_ updater: SPUUpdater, willInstallUpdateOnQuit item: SUAppcastItem,
                 immediateInstallationBlock install: @escaping () -> Void) -> Bool {
        // A menu bar app can stay open for weeks. Keep Sparkle's install-on-quit
        // behavior while the user is working or has an unfinished draft.
        guard let client, client.ready, !NSApp.isActive, client.panel == nil else { return false }
        install()
        return true
    }

    func updater(_ updater: SPUUpdater, shouldPostponeRelaunchForUpdate item: SUAppcastItem,
                 untilInvokingBlock installHandler: @escaping () -> Void) -> Bool {
        guard client?.startupFailure == nil else { return false }
        deferred = installHandler
        resumeIfIdle()
        return true
    }

    func resumeIfIdle() {
        guard deferred != nil, let client, client.ready else { return }
        if client.transfers.contains(where: { $0.inProgress }) {
            client.flash(localized("Selo will update when transfers finish."))
            return
        }
        // A CLI transfer can already be running before its event reaches this window.
        client.run({ try $0.call(.transfers, as: [Transfer].self) }, then: { [weak self] transfers in
            guard let self, let install = self.deferred, client.ready,
                  !transfers.contains(where: { $0.inProgress }),
                  !client.transfers.contains(where: { $0.inProgress }) else { return }
            self.deferred = nil
            install()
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
    let updates: Updates
    @State private var automatic = false
    @State private var install = false

    var body: some View {
        Form {
            Toggle("Automatically check for updates", isOn: $automatic)
                .onChange(of: automatic) {
                    updates.updater.automaticallyChecksForUpdates = automatic
                    install = updates.updater.automaticallyDownloadsUpdates
                }
            Toggle("Download and install updates automatically", isOn: $install)
                .disabled(!automatic)
                .onChange(of: install) {
                    if automatic { updates.updater.automaticallyDownloadsUpdates = install }
                }
            UpdateButton(updates: updates)
        }.onAppear {
            automatic = updates.updater.automaticallyChecksForUpdates
            install = updates.updater.automaticallyDownloadsUpdates
        }
    }
}
#endif
