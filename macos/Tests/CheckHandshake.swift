import Foundation

// Isolate the production XPC transport from the app's identity and engine.
let serviceName = "io.github.fariszr.Selo.CheckHandshake"
func agentRequirement() -> String { "identifier \"\(serviceName)\"" }
struct Event: Codable {}
struct Remote { let exchange: @Sendable (Data) throws -> Data }
struct Problem: Error {
    let message: String
    init(_ message: String) { self.message = message }
}

private final class TestAgent: NSObject, NSXPCListenerDelegate, AgentProtocol {
    func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
        connection.exportedInterface = NSXPCInterface(with: AgentProtocol.self)
        connection.exportedObject = self
        connection.resume()
        return true
    }

    func request(_ data: Data, reply: @escaping (Data?, String?) -> Void) {
        switch data.first {
        case 1:
            DispatchQueue.global().asyncAfter(deadline: .now() + 0.8) { reply(data, nil) }
        case 2:
            reply(nil, "Agent error")
        default:
            reply(data, nil)
        }
    }
}

@main enum CheckHandshake {
    static func main() throws {
        let listener = NSXPCListener.anonymous()
        let agent = TestAgent()
        listener.delegate = agent
        listener.resume()
        defer { listener.invalidate(); withExtendedLifetime(agent) {} }
        func connect() -> AgentConnection {
            AgentConnection(events: { _ in }, connection: NSXPCConnection(listenerEndpoint: listener.endpoint))
        }
        let fast = Data([0]), slow = Data([1])
        for stalledVersion in [true, false] {
            let connection = connect()
            let deadline = DispatchTime.now() + 0.2
            let startup = connection.startup(until: deadline)
            if !stalledVersion {
                let version = try startup.exchange(fast)
                precondition(version == fast)
            }
            do {
                _ = try startup.exchange(slow)
                fatalError("Startup waited for a late reply")
            } catch let error as Problem {
                precondition(error.message.contains("Cannot reach Selo"))
                precondition(DispatchTime.now() >= deadline && DispatchTime.now() < deadline + 0.4)
            }
        }

        let connection = connect()
        let startup = connection.startup(until: .now() + 0.2)
        let version = try startup.exchange(fast)
        precondition(version == fast)
        do {
            _ = try startup.exchange(Data([2]))
            fatalError("Lost the agent error")
        } catch let error as Problem {
            precondition(error.message == "Agent error")
        }
        // A normal operation may take longer than the original startup deadline.
        let result = try connection.remote.exchange(slow)
        precondition(result == slow)
        print("Verified XPC startup deadlines, agent errors and a slow command.")
    }
}
