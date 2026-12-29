import SwiftUI

@main
struct SeloApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings

    // The app language can differ from the Mac's language and region.
    static let direction: LayoutDirection = {
        let language = Locale.Language(identifier: Bundle.main.preferredLocalizations.first ?? "en")
        return language.characterDirection == .rightToLeft ? .rightToLeft : .leftToRight
    }()

    // AppKit lays out tab bars and segmented controls using the Mac’s direction.
    static var reverseControls: Bool {
        (direction == .rightToLeft) != (NSApp.userInterfaceLayoutDirection == .rightToLeft)
    }

    var body: some Scene {
        Window("Selo", id: "main") {
            Home(client: delegate.client)
                .environment(\.layoutDirection, Self.direction)
                .onAppear {
                    delegate.client.showWindow = {
                        NSApp.activate()
                        openWindow(id: "main")
                    }
                    #if SCREENSHOTS
                    Task { await Gallery.capture(delegate.client, openSettings: openSettings) }
                    #endif
                }
        }
        .defaultSize(width: 900, height: 670)
        .commands {
            SidebarCommands()
            #if SPARKLE
            CommandGroup(after: .appInfo) { UpdateButton(updates: delegate.client.updates) }
            #endif
            CommandGroup(replacing: .newItem) {
                Button("Send files…") { delegate.client.chooseFiles(for: delegate.client.targets) }
                    .keyboardShortcut("o")
                Button("Send text…") { delegate.present(.send([], "", delegate.client.selectedDevice?.id)) }
                    .keyboardShortcut("n")
                Menu("Send clipboard") { ClipboardActions(client: delegate.client) }
                Button("One-time transfer…") { delegate.present(.once()) }.keyboardShortcut("t")
                Divider()
                Button("Add device…") { delegate.present(.pair()) }.keyboardShortcut("p", modifiers: [.command, .shift])
            }
            CommandMenu("Transfers") {
                Button("All transfers") { delegate.client.filter = .all }.keyboardShortcut("1")
                Button("Received") { delegate.client.filter = .incoming }.keyboardShortcut("2")
                Button("Sent") { delegate.client.filter = .outgoing }.keyboardShortcut("3")
                Divider()
                Button("Open downloads") { NSWorkspace.shared.open(delegate.client.downloads) }
                    .keyboardShortcut("d", modifiers: [.command, .shift])
                Button("Clear history") { delegate.client.clearFinished() }
            }
        }
        Settings {
            Preferences(client: delegate.client)
                .environment(\.layoutDirection, Self.direction)
        }

        MenuBarExtra("Selo", systemImage: "arrow.up.arrow.down.circle") {
            QuickSend(client: delegate.client)
                .environment(\.layoutDirection, Self.direction)
        }.menuBarExtraStyle(.window)
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    let client = Client()

    #if !SCREENSHOTS
    func applicationWillFinishLaunching(_ notification: Notification) {
        client.alerts.install()
    }
    #endif

    func applicationDidFinishLaunching(_ notification: Notification) {
        UserDefaults.standard.register(defaults: ["mute": true])
        NSApp.servicesProvider = self
        #if !SCREENSHOTS
        NSWorkspace.shared.notificationCenter.addObserver(self, selector: #selector(didWake),
            name: NSWorkspace.didWakeNotification, object: nil)
        #if SPARKLE
        client.updates.start(client)
        #endif
        client.start()
        #endif
    }

    @objc private func didWake(_ notification: Notification) {
        client.run { try $0.perform(.wake) }
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool { false }

    func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
        client.stop { sender.reply(toApplicationShouldTerminate: true) }
        return .terminateLater
    }

    func present(_ panel: Panel) {
        client.showWindow()
        client.panel = panel
    }

    func application(_ application: NSApplication, open urls: [URL]) {
        if !urls.isEmpty, urls.allSatisfy(\.isFileURL) {
            present(.send(urls))
        } else if let link = urls.first?.absoluteString {
            // External URLs only populate the form. Trust requires an explicit click.
            if link.hasPrefix("selo://pair/") { present(.pair(link)) }
            if link.hasPrefix("selo://receive/") { present(.once(link)) }
        }
    }

    @objc func sendWithSelo(_ board: NSPasteboard, userData: String?,
                            error: AutoreleasingUnsafeMutablePointer<NSString?>) {
        if let urls = board.readObjects(forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]) as? [URL],
           !urls.isEmpty {
            present(.send(urls))
        } else if let text = board.string(forType: .string) {
            present(.send([], text))
        } else {
            error.pointee = localized("Choose files or text to send.") as NSString
        }
    }
}

struct QuickSend: View {
    @ObservedObject var client: Client
    @Environment(\.openWindow) private var openWindow

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack {
                Text("Selo").font(.headline)
                Spacer()
                Button("Open") { open() }
                SettingsLink { Label("Settings", systemImage: "gearshape") }.labelStyle(.iconOnly).help("Settings")
            }
            if !client.devices.isEmpty {
                Divider()
                ForEach(client.devices, id: \.id) { device in
                    HStack {
                        Button {
                            open()
                            client.chooseFiles(for: [device.id])
                        } label: {
                            Label(device.name, systemImage: device.icon)
                                .frame(maxWidth: .infinity, alignment: .leading).contentShape(Rectangle())
                        }.buttonStyle(.plain).help("Send files").disabled(!device.receives.contains("file"))
                        RingButton(client: client, device: device).labelStyle(.iconOnly)
                        Button { client.sendClipboard(to: device) } label: {
                            Image(systemName: "doc.on.clipboard")
                        }.help("Send clipboard").disabled(!device.takesClipboard)
                    }
                    RingNote(device: device)
                }
            }
            ForEach(client.transfers.filter { !$0.finished }, id: \.id) { item in
                TransferRow(client: client, item: item)
            }
            if let status = client.status { Text(status).foregroundStyle(.secondary) }
            Divider()
            Button("One-time transfer…") { open(.once()) }
            Button("Add device…") { open(.pair()) }
            Divider()
            Button("Quit Selo") { NSApp.terminate(nil) }
        }
        .buttonStyle(.borderless).padding(16).frame(width: 300)
    }

    private func open(_ panel: Panel? = nil) {
        NSApp.activate()
        openWindow(id: "main")
        if let panel { client.panel = panel }
    }
}
