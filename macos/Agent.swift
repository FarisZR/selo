import AppKit

private final class Session: NSObject, AgentProtocol {
    let session: AgentSession
    init(_ session: AgentSession) { self.session = session }

    func request(_ data: Data, reply: @escaping (Data?, String?) -> Void) {
        // XPC delivers one request at a time, and some wait for a sleeping phone.
        DispatchQueue.global(qos: .userInitiated).async { [session] in
            do { reply(try session.reply(data), nil) }
            catch { reply(nil, message(error)) }
        }
    }
}

@main
final class Agent: NSObject, NSXPCListenerDelegate, @unchecked Sendable {
    private let clients = NSHashTable<NSXPCConnection>.weakObjects()
    private let queue = DispatchQueue(label: "Selo.events")
    private let invitations = Invitations()
    private var engine: Selo!
    private var battery: BatteryWatch?

    static func main() {
        #if SELO_CRASH_REPORTS
        CrashReports.start()
        #endif
        let service = Agent()
        let listener = NSXPCListener(machServiceName: serviceName)
        listener.setConnectionCodeSigningRequirement(clientRequirement())
        listener.delegate = service
        do {
            service.engine = try Selo.start(
                dataDir: URL.applicationSupportDirectory.appending(path: "Selo").path,
                downloadDir: URL.downloadsDirectory.appending(path: "Selo").path,
                defaultName: Host.current().localizedName ?? "Mac", kind: .laptop,
                receives: ["file", "text", "clipboard", "clipboard_image", "notification", "notification_dismiss", "call", "ringing", "battery", "media"],
                listener: Events { [weak service] event in
                    // Here and not in the app, which may have been quit.
                    if case .transfer(let item) = event, let link = item.link.flatMap({ URL(string: $0) }) {
                        DispatchQueue.main.async { NSWorkspace.shared.open(link) }
                    }
                    if case .devices = event { service?.battery?.update() }
                    service?.publish(event)
                })
        } catch {
            NSLog("Selo failed to start: %@", message(error))
            exit(1)
        }
        service.battery = BatteryWatch(service.engine)
        service.battery?.update()
        // The agent stays reachable even when the window and menu bar have quit.
        let wake = NSWorkspace.shared.notificationCenter.addObserver(
            forName: NSWorkspace.didWakeNotification, object: nil, queue: .main
        ) { _ in
            DispatchQueue.global(qos: .utility).async {
                service.engine.networkChanged()
                service.engine.announceReady()
            }
        }
        listener.resume()
        service.engine.announceReady()
        service.engine.setPeerWatch(enabled: true, persistent: true)
        service.engine.sync()
        service.engine.probe()
        signal(SIGTERM, SIG_IGN)
        let termination = DispatchSource.makeSignalSource(signal: SIGTERM, queue: .main)
        termination.setEventHandler { service.engine.stop(); exit(0) }
        termination.resume()
        // Workspace notifications need a running main run loop.
        withExtendedLifetime((listener, termination, service, wake)) { CFRunLoopRun() }
    }

    func listener(_ listener: NSXPCListener, shouldAcceptNewConnection connection: NSXPCConnection) -> Bool {
        guard connection.effectiveUserIdentifier == geteuid() else { return false }
        let session = AgentSession(engine, version: buildVersion, invitations: invitations) { [weak self] in self?.publish($0) }
        connection.exportedInterface = NSXPCInterface(with: AgentProtocol.self)
        connection.exportedObject = Session(session)
        connection.remoteObjectInterface = NSXPCInterface(with: ObserverProtocol.self)
        connection.invalidationHandler = { session.close() }
        queue.sync { clients.add(connection) }
        connection.resume()
        return true
    }

    private func publish(_ event: Event) {
        queue.async {
            guard let data = try? JSONEncoder().encode(event) else { return }
            for connection in self.clients.allObjects {
                let observer = connection.remoteObjectProxyWithErrorHandler { _ in } as? ObserverProtocol
                observer?.deliver(data)
            }
        }
    }
}
