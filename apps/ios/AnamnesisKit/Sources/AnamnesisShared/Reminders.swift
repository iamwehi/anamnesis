import AnamnesisCore
import Foundation
import UserNotifications

/// What the core has planned.
public struct ReminderPlan: Decodable, Sendable {
    public struct Item: Decodable, Sendable { public var id: String; public var person: String; public var instant: String; public var shortText: String; public var text: String }
    public struct End: Decodable, Sendable { public var instant: String; public var text: String }
    /// Of the last day, and still not logged.
    public var due: [Item]
    public var reminders: [Item]
    public var end: End?

    public static func read(_ health: Health) throws -> ReminderPlan {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(ReminderPlan.self, from: Data(try health.reminders(limit: 60).utf8))
    }
}

/// Local notifications for the next days. The core decides which; iOS allows 64, and the core plans at most 60.
@MainActor public final class Reminders {
    private let center: UNUserNotificationCenter?
    static let prefix = "dose/"

    /// Nil in tests, where there is no app that could notify.
    public init(center: UNUserNotificationCenter? = Bundle.main.bundleIdentifier == nil || Bundle.main.bundlePath.hasSuffix(".xctest") ? nil : .current()) { self.center = center }

    public enum Permission: Sendable { case unknown, allowed, denied }
    public func permission() async -> Permission {
        guard let center else { return .unknown }
        switch await center.notificationSettings().authorizationStatus {
        case .notDetermined: return .unknown
        case .denied: return .denied
        default: return .allowed
        }
    }
    @discardableResult public func ask() async -> Bool { (try? await center?.requestAuthorization(options: [.alert, .sound])) ?? false }

    /// Medicines are named only if the user wants that: the lock screen shows it to everyone.
    public static func requests(_ plan: ReminderPlan, naming: Bool, now: Date = .now) -> [UNNotificationRequest] {
        var all = plan.reminders.map { ($0.id, naming ? $0.text : $0.shortText, $0.instant, $0.person) }
        if let end = plan.end { all.append(("end", end.text, end.instant, "")) }
        return all.compactMap { id, text, instant, person in
            guard let at = try? Date(instant, strategy: .iso8601), at > now else { return nil }
            let content = UNMutableNotificationContent()
            content.body = text
            content.sound = .default
            content.threadIdentifier = person
            // An interval, because a date in parts would move when the phone changes its time zone.
            let trigger = UNTimeIntervalNotificationTrigger(timeInterval: max(1, at.timeIntervalSince(now)), repeats: false)
            return UNNotificationRequest(identifier: prefix + id, content: content, trigger: trigger)
        }
    }

    private var last: Task<Void, Never>?
    public func schedule(_ plan: ReminderPlan, naming: Bool) async {
        guard let center else { return }
        // One after the other, so that an older plan never replaces a newer one.
        let before = last
        let next = Task {
            await before?.value
            let requests = Self.requests(plan, naming: naming)
            let old = await center.pendingNotificationRequests().map(\.identifier).filter { $0.hasPrefix(Self.prefix) }
            center.removePendingNotificationRequests(withIdentifiers: Array(Set(old).subtracting(requests.map(\.identifier))))
            for request in requests { try? await center.add(request) }
            // A reminder that still asks for a dose which is logged by now invites a second one.
            let open = Set((plan.due + plan.reminders).map { Self.prefix + $0.id })
            let shown = await center.deliveredNotifications().map(\.request.identifier).filter { $0.hasPrefix(Self.prefix) && !open.contains($0) }
            center.removeDeliveredNotifications(withIdentifiers: shown)
        }
        last = next
        await next.value
    }
    public func clear() async {
        await last?.value
        center?.removeAllPendingNotificationRequests()
        center?.removeAllDeliveredNotifications()
    }
}
