import ServiceManagement
import SwiftUI

enum Filter: Hashable {
    case all, incoming, outgoing, device(String)

    func matches(_ item: Transfer) -> Bool {
        switch self {
        case .all: true
        case .incoming: item.incoming
        case .outgoing: !item.incoming
        case .device(let id): item.deviceId == id
        }
    }
}

extension Device {
    var takesClipboard: Bool { receives.contains("clipboard") || receives.contains("clipboard_image") }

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
    @State private var targeted = false

    private var title: String {
        switch client.filter {
        case .all: localized("All transfers")
        case .incoming: localized("Received")
        case .outgoing: localized("Sent")
        case .device: client.selectedDevice?.name ?? localized("All transfers")
        }
    }

    var body: some View {
        NavigationSplitView {
            sidebar.navigationSplitViewColumnWidth(min: 190, ideal: 224, max: 320)
        } detail: {
            VStack(spacing: 0) {
                if let message = client.startupFailure {
                    ContentUnavailableView {
                        Label("Couldn’t start Selo", systemImage: "exclamationmark.triangle")
                    } description: { Text(message) } actions: {
                        Button("Try again", action: client.start)
                        Button("Login Items…") { SMAppService.openSystemSettingsLoginItems() }
                    }
                } else if !client.ready {
                    ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                } else if client.devices.isEmpty && client.transfers.isEmpty {
                    welcome
                } else {
                    Transfers(client: client)
                }
                Divider()
                HStack {
                    Text(client.status ?? summary).lineLimit(2).foregroundStyle(.secondary)
                    Spacer()
                    Button { NSWorkspace.shared.open(client.downloads) } label: {
                        Label("Downloads", systemImage: "folder")
                    }.buttonStyle(.borderless).disabled(!client.ready)
                }
                .font(.callout).padding(.horizontal, 18).padding(.vertical, 9)
            }
            .overlay {
                if targeted {
                    RoundedRectangle(cornerRadius: 14).strokeBorder(.tint, lineWidth: 3).padding(5)
                        .allowsHitTesting(false)
                }
            }
            .dropDestination(for: URL.self) { urls, _ in
                guard client.ready, !urls.isEmpty, urls.allSatisfy(\.isFileURL) else { return false }
                if let device = client.selectedDevice {
                    guard device.receives.contains("file") else { return false }
                    client.send(urls, to: [device.id])
                }
                else { client.panel = .send(urls) }
                return true
            } isTargeted: { targeted = $0 }
            .navigationTitle(title)
            .toolbar(id: "transfers") {
                ToolbarItem(id: "files") {
                    Button { client.chooseFiles(for: client.targets) } label: {
                        Label("Send files", systemImage: "folder.badge.plus")
                    }.help("Send files or folders").disabled(!client.ready || client.selectedDevice?.receives.contains("file") == false)
                }
                ToolbarItem(id: "text") {
                    Button { client.panel = .send([], "", client.selectedDevice?.id) } label: {
                        Label("Send text", systemImage: "square.and.pencil")
                    }.help("Send text").disabled(!client.ready || client.selectedDevice?.receives.contains("text") == false)
                }
                ToolbarItem(id: "clipboard") {
                    Menu { ClipboardActions(client: client) } label: {
                        Label("Send clipboard", systemImage: "doc.on.clipboard")
                    }.help("Send clipboard").disabled(!client.devices.contains(where: \.takesClipboard))
                }
                ToolbarItem(id: "once", placement: .primaryAction) {
                    Button { client.panel = .once() } label: {
                        Label("One-time transfer", systemImage: "qrcode")
                    }.help("One-time transfer").disabled(!client.ready)
                }
                ToolbarItem(id: "pair", placement: .primaryAction) {
                    Button { client.panel = .pair() } label: {
                        Label("Add device", systemImage: "plus")
                    }.help("Add device").disabled(!client.ready)
                }
            }
        }
        .frame(minWidth: 690, minHeight: 460)
        // A file or link may arrive before the agent is approved. Leave startup recovery accessible.
        .sheet(item: Binding(get: { client.ready ? client.panel : nil }, set: { client.panel = $0 })) { panel in
            panelContent(panel).environment(\.layoutDirection, SeloApp.direction)
        }
    }

