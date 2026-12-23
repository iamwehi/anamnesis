import AnamnesisGlance
import Foundation
import UserNotifications

public protocol ReminderScheduling: Sendable {
    func requestPermission() async -> Bool
    func isAllowed() async -> Bool
    /// Replaces every planned reminder with these. A reminder that was put off stays while one of its doses is in `open`.
    func replaceAll(_ reminders: [Reminder], open: Set<DoseKey>) async
}

public enum ReminderButton: String, CaseIterable, Sendable { case take, skip, later }

public struct SystemReminders: ReminderScheduling {
    private static let one = "dose", several = "doses", key = "doses", latePrefix = "later-"
    static let delay: TimeInterval = 15 * 60

    public init() {}

    public func requestPermission() async -> Bool {
        (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound])) ?? false
    }

    public func isAllowed() async -> Bool {
        [.authorized, .provisional].contains(await UNUserNotificationCenter.current().notificationSettings().authorizationStatus)
    }

    /// The buttons work on a locked phone and show no names. A tap there is kept and written after the next unlock.
    @MainActor static func registerButtons() {
        func category(_ id: String, take: String, skip: String) -> UNNotificationCategory {
            UNNotificationCategory(identifier: id, actions: [
                UNNotificationAction(identifier: ReminderButton.take.rawValue, title: take, options: []),
                UNNotificationAction(identifier: ReminderButton.skip.rawValue, title: skip, options: []),
                UNNotificationAction(identifier: ReminderButton.later.rawValue, title: String(localized: "Remind me in 15 minutes"), options: []),
            ], intentIdentifiers: [])
        }
        UNUserNotificationCenter.current().setNotificationCategories([
            category(one, take: String(localized: "Take"), skip: String(localized: "Skip")),
            category(several, take: String(localized: "Take all"), skip: String(localized: "Skip all")),
        ])
    }

    static func doses(_ content: UNNotificationContent) -> [DoseKey] { (content.userInfo[key] as? [String] ?? []).compactMap(DoseKey.init) }

    static func remindLater(_ content: UNNotificationContent) async {
        try? await UNUserNotificationCenter.current().add(UNNotificationRequest(
            identifier: latePrefix + UUID().uuidString, content: content, trigger: UNTimeIntervalNotificationTrigger(timeInterval: delay, repeats: false)))
    }

    public func replaceAll(_ reminders: [Reminder], open: Set<DoseKey>) async {
        let center = UNUserNotificationCenter.current()
        let old = await center.pendingNotificationRequests().filter { !$0.identifier.hasPrefix(Self.latePrefix) || open.isDisjoint(with: Self.doses($0.content)) }
        center.removePendingNotificationRequests(withIdentifiers: old.map(\.identifier))
        // A dose that was logged elsewhere needs no reminder on the Lock Screen any more.
        let settled = await center.deliveredNotifications().map(\.request).filter { !Self.doses($0.content).isEmpty && open.isDisjoint(with: Self.doses($0.content)) }
        center.removeDeliveredNotifications(withIdentifiers: settled.map(\.identifier))
        for reminder in reminders {
            let content = UNMutableNotificationContent()
            content.title = reminder.title
            content.body = reminder.body
            content.sound = .default
            if !reminder.doses.isEmpty {
                content.categoryIdentifier = reminder.doses.count == 1 ? Self.one : Self.several
                content.userInfo = [Self.key: reminder.doses.map(\.text)]
            }
            // The moment is fixed here from the time zone in use now; opening the app after travelling plans again.
            let parts = Day.calendar(.current).dateComponents([.year, .month, .day, .hour, .minute], from: reminder.date)
            try? await center.add(UNNotificationRequest(identifier: reminder.id, content: content, trigger: UNCalendarNotificationTrigger(dateMatching: parts, repeats: false)))
        }
    }
}

/// Receives taps on notifications, also when the system starts the app for one in the background.
@MainActor public final class ReminderResponder: NSObject, UNUserNotificationCenterDelegate {
    private let model: AppModel

    public init(model: AppModel) {
        self.model = model
        super.init()
        UNUserNotificationCenter.current().delegate = self
        SystemReminders.registerButtons()
    }

    nonisolated public func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse) async {
        let content = response.notification.request.content, at = Date.now
        let doses = SystemReminders.doses(content)
        guard let button = ReminderButton(rawValue: response.actionIdentifier), !doses.isEmpty else { return }
        switch button {
        case .take: await model.handle(GlanceAction(.take(doses), at: at))
        case .skip: await model.handle(GlanceAction(.skip(doses), at: at))
        case .later: await SystemReminders.remindLater(content)
        }
    }

    nonisolated public func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification) async -> UNNotificationPresentationOptions { [.banner, .list, .sound] }
}
