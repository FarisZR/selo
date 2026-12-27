import SwiftUI
import UniformTypeIdentifiers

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
                    ProgressView(sending ? "Sending" : "Preparing")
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
                    Button(queued ? "Done" : "Cancel") {
                        box?.discard()
                        context.completeRequest(returningItems: nil, completionHandler: nil)
                    }.disabled(sending)
                }
            }
        }
        .task { await load() }
    }

    private func load() async {
        do {
            let root = try Storage.directory()
            if let data = try? Data(contentsOf: root.appendingPathComponent("Devices.json")) {
                devices = try JSONDecoder().decode([Destination].self, from: data)
            }
            let staging = Outbox(root: root)
            do {
                let items = context.inputItems.compactMap { $0 as? NSExtensionItem }
                var parts: [String] = []
                for item in items {
                    if let body = item.attributedContentText?.string { parts.append(body) }
                    for provider in item.attachments ?? [] {
                        if let part = try await importItem(provider, into: staging), !parts.contains(part) {
                            parts.append(part)
                        }
                    }
                }
                let value = parts.joined(separator: "\n")
                let paths = (try? staging.files()) ?? []
                if paths.isEmpty {
                    guard !value.isEmpty else { throw Problem("Nothing to send.") }
                    summary = value
                    text = value
                } else {
                    if !value.isEmpty {
                        let dir = staging.folder.appendingPathComponent(UUID().uuidString)
                        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
                        try value.write(to: dir.appendingPathComponent("Message.txt"), atomically: true, encoding: .utf8)
                    }
                    let count = paths.count + (value.isEmpty ? 0 : 1)
                    summary = count == 1 ? URL(fileURLWithPath: paths[0]).lastPathComponent : "\(count) files"
                }
                box = staging
            } catch { staging.discard(); throw error }
        } catch { failure = error.localizedDescription }
    }

    private func importItem(_ provider: NSItemProvider, into staging: Outbox) async throws -> String? {
        let types = provider.registeredTypeIdentifiers.compactMap { UTType($0) }
        let isFile = types.contains(where: { $0.conforms(to: .fileURL) })
        if !isFile && provider.hasItemConformingToTypeIdentifier(UTType.url.identifier) {
            if let url = try await provider.loadItem(forTypeIdentifier: UTType.url.identifier) as? URL,
               !url.isFileURL { return url.absoluteString }
        }
        if !isFile && provider.hasItemConformingToTypeIdentifier(UTType.plainText.identifier),
           let value = try await provider.loadItem(forTypeIdentifier: UTType.plainText.identifier) as? String {
            return value
        }
        guard let type = types.first(where: { $0.conforms(to: .data) && !$0.conforms(to: .url) }) else {
            throw Problem("Couldn’t read this file. Try sharing it from Files.")
        }
        let name = provider.suggestedName
        // The temporary URL is valid only for the lifetime of the callback.
        try await withCheckedThrowingContinuation { (result: CheckedContinuation<Void, Error>) in
            provider.loadFileRepresentation(forTypeIdentifier: type.identifier) { url, error in
                do {
                    guard let url else { throw error ?? Problem("Couldn’t read this file.") }
                    try staging.copy(url, name: name)
                    result.resume()
                } catch { result.resume(throwing: error) }
            }
        }
        return nil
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
                    // Selo owns the engine. Its next foreground pass drains the request.
                    queued = true
                }
                if !queued { await context.completeRequest(returningItems: nil) }
            } catch {
                _ = await session.stop()
                failure = error.localizedDescription
            }
        }
    }
}
