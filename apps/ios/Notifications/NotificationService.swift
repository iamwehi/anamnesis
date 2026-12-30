import AnamnesisShared
import UserNotifications

/// A push says only "You have a reminder". The phone finds out what it is about, while nobody else can.
final class NotificationService: UNNotificationServiceExtension {
    private var finish: (() -> Void)?

    override func didReceive(_ request: UNNotificationRequest, withContentHandler contentHandler: @escaping (UNNotificationContent) -> Void) {
        nonisolated(unsafe) let handler = contentHandler
        nonisolated(unsafe) let neutral = request.content
        let once = Once()
        let end: @Sendable (AlertText?) -> Void = { found in
            guard once.first() else { return }
            guard let found, let content = neutral.mutableCopy() as? UNMutableNotificationContent else { return handler(neutral) }
            content.body = found.text
            content.threadIdentifier = found.person
            handler(content)
        }
        finish = { end(nil) }
        guard let timer = request.content.userInfo[Push.timer] as? String, let phone = Phone.shared() else { return end(nil) }
        Task {
            let found = await Push.find(timer, phone: phone)
            // The alert is what counts: planning may take a moment, but never all the time that is left.
            let plan = Task { await Push.refill(phone: phone) }
            let limit = Task { try? await Task.sleep(for: .seconds(5)); end(found) }
            await plan.value
            limit.cancel()
            end(found)
        }
    }

    /// Out of time: the neutral text stays.
    override func serviceExtensionTimeWillExpire() { finish?() }
}

private final class Once: @unchecked Sendable {
    private let lock = NSLock()
    private var isDone = false
    func first() -> Bool { lock.withLock { defer { isDone = true }; return !isDone } }
}
