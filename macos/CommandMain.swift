import Foundation

@main
enum CommandMain {
    static func main() {
        do {
            let cli = try CLI(Array(CommandLine.arguments.dropFirst()))
            if let help = cli.help { print(help, terminator: ""); return }
            let paired = DispatchSemaphore(value: 0)
            let changes = DispatchSemaphore(value: 0)
            func connect() throws -> Remote {
                let remote = AgentConnection(events: { event in
                    switch event {
                    case .paired: paired.signal()
                    case .transfer(let row) where row.finished || row.phase == .waiting: changes.signal()
                    default: break
                    }
                }).remote
                guard try remote.call(.version, as: String.self) == buildVersion else {
                    throw Problem("Relaunch Selo to finish updating.")
                }
                return remote
            }
            // Only the containing app can register the launch agent on first use.
            if let remote = try? connect() {
                try cli.run(remote, paired: paired, changes: changes)
                return
            }
            let executable = (Bundle.main.executableURL ?? URL(fileURLWithPath: CommandLine.arguments[0])).resolvingSymlinksInPath()
            let app = executable.deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            guard app.pathExtension == "app" else { throw Problem("Open Selo to start its background agent.") }
            let open = Process()
            open.executableURL = URL(fileURLWithPath: "/usr/bin/open")
            open.arguments = ["-gj", app.path]
            try open.run()
            for _ in 0..<30 {
                Thread.sleep(forTimeInterval: 0.3)
                if let remote = try? connect() {
                    try cli.run(remote, paired: paired, changes: changes)
                    return
                }
            }
            throw Problem("Open Selo and allow its background agent in System Settings → Login Items.")
        } catch {
            FileHandle.standardError.write(Data((message(error) + "\n").utf8))
            exit(1)
        }
    }
}
