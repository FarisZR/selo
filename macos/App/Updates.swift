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

    private var busy: Bool {
        client?.transfers.contains { $0.phase == .active || $0.phase == .connecting } == true
    }

    func updater(_ updater: SPUUpdater, shouldPostponeRelaunchForUpdate item: SUAppcastItem,
                 untilInvokingBlock installHandler: @escaping () -> Void) -> Bool {
        guard busy else { return false }
        deferred = installHandler
        client?.flash("Selo will update when transfers finish.")
        return true
    }

    func resumeIfIdle() {
        guard let install = deferred, !busy else { return }
        deferred = nil
        install()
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
                .onChange(of: automatic) { updates.updater.automaticallyChecksForUpdates = automatic }
            Toggle("Download and install updates automatically", isOn: $install)
                .disabled(!automatic)
                .onChange(of: install) { updates.updater.automaticallyDownloadsUpdates = install }
            UpdateButton(updates: updates)
        }.onAppear {
            automatic = updates.updater.automaticallyChecksForUpdates
            install = updates.updater.automaticallyDownloadsUpdates
        }
    }
}
#endif
