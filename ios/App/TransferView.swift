import QuickLook
import SwiftUI

struct TransferRow: View {
    let item: Transfer
    let open: () -> Void
    let cancel: () -> Void

    private var icon: String {
        switch item.phase {
        case .failed: "exclamationmark.triangle.fill"
        case .waiting: "clock"
        case .cancelled: "xmark"
        default: item.incoming ? "arrow.down.left" : "arrow.up.right"
        }
    }

    private var tint: Color {
        switch item.phase {
        case .failed: .red
        case .waiting: .orange
        case .cancelled: .secondary
        default: item.incoming ? .teal : .blue
        }
    }

    var body: some View {
        HStack {
            Button(action: open) {
                HStack(spacing: 14) {
                    Image(systemName: icon)
                        .font(.body.weight(.semibold)).foregroundStyle(tint)
                        .frame(width: 38, height: 38)
                        .background(tint.opacity(0.12), in: Circle())
                        .frame(width: 48)
                    VStack(alignment: .leading, spacing: 4) {
                        Text(item.title).font(.body.weight(.medium)).lineLimit(1).truncationMode(.middle)
                        Text(item.detail).font(.subheadline).foregroundStyle(.secondary)
                        if let note = item.progressNote {
                            Text(note).font(.subheadline).monospacedDigit().foregroundStyle(.secondary)
                        }
                        if item.phase == .active && item.bytesTotal > 0 {
                            ProgressView(value: min(1, Double(item.bytesDone) / Double(item.bytesTotal)))
                                .padding(.top, 4)
                        }
                    }
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            if !item.finished {
                Button("Cancel transfer", systemImage: "xmark.circle", action: cancel)
                    .labelStyle(.iconOnly).font(.title2).buttonStyle(.borderless)
                    .frame(width: 44, height: 44)
            }
        }
        .padding(.vertical, 5)
    }
}

struct TransferDetail: View {
    @ObservedObject var client: Client
    let item: Transfer
    @State private var preview: URL?
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let current = client.state.transfers.first { $0.id == item.id } ?? item
        NavigationStack {
            List {
                Section {
                    Text(current.detail)
                    if let note = current.progressNote { Text(note).monospacedDigit().foregroundStyle(.secondary) }
                    if let text = current.text {
                        Text(text).textSelection(.enabled)
                        Button("Copy text", systemImage: "doc.on.doc") { client.copy(text); dismiss() }
                        ShareLink(item: text)
                    }
                    if current.saved.isEmpty {
                        ForEach(Array(current.names.enumerated()), id: \.offset) { _, name in Text(name) }
                    } else {
                        ForEach(current.saved, id: \.self) { path in
                            let url = URL(fileURLWithPath: path)
                            HStack {
                                Button(url.lastPathComponent) { preview = url }
                                    .disabled(!QLPreviewController.canPreview(url as NSURL))
                                Spacer()
                                ShareLink(item: url).labelStyle(.iconOnly)
                            }.buttonStyle(.borderless)
                        }
                    }
                }
                if !current.finished {
                    Button("Cancel transfer", role: .destructive) {
                        client.perform { $0.cancel(transfer: item.id) }
                        dismiss()
                    }
                }
            }
            .navigationTitle("Transfer")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .quickLookPreview($preview)
        }
        .presentationDetents([.medium, .large])
    }
}

struct TextComposer: View {
    @ObservedObject var client: Client
    let targets: [Device]
    @State private var text = ""
    @FocusState private var editing: Bool
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Form {
                TextField("Message or link", text: $text, axis: .vertical)
                    .lineLimit(4...12).focused($editing)
            }
            .navigationTitle(targets.count == 1 ? localized("Send to {0}", targets[0].name) : localized("Send to all devices"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    Button("Send", systemImage: "arrow.up") {
                        let ids = targets.map(\.id), value = text
                        client.perform { _ = try $0.sendTextMany(devices: ids, text: value) }
                        Storage.scheduleRetry()
                        dismiss()
                    }.disabled(text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                }
            }
            .onAppear { editing = true }
        }
        .presentationDetents([.medium, .large])
    }
}
