#if DEBUG && targetEnvironment(simulator)
import SwiftUI

// Deterministic simulator captures. No real peer identities or pairing secrets.
enum Gallery {
    @MainActor static func configure(_ client: Client) -> Bool {
        guard let screen = ProcessInfo.processInfo.environment["SELO_SCREEN"] else { return false }
        client.preview = true
        client.ready = true
        client.state.name = UIDevice.current.userInterfaceIdiom == .pad ? "iPad" : "iPhone"
        if screen == "Welcome" { return true }
        let sharing = client.state.features
        let desktop = ["file", "text", "clipboard", "clipboard_image", "notification",
                       "notification_dismiss", "call", "ringing", "battery", "media"]
        let laptop = Device(id: "1", name: "ThinkPad", kind: .laptop, connected: true, versionNote: "",
                            share: sharing, receives: desktop, battery: Battery(percent: 62, charging: true))
        let phone = Device(id: "2", name: "Pixel 10", kind: .phone, connected: true, versionNote: "",
                           share: sharing, receives: desktop + ["ring", "notification_action"],
                           battery: Battery(percent: 84, charging: false),
                           media: Media(player: "1", app: "Music", title: "Low Tide", artist: "The Harbour", playing: true,
                                        positionMs: 61_000, durationMs: 214_000, rate: 1, canToggle: true,
                                        canNext: true, canPrevious: true, canSeek: true))
        let computer = Device(id: "3", name: "Studio PC", kind: .desktop, connected: false, versionNote: "",
                              share: sharing, receives: desktop)
        client.state.devices = [laptop, phone, computer]
        client.state.transfers = [
            Transfer(id: "a", deviceId: "1", deviceName: laptop.name, incoming: false, phase: .active,
                     names: ["Lake District.mov"], fileCount: 1, text: nil, bytesDone: 80400000, bytesTotal: 124000000,
                     direct: true, saved: [], error: nil),
            Transfer(id: "b", deviceId: "2", deviceName: phone.name, incoming: true, phase: .done,
                     names: ["Morning light.heic"], fileCount: 1, text: nil, bytesDone: 3400000, bytesTotal: 3400000,
                     direct: true, saved: [], error: nil),
            Transfer(id: "c", deviceId: "1", deviceName: laptop.name, incoming: true, phase: .done,
                     names: [], fileCount: 0, text: "https://github.com/FarisZR/selo", bytesDone: 0, bytesTotal: 0,
                     direct: true, saved: [], error: nil),
            Transfer(id: "d", deviceId: "3", deviceName: computer.name, incoming: false, phase: .waiting,
                     names: ["Itinerary.pdf"], fileCount: 1, text: nil, bytesDone: 0, bytesTotal: 460000,
                     direct: false, saved: [], error: nil),
        ]
        switch screen {
        case "OneTime": client.sheet = .oneTime(nil)
        case "Pair":
            client.code = "selo://pair/" + String(repeating: "SampleNotAnInvitation", count: 7)
            client.sheet = .pairing
        case "Settings": client.sheet = .settings
        case "Guide": client.sheet = .setup
        case "Sharing": client.sheet = .sharing(laptop)
        default: break
        }
        return true
    }
}
#endif
