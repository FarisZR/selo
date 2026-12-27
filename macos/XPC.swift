import Foundation

let serviceName = "io.github.fariszr.Selo.agent"

@objc protocol AgentProtocol {
    func request(_ data: Data, reply: @escaping (Data?, String?) -> Void)
}

@objc protocol ObserverProtocol {
    func deliver(_ data: Data)
}

private final class Observer: NSObject, ObserverProtocol {
    let receive: (Event) -> Void
    init(_ receive: @escaping (Event) -> Void) { self.receive = receive }
    func deliver(_ data: Data) {
        if let event = try? JSONDecoder().decode(Event.self, from: data) { receive(event) }
    }
}

// The build embeds the signing team's requirement in all three binaries.
func requirement(_ identifiers: [String]) -> String {
    let ids = identifiers.map { "identifier \"\($0)\"" }.joined(separator: " or ")
    return signingRequirement + "(" + ids + ")"
}

final class AgentConnection: @unchecked Sendable {
    private let connection = NSXPCConnection(machServiceName: serviceName, options: [])

    init(events: @escaping (Event) -> Void, disconnected: @escaping () -> Void = {}) {
        connection.setCodeSigningRequirement(requirement([serviceName]))
        connection.remoteObjectInterface = NSXPCInterface(with: AgentProtocol.self)
        connection.exportedInterface = NSXPCInterface(with: ObserverProtocol.self)
        connection.exportedObject = Observer(events)
        connection.interruptionHandler = disconnected
        connection.resume()
    }

    deinit { connection.invalidate() }

    // Only used off the UI thread. Never replay a send after a lost reply.
    var remote: Remote {
        Remote { [self] data in
            var response: Data?
            var failure: String?
            let proxy = connection.synchronousRemoteObjectProxyWithErrorHandler { _ in
                failure = "Cannot reach Selo. Open the app and allow its background agent in System Settings."
            } as? AgentProtocol
            proxy?.request(data) { response = $0; failure = $1 }
            guard let response else { throw Problem(failure ?? "The Selo agent did not respond.") }
            return response
        }
    }
}
