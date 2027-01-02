import SwiftUI
import UserNotifications

struct SettingsView: View {
    @ObservedObject var client: Client
    @Environment(\.dismiss) private var dismiss
    @State private var editing = false
    @State private var name = ""
    @State private var editingRelay = false
    @State private var relay = ""
    @State private var leaving = false
    @State private var confirmLeave = false
    @State private var unreachable = false
    @AppStorage("automaticClipboard") private var automatic = false
    @AppStorage("keepScreenOn") private var keepScreenOn = false

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    Button { name = client.state.name; editing = true } label: {
                        LabeledContent {
                            Text(client.state.name)
                        } label: {
                            Label("Device name", systemImage: "iphone")
                        }
                    }
                    .foregroundStyle(.primary)
                    NavigationLink { GuideView(client: client) } label: {
                        Label("Setup guide", systemImage: "checklist")
                    }
                }
                Section {
                    FeatureToggles(client: client, device: nil)
                } header: { Text("Continuity") } footer: {
                    Text("Receive notifications and call alerts from paired devices. Selo can also share call activity while it’s running.")
                }
                if client.state.features.clipboard {
                    Section {
                        Toggle("Send clipboard on open", isOn: $automatic)
                            .onChange(of: automatic) { if !automatic { client.cancelAutomaticImage() } }
                    } footer: {
                        Text("Allow pasting to send what you copied when you open Selo. This can include passwords.")
                    }
                }
                Section {
                    Toggle("Keep screen on while waiting", isOn: $keepScreenOn)
                    Button {
                        relay = client.state.relay
                        editingRelay = true
                    } label: {
                        LabeledContent("Relay server", value: client.state.relay.isEmpty ? localized("Public relays") : client.state.relay)
                            .lineLimit(1)
                    }
                    .foregroundStyle(.primary)
                } footer: {
                    Text("Keep Selo open to receive files. The screen already stays on during transfers and pairing.")
                }
                if !client.state.devices.isEmpty {
                    Section("Sharing by device") {
                        ForEach(client.state.devices, id: \.id) { device in
                            NavigationLink { SharingView(client: client, device: device, pushed: true) } label: {
                                Label(device.name, systemImage: Destination(device).symbol)
                            }
                        }
                    }
                }
                if !client.state.devices.isEmpty {
                    Section {
                        Button("Leave network", role: .destructive) { confirmLeave = true }.disabled(leaving)
                    } footer: {
                        Text(leaving ? localized("Telling your other devices…") : localized("Remove this device from all your devices"))
                    }
                }
                #if SELO_CRASH_REPORTS
                CrashSettings()
                #endif
                Section {
                    NavigationLink("Open-source licences") {
                        List {
                            LabeledContent("Selo", value: "MIT")
                            LabeledContent("iroh", value: "Apache-2.0 / MIT")
                            LabeledContent("UniFFI", value: "MPL-2.0")
                            Link("Source code", destination: URL(string: "https://github.com/FarisZR/selo")!)
                        }.navigationTitle("Open-source licences").navigationBarTitleDisplayMode(.inline)
                    }
                } footer: {
                    Text("Selo \(Bundle.main.object(forInfoDictionaryKey: "CFBundleShortVersionString") as? String ?? "")")
                }
            }
            .navigationTitle("Settings")
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .interactiveDismissDisabled(leaving)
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
            .alert("Relay server", isPresented: $editingRelay) {
                TextField("https://relay.example.org", text: $relay)
                    .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                Button("Save") {
                    let url = relay.trimmingCharacters(in: .whitespacesAndNewlines)
                    client.perform { try $0.setRelayUrl(url: url) }
                }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Selo connects directly when possible. Enter an iroh relay address or leave it blank to use public relays.")
            }
            .alert("Device name", isPresented: $editing) {
                TextField("Name", text: $name)
                Button("Save") {
                    let updated = name
                    client.perform { $0.setName(name: updated) }
                }.disabled(name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                Button("Cancel", role: .cancel) {}
            }
        }
    }

    private func leave(anyway: Bool = false) {
        leaving = true
        client.leave(anyway: anyway) { left in
            leaving = false
            unreachable = left == false
        }
    }
}

private struct FeatureToggles: View {
    @ObservedObject var client: Client
    let device: Device?
    @State private var choices = Features(clipboard: true, notifications: true, calls: true, media: true)

    var body: some View {
        Toggle(isOn: $choices.clipboard) { label(localized("Shared clipboard"), "doc.on.clipboard", "clipboard") }
        Toggle(isOn: $choices.notifications) { label(localized("Notifications"), "bell", "notification") }
        // Nothing that plays here is shared, so one device has nothing to switch.
        if device == nil {
            Toggle(isOn: $choices.media) { label(localized("Media controls"), "playpause", "media") }
        }
        Toggle(isOn: $choices.calls) { label(localized("Call alerts"), "phone", "call") }
            .onAppear { choices = device?.share ?? client.state.features }
            .onChange(of: choices) {
                let current = client.state.devices.first { $0.id == device?.id }?.share ?? client.state.features
                if choices != current { client.setFeatures(choices, device: device) }
            }
    }

