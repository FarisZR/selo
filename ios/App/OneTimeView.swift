import SwiftUI
import UniformTypeIdentifiers

struct OneTimeView: View {
    @ObservedObject var client: Client
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @State private var receive = false
    @State private var expired = false
    @State private var files: [URL] = []
    @State private var text = ""
    @State private var link: String
    @State private var choosing = false
    @State private var scanning = false
    @State private var pairingCode = false
    @State private var entering = false
    @State private var sending = false

    init(client: Client, link: String?) {
        self.client = client
        _link = State(initialValue: link ?? "")
    }

    private var waiting: Bool { receive && !expired && client.ready && phase != .background }
    private var hasContent: Bool {
        !files.isEmpty || !text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    var body: some View {
        NavigationStack {
            VStack(spacing: 0) {
                Picker("One-time transfer", selection: $receive) {
                    Text("Send").tag(false)
                    Text("Receive").tag(true)
                }
                .pickerStyle(.segmented)
                .padding()
                .disabled(sending)
                if receive { receiver } else { sender }
            }
            .background(Color(uiColor: .systemGroupedBackground))
            .navigationTitle("One-time transfer")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) {
                Button("Close", systemImage: "xmark") { dismiss() }.disabled(sending)
            } }
        }
        .interactiveDismissDisabled(sending)
        .onChange(of: receive) { expired = false }
        .task(id: waiting) { if waiting { await showCode() } }
        .onChange(of: client.state.transfers) {
            if let code = client.receiving, client.state.transfers.contains(where: { $0.id == code.id && $0.incoming }) {
                dismiss()
            }
        }
    }

    private var receiver: some View {
        ScrollView {
            VStack(spacing: 20) {
                if expired {
                    Text("This code has expired.")
                    Button("New code") { expired = false }.buttonStyle(.glassProminent)
                } else {
                    Text("Ask the sender to scan this code. Keep Selo open while you wait.")
                    LinkCode(code: client.receiving?.link, label: localized("One-time transfer code"), lifetime: 600)
                    Text("Anyone with this code can send one transfer in the next 10 minutes. Closing this screen ends the invitation.")
                        .font(.footnote).foregroundStyle(.secondary)
                }
            }
            .multilineTextAlignment(.center)
            .frame(maxWidth: 370).padding()
            .frame(maxWidth: .infinity)
        }
    }

    private var sender: some View {
        Form {
            Section {
                if files.isEmpty {
                    if text.isEmpty {
                        Button("Choose files", systemImage: "folder") { choosing = true }
                    }
                    TextField("Message or link", text: $text, axis: .vertical).lineLimit(2...8)
                } else {
                    ForEach(files, id: \.self) { Label($0.lastPathComponent, systemImage: "doc") }
                    Button("Change files") { choosing = true }
                    Button("Remove files", role: .destructive) { files = [] }
                }
            } footer: {
                Text("Send files or text without pairing. The recipient won’t join your devices.")
            }
            Section {
                if sending { ProgressView("Preparing transfer") }
                else if link.isEmpty {
                    Button("Scan to send", systemImage: "qrcode.viewfinder") { scanning = true }
                    Button("Paste link", systemImage: "doc.on.clipboard") { entering = true }
                } else {
                    Button("Send", systemImage: "arrow.up") { send(link) }
                    Button("Use another code") { link = "" }
                }
            } header: { Text("Recipient") }
            .disabled(!hasContent)
        }
        .disabled(sending || !client.ready)
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.data], allowsMultipleSelection: true) {
            do { files = try $0.get() } catch { client.report(error) }
        }
        .alert("Paste one-time link", isPresented: $entering) {
            TextField("selo://receive/…", text: $link)
                .textInputAutocapitalization(.never).autocorrectionDisabled().keyboardType(.URL)
            Button("Send") { send(link) }.disabled(link.isEmpty)
            Button("Cancel", role: .cancel) { link = "" }
        }
        .scanLink($scanning, paste: { entering = true }, accept: send)
        .alert("This is a pairing code. Ask for a one-time transfer code to send without pairing.", isPresented: $pairingCode) {
            Button("OK") {}
        }
    }

    private func showCode() async {
        do {
            let code = try await client.session.run { try $0.startReceiving() }
            if !Task.isCancelled {
                client.receiving = code
                try? await Task.sleep(for: .seconds(600))
                if !Task.isCancelled { expired = true }
            }
            if client.receiving?.id == code.id { client.receiving = nil }
            try? await client.session.run { $0.stopReceiving(id: code.id) }
        } catch {
            if !Task.isCancelled { receive = false; client.report(error) }
        }
    }

    private func send(_ value: String) {
        guard hasContent, !sending else { return }
        let code = value.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !code.hasPrefix("selo://pair/") else {
            link = ""
            pairingCode = true
            return
        }
        sending = true
        client.importing = true
        Task {
            defer { sending = false; client.importing = false }
            do {
                let id = try await client.session.sendOnce(link: code, files: files, text: files.isEmpty ? text : nil)
                Storage.scheduleRetry()
                dismiss()
                if client.ready {
                    client.state.transfers = try await client.session.transfers()
                    if !files.isEmpty { client.sendTime.track(client.state.transfers, new: [id]) }
                }
            } catch { client.report(error) }
        }
    }
}
