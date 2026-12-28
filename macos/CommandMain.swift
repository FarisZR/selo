import Foundation

@main
enum CommandMain {
    static func main() {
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
        func probe() throws -> (Remote, CommandEvents) {
            let events = CommandEvents()
            let remote = AgentConnection(events: events.accept, disconnected: events.disconnect).remote
            guard try remote.call(.version, as: String.self) == buildVersion else {
                throw Problem("Relaunch Selo to finish updating.")
            }
            return (remote, events)
        }
        if ProcessInfo.processInfo.environment["SELO_NO_LAUNCH"] == "1" { return try probe() }
        if let remote = try? probe() { return remote }
        // Only the containing app can register the launch agent on first use.
        let executable = (Bundle.main.executableURL ?? URL(fileURLWithPath: CommandLine.arguments[0])).resolvingSymlinksInPath()
        let app = executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
        guard app.pathExtension == "app" else { throw Problem("Open Selo to start its background agent.") }
        let open = Process()
        open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
        open.arguments = ["-gj", app.path]
        try open.run()
        for _ in 0..<30 {
            Thread.sleep(forTimeInterval: 0.3)
            if let remote = try? probe() { return remote }
        }
        return try probe()
    }
}
