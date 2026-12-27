import SwiftUI
import UserNotifications

struct SettingsView: View {
    @ObservedObject var client: Client
    @Environment(\.dismiss) private var dismiss
    @State private var editing = false
    @State private var name = ""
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
                    } footer: {
                        Text("Allow pasting to send copied text when you open Selo. This can include passwords.")
                    }
                }
                Section {
                    Toggle("Keep screen on while waiting", isOn: $keepScreenOn)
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
}

private struct FeatureToggles: View {
    @ObservedObject var client: Client
    let device: Device?
    @State private var choices = Features(clipboard: true, notifications: true, calls: true)

    var body: some View {
        Toggle(isOn: $choices.clipboard) { Label("Shared clipboard", systemImage: "doc.on.clipboard") }
        Toggle(isOn: $choices.notifications) { Label("Notifications", systemImage: "bell") }
        Toggle(isOn: $choices.calls) { Label("Call alerts", systemImage: "phone") }
            .onAppear { choices = device?.share ?? client.state.features }
            .onChange(of: choices) {
                let current = client.state.devices.first { $0.id == device?.id }?.share ?? client.state.features
                if choices != current { client.setFeatures(choices, device: device) }
            }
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
                Text("Choose what to share automatically with \(device.name). You can still send files and text any time.")
            }
        }
        .navigationTitle(device.name).navigationBarTitleDisplayMode(.inline)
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
                    Button(status == .denied ? "Open Settings" : "Allow notifications") {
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
                Label("Tap a device to choose files. You can also choose Selo in the share sheet.", systemImage: "square.and.arrow.up")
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
