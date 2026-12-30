import SwiftUI

// Compiled only into a separate gallery build. No network, identity or valid invitations.
@MainActor
enum Gallery {
    static func capture(_ client: Client, openSettings: OpenSettingsAction) async {
        guard !client.ready else { return }
        print("Gallery launched")
        fflush(stdout)
        client.name = "Studio Mac"
        // A Services request may arrive while the agent still needs approval.
        client.panel = .send([], "Test selection")
        client.startupFailure = "Waiting for approval"
        await settle()
        guard let window = NSApp.windows.first(where: { $0.isVisible && $0.frame.width > 700 }) else {
            fatalError("No Selo window")
        }
        precondition(window.attachedSheet == nil, "A sheet is blocking startup recovery")
        client.startupFailure = nil
        client.ready = true
        await settle()
        precondition(window.attachedSheet != nil, "The pending send was lost on retry")
        client.panel = nil
        await settle()
        window.setContentSize(NSSize(width: 920, height: 660))
        window.center()
        window.makeKeyAndOrderFront(nil)
        await settle()
        await save(window, "welcome")

        let sharing = Features(clipboard: true, notifications: true, calls: true, media: true)
        let receives = ["file", "text", "clipboard", "clipboard_image", "notification",
                        "notification_dismiss", "call", "ringing", "battery", "media"]
        client.devices = [
            Device(id: "a", name: "Pixel 9", kind: .phone, connected: true, versionNote: "",
                   share: sharing, receives: receives + ["ring", "notification_action"],
                   battery: Battery(percent: 84, charging: false),
                   media: Media(player: "1", app: "Music", title: "Low Tide", artist: "The Harbour", playing: true,
                                positionMs: 61_000, durationMs: 214_000, rate: 1, canToggle: true,
                                canNext: true, canPrevious: true, canSeek: true)),
            Device(id: "b", name: "Living room", kind: .desktop, connected: true, versionNote: "",
                   share: sharing, receives: receives),
            Device(id: "c", name: "Tablet", kind: .tablet, connected: false, versionNote: "",
                   share: sharing, receives: receives)
        ]
        client.transfers = [
            transfer("Coastline.mov", device: client.devices[0], size: 254_000_000, progress: 0.62),
            transfer("Field notes.pdf", device: client.devices[1], size: 2_400_000, incoming: false),
            transfer("IMG_0842.heic", device: client.devices[0], size: 4_200_000),
            transfer("Meet at the north entrance at 4", device: client.devices[2], size: 0, text: true),
            transfer("Archive.zip", device: client.devices[1], size: 35_700_000, incoming: false),
            transfer("Trail map.pdf", device: client.devices[0], size: 9_400_000)
        ]
        await settle()
        await save(window, "transfers")
        NSApp.appearance = NSAppearance(named: .darkAqua)
        await settle()
        await save(window, "dark")
        NSApp.appearance = NSAppearance(named: .aqua)
        for (name, panel) in [("pairing", Panel.pair()), ("once", .once()), ("send", .send([], "Meet at the north entrance at 4"))] {
            client.panel = panel
            await settle()
            guard let sheet = window.attachedSheet else { fatalError("No \(name) sheet") }
            await save(sheet, name)
            client.panel = nil
            await settle()
        }
        openSettings()
        await settle()
        guard let settings = NSApp.windows.first(where: { $0.isVisible && $0 !== window && $0.frame.width >= 470 }) else {
            fatalError("No settings window")
        }
        await save(settings, "settings")
        exit(0)
    }

    private static func transfer(_ title: String, device: Device, size: UInt64, progress: Double = 1,
                                 incoming: Bool = true, text: Bool = false) -> Transfer {
        Transfer(id: title, deviceId: device.id, deviceName: device.name, incoming: incoming,
                 phase: progress < 1 ? .active : .done, names: text ? [] : [title], fileCount: text ? 0 : 1,
                 text: text ? title : nil, bytesDone: UInt64(Double(size) * progress), bytesTotal: size,
                 direct: true, saved: incoming && !text ? [title] : [], error: nil)
    }

    private static func settle() async {
        try? await Task.sleep(for: .seconds(1))
    }

    private static func save(_ window: NSWindow, _ name: String) async {
        let folder = URL(fileURLWithPath: "macos/build/screenshots", isDirectory: true)
        let url = folder.appending(path: "\(name).png")
        print("Capturing \(name)")
        fflush(stdout)
        // Stage Manager can return a sidebar thumbnail or a blank sheet for a background app.
        if NSApp.isActive && window.occlusionState.contains(.visible) {
            try! "\(window.windowNumber) \(name)".write(to: folder.appending(path: "request"), atomically: true, encoding: .utf8)
            for _ in 0..<50 {
                if FileManager.default.fileExists(atPath: url.path) { return }
                try? await Task.sleep(for: .milliseconds(100))
            }
        }
        // Off-screen drawing also works without screen recording permission.
        let view = window.contentView!.superview!
        let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds)!
        view.cacheDisplay(in: view.bounds, to: rep)
        try! rep.representation(using: .png, properties: [:])!.write(to: url)
    }
}
