import Foundation
import Observation

/// Choices kept on this device. Nothing from the record goes in here: these are plain preferences.
@MainActor @Observable public final class AppSettings {
    private let defaults: UserDefaults
    public let server: URL

    public var faceLock: Bool { didSet { defaults.set(faceLock, forKey: "faceLock") } }
    public var calendar: CalendarChoices {
        didSet {
            defaults.set(calendar.events, forKey: "calendarEvents")
            defaults.set(calendar.reminders, forKey: "calendarReminders")
            defaults.set(calendar.details, forKey: "calendarDetails")
            defaults.set(calendar.allowsCopies, forKey: "calendarAllowsCopies")
        }
    }
    /// What the user chose. Nil: names are shown, unless the app lock is on.
    public var widgetNamesChoice: Bool? { didSet { defaults.set(widgetNamesChoice, forKey: "widgetNames") } }
    public var showsWidgetNames: Bool { widgetNamesChoice ?? !faceLock }
    /// May the private AI read scans and answer questions? Nil: not asked yet.
    public var aiChoice: Bool? { didSet { defaults.set(aiChoice, forKey: "privateAI") } }

    /// This phone copies daily values from Apple Health.
    public var health: Bool { didSet { defaults.set(health, forKey: "appleHealth") } }

    /// The server looked wrong before the last sign-in, so an agent may have its access back. Kept until the user has seen the list.

    public init(defaults: UserDefaults = .standard, server: URL) {
        self.defaults = defaults
        self.server = server
        faceLock = defaults.bool(forKey: "faceLock")
        calendar = CalendarChoices(
            events: defaults.bool(forKey: "calendarEvents"), reminders: defaults.bool(forKey: "calendarReminders"),
            details: defaults.bool(forKey: "calendarDetails"), allowsCopies: defaults.bool(forKey: "calendarAllowsCopies"))
        widgetNamesChoice = defaults.object(forKey: "widgetNames") as? Bool
        aiChoice = defaults.object(forKey: "privateAI") as? Bool
        health = defaults.bool(forKey: "appleHealth")
    }

    func forgetAccount() {
        calendar = CalendarChoices()
        widgetNamesChoice = nil
        aiChoice = nil
        health = false
        faceLock = false
    }
}
