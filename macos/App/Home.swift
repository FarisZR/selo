import SwiftUI

enum Filter: String, CaseIterable {
    case all = "All transfers", incoming = "Received", outgoing = "Sent"

    var icon: String {
        switch self {
        case .all: "arrow.up.arrow.down"
        case .incoming: "tray.and.arrow.down"
        case .outgoing: "paperplane"
        }
    }

    func matches(_ item: Transfer) -> Bool {
        self == .all || item.incoming == (self == .incoming)
    }
}

extension Device {
    var icon: String {
        switch kind {
        case .phone: "iphone"
        case .tablet: "ipad"
        case .laptop: "laptopcomputer"
        case .desktop: "desktopcomputer"
        }
    }
}

struct Home: View {
    @ObservedObject var client: Client

    var body: some View {
        NavigationSplitView {
            sidebar
                .navigationSplitViewColumnWidth(min: 200, ideal: 230, max: 300)
        } detail: {
            VStack(spacing: 0) {
                if let message = client.startupFailure {
                    ContentUnavailableView {
                        Label("Couldn’t start Selo", systemImage: "exclamationmark.triangle")
                    } description: { Text(message) } actions: { Button("Try again", action: client.start) }
                } else if !client.ready {
                    ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if client.devices.isEmpty && client.transfers.isEmpty {
                    welcome
                } else {
                    Transfers(client: client)
                }
                Divider()
                HStack {
                    Text(client.status ?? summary).lineLimit(2)
                    Spacer()
                    Button { NSWorkspace.shared.open(client.downloads) } label: {
                        Label("Downloads", systemImage: "folder")
                    }.buttonStyle(.link).disabled(!client.ready)
                }
                .foregroundStyle(.secondary).font(.callout).padding(.horizontal, 22).padding(.vertical, 11)
            }
            .navigationTitle(client.filter.rawValue)
            .toolbar {
                Button { client.panel = .once() } label: {
                    Label("One-time transfer", systemImage: "qrcode")
                }.help("One-time transfer").disabled(!client.ready)
                Button { client.panel = .pair() } label: {
                    Label("Add device", systemImage: "plus")
                }.help("Add device").disabled(!client.ready)
            }
        }
        .frame(minWidth: 740, minHeight: 500)
        .sheet(item: $client.panel) { panel in
            if client.ready {
                switch panel {
                case .pair(let link): LinkPanel(client: client, pairing: true, link: link)
                case .once(let link, let files, let text): LinkPanel(client: client, pairing: false, link: link, files: files, text: text)
                case .send(let files, let text, let device):
                    SendPanel(client: client, files: files, text: text, device: device)
                case .settings: Preferences(client: client)
                case .sharing(let device): Sharing(client: client, device: device)
                case .text(let text): TextPanel(client: client, text: text)
                }
            } else {
                ProgressView().padding(40)
            }
        }
    }

    private var summary: String {
        let count = client.transfers.filter { !$0.finished }.count
        if count == 1 { return "1 transfer in progress" }
        if count > 1 { return "\(count) transfers in progress" }
        return client.ready ? "Ready to receive" : ""
    }

    private var sidebar: some View {
        List {
            Section("Transfers") {
                ForEach(Filter.allCases, id: \.self) { option in
                    Button { client.filter = option } label: {
                        Label(option.rawValue, systemImage: option.icon)
                            .frame(maxWidth: .infinity, alignment: .leading)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .listRowBackground(client.filter == option ? Color.accentColor.opacity(0.18) : Color.clear)
                }
            }
            Section("Devices") {
                ForEach(client.devices, id: \.id) { device in
                    DeviceRow(client: client, device: device)
                }
                Button { client.panel = .pair() } label: {
                    Label("Add device", systemImage: "plus.circle").foregroundStyle(.tint)
                }.buttonStyle(.plain).disabled(!client.ready)
            }
        }
        .listStyle(.sidebar)
        .safeAreaInset(edge: .bottom) {
            HStack(spacing: 10) {
                Image(systemName: "laptopcomputer").font(.title2)
                VStack(alignment: .leading, spacing: 2) {
                    Text(client.name).fontWeight(.medium).lineLimit(1)
                    Text("This Mac").foregroundStyle(.secondary).font(.caption)
                }
                Spacer()
                Button { client.panel = .settings } label: {
                    Image(systemName: "gearshape").font(.title3)
                }.buttonStyle(.borderless).help("Settings").disabled(!client.ready)
            }.padding(16)
        }
    }

    private var welcome: some View {
        VStack(spacing: 14) {
            Image(nsImage: NSApp.applicationIconImage).resizable().frame(width: 110, height: 110)
            Text("Connect your devices").font(.largeTitle.bold())
            Text("Pair once to send files, share your clipboard and see phone alerts on this Mac.")
                .font(.title3).foregroundStyle(.secondary).multilineTextAlignment(.center).frame(maxWidth: 350)
            Button("Add device") { client.panel = .pair() }
                .buttonStyle(.borderedProminent).controlSize(.large).padding(.top, 8)
            Button("One-time transfer") { client.panel = .once() }.buttonStyle(.link)
        }.frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct DeviceRow: View {
    @ObservedObject var client: Client
    let device: Device
    @State private var targeted = false

    var body: some View {
        HStack {
            Button { client.chooseFiles(for: [device.id]) } label: {
                HStack(spacing: 10) {
                    Image(systemName: device.icon).font(.title2).frame(width: 24).foregroundStyle(.tint)
                    VStack(alignment: .leading, spacing: 3) {
                        Text(device.name).lineLimit(1)
                        HStack(spacing: 4) {
                            Circle().fill(device.connected ? Color.green : Color.secondary).frame(width: 6, height: 6)
                            Text(device.connected ? "Connected" : "Offline")
                        }.font(.caption).foregroundStyle(.secondary)
                    }
                    Spacer(minLength: 0)
                }.contentShape(Rectangle())
            }
            .buttonStyle(.plain).help("Send files to \(device.name)")
            Menu { options } label: { Image(systemName: "ellipsis.circle") }
                .menuIndicator(.hidden).menuStyle(.borderlessButton).fixedSize()
                .accessibilityLabel("Options for \(device.name)")
        }
        .padding(.vertical, 5)
        .background(targeted ? Color.accentColor.opacity(0.18) : Color.clear)
        .contextMenu { options }
        .dropDestination(for: URL.self) { urls, _ in
            guard !urls.isEmpty, urls.allSatisfy(\.isFileURL) else { return false }
            client.send(urls, to: [device.id])
            return true
        } isTargeted: { targeted = $0 }
    }

    @ViewBuilder private var options: some View {
        Button("Send files…") { client.chooseFiles(for: [device.id]) }
        Button("Send text…") { client.panel = .send([], "", device.id) }
        Button("Send clipboard") { client.sendClipboard(to: [device.id]) }
        Divider()
        Button("Sharing…") { client.panel = .sharing(device) }
    }
}

struct Transfers: View {
    @ObservedObject var client: Client
    @State private var targeted = false

    var body: some View {
        let items = client.transfers.filter(client.filter.matches)
        ScrollView {
            VStack(alignment: .leading, spacing: 22) {
                if !client.devices.isEmpty {
                    dropArea
                }
                let active = items.filter { !$0.finished }
                if !active.isEmpty { section("In progress", items: active) }
                let recent = items.filter(\.finished)
                if !recent.isEmpty { section("Recent", items: recent, clear: true) }
                if items.isEmpty {
                    ContentUnavailableView("No transfers yet", systemImage: "tray",
                        description: Text("Select a device to send files or drop them on its name."))
                        .frame(maxWidth: .infinity).padding(.top, 36)
                }
            }.padding(24)
        }
        .dropDestination(for: URL.self) { urls, _ in
            guard !urls.isEmpty, urls.allSatisfy(\.isFileURL) else { return false }
            client.panel = .send(urls)
            return true
        } isTargeted: { targeted = $0 }
    }

    private var dropArea: some View {
        VStack(spacing: 12) {
            Image(systemName: "folder.badge.plus").symbolRenderingMode(.hierarchical)
                .font(.system(size: 38)).foregroundStyle(.tint)
            Text("Drop files or folders here").font(.title3.weight(.medium))
            HStack(spacing: 10) {
                Button("Choose files…") { client.chooseFiles() }.buttonStyle(.borderedProminent)
                Button("Send text…") { client.panel = .send([]) }
                Menu {
                    ForEach(client.devices, id: \.id) { device in
                        Button(device.name) { client.sendClipboard(to: [device.id]) }
                    }
                    if client.devices.count > 1 {
                        Divider()
                        Button("All devices") { client.sendClipboard(to: client.devices.map(\.id)) }
                    }
                } label: { Label("Clipboard", systemImage: "doc.on.clipboard") }.fixedSize()
            }
        }
        .padding(.vertical, 20).frame(maxWidth: .infinity)
        .background(Color.accentColor.opacity(targeted ? 0.15 : 0.045), in: .rect(cornerRadius: 14))
        .overlay(RoundedRectangle(cornerRadius: 14)
            .strokeBorder(Color.accentColor.opacity(targeted ? 1 : 0.45), style: StrokeStyle(lineWidth: 1.3, dash: [5, 4])))
    }

    private func section(_ title: String, items: [Transfer], clear: Bool = false) -> some View {
        VStack(spacing: 0) {
            HStack {
                Text(title).font(.title3.bold())
                Spacer()
                if clear {
                    Button("Clear history") {
                        client.run({ engine in
                            engine.clearFinished()
                            return engine.transfers()
                        }, then: { client.transfers = $0.reversed() })
                    }.buttonStyle(.link).help("Clear all finished transfers. Files stay in Downloads.")
                }
            }.padding(.bottom, 6)
            ForEach(items, id: \.id) { item in
                if item.id != items.first?.id { Divider().padding(.leading, 48) }
                TransferRow(client: client, item: item)
            }
        }
    }
}

struct TransferRow: View {
    @ObservedObject var client: Client
    let item: Transfer

    private var symbol: (String, Color) {
        if item.text != nil { return ("text.alignleft", .indigo) }
        if item.fileCount > 1 { return ("folder.fill", .blue) }
        switch (item.title as NSString).pathExtension.lowercased() {
        case "png", "jpg", "jpeg", "heic", "webp": return ("photo.fill", .teal)
        case "mov", "mp4", "mkv": return ("film.fill", .purple)
        case "pdf": return ("doc.richtext.fill", .red)
        case "zip", "gz": return ("doc.zipper", .orange)
        default: return ("doc.fill", .blue)
        }
    }

    private func size(_ bytes: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: bytes), countStyle: .file)
    }

    private var status: String {
        switch item.phase {
        case .active:
            "\(size(item.bytesDone)) of \(size(item.bytesTotal)) · \(item.direct ? "Direct" : "Relay")"
        case .waiting: "Waiting for \(item.deviceName)"
        case .connecting: "Connecting…"
        case .failed: item.error ?? "Failed"
        case .done: item.text == nil ? size(item.bytesTotal) : "Text"
        case .cancelled: "Cancelled"
        }
    }

    var body: some View {
        HStack(spacing: 12) {
            Image(systemName: symbol.0).font(.title2).foregroundStyle(symbol.1)
                .frame(width: 36, height: 38).background(symbol.1.opacity(0.1), in: .rect(cornerRadius: 9))
            VStack(alignment: .leading, spacing: 5) {
                Text(verbatim: item.title).fontWeight(.medium).lineLimit(1).truncationMode(.middle)
                HStack(spacing: 5) {
                    Image(systemName: item.incoming ? "arrow.down.left" : "arrow.up.right")
                    Text(item.deviceName)
                    Text("·")
                    Text(status).foregroundStyle(item.phase == .failed ? Color.red : Color.secondary)
                }.font(.callout).foregroundStyle(.secondary).lineLimit(item.phase == .failed ? 3 : 1)
                if item.phase == .active {
                    ProgressView(value: Double(item.bytesDone), total: Double(max(1, item.bytesTotal)))
                }
            }
            Spacer()
            if !item.finished {
                Button { client.run { $0.cancel(transfer: item.id) } } label: {
                    Image(systemName: "xmark.circle")
                }.help("Cancel transfer")
            } else if let text = item.text {
                Button { client.panel = .text(text) } label: { Image(systemName: "eye") }.help("View text")
                Button { client.copy(text); client.flash("Copied") } label: {
                    Image(systemName: "doc.on.doc")
                }.help("Copy text")
            } else if !item.saved.isEmpty {
                Button {
                    NSWorkspace.shared.activateFileViewerSelecting(item.saved.map { URL(fileURLWithPath: $0) })
                } label: { Image(systemName: "magnifyingglass") }.help("Show in Finder")
            } else if item.phase == .done {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).help("Sent")
            }
        }
        .buttonStyle(.borderless).padding(.vertical, 12)
        .help(item.error ?? item.names.joined(separator: "\n"))
        .contextMenu {
            if let text = item.text { Button("Copy") { client.copy(text) } }
            if item.saved.count == 1 {
                Button("Open") { NSWorkspace.shared.open(URL(fileURLWithPath: item.saved[0])) }
            }
        }
    }
}