    private func label(_ title: String, _ image: String, _ content: String) -> some View {
        Label {
            VStack(alignment: .leading) {
                Text(title)
                if let device = client.state.devices.first(where: { $0.id == device?.id }),
                   !(content == "clipboard" ? device.takesClipboard : device.receives.contains(content)) {
                    Text(localized("{0} doesn’t accept this right now", device.name))
                        .font(.footnote).foregroundStyle(.secondary)
                }
            }
        } icon: { Image(systemName: image) }
    }
}

struct SharingView: View {
    @ObservedObject var client: Client
    let device: Device
    var pushed = false
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        if pushed { options }
        else {
            NavigationStack {
                options.toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            }.presentationDetents([.medium, .large])
        }
    }

    private var options: some View {
        Form {
            Section {
                FeatureToggles(client: client, device: device)
            } footer: {
                Text(localized("Choose what to share automatically with {0}. You can still send files and text any time.", device.name))
            }
            NavigationLink("Notification apps") { NotificationAppsView(client: client, device: device) }
        }
        .navigationTitle(device.name).navigationBarTitleDisplayMode(.inline)
    }
}

private struct NotificationAppsView: View {
    @ObservedObject var client: Client
    let device: Device
    @State private var query = ""

    var body: some View {
        let filter = client.incomingApps[device.id] ?? IncomingApps()
        let apps = filter.names.filter { id, name in
            query.isEmpty || name.localizedCaseInsensitiveContains(query) || id.localizedCaseInsensitiveContains(query)
        }.sorted { $0.value.localizedStandardCompare($1.value) == .orderedAscending }
        List {
            Section {
                Button("Allow all") { set(nil, true) }
                Button("Block all") { set(nil, false) }
            } footer: {
                Text(filter.allowNew ? localized("New apps are allowed.") : localized("New apps are blocked."))
            }
            Section(localized("From {0}", device.name)) {
                if apps.isEmpty {
                    Text(query.isEmpty ? localized("Apps appear here when they send a notification.") : localized("No matching apps."))
                        .foregroundStyle(.secondary)
                }
                ForEach(apps, id: \.key) { id, name in
                    Toggle(isOn: Binding(get: { filter.allows(id) }, set: { set(id, $0) })) {
                        Text(name)
                        if name != id { Text(id).font(.caption).foregroundStyle(.secondary) }
                    }
                }
            }
        }
        .searchable(text: $query, prompt: localized("Search apps"))
        .navigationTitle("Notification apps")
        .navigationBarTitleDisplayMode(.inline)
    }

    private func set(_ id: String?, _ allowed: Bool) {
        client.incomingApps[device.id, default: IncomingApps()].set(id, allowed: allowed)
    }
}

struct GuideView: View {
    @ObservedObject var client: Client
    @Environment(\.dismiss) private var dismiss
    @Environment(\.scenePhase) private var phase
    @Environment(\.openURL) private var openURL
    @AppStorage("guideSeen") private var seen = false
    @State private var status: UNAuthorizationStatus = .notDetermined

    var body: some View {
        if client.sheet?.id == "setup" {
            NavigationStack {
                guide.toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            }.onDisappear { seen = true }
        } else { guide }
    }

    private var guide: some View {
        List {
            Section {
                Label("See received files, mirrored notifications and call alerts.", systemImage: "bell.badge")
                if status == .authorized {
                    Label("Notifications allowed", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
                } else {
                    Button(status == .denied ? localized("Open Settings") : localized("Allow notifications")) {
                        if status == .denied { openURL(URL(string: UIApplication.openSettingsURLString)!); return }
                        Task {
                            do {
                                _ = try await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])
                                await check()
                            } catch { client.report(error) }
                        }
                    }
                }
            }
            Section("Sending") {
                if Storage.privateStorage {
                    Label("Tap a device to send files.", systemImage: "doc")
                } else {
                    Label("Tap a device to choose files. You can also choose Selo in the share sheet.", systemImage: "square.and.arrow.up")
                }
                Label("For quick access, add Send clipboard to Control Center using a Shortcut.", systemImage: "doc.on.clipboard")
            }
            Section("Receiving") {
                Label("Open Selo to receive. Turn on Keep screen on while waiting in Settings if you’re expecting files.", systemImage: "iphone")
                Label("iOS may pause transfers in the background. They resume when you return.", systemImage: "arrow.triangle.2.circlepath")
                Label("Find received files in the Selo folder in Files.", systemImage: "folder")
            }
        }
        .navigationTitle("Setup guide")
        .task(id: phase) { await check() }
    }

    private func check() async { status = await UNUserNotificationCenter.current().notificationSettings().authorizationStatus }
}
