import ServiceManagement
import SwiftUI

struct Preferences: View {
    @ObservedObject var client: Client
    @AppStorage("settingsPane") private var pane = 0
    @State private var savingName = false
    @State private var savingRelay = false
    @State private var name = ""
    @State private var relay = ""
    @State private var login = SMAppService.mainApp.status == .enabled
    @AppStorage("autoCopy") private var autoCopy = false
    @AppStorage("mute") private var mute = true
    @FocusState private var editing: Field?

    private enum Field { case name, relay }

    var body: some View {
        TabView(selection: $pane) {
            Form {
                Section {
                    TextField("Device name", text: $name)
                        .focused($editing, equals: .name).disabled(savingName)
                    Toggle("Open at login", isOn: Binding(get: { login }, set: setLogin))
                    if SMAppService.mainApp.status == .requiresApproval {
                        Button("Allow in System Settings…") { SMAppService.openSystemSettingsLoginItems() }
                    }
                }
                Section {
                    TextField("Relay server", text: $relay, prompt: Text("Default"))
                        .focused($editing, equals: .relay).disabled(savingRelay)
                } footer: {
                    Text("Enter an HTTPS address or leave blank to use public relays.")
                }
                LabeledContent("Save files to") {
                    Button { NSWorkspace.shared.open(client.downloads) } label: {
                        Label("Downloads/Selo", systemImage: "folder")
                    }
                }
            }
            .onSubmit { editing = nil }
            .onChange(of: editing) { previous, _ in save(previous) }
            .onDisappear { save(editing) }
            .tabItem { Label("General", systemImage: "gearshape") }.tag(0)

            Form {
                Section {
                    FeatureToggles(features: $client.features) { client.save($0, device: nil) }
                } footer: {
                    Text("To change sharing for one device, use its menu in the sidebar.")
                }
                Section {
                    Toggle("Automatically send copied text", isOn: $autoCopy)
                        .disabled(!client.features.clipboard)
                        .onChange(of: autoCopy) { client.updateClipboard() }
                    Toggle("Mute this Mac during calls", isOn: $mute)
                        .disabled(!client.features.calls)
                        .onChange(of: mute) { client.alerts.checkCalls() }
                    Button("Notification settings…") {
                        if let url = URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension") {
                            NSWorkspace.shared.open(url)
                        }
                    }
                } footer: {
                    Text("Automatic sharing skips Selo links and items marked private.")
                }
            }
            .tabItem { Label("Continuity", systemImage: "rectangle.connected.to.line.below") }.tag(1)
        }
        .formStyle(.grouped)
        .frame(width: 480, height: 350)
        .disabled(!client.ready)
        .onChange(of: client.ready, initial: true) { name = client.name; relay = client.relay }
    }

    private func save(_ field: Field?) {
        switch field {
        case .name:
            guard !savingName else { return }
            let value = name.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !value.isEmpty, value != client.name else { name = client.name; return }
            savingName = true
            client.run({ engine in
                engine.setName(name: value)
                return engine.name()
            }, then: { client.name = $0; name = $0; savingName = false })
        case .relay:
            let value = relay.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !savingRelay, value != client.relay else { return }
            savingRelay = true
            client.run({ engine in
                try engine.setRelayUrl(url: value)
                return engine.relayUrl()
            }, then: { client.relay = $0; relay = $0; savingRelay = false },
                failed: { relay = client.relay; savingRelay = false })
        case nil: break
        }
    }

    private func setLogin(_ enabled: Bool) {
        Task {
            do {
                if enabled { try SMAppService.mainApp.register() }
                else { try await SMAppService.mainApp.unregister() }
            } catch { client.error(error.localizedDescription) }
            login = SMAppService.mainApp.status == .enabled
            if SMAppService.mainApp.status == .requiresApproval { SMAppService.openSystemSettingsLoginItems() }
        }
    }
}

struct FeatureToggles: View {
    @Binding var features: Features
    var save: (Features) -> Void

    var body: some View {
        Toggle(isOn: toggle(\.clipboard)) { Label("Shared clipboard", systemImage: "doc.on.clipboard") }
        Toggle(isOn: toggle(\.notifications)) { Label("Mirrored notifications", systemImage: "bell") }
        Toggle(isOn: toggle(\.calls)) { Label("Call alerts", systemImage: "phone") }
    }

    private func toggle(_ key: WritableKeyPath<Features, Bool>) -> Binding<Bool> {
        Binding(get: { features[keyPath: key] }, set: {
            features[keyPath: key] = $0
            save(features)
        })
    }
}

struct Sharing: View {
    @ObservedObject var client: Client
    let device: Device
    @State private var filter = NotificationApps(blockNew: false, apps: [])
    @State private var features: Features
    @State private var confirm = false
    @State private var query = ""

    init(client: Client, device: Device) {
        self.client = client
        self.device = device
        _features = State(initialValue: device.share)
    }

    var body: some View {
        VStack(spacing: 0) {
            Label(device.name, systemImage: device.icon).font(.title2.bold()).padding(.top, 20)
            Form {
                Section("Sharing") {
                    FeatureToggles(features: $features) { client.save($0, device: device.id) }
                }
                Section {
                    HStack {
                        Button("Allow all") { set(nil, true) }
                        Button("Block all") { set(nil, false) }
                        Spacer()
                        Text(filter.blockNew ? "New apps blocked" : "New apps allowed").foregroundStyle(.secondary)
                    }
                    if filter.apps.isEmpty {
                        Text("Apps appear here when they send a notification.").foregroundStyle(.secondary)
                    } else {
                        if filter.apps.count > 6 { TextField("Search apps", text: $query) }
                        ForEach(filter.apps.filter { query.isEmpty || $0.name.localizedCaseInsensitiveContains(query)
                            || $0.id.localizedCaseInsensitiveContains(query) }, id: \.id) { app in
                            Toggle(app.name, isOn: Binding(get: { app.enabled }, set: { set(app.id, $0) }))
                                .help(app.id)
                        }
                    }
                } header: { Text("Notifications from \(device.name)") }
            }.formStyle(.grouped)
            HStack {
                Button("Remove device…", role: .destructive) { confirm = true }
                Spacer()
                Button("Done") { client.panel = nil }.keyboardShortcut(.defaultAction)
            }.padding([.horizontal, .bottom], 20)
        }
        .frame(width: 460, height: 460)
        .onAppear { load() }
        .alert("Remove \(device.name)?", isPresented: $confirm) {
            Button("Cancel", role: .cancel) {}
            Button("Remove", role: .destructive) {
                client.run({ try $0.unpair(device: device.id) }, then: { client.panel = nil })
            }
        } message: { Text("This disconnects the device from your network and cancels its transfers.") }
    }

    private func load() {
        client.run({ try $0.notificationApps(device: device.id) }, then: { filter = $0 })
    }

    private func set(_ id: String?, _ enabled: Bool) {
        client.run({ try $0.setNotificationApp(device: device.id, app: id, enabled: enabled) }, then: { load() })
    }
}
