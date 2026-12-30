import Foundation
import Observation

/// Choices kept on this phone. Nothing from the record goes in here: these are plain preferences.
@MainActor @Observable public final class AppSettings {
    private let defaults: UserDefaults

    /// On until the user turns it off.
    public var appLock: Bool { didSet { defaults.set(appLock, forKey: "appLock") } }
    /// Reminders on the lock screen name the medicines. Off until the user turns it on.
    public var namesMedicines: Bool { didSet { defaults.set(namesMedicines, forKey: "namesMedicines") } }
    /// The user has read where the chat sends its questions, and wants it.
    var chat: Bool { didSet { defaults.set(chat, forKey: "chat") } }
    /// The user has read that nobody can bring back a record without a key.
    var knowsAboutKeys: Bool { didSet { defaults.set(knowsAboutKeys, forKey: "knowsAboutKeys") } }

    public init(defaults: UserDefaults = .standard) {
        self.defaults = defaults
        appLock = defaults.object(forKey: "appLock") == nil || defaults.bool(forKey: "appLock")
        namesMedicines = defaults.bool(forKey: "namesMedicines")
        chat = defaults.bool(forKey: "chat")
        knowsAboutKeys = defaults.bool(forKey: "knowsAboutKeys")
    }

    func forget() {
        appLock = true
        namesMedicines = false
        chat = false
        knowsAboutKeys = false
    }
}
