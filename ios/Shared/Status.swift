import Foundation

extension Device {
    var lastSeen: String? {
        guard !connected, let lastSeenMs else { return nil }
        let date = Date(timeIntervalSince1970: Double(lastSeenMs) / 1000)
        return localized("Last seen {0}", date.formatted(date: .numeric, time: .shortened))
    }
}

extension Transfer {
    var progressNote: String? {
        if phase == .waiting { return localized("Will resume automatically") }
        guard phase == .active, let bytesPerSecond, let secondsRemaining else { return nil }
        let rate = ByteCountFormatter.string(fromByteCount: Int64(clamping: bytesPerSecond), countStyle: .file)
        let time = Duration.seconds(Int64(clamping: secondsRemaining))
        let remaining = time.formatted(.time(pattern: secondsRemaining < 3600 ? .minuteSecond : .hourMinuteSecond))
        return localized("{0}/s · {1} remaining", rate, remaining)
    }
}
