import Foundation
import BackgroundTasks

enum Storage {
    static let privateStorage = Bundle.main.object(forInfoDictionaryKey: "SeloPrivateStorage") as? Bool == true
    static var shareNotice: CFString { (retryID + ".share") as CFString }

    // Sideloading tools may rewrite the bundle ID and the task identifiers.
    static let tasks = Bundle.main.object(forInfoDictionaryKey: "BGTaskSchedulerPermittedIdentifiers") as? [String] ?? []
    static let retryID = tasks.first { $0.hasSuffix(".retry") } ?? Bundle.main.bundleIdentifier! + ".retry"

    static func scheduleRetry() {
        let job = BGProcessingTaskRequest(identifier: retryID)
        job.requiresNetworkConnectivity = true
        try? BGTaskScheduler.shared.submit(job)
    }

    static func directory() throws -> URL {
        let group = Bundle.main.object(forInfoDictionaryKey: "SeloGroup") as? String
        // Signed builds with a share extension must never silently fork their identity.
        var base = privateStorage ? URL.applicationSupportDirectory :
            group.flatMap { FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: $0) }
        #if targetEnvironment(simulator)
        // Unsigned simulator builds don't have an App Group entitlement.
        if base == nil { base = .applicationSupportDirectory }
        #endif
        guard var root = base?.appendingPathComponent("Selo") else {
            throw Problem(localized("Check the Selo App Group in Xcode."))
        }
        try FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try root.setResourceValues(values)
        return root
    }
}

extension Session {
    func start(tablet: Bool, events: Events) throws -> Bool {
        try start(root: Storage.directory(), documents: .documentsDirectory, tablet: tablet, events: events)
    }
}
