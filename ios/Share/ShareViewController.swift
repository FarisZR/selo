import SwiftUI

final class ShareViewController: UIViewController {
    override func viewDidLoad() {
        super.viewDidLoad()
        guard let context = extensionContext else { return }
        let host = UIHostingController(rootView: SendSheet(context: context))
        addChild(host)
        view.addSubview(host.view)
        host.view.frame = view.bounds
        host.view.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        host.didMove(toParent: self)
    }
}

private struct SendSheet: View {
    let context: NSExtensionContext
    @State private var devices: [Destination] = []
    @State private var box: Outbox?
    @State private var text: String?
    @State private var summary = ""
    @State private var sending = false
    @State private var failure: String?
    @State private var queued = false

    var body: some View {
        NavigationStack {
            List {
                if let failure {
                    Label(failure, systemImage: "exclamationmark.triangle")
                } else if queued {
                    Label("Open Selo to finish sending.", systemImage: "clock")
                } else if box == nil || sending {
                    ProgressView(sending ? localized("Sending") : localized("Preparing"))
                } else if devices.isEmpty {
                    Text("Save these items, then open Selo to pair a device and send them.")
                    Button("Save for pairing") { send([]) }
                } else {
                    Section {
                        ForEach(devices) { device in
                            Button { send([device.id]) } label: { Label(device.name, systemImage: device.symbol) }
                        }
                        if devices.count > 1 {
                            Button("All devices", systemImage: "laptopcomputer.and.iphone") { send(devices.map(\.id)) }
                        }
                    } header: { Text(summary).lineLimit(2) }
                }
            }
            .navigationTitle("Send with Selo")
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button(queued ? localized("Done") : localized("Cancel")) {
                        box?.discard()
                        complete()
                    }.disabled(sending)
                }
            }
        }
        .task { await load() }
        .onDisappear { box?.discard() }
    }

    private func complete() {
        context.completeRequest(returningItems: nil, completionHandler: nil)
    }

    private func load() async {
        do {
            let root = try Storage.directory()
            if let data = try? Data(contentsOf: root.appendingPathComponent("Devices.json")) {
                devices = try JSONDecoder().decode([Destination].self, from: data)
            }
            let staging = try Outbox(root: root)
            do {
                let items = context.inputItems.compactMap { $0 as? NSExtensionItem }
                var parts: [String] = []
                for item in items {
                    if let body = item.attributedContentText?.string { parts.append(body) }
                    for provider in item.attachments ?? [] {
                        if let part = try await staging.importItem(provider), !parts.contains(part) {
                            parts.append(part)
                        }
                    }
                }
                let value = parts.joined(separator: "\n")
                let paths = (try? staging.files()) ?? []
                if paths.isEmpty {
                    guard !value.isEmpty else { throw Problem(localized("Nothing to send.")) }
                    summary = value
                    text = value
                } else {
                    if !value.isEmpty {
                        let dir = staging.folder.appendingPathComponent(UUID().uuidString)
                        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                        try value.write(to: dir.appendingPathComponent("Message.txt"), atomically: true, encoding: .utf8)
                    }
                    let count = paths.count + (value.isEmpty ? 0 : 1)
                    summary = count == 1 ? URL(fileURLWithPath: paths[0]).lastPathComponent : localized("{0} files", count)
                }
                let content = paths.isEmpty ? "text" : "file"
                devices = devices.filter { $0.receives?.contains(content) == true }
                try Task.checkCancellation()
                box = staging
            } catch { staging.discard(); throw error }
        } catch { failure = error.localizedDescription }
    }

    private func send(_ ids: [String]) {
        guard let box else { return }
        sending = true
        Task {
            defer { sending = false }
            let session = Session(exporting: false)
            do {
                try box.publish(to: ids, text: text)
                self.box = nil
                guard !ids.isEmpty else { queued = true; return }
                let tablet = UIDevice.current.userInterfaceIdiom == .pad
                if try await session.start(tablet: tablet, events: Events({ _ in })) {
                    try await session.drain()
                    for _ in 0..<40 {
                        let items = try await session.transfers()
                        if items.allSatisfy({ $0.finished || $0.phase == .waiting }) { break }
                        try await Task.sleep(for: .milliseconds(250))
                    }
                    queued = await session.stop()
                } else {
                    CFNotificationCenterPostNotification(CFNotificationCenterGetDarwinNotifyCenter(),
                                                         CFNotificationName(Storage.shareNotice), nil, nil, true)
                    queued = true
                }
                if queued {
                    Storage.scheduleRetry()
                } else { complete() }
            } catch {
                _ = await session.stop()
                failure = error.localizedDescription
            }
        }
    }
}
