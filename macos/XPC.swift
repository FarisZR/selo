import Foundation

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

// XPC calls exactly one of the reply and error handlers. A late reply after
// timeout only touches this request's storage, never a later connection.
private final class StartupReply: @unchecked Sendable {
    let ready = DispatchSemaphore(value: 0)
    var data: Data?
    var failure: String?

    func receive(_ data: Data?, _ failure: String?) {
        self.data = data
        self.failure = failure
        ready.signal()
    }
}

final class AgentConnection: @unchecked Sendable {
    private let connection: NSXPCConnection
    private static let unavailable = "Cannot reach Selo. Open the app and allow its background agent in System Settings."

    init(events: @escaping (Event) -> Void, disconnected: @escaping () -> Void = {},
         connection: NSXPCConnection = NSXPCConnection(machServiceName: serviceName, options: [])) {
        self.connection = connection
        connection.setCodeSigningRequirement(agentRequirement())
        connection.remoteObjectInterface = NSXPCInterface(with: AgentProtocol.self)
        connection.exportedInterface = NSXPCInterface(with: ObserverProtocol.self)
        connection.exportedObject = Observer(events)
        connection.interruptionHandler = disconnected
        connection.resume()
    }

    deinit { connection.invalidate() }

    // launchd can keep the service name alive even when the agent fails to start.
    // Only the initial version and snapshot use this deadline.
    func startup(until deadline: DispatchTime) -> Remote {
        Remote { [self] data in
            let reply = StartupReply()
            let proxy = connection.remoteObjectProxyWithErrorHandler { _ in
                reply.receive(nil, Self.unavailable)
            } as? AgentProtocol
            guard let proxy else { throw Problem(Self.unavailable) }
            proxy.request(data, reply: reply.receive)
            guard reply.ready.wait(timeout: deadline) == .success else {
                connection.invalidate()
                throw Problem(Self.unavailable)
            }
            guard let response = reply.data else { throw Problem(reply.failure ?? Self.unavailable) }
            return response
        }
    }

    // Only used off the UI thread. Never replay a send after a lost reply.
    var remote: Remote {
        Remote { [self] data in
            var response: Data?
            var failure: String?
            let proxy = connection.synchronousRemoteObjectProxyWithErrorHandler { _ in
                failure = Self.unavailable
            } as? AgentProtocol
            proxy?.request(data) { response = $0; failure = $1 }
            guard let response else { throw Problem(failure ?? "The Selo agent did not respond.") }
            return response
        }
    }
}
