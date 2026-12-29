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

#if canImport(UserNotifications)
import UserNotifications

// Categories survive a language change. Preserve the sender’s own button labels.
func localizedMirror(_ category: UNNotificationCategory) -> UNNotificationCategory {
    let actions = category.actions.map { action -> UNNotificationAction in
        if let reply = action as? UNTextInputNotificationAction {
            return UNTextInputNotificationAction(identifier: reply.identifier, title: reply.title,
                options: reply.options, textInputButtonTitle: localized("Send"),
                textInputPlaceholder: reply.textInputPlaceholder)
        }
        switch action.identifier {
        case "dismiss":
            return UNNotificationAction(identifier: action.identifier, title: localized("Dismiss on device"), options: action.options)
        case "mute":
            return UNNotificationAction(identifier: action.identifier, title: localized("Mute app here"), options: action.options)
        default: return action
        }
    }
    return UNNotificationCategory(identifier: category.identifier, actions: actions,
                                  intentIdentifiers: category.intentIdentifiers, options: category.options)
}
#endif
