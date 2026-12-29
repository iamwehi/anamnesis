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

    /// Nil for a cancelled action, which needs no message.
    public init?(_ error: any Error) {
        if let problem = error as? Problem { self = problem; return }
        if error is CancellationError { return nil }
        guard let error = error as? Failure else {
            self.init(title: String(localized: "Something went wrong"), message: String(localized: "Please try again."))
            return
        }
        switch error {
        case .Offline:
            self.init(title: String(localized: "You are offline"), message: String(localized: "This needs an internet connection. Your records still work without one."))
        case .Usage(let text): self.init(title: String(localized: "Please check this"), message: text.asSentence)
        case .Refused(let text): self.init(title: String(localized: "Not allowed"), message: text.asSentence)
        case .Conflict(let text): self.init(title: String(localized: "Please look again"), message: text.asSentence)
        case .Server(let text): self.init(title: String(localized: "The server did not accept this"), message: text.asSentence)
        case .Damaged(let text): self.init(title: String(localized: "Something in the record is damaged"), message: text.asSentence)
        case .NoRecord(let text), .Other(let text): self.init(title: String(localized: "Something went wrong"), message: text.asSentence)
        }
    }
}

extension Problem {
    /// Nil if the user cancelled.
    static func unsaved(_ error: any Error) -> Problem? {
        if (error as? CocoaError)?.code == .userCancelled { return nil }
        return Problem(title: String(localized: "The file was not saved"), message: String(localized: "Please choose another place."))
    }
}

extension String {
    /// The core writes without a capital and a full stop.
    var asSentence: String {
        guard let last else { return self }
        return prefix(1).uppercased() + dropFirst() + (".!?…".contains(last) ? "" : ".")
    }
}
