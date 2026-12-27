import SwiftUI

// Compiled only into a separate gallery build. No network, identity or valid invitations.
@MainActor
enum Gallery {
    static func capture(_ client: Client, openSettings: OpenSettingsAction) async {
        guard !client.ready else { return }
        client.name = "Studio Mac"
        client.ready = true
        await settle()
        guard let window = NSApp.windows.first(where: { $0.isVisible && $0.frame.width > 700 }) else {
            fatalError("No Selo window")
        }
        window.setContentSize(NSSize(width: 920, height: 660))
        NSApp.activate()
        window.center()
        window.makeKeyAndOrderFront(nil)
        await settle()
        save(window, "welcome")

        let sharing = Features(clipboard: true, notifications: true, calls: true)
        client.devices = [
            Device(id: "a", name: "Pixel 9", kind: .phone, connected: true, share: sharing),
            Device(id: "b", name: "Living room", kind: .desktop, connected: true, share: sharing),
            Device(id: "c", name: "Tablet", kind: .tablet, connected: false, share: sharing)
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
        save(window, "transfers")
        NSApp.appearance = NSAppearance(named: .darkAqua)
        await settle()
        save(window, "dark")
        NSApp.appearance = NSAppearance(named: .aqua)
        for (name, panel) in [("pairing", Panel.pair()), ("once", .once()), ("send", .send([], "Meet at the north entrance at 4"))] {
            client.panel = panel
            await settle()
            guard let sheet = window.attachedSheet else { fatalError("No \(name) sheet") }
            save(sheet, name)
            client.panel = nil
            await settle()
        }
        openSettings()
        await settle()
        guard let settings = NSApp.windows.first(where: { $0.isVisible && $0 !== window && $0.frame.width >= 470 }) else {
            fatalError("No settings window")
        }
        save(settings, "settings")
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

    private static func save(_ window: NSWindow, _ name: String) {
        let url = URL(fileURLWithPath: CommandLine.arguments[1]).appending(path: "\(name).png")
        let capture = Process()
        capture.executableURL = URL(fileURLWithPath: "/usr/sbin/screencapture")
        capture.arguments = ["-x", "-o", "-l\(window.windowNumber)", url.path]
        try! capture.run()
        capture.waitUntilExit()
        if capture.terminationStatus != 0 {
            let view = window.contentView!.superview!
            let rep = view.bitmapImageRepForCachingDisplay(in: view.bounds)!
            view.cacheDisplay(in: view.bounds, to: rep)
            try! rep.representation(using: .png, properties: [:])!.write(to: url)
        }
        print("Captured \(name)")
    }
}
