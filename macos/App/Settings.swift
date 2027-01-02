import ServiceManagement
import SwiftUI

struct Preferences: View {
    @ObservedObject var client: Client
    @AppStorage("settingsPane") private var pane = 0
    @State private var savingName = false
    @State private var retryName = false
    @State private var savingRelay = false
    @State private var installation: String?
    @State private var name = ""
    @State private var relay = ""
    @State private var leaving = false
    @State private var confirmLeave = false
    @State private var unreachable = false
    @State private var login = SMAppService.mainApp.status == .enabled
    @AppStorage("autoCopy") private var autoCopy = false
    @AppStorage("mute") private var mute = true
    @FocusState private var editing: Field?

    private enum Field { case name, relay }

    var body: some View {
        let general = Form {
            Section {
                TextField("Device name", text: $name)
                    .focused($editing, equals: .name).disabled(savingName)
                Toggle("Open at login", isOn: Binding(get: { login }, set: setLogin))
                if SMAppService.mainApp.status == .requiresApproval {
                    Button("Allow in System Settings…") { SMAppService.openSystemSettingsLoginItems() }
                }
            }
            .disabled(!client.ready)
            #if SELO_CRASH_REPORTS
            CrashSettings()
            #endif
            Section {
                TextField("Relay server", text: $relay, prompt: Text("Default"))
                    .focused($editing, equals: .relay).disabled(savingRelay)
            } footer: {
                Text("Enter an HTTPS address or leave blank to use public relays.")
            }
            .disabled(!client.ready)
            #if !SCREENSHOTS
            LabeledContent("Command line") {
                Button("Install in ~/.local/bin") { installCLI() }
                    .help("Homebrew already installs the selo command.")
            }
            .disabled(!client.ready)
            #endif
            LabeledContent("Save files to") {
                Button { NSWorkspace.shared.open(client.downloads) } label: {
                    Label("Downloads/Selo", systemImage: "folder")
                }
            }
            .disabled(!client.ready)
            if !client.devices.isEmpty {
                Section {
                    LabeledContent(leaving ? localized("Telling your other devices…") : localized("Remove this device from all your devices")) {
                        Button("Leave network", role: .destructive) { confirmLeave = true }.disabled(leaving)
                    }
                }
            }
        }
        .onSubmit { editing = nil }
        .alert("Leave network?", isPresented: $confirmLeave) {
            Button("Cancel", role: .cancel) {}
            Button("Leave", role: .destructive) { leave() }
        } message: {
            Text("All your devices will disconnect from this one, and waiting transfers will be cancelled. Received files stay. You can pair again any time.")
        }
        .alert("None of your devices could be reached", isPresented: $unreachable) {
            Button("Cancel", role: .cancel) {}
            Button("Leave anyway", role: .destructive) { leave(anyway: true) }
        } message: { Text("They will keep listing this device until you remove it on one of them.") }
        .onChange(of: editing) { previous, _ in save(previous) }
        .onDisappear { save(editing) }
        .tabItem { Label("General", systemImage: "gearshape") }.tag(0)

        let continuity = Form {
            Section {
                FeatureToggles(features: $client.features) { client.save($0, device: nil) }
            } footer: {
                Text("To change sharing for one device, use its menu in the sidebar.")
            }
            Section {
                Toggle("Automatically send clipboard", isOn: $autoCopy)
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
        .disabled(!client.ready)
        .tabItem { Label("Continuity", systemImage: "rectangle.connected.to.line.below") }.tag(1)
        #if SPARKLE
        let updates = UpdateSettings(updates: client.updates)
            .disabled(!client.ready)
            .tabItem { Label("Updates", systemImage: "arrow.down.circle") }.tag(2)
        #endif
        TabView(selection: $pane) {
            if SeloApp.reverseControls {
                #if SPARKLE
                updates
                #endif
                continuity
                general
            } else {
                general
                continuity
                #if SPARKLE
                updates
                #endif
            }
        }
        .alert("Command line", isPresented: Binding(get: { installation != nil }, set: { if !$0 { installation = nil } })) {
            Button("OK") {}
        } message: { Text(installation ?? "") }
        .formStyle(.grouped)
        .frame(width: 480, height: 350)
        .onChange(of: client.name) { if editing != .name && !savingName && !retryName { name = client.name } }
        .onChange(of: client.relay) { if editing != .relay { relay = client.relay } }
        .onChange(of: client.ready, initial: true) {
            if !savingName && !retryName { name = client.name }
            relay = client.relay
        }
    }

    private func leave(anyway: Bool = false) {
        leaving = true
        client.run({ try $0.call(.leave(anyway: anyway), as: Bool.self) },
                   then: { leaving = false; unreachable = !$0 }, failed: { leaving = false })
    }

    private func installCLI() {
        let files = FileManager.default
        let dir = files.homeDirectoryForCurrentUser.appending(path: ".local/bin")
        let link = dir.appending(path: "selo")
        let command = Bundle.main.bundleURL.appending(path: "Contents/Helpers/selo")
        do {
            try files.createDirectory(at: dir, withIntermediateDirectories: true)
            if link.resolvingSymlinksInPath() != command.resolvingSymlinksInPath() {
                try files.createSymbolicLink(at: link, withDestinationURL: command)
            }
            installation = localized("Installed ~/.local/bin/selo. Add ~/.local/bin to your PATH if needed.")
        } catch { installation = error.localizedDescription }
    }

    private func save(_ field: Field?) {
        switch field {
        case .name:
            guard !savingName else { return }
            retryName = false
            let value = name.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !value.isEmpty, value != client.name else { name = client.name; return }
            savingName = true
            client.run({ engine in
                try engine.call(.name(value), as: String.self)
            }, then: { client.name = $0; name = $0; savingName = false },
                failed: { savingName = false; retryName = true })
        case .relay:
            let value = relay.trimmingCharacters(in: .whitespacesAndNewlines)
            guard !savingRelay, value != client.relay else { return }
            savingRelay = true
            client.run({ engine in
                try engine.call(.relay(value), as: String.self)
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
    var device: Device?
    var save: (Features) -> Void

    var body: some View {
        Toggle(isOn: toggle(\.clipboard)) { label(localized("Shared clipboard"), "doc.on.clipboard", "clipboard") }
        Toggle(isOn: toggle(\.notifications)) { label(localized("Mirrored notifications"), "bell", "notification") }
        Toggle(isOn: toggle(\.calls)) { label(localized("Call alerts"), "phone", "call") }
        // Nothing that plays here is shared, so one device has nothing to switch.
        if device == nil {
            Toggle(isOn: toggle(\.media)) { label(localized("Media controls"), "playpause", "media") }
        }
    }

    private func label(_ title: String, _ image: String, _ content: String) -> some View {
        Label {
            VStack(alignment: .leading) {
                Text(title)
                if let device,
                   !(content == "clipboard" ? device.takesClipboard : device.receives.contains(content)) {
                    Text(localized("{0} doesn’t accept this right now", device.name)).font(.caption).foregroundStyle(.secondary)
                }
            }
        } icon: { Image(systemName: image) }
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
                    FeatureToggles(features: $features, device: client.devices.first { $0.id == device.id }) { client.save($0, device: device.id) }
                }
                Section {
                    HStack {
                        Button("Allow all") { set(nil, true) }
                        Button("Block all") { set(nil, false) }
                        Spacer()
                        Text(filter.blockNew ? localized("New apps blocked") : localized("New apps allowed")).foregroundStyle(.secondary)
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
                } header: { Text(localized("Notifications from {0}", device.name)) }
            }.formStyle(.grouped)
            HStack {
                Button("Remove device…", role: .destructive) { confirm = true }
                Spacer()
                Button("Done") { client.panel = nil }.keyboardShortcut(.defaultAction)
            }.padding([.horizontal, .bottom], 20)
        }
        .frame(width: 460, height: 460)
        .onAppear { load() }
        .alert(localized("Remove {0}?", device.name), isPresented: $confirm) {
            Button("Cancel", role: .cancel) {}
            Button("Remove", role: .destructive) {
                client.run({ try $0.perform(.unpair(device.id)) }, then: { client.panel = nil })
            }
        } message: { Text("This disconnects the device from your network and cancels its transfers.") }
    }

    private func load() {
        client.run({ try $0.call(.apps(device.id), as: NotificationApps.self) }, then: { filter = $0 })
    }

    private func set(_ id: String?, _ enabled: Bool) {
        client.run({ try $0.perform(.filter(device.id, id, enabled)) }, then: { load() })
    }
}
