import Foundation

// SwiftUI looks up literal labels itself. Notifications and computed labels need a String.
func localized(_ key: String, _ values: Any...) -> String {
    let text = NSLocalizedString(key, comment: "")
    guard !values.isEmpty else { return text }
    var format = text.replacingOccurrences(of: "%", with: "%%")
    for i in values.indices {
        format = format.replacingOccurrences(of: "{\(i)}", with: "%\(i + 1)$@")
    }
    return String(format: format, arguments: values.map { String(describing: $0) })
}
