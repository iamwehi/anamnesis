import Foundation
import Observation

/// Choices kept on this device. Nothing from the record goes in here: these are plain preferences.
@MainActor @Observable public final class AppSettings {
    private let defaults: UserDefaults
    public let defaultServer: URL

    public var server: URL { didSet { defaults.set(server.absoluteString, forKey: "server") } }
    public var faceLock: Bool { didSet { defaults.set(faceLock, forKey: "faceLock") } }
    public var reminders: ReminderChoices {
        didSet {
            defaults.set(reminders.doses, forKey: "remindDoses")
            defaults.set(reminders.checkIns, forKey: "remindCheckIns")
            defaults.set(reminders.appointments, forKey: "remindAppointments")
            defaults.set(reminders.showNames, forKey: "remindNames")
        }
    }
    public var calendar: CalendarChoices {
        didSet {
            defaults.set(calendar.events, forKey: "calendarEvents")
            defaults.set(calendar.reminders, forKey: "calendarReminders")
            defaults.set(calendar.doses, forKey: "calendarDoses")
            defaults.set(calendar.checkIns, forKey: "calendarCheckIns")
            defaults.set(calendar.details, forKey: "calendarDetails")
            defaults.set(calendar.allowsCopies, forKey: "calendarAllowsCopies")
        }
    }
    /// What the user chose. Nil: names are shown, unless the app lock is on.
    public var widgetNamesChoice: Bool? { didSet { defaults.set(widgetNamesChoice, forKey: "widgetNames") } }
    public var showsWidgetNames: Bool { widgetNamesChoice ?? !faceLock }
    /// Sign-up was interrupted before the recovery words were checked. New ones can replace them.
    public var recoveryNotSaved: Bool { didSet { defaults.set(recoveryNotSaved, forKey: "recoveryNotSaved") } }

    public init(defaults: UserDefaults = .standard, defaultServer: URL) {
        self.defaults = defaults
        self.defaultServer = defaultServer
        server = defaults.string(forKey: "server").flatMap(URL.init(string:)) ?? defaultServer
        faceLock = defaults.bool(forKey: "faceLock")
        reminders = ReminderChoices(
            doses: defaults.bool(forKey: "remindDoses"), checkIns: defaults.bool(forKey: "remindCheckIns"),
            appointments: defaults.bool(forKey: "remindAppointments"), showNames: defaults.bool(forKey: "remindNames"))
        calendar = CalendarChoices(
            events: defaults.bool(forKey: "calendarEvents"), reminders: defaults.bool(forKey: "calendarReminders"), doses: defaults.bool(forKey: "calendarDoses"),
            checkIns: defaults.bool(forKey: "calendarCheckIns"), details: defaults.bool(forKey: "calendarDetails"), allowsCopies: defaults.bool(forKey: "calendarAllowsCopies"))
        widgetNamesChoice = defaults.object(forKey: "widgetNames") as? Bool
        recoveryNotSaved = defaults.bool(forKey: "recoveryNotSaved")
    }

    func forgetAccount() {
        recoveryNotSaved = false
        reminders = ReminderChoices()
        calendar = CalendarChoices()
        widgetNamesChoice = nil
        faceLock = false
    }
}

enum ServerAddress {
    /// HTTPS only, except for a server on this very device while developing.
    static func parse(_ text: String) -> URL? {
        var text = text.trimmingCharacters(in: .whitespacesAndNewlines)
        if !text.contains("://") { text = "https://" + text }
        while text.hasSuffix("/") { text.removeLast() }
        guard let parts = URLComponents(string: text), let host = parts.host, !host.isEmpty, parts.user == nil, parts.password == nil,
              parts.query == nil, parts.fragment == nil else { return nil }
        guard parts.scheme == "https" || (parts.scheme == "http" && ["localhost", "127.0.0.1"].contains(host)) else { return nil }
        return parts.url
    }
}
