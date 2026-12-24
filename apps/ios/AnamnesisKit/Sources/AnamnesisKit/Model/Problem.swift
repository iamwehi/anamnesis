import AnamnesisCore
import Foundation

/// An error in words the user can act on.
public struct Problem: Equatable, Sendable, Identifiable, Error {
    public var title: String
    public var message: String
    public var id: String { title + message }

    public init(title: String, message: String) {
        self.title = title
        self.message = message
    }

    /// "dose.unit" and its message become "Dose unit: a number needs its unit".
    private static func line(_ violation: Violation) -> String {
        guard let field = violation.field, !field.isEmpty else { return violation.message }
        let name = field.replacingOccurrences(of: "_", with: " ").replacingOccurrences(of: ".", with: " ")
        return name.prefix(1).uppercased() + name.dropFirst() + ": " + violation.message
    }

    /// For a decision about a proposal that arrived in a newer version while the user was looking.
    static var suggestionChanged: Problem {
        Problem(title: String(localized: "This suggestion changed"), message: String(localized: "Please check it again. Nothing was added to your record."))
    }

    /// Nil for a cancelled action, which needs no message.
    public init?(_ error: any Error) {
        if let problem = error as? Problem { self = problem; return }
        if error is CancellationError { return nil }
        if error is SecureStoreError { self.init(AppError.StorageUnavailable(message: "")); return }
        guard let error = error as? AppError else {
            self.init(title: String(localized: "Something went wrong"), message: String(localized: "Nothing was saved. Please try again."))
            return
        }
        switch error {
        case .Offline:
            self.init(title: String(localized: "You are offline"), message: String(localized: "This needs an internet connection. Your records still work without one."))
        case .SignedOut:
            self.init(title: String(localized: "Sign in again"), message: String(localized: "You are no longer signed in here."))
        case .PasskeyNeeded:
            self.init(title: String(localized: "Please confirm that it is you"), message: String(localized: "Use your passkey, then try again."))
        case .PasskeyUnsuitable:
            self.init(title: String(localized: "This passkey cannot protect your records"), message: String(localized: "This password manager cannot do it yet. Please try again and choose Apple’s Passwords app."))
        case .OthersMustSignOut:
            self.init(title: String(localized: "First, sign out everywhere else"), message: String(localized: "You find this in Settings, under Account."))
        case .ServerRestored:
            self.init(title: String(localized: "Our server was restored from a backup"), message: String(localized: "Please sign out everywhere else. You find this in Settings, under Account."))
        case .Refused(let message):
            self.init(title: String(localized: "Not allowed"), message: message.asSentence)
        case .Rules(let violations):
            self.init(title: String(localized: "Please check this record"), message: violations.map(Self.line).joined(separator: "\n"))
        case .Conflict:
            self.init(title: String(localized: "This record changed elsewhere"), message: String(localized: "Another device changed it first. Close this, look at the new version, then make your change again."))
        case .Attestation:
            self.init(title: String(localized: "The private AI could not be verified"), message: String(localized: "Nothing was sent. You can try again later. Your records work without it."))
        case .StorageUnavailable:
            self.init(title: String(localized: "Your record cannot be read right now"), message: String(localized: "Nothing is lost. Unlock the device, wait a moment and try again. If it keeps happening, restart the device."))
        case .LocalDataLost:
            self.init(title: String(localized: "This copy of your record cannot be opened"), message: String(localized: "Its key is no longer on this device, for example after restoring a backup. The account on the server is not affected."))
        case .Other(let message):
            self.init(title: String(localized: "Something went wrong"), message: message.asSentence)
        }
    }
}

extension String {
    /// The core writes without a capital and a full stop.
    var asSentence: String {
        guard let last else { return self }
        return prefix(1).uppercased() + dropFirst() + (".!?…".contains(last) ? "" : ".")
    }
}
