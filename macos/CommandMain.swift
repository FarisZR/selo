import Foundation

@main
enum CommandMain {
    static func main() {
        #if SELO_CRASH_REPORTS
        if !CommandLine.arguments.contains("--version") { CrashReports.start() }
        #endif
        do {
            let result = try runCli(
                arguments: Array(CommandLine.arguments.dropFirst()),
                client: CLI(handleInterrupt: true, connect: connect)
            )
            if !result.isEmpty { print(result, terminator: result.hasSuffix("\n") ? "" : "\n") }
        } catch {
            let text: String
            if case CliError.Message(let reason) = error { text = reason }
            else { text = message(error) }
            FileHandle.standardError.write(Data((text + "\n").utf8))
            exit(1)
        }
    }

    private static func connect() throws -> (Remote, CommandEvents) {
        func probe(until limit: DispatchTime) throws -> (Remote, CommandEvents) {
            let events = CommandEvents()
            let connection = AgentConnection(events: events.accept, disconnected: events.disconnect)
            let startup = connection.startup(until: limit)
            guard try startup.call(.version, as: String.self) == buildVersion else {
                throw Problem("Relaunch Selo to finish updating.")
            }
            return (connection.remote, events)
        }
        if ProcessInfo.processInfo.environment["SELO_NO_LAUNCH"] == "1" { return try probe(until: .now() + 10) }
        if let remote = try? probe(until: .now() + 1) { return remote }
        // Only the containing app can register the launch agent on first use.
        guard appURL.pathExtension == "app" else { throw Problem("Open Selo to start its background agent.") }
        let open = Process()
        open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        open.arguments = ["-gj", appURL.path]
        try open.run()
        // Allow one registration recovery after an upgrade. A stale service
        // must not spend that whole interval waiting for a single reply.
        let deadline = DispatchTime.now() + 25
        while true {
            Thread.sleep(forTimeInterval: 0.3)
            do { return try probe(until: min(deadline, .now() + 2)) }
            catch { if DispatchTime.now() + 0.3 >= deadline { throw error } }
        }
    }
}
