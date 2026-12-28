import Foundation
import IOKit.ps
import notify

// The battery of this Mac, followed only while a connected device shows it.
final class BatteryWatch: @unchecked Sendable {
    private let engine: Selo
    private let queue = DispatchQueue(label: "Selo.battery")
    private var token: Int32?

    init(_ engine: Selo) { self.engine = engine }

    deinit {
        if let token { notify_cancel(token) }
    }

    // Call after every change to the devices.
    func update() {
        queue.async { [self] in
            let wanted = engine.batteryWanted()
            guard wanted != (token != nil) else { return }
            if let token {
                notify_cancel(token)
                self.token = nil
                engine.setBattery(battery: nil)
            } else {
                // Covers the percentage and the charger too. The agent has no run loop for the usual source.
                var token: Int32 = 0
                if notify_register_dispatch(kIOPSNotifyTimeRemaining, &token, queue, { [weak self] _ in self?.send() }) == 0 {
                    self.token = token
                    send()
                }
            }
        }
    }

    private func send() {
        guard token != nil else { return }
        engine.setBattery(battery: Self.read())
    }

    // Nothing on a Mac without one. A UPS is listed as well.
    private static func read() -> Battery? {
        guard let info = IOPSCopyPowerSourcesInfo()?.takeRetainedValue(),
              let sources = IOPSCopyPowerSourcesList(info)?.takeRetainedValue() as? [CFTypeRef] else { return nil }
        for source in sources {
            guard let state = IOPSGetPowerSourceDescription(info, source)?.takeUnretainedValue() as? [String: Any],
                  state[kIOPSTypeKey] as? String == kIOPSInternalBatteryType,
                  let level = state[kIOPSCurrentCapacityKey] as? Int,
                  let full = state[kIOPSMaxCapacityKey] as? Int, full > 0 else { continue }
            return Battery(percent: UInt8(min(max(level * 100 / full, 0), 100)),
                           charging: state[kIOPSIsChargingKey] as? Bool == true)
        }
        return nil
    }
}
