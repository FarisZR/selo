import QuickLook
import SwiftUI
import UniformTypeIdentifiers

extension Device {
    var takesClipboard: Bool { receives.contains("clipboard") || receives.contains("clipboard_image") }
}

struct HomeView: View {
    @ObservedObject var client: Client
    @Environment(\.openURL) private var openURL
    @State private var showingFiles = false
    @State private var fileTargets: [Device] = []
    @State private var previewFile: URL?

    private var devices: [Device] { client.state.devices }
    private var transfers: [Transfer] { client.state.transfers }

    var body: some View {
        NavigationStack {
            Group {
                if !client.ready {
                    if let error = client.error {
                        ContentUnavailableView {
                            Label("Couldn’t start Selo", systemImage: "exclamationmark.triangle")
                        } description: { Text(error) } actions: {
                            Button("Try again") { client.activate() }
                        }
                    } else { ProgressView("Starting Selo") }
                } else if devices.isEmpty && transfers.isEmpty {
                    welcome
                } else {
                    dashboard
                }
            }
            .navigationTitle("Selo")
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("One-time transfer", systemImage: "qrcode") { client.sheet = .oneTime(nil) }
                        .disabled(!client.ready)
                }
                ToolbarItem(placement: .topBarTrailing) {
                    Button("Settings", systemImage: "gearshape") { client.sheet = .settings }
                        .disabled(!client.ready)
                }
            }
            .safeAreaInset(edge: .bottom) {
                VStack(spacing: 12) {
                    if let notice = client.notice {
                        Text(notice).font(.callout.weight(.medium))
                            .padding(.horizontal, 20).padding(.vertical, 12)
                            .glassEffect().transition(.move(edge: .bottom).combined(with: .opacity))
                    }
                    if client.ready && (!devices.isEmpty || !transfers.isEmpty) { actions }
                }
                .padding(.bottom, 8)
            }
        }
        .sheet(item: $client.sheet) { sheet in
            Group {
                switch sheet {
                case .pairing: PairView(client: client)
                case .oneTime(let link): OneTimeView(client: client, link: link)
                case .photos(let targets): PhotoPicker { client.sendPhotos($0, to: targets) }.ignoresSafeArea()
                case .settings: SettingsView(client: client)
                case .setup: GuideView(client: client)
                case .sharing(let device): SharingView(client: client, device: device)
                case .text(let targets): TextComposer(client: client, targets: targets)
                case .detail(let item): TransferDetail(client: client, item: item)
                }
            }
            .seloErrors(client, presented: true)
        }
        .seloErrors(client, presented: false)
        .alert("Pair with this device?", isPresented: Binding(get: { client.invitation != nil },
                set: { if !$0 { client.invitation = nil } }), presenting: client.invitation) { link in
            Button("Pair") { client.pair(link) }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("Only pair with your own devices. They join your network and can send files without asking.") }
        .alert(localized("Remove {0}?", client.remove?.name ?? localized("device")), isPresented: Binding(
            get: { client.remove != nil }, set: { if !$0 { client.remove = nil } }),
            presenting: client.remove) { device in
            Button("Remove", role: .destructive) { client.perform { try $0.unpair(device: device.id) } }
            Button("Cancel", role: .cancel) {}
        } message: { _ in Text("This disconnects it from all your devices.") }
        .onChange(of: client.picker) {
            if !client.picker.isEmpty {
                fileTargets = client.picker
                client.picker = []
                showingFiles = true
            }
        }
        .fileImporter(isPresented: $showingFiles, allowedContentTypes: [.item], allowsMultipleSelection: true) { result in
            do { client.sendFiles(try result.get(), to: fileTargets) }
            catch { client.report(error) }
        }
        .quickLookPreview($previewFile)
    }

    private var welcome: some View {
        ContentUnavailableView {
            Image(systemName: "laptopcomputer.and.iphone")
                .font(.system(size: 60, weight: .medium))
                .foregroundStyle(.blue.gradient)
                .padding(.bottom, 10)
            Text("Connect your devices")
        } description: {
            Text("Pair once to send files, links and your clipboard between your devices.")
        } actions: {
            addButton.controlSize(.large)
            Button("One-time transfer") { client.sheet = .oneTime(nil) }
        }
    }

    private var addButton: some View {
        Button { client.sheet = .pairing } label: {
            Label("Add device", systemImage: "plus").fontWeight(.semibold)
        }
        .buttonStyle(.glassProminent)
        .accessibilityIdentifier("add")
    }

    private var actions: some View {
        GlassEffectContainer(spacing: 12) {
            HStack(spacing: 12) {
                if devices.contains(where: \.takesClipboard) {
                    Button { client.sendClipboard() } label: {
                        Label("Clipboard", systemImage: "doc.on.clipboard").fontWeight(.medium)
                    }
                    .buttonStyle(.glass)
                    .disabled(client.sendingClipboard)
                    .accessibilityLabel("Send clipboard to all devices")
                }
                addButton
            }
            .controlSize(.large)
        }
        .padding(.horizontal)
    }

    private var dashboard: some View {
        List {
            if client.state.pendingShare {
                Section {
                    Label("Choose a device for your shared items", systemImage: "square.and.arrow.up")
                    Button("Discard shared items", role: .destructive) { client.discardPending() }
                }
            }
            if !devices.isEmpty {
                Section {
                    ForEach(devices, id: \.id) { device in
                        destination([device])
                        if let media = device.media {
                            MediaRow(media: media) { action in
                                client.perform { try $0.controlMedia(device: device.id, action: action) }
                            }
                            .listRowSeparator(.hidden, edges: .top)
                        }
                    }
                    if devices.count > 1 { destination(devices) }
                } header: {
                    Text("Devices")
                } footer: {
                    if client.importing { ProgressView("Preparing files") }
                    else if transfers.isEmpty && !client.state.pendingShare && devices.contains(where: { $0.receives.contains("file") }) {
                        Text("Tap a device to send files.")
                    }
                }
                .disabled(client.importing)
            }
            if !transfers.isEmpty {
                Section {
                    ForEach(transfers, id: \.id) { item in
                        TransferRow(item: item, open: { open(item) }) {
                            client.perform { $0.cancel(transfer: item.id) }
                        }
                    }
                } header: {
                    HStack {
                        Text("Recent")
                        Spacer()
                        if transfers.contains(where: \.finished) {
                            Button("Clear") { client.clear() }.font(.subheadline)
                        }
                    }
                }
            }
        }
        .refreshable { try? await client.session.run { $0.sync(); $0.probe() } }
    }

    private func destination(_ targets: [Device]) -> some View {
        let one = targets.count == 1 ? targets.first : nil
        let name = one?.name ?? localized("All devices")
        let files = targets.filter { $0.receives.contains("file") }
        let texts = targets.filter { $0.receives.contains("text") }
        let primary = client.state.pendingShare
            ? targets.filter { !client.state.pendingContent.isDisjoint(with: $0.receives) }
            : files
        return HStack {
            Button { client.pick(primary) } label: {
                HStack(spacing: 14) {
                    Image(systemName: one.map { Destination($0).symbol } ?? "laptopcomputer.and.iphone")
                        .font(.system(size: 23, weight: .medium))
                        .foregroundStyle(.white)
                        .frame(width: 48, height: 48)
                        .background((one == nil ? Color.indigo : Color.blue).gradient, in: .rect(cornerRadius: 14))
                    VStack(alignment: .leading, spacing: 4) {
                        Text(name).font(.headline).foregroundStyle(.primary)
                        HStack(spacing: 5) {
                            if let one {
                                Circle().fill(one.connected ? Color.green : Color.secondary).frame(width: 7, height: 7)
                                Text(one.connected ? localized("Connected") : one.lastSeen ?? localized("Offline"))
                                if let battery = one.battery { BatteryLevel(battery: battery) }
                            } else { Text(localized("{0} devices", targets.count)) }
                        }
                        .font(.subheadline).foregroundStyle(.secondary)
                        if let one, !one.versionNote.isEmpty {
                            Text(one.versionNote).font(.footnote).foregroundStyle(.secondary)
                        }
                        if let ring = one?.ring {
                            Text(ring.note).font(.footnote).foregroundStyle(ring.failed ? Color.red : Color.secondary)
                        }
                    }
                    Spacer(minLength: 0)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(primary.isEmpty)
            .accessibilityHint("Choose files to send")
            Menu {
                if !files.isEmpty {
                    Button("Send files", systemImage: "folder") { client.picker = files }
                    Button("Send photos or videos", systemImage: "photo.on.rectangle") { client.sheet = .photos(files) }
                }
                if !texts.isEmpty {
                    Button("Send text", systemImage: "text.bubble") { client.sheet = .text(texts) }
                }
                if targets.contains(where: \.takesClipboard) {
                    Button("Send clipboard", systemImage: "doc.on.clipboard") { client.sendClipboard(to: one) }
                        .disabled(client.sendingClipboard)
                }
                if let one {
                    let ringing = one.ring?.on == true
                    if one.receives.contains("ring") {
                        Button(ringing ? localized("Stop ringing") : localized("Ring"), systemImage: ringing ? "bell.slash" : "bell") {
                            client.perform { try $0.ring(device: one.id, on: !ringing) }
                        }
                    }
                    Divider()
                    Button("Sharing", systemImage: "slider.horizontal.3") { client.sheet = .sharing(one) }
                    Button("Remove", systemImage: "trash", role: .destructive) { client.remove = one }
                }
            } label: {
                Image(systemName: "ellipsis.circle").font(.title2).frame(width: 44, height: 44)
                    .foregroundStyle(.secondary)
            }
            .accessibilityLabel(localized("Options for {0}", name))
        }
        .padding(.vertical, 5)
    }

    private func open(_ item: Transfer) {
        if item.phase == .done && item.incoming {
            if let url = item.webURL { openURL(url); return }
            if let text = item.text { client.copy(text); client.message(localized("Copied")); return }
            if item.saved.count == 1, let path = item.saved.first, FileManager.default.fileExists(atPath: path) {
                let url = URL(fileURLWithPath: path)
                if QLPreviewController.canPreview(url as NSURL) { previewFile = url; return }
            }
        }
        client.sheet = .detail(item)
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

struct MediaRow: View {
    let media: Media
    let press: (MediaAction) -> Void

    var body: some View {
        HStack(spacing: 4) {
            Text(verbatim: [media.title.isEmpty ? media.app : media.title, media.artist]
                .filter { !$0.isEmpty }.joined(separator: " · "))
                .font(.subheadline).foregroundStyle(.secondary).lineLimit(1)
            Spacer(minLength: 0)
            if media.canPrevious { button(localized("Previous track"), "backward.fill", .previous) }
            if media.canToggle {
                button(media.playing ? localized("Pause") : localized("Play"), media.playing ? "pause.fill" : "play.fill",
                       media.playing ? .pause : .play)
            }
            if media.canNext { button(localized("Next track"), "forward.fill", .next) }
        }
        .buttonStyle(.borderless).labelStyle(.iconOnly)
    }

    private func button(_ title: String, _ symbol: String, _ action: MediaAction) -> some View {
        Button { press(action) } label: { Label(title, systemImage: symbol).frame(width: 44, height: 44) }
    }
}

extension View {
    func seloErrors(_ client: Client, presented: Bool) -> some View {
        alert("Selo", isPresented: Binding(
            get: { client.ready && client.error != nil && (client.sheet != nil) == presented },
            set: { if !$0 { client.error = nil } }
        )) { Button("OK", role: .cancel) {} } message: { Text(client.error ?? "") }
    }
}