    @ViewBuilder
    private func panelContent(_ panel: Panel) -> some View {
        switch panel {
        case .pair(let link, _): LinkPanel(client: client, pairing: true, link: link)
        case .once(let link, let files, let text, _): LinkPanel(client: client, pairing: false, link: link, files: files, text: text)
        case .send(let files, let text, let device, _):
            SendPanel(client: client, files: files, text: text, device: device)
        case .sharing(let device): Sharing(client: client, device: device)
        case .text(let text): TextPanel(client: client, text: text)
        }
    }

    private var summary: String {
        let count = client.transfers.filter { !$0.finished }.count
        if count == 1 { return localized("1 transfer in progress") }
        if count > 1 { return localized("{0} transfers in progress", count) }
        return client.ready ? localized("Ready to receive") : ""
    }

    private var sidebar: some View {
        List(selection: Binding<Filter?>(get: { client.filter }, set: { if let value = $0 { client.filter = value } })) {
            Section("Transfers") {
                Label("All transfers", systemImage: "arrow.up.arrow.down").tag(Filter.all)
                Label("Received", systemImage: "tray.and.arrow.down").tag(Filter.incoming)
                Label("Sent", systemImage: "paperplane").tag(Filter.outgoing)
            }
            Section("Devices") {
                ForEach(client.devices, id: \.id) { device in
                    DeviceRow(client: client, device: device).tag(Filter.device(device.id))
                }
                if client.devices.isEmpty {
                    Button { client.panel = .pair() } label: {
                        Label("Add device", systemImage: "plus")
                    }.buttonStyle(.plain).disabled(!client.ready)
                }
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
                SettingsLink { Label("Settings", systemImage: "gearshape") }
                    .labelStyle(.iconOnly).buttonStyle(.borderless).help("Settings").disabled(!client.ready)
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

struct ClipboardActions: View {
    @ObservedObject var client: Client
    var body: some View {
        let devices = client.devices.filter(\.takesClipboard)
        ForEach(devices, id: \.id) { device in
            Button(device.name) { client.sendClipboard(to: device) }
        }
        if devices.count > 1 {
            Divider()
            Button("All devices") { client.sendClipboard() }
        }
    }
}

struct BatteryLevel: View {
    let battery: Battery

    var body: some View {
        let symbol = battery.charging ? "battery.100percent.bolt"
            : "battery.\((Int(battery.percent) + 12) / 25 * 25)percent"
        HStack(spacing: 3) {
            Image(systemName: symbol)
            Text(verbatim: "\(battery.percent)%")
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(localized(battery.charging ? "Battery {0}%, charging" : "Battery {0}%", battery.percent))
    }
}

struct DeviceRow: View {
    @ObservedObject var client: Client
    let device: Device
    @State private var targeted = false

    var body: some View {
        HStack {
            Label {
                VStack(alignment: .leading, spacing: 2) {
                    Text(device.name).lineLimit(1)
                    HStack(spacing: 4) {
                        Circle().fill(device.connected ? Color.green : Color.secondary).frame(width: 6, height: 6)
                        Text(device.connected ? localized("Connected") : device.lastSeen ?? localized("Offline"))
                        if let battery = device.battery { BatteryLevel(battery: battery) }
                    }.font(.caption).foregroundStyle(.secondary)
                    if !device.versionNote.isEmpty {
                        Text(device.versionNote).font(.caption).foregroundStyle(.secondary)
                    }
                    RingNote(device: device)
                    if let media = device.media { MediaRow(media: media) { client.press($0, on: device) } }
                }
            } icon: { Image(systemName: device.icon) }
            Spacer(minLength: 0)
            Menu { options } label: { Image(systemName: "ellipsis.circle") }
                .menuIndicator(.hidden).menuStyle(.borderlessButton).fixedSize()
                .accessibilityLabel(localized("Options for {0}", device.name))
        }
        .padding(.vertical, 4)
        .background(targeted ? Color.accentColor.opacity(0.18) : Color.clear)
        .contextMenu { options }
        .dropDestination(for: URL.self) { urls, _ in
            guard device.receives.contains("file"), !urls.isEmpty, urls.allSatisfy(\.isFileURL) else { return false }
            client.send(urls, to: [device.id])
            return true
        } isTargeted: { targeted = $0 }
    }

    @ViewBuilder private var options: some View {
        if device.receives.contains("file") { Button("Send files…") { client.chooseFiles(for: [device.id]) } }
        if device.receives.contains("text") { Button("Send text…") { client.panel = .send([], "", device.id) } }
        if device.takesClipboard { Button("Send clipboard") { client.sendClipboard(to: device) } }
        RingButton(client: client, device: device)
        Divider()
        Button("Sharing…") { client.panel = .sharing(device) }
    }
}

struct RingButton: View {
    let client: Client
    let device: Device

    var body: some View {
        let ringing = device.ring?.on == true
        let canRing = device.receives.contains("ring")
        if ringing || canRing {
            Button { client.run { try $0.perform(.ring(device.id, !ringing)) } } label: {
                Label(ringing ? localized("Stop ringing") : localized("Ring"), systemImage: ringing ? "bell.slash" : "bell")
            }
            .disabled(!canRing)
            .help(ringing ? localized("Stop ringing") : localized("Ring to find it"))
        }
    }
}

struct RingNote: View {
    let device: Device

    var body: some View {
        if let ring = device.ring {
            Text(ring.note).font(.caption).foregroundStyle(ring.failed ? Color.red : Color.secondary)
        }
    }
}

struct MediaRow: View {
    let media: Media
    let press: (MediaAction) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(verbatim: [media.title.isEmpty ? media.app : media.title, media.artist]
                .filter { !$0.isEmpty }.joined(separator: " · "))
                .font(.caption).foregroundStyle(.secondary).lineLimit(1)
            HStack(spacing: 10) {
                if media.canPrevious { button(localized("Previous track"), "backward.fill", .previous) }
                if media.canToggle {
                    button(media.playing ? localized("Pause") : localized("Play"), media.playing ? "pause.fill" : "play.fill",
                           media.playing ? .pause : .play)
                }
                if media.canNext { button(localized("Next track"), "forward.fill", .next) }
            }
        }
        .buttonStyle(.borderless).labelStyle(.iconOnly)
    }

    private func button(_ title: String, _ symbol: String, _ action: MediaAction) -> some View {
        Button { press(action) } label: { Label(title, systemImage: symbol) }.help(title)
    }
}

struct Transfers: View {
    @ObservedObject var client: Client
    @State private var search = ""
    @State private var selected: String?

    var body: some View {
        let items = client.transfers.filter { item in
            client.filter.matches(item) && (search.isEmpty || item.title.localizedCaseInsensitiveContains(search)
                || item.deviceName.localizedCaseInsensitiveContains(search)
                || item.names.contains { $0.localizedCaseInsensitiveContains(search) })
        }
        List(selection: $selected) {
            if let device = client.selectedDevice {
                HStack {
                    VStack(alignment: .leading, spacing: 2) {
                        Label(device.connected ? localized("Connected") : localized("Send when available"), systemImage: device.icon)
                        if let lastSeen = device.lastSeen { Text(lastSeen).font(.caption) }
                    }.foregroundStyle(.secondary)
                    Spacer()
                    Button("Sharing…") { client.panel = .sharing(device) }
                    if device.receives.contains("file") {
                        Button("Send files…") { client.chooseFiles(for: [device.id]) }.buttonStyle(.borderedProminent)
                    }
                }.padding(.vertical, 6)
            }
            let active = items.filter { !$0.finished }
            if !active.isEmpty { section(localized("In progress"), items: active) }
            let recent = items.filter(\.finished)
            if !recent.isEmpty { section(localized("Recent"), items: recent) }
        }
        .listStyle(.inset)
        .contextMenu(forSelectionType: String.self) { ids in
            if let item = items.first(where: { ids.contains($0.id) }) {
                if let text = item.text { Button("Copy") { client.copy(text) } }
                if !item.saved.isEmpty { Button("Show in Finder") { item.reveal() } }
                if item.saved.count == 1 { Button("Open") { NSWorkspace.shared.open(URL(fileURLWithPath: item.saved[0])) } }
                if !item.finished { Button("Cancel transfer") { client.run { try $0.perform(.cancel(item.id)) } } }
            }
        } primaryAction: { ids in
            if let item = items.first(where: { ids.contains($0.id) }) {
                if let text = item.text { client.panel = .text(text) }
                else if !item.saved.isEmpty { item.reveal() }
            }
        }
        .overlay {
            if items.isEmpty {
                if search.isEmpty {
                    ContentUnavailableView {
                        Label("No transfers yet", systemImage: "tray")
                    } description: {
                        Text("Drop files here or onto a device in the sidebar.")
                    } actions: {
                        Button("Choose files…") { client.chooseFiles(for: client.targets) }
                        Button("One-time transfer…") { client.panel = .once() }
                    }
                } else { ContentUnavailableView.search(text: search) }
            }
        }
        .searchable(text: $search, placement: .toolbar, prompt: localized("Search transfers"))
        .onChange(of: client.filter) { selected = nil; search = "" }
    }

    private func section(_ title: String, items: [Transfer]) -> some View {
        Section {
            ForEach(items, id: \.id) { item in
                TransferRow(client: client, item: item).tag(item.id)
            }
        } header: {
            HStack {
                Text(title).font(.headline)
                Spacer()
                if client.filter == .all && items.first?.finished == true && search.isEmpty {
                    Button("Clear history") { client.clearFinished() }
                        .buttonStyle(.borderless).help("Clear finished transfers. Files stay in Downloads.")
                }
            }
        }
    }
}

extension Transfer {
    func reveal() {
        NSWorkspace.shared.activateFileViewerSelecting(saved.map { URL(fileURLWithPath: $0) })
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
            localized("{0} of {1} · {2}", size(item.bytesDone), size(item.bytesTotal), item.direct ? localized("Direct") : localized("Relay"))
        case .waiting: localized("Waiting for {0}", item.deviceName)
        case .connecting: localized("Connecting…")
        case .failed: item.error ?? localized("Failed")
        case .done: item.text == nil ? size(item.bytesTotal) : localized("Text")
        case .cancelled: localized("Cancelled")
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
                if let note = item.progressNote {
                    Text(note).font(.callout).monospacedDigit().foregroundStyle(.secondary)
                }
                if item.phase == .active {
                    ProgressView(value: Double(item.bytesDone), total: Double(max(1, item.bytesTotal)))
                }
            }
            Spacer()
            if !item.finished {
                Button { client.run { try $0.perform(.cancel(item.id)) } } label: {
                    Label("Cancel transfer", systemImage: "xmark.circle")
                }.help("Cancel transfer")
            } else if let text = item.text {
                Button { client.panel = .text(text) } label: { Label("View text", systemImage: "eye") }.help("View text")
                Button { client.copy(text); client.flash(localized("Copied")) } label: {
                    Label("Copy text", systemImage: "doc.on.doc")
                }.help("Copy text")
            } else if !item.saved.isEmpty {
                Button {
                    item.reveal()
                } label: { Label("Show in Finder", systemImage: "magnifyingglass") }.help("Show in Finder")
            } else if item.phase == .done {
                Image(systemName: "checkmark.circle.fill").foregroundStyle(.green).help("Sent")
            }
        }
        .labelStyle(.iconOnly).buttonStyle(.borderless).padding(.vertical, 8)
        .help(item.error ?? item.names.joined(separator: "\n"))
    }
}
