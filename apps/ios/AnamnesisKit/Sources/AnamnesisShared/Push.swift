import Foundation
import UserNotifications

/// What a push says after the phone has found out what it is about.
public struct AlertText: Decodable, Sendable, Equatable {
    public var person: String
    public var name: String
    public var text: String
}

public enum Push {
    /// The only thing in a push from us, besides the neutral text.
    public static let timer = "timer"

    /// Every run of the extension is also a chance to plan the next days, as the app may not be opened for a long time.
    public static func refill(phone: Phone) async {
        let found = try? await Work.run { () -> ReminderPlan? in
            let place = try phone.existing()
            return place.hasRecord() ? try ReminderPlan.read(try place.open()) : nil
        }
        if let plan = found ?? nil { await Reminders().schedule(plan, naming: phone.namesMedicines) }
    }

    /// Nil: the neutral text stays.
    public static func find(_ timer: String, phone: Phone) async -> AlertText? {
        try? await Work.run {
            let place = try phone.existing()
            guard place.hasRecord(), let text = try place.open().alertText(timer: timer) else { return nil }
            return try JSONDecoder().decode(AlertText.self, from: Data(text.utf8))
        }
    }
}
