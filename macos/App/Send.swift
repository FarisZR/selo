import SwiftUI

struct SendPanel: View {
    @ObservedObject var client: Client
    let files: [URL]
    @State var text: String
    let device: String?
    @State private var sending = false

    var body: some View {
        let devices = client.devices.filter { $0.receives.contains(files.isEmpty ? "text" : "file") }
        let rows = devices.isEmpty ? client.devices.count : devices.count + (devices.count > 1 ? 1 : 0)
        VStack(alignment: .leading, spacing: 16) {
            Text(files.isEmpty ? localized("Send text") : localized("Send files")).font(.title2.bold())
            if files.isEmpty {
                TextDraft(text: $text)
            } else {
                FileSummary(files: files)
            }
            if !devices.isEmpty { Text("Send to").font(.headline) }
            ScrollView {
                VStack(spacing: 4) {
                    if devices.isEmpty {
                        ForEach(client.devices, id: \.id) { target in
                            Text(localized("{0} doesn’t accept this right now", target.name))
                                .foregroundStyle(.secondary)
                        }
                    }
                    ForEach(devices, id: \.id) { target in
                        recipient(target.name, icon: target.icon, ids: [target.id], offline: !target.connected)
                    }
                    if devices.count > 1 {
                        Divider()
                        recipient(localized("All devices"), icon: "rectangle.on.rectangle", ids: devices.map(\.id))
                    }
                }
            }
            .frame(height: CGFloat(min(5, rows)) * 48)
            .disabled((files.isEmpty && text.isEmpty) || sending)
            HStack {
                Button("One-time transfer…") {
                    client.panel = .once("", files, text)
                }.disabled(sending)
                Spacer()
                if sending { ProgressView().controlSize(.small) }
                Button("Cancel") { client.panel = nil }.keyboardShortcut(.cancelAction).disabled(sending)
            }
        }.padding(24).frame(width: 430)
    }

    private func recipient(_ name: String, icon: String, ids: [String], offline: Bool = false) -> some View {
        Button {
            sending = true
            client.send(files, text: text, to: ids, failed: { sending = false })
        } label: {
            HStack {
                Image(systemName: icon).frame(width: 22)
                Text(name)
                if offline { Text("Send when available").font(.caption).foregroundStyle(.secondary) }
                Spacer()
                Image(systemName: "paperplane")
            }.frame(height: 30).padding(.horizontal, 6).contentShape(Rectangle())
        }
        .buttonStyle(.bordered)
        .keyboardShortcut(ids.count == 1 && ids.first == device ? .defaultAction : nil)
    }
}

struct TextDraft: View {
    @Binding var text: String
    var body: some View {
        TextEditor(text: $text)
            .font(.body).padding(6).scrollContentBackground(.hidden)
            .frame(height: 94).background(.background, in: .rect(cornerRadius: 8))
            .overlay(RoundedRectangle(cornerRadius: 8).stroke(.separator))
            .accessibilityLabel("Text to send")
    }
}

struct FileSummary: View {
    let files: [URL]
    var body: some View {
        Label(files.map(\.lastPathComponent).joined(separator: ", "), systemImage: "doc.on.doc")
            .lineLimit(3).truncationMode(.middle).help(files.map(\.path).joined(separator: "\n"))
    }
}

struct TextPanel: View {
    @ObservedObject var client: Client
    let text: String

    var body: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("Shared text").font(.title2.bold())
            ScrollView {
                Text(verbatim: text).textSelection(.enabled).frame(maxWidth: .infinity, alignment: .leading)
            }.frame(maxHeight: 280)
            HStack {
                Button("Copy") { client.copy(text); client.panel = nil }
                if let url = URL(string: text), ["http", "https"].contains(url.scheme?.lowercased() ?? ""),
                   url.host != nil {
                    Link("Open link", destination: url)
                }
                Spacer()
                Button("Done") { client.panel = nil }.keyboardShortcut(.defaultAction)
            }
        }.padding(24).frame(width: 460)
    }
}
