#if SELO_CRASH_REPORTS
import Foundation

struct CrashPreference {
    let defaults: UserDefaults
    var enabled: Bool { !defaults.bool(forKey: "disableCrashReports") }

    func setEnabled(_ enabled: Bool) {
        if enabled { defaults.set(Date(), forKey: "crashReportsSince") }
        defaults.set(!enabled, forKey: "disableCrashReports")
    }

    // MetricKit can deliver reports from an earlier run after reporting resumes.
    func accepts(_ start: Date) -> Bool {
        let since = defaults.object(forKey: "crashReportsSince") as? Date
        return enabled && start >= (since ?? .distantPast)
    }
}

#if os(iOS) || os(macOS)
@preconcurrency import MetricKit
#if os(macOS)
import notify
#endif

// The queue owns the subscription and any in-flight requests. Selo never
// saves the system's raw diagnostics or forwards them to Sentry.
final class CrashReports: NSObject, MXMetricManagerSubscriber, @unchecked Sendable {
    private static let shared = CrashReports()
    #if os(macOS)
    private let preference = CrashPreference(defaults: UserDefaults(suiteName: "io.github.fariszr.Selo")!)
    private static let changed = "io.github.fariszr.Selo.crashReportsChanged"
    private let destination = CrashEnvelope.macos
    #else
    private let preference = CrashPreference(defaults: .standard)
    private let destination = CrashEnvelope.ios
    #endif

    static var enabled: Bool { shared.preference.enabled }
    private let queue = DispatchQueue(label: "Selo.crashes")
    private var session: URLSession?
    private var subscribed = false

    static func start() {
        #if os(macOS) && SELO_HELPER
        var token: Int32 = 0
        notify_register_dispatch(changed, &token, shared.queue) { _ in
            shared.preference.defaults.synchronize()
            shared.apply()
        }
        #endif
        shared.queue.sync { shared.apply() }
    }

    static func setEnabled(_ enabled: Bool) {
        shared.preference.setEnabled(enabled)
        #if os(macOS)
        shared.preference.defaults.synchronize()
        notify_post(changed)
        #endif
        shared.queue.sync { shared.apply() }
    }

    private func apply() {
        guard subscribed != preference.enabled else { return }
        subscribed = preference.enabled
        if subscribed {
            MXMetricManager.shared.add(self)
        } else {
            MXMetricManager.shared.remove(self)
            session?.invalidateAndCancel()
            session = nil
        }
    }

    func didReceive(_ payloads: [MXDiagnosticPayload]) {
        queue.async { [self] in
            for payload in payloads {
                guard subscribed, preference.accepts(payload.timeStampBegin) else { continue }
                for crash in payload.crashDiagnostics ?? [] {
                    guard preference.enabled else { return }
                    guard let request = destination.request(
                        version: crash.applicationVersion, exception: crash.exceptionType.map { Int($0.intValue) },
                        stack: crash.callStackTree.jsonRepresentation()
                    ) else { continue }
                    if session == nil {
                        let config = URLSessionConfiguration.ephemeral
                        config.httpCookieStorage = nil
                        config.urlCache = nil
                        config.httpAdditionalHeaders = ["User-Agent": "Selo"]
                        session = URLSession(configuration: config)
                    }
                    session?.dataTask(with: request).resume()
                }
            }
        }
    }
}

#if !SELO_HELPER
import SwiftUI

struct CrashSettings: View {
    @State private var enabled = CrashReports.enabled

    var body: some View {
        Section {
            Toggle("Share crash reports", isOn: $enabled)
                .onChange(of: enabled) { CrashReports.setEnabled(enabled) }
        } footer: {
            Text("Send crash type, app version and code locations to Sentry. No file contents or names.")
        }
    }
}
#endif
#endif
#endif
