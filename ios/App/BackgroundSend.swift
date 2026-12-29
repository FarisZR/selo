import BackgroundTasks
import Foundation

// iOS gives a user-initiated send extra time while bytes are moving. Leave
// offline jobs to the durable queue instead of keeping a Live Activity open.
@MainActor
final class BackgroundSend {
    private static var identifier: String? {
        let prefix = Bundle.main.bundleIdentifier! + ".transfer."
        return Storage.tasks.contains(prefix + "*") ? prefix + "send" : nil
    }
    private var task: BGContinuedProcessingTask?
    private var ids: Set<String> = []
    private var submitted = false
    var running: Bool { task != nil }

    func register() {
        guard let identifier = Self.identifier else { return }
        BGTaskScheduler.shared.register(forTaskWithIdentifier: identifier, using: .main) { task in
            Task { @MainActor in
                guard let job = task as? BGContinuedProcessingTask, !self.ids.isEmpty else {
                    task.setTaskCompleted(success: false)
                    return
                }
                self.task = job
                job.expirationHandler = {
                    Task { @MainActor in
                        self.finish(false)
                        await Client.shared.stop()
                    }
                }
                self.update(Client.shared.state.transfers)
            }
        }
    }

    func track(_ transfers: [Transfer], new: [String]) {
        guard let identifier = Self.identifier else { return }
        let files = transfers.filter { new.contains($0.id) && !$0.finished }
        guard !files.isEmpty else { return }
        ids.formUnion(files.map(\.id))
        if !submitted {
            let request = BGContinuedProcessingTaskRequest(identifier: identifier, title: localized("Sending files"),
                                                           subtitle: files.first?.title ?? localized("Preparing"))
            request.strategy = .fail
            do {
                try BGTaskScheduler.shared.submit(request)
                submitted = true
            } catch {
                // The ordinary background grace period still applies.
                ids.removeAll()
            }
        }
        update(transfers)
    }

    func update(_ transfers: [Transfer]) {
        guard submitted else { return }
        let jobs = transfers.filter { ids.contains($0.id) }
        if jobs.allSatisfy({ $0.finished || $0.phase == .waiting }) {
            finish(!jobs.isEmpty && jobs.allSatisfy { $0.phase == .done })
            return
        }
        guard let task else { return }
        task.progress.totalUnitCount = jobs.reduce(Int64(0)) { $0 + Int64(clamping: $1.bytesTotal) }
        task.progress.completedUnitCount = jobs.reduce(Int64(0)) { $0 + Int64(clamping: $1.bytesDone) }
    }

    func finish(_ success: Bool) {
        task?.setTaskCompleted(success: success)
        task = nil
        submitted = false
        ids.removeAll()
    }
}
