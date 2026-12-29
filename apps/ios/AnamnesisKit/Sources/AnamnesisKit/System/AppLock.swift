import LocalAuthentication
import SwiftUI

/// The optional Face ID lock. It guards the screen; the keys are guarded by the Keychain and the device passcode.
@MainActor @Observable public final class AppLock {
    public private(set) var isLocked: Bool
    public private(set) var isAsking = false
    private var leftAt: Date?
    /// The system prompt itself makes the app inactive and active again, so ask by itself only once per visit.
    private var shouldAsk = true
    private let isOn: @MainActor () -> Bool
    private let authenticate: @MainActor () async -> Bool
    /// Long enough to switch apps for a moment without asking again.
    static let grace: TimeInterval = 30

    public init(isOn: @escaping @MainActor () -> Bool, authenticate: @escaping @MainActor () async -> Bool = AppLock.systemCheck) {
        self.isOn = isOn
        self.authenticate = authenticate
        isLocked = isOn()
    }

    public func wentToBackground(at now: Date = .now) {
        if leftAt == nil { leftAt = now }
        shouldAsk = true
    }

    public func returned(at now: Date = .now) {
        // A clock moved backwards must not keep the app open.
        if let leftAt, isOn(), !(0..<Self.grace).contains(now.timeIntervalSince(leftAt)) { isLocked = true }
        leftAt = nil
        if !isOn() { isLocked = false }
    }

    /// Asks when the user arrives. After a cancelled prompt they use the button instead.
    public func askOnArrival() async {
        guard isLocked, shouldAsk else { return }
        shouldAsk = false
        await unlock()
    }

    public func unlock() async {
        guard isLocked, !isAsking else { return }
        isAsking = true
        if await authenticate() { isLocked = false }
        isAsking = false
    }

    /// Asks once before something that matters.
    func confirm() async -> Bool { await authenticate() }
    /// The same for an action that must not end without a word: a phone without a passcode can never say yes.
    func require() async throws {
        if await authenticate() { return }
        if Self.isAvailable { throw CancellationError() }
        throw Problem(title: String(localized: "Set a passcode first"), message: String(localized: "This needs the passcode of your phone, and it has none. Nothing was changed."))
    }

    public static func systemCheck() async -> Bool {
        let context = LAContext()
        return (try? await context.evaluatePolicy(.deviceOwnerAuthentication, localizedReason: String(localized: "Open your health record"))) ?? false
    }

    public static var isAvailable: Bool { LAContext().canEvaluatePolicy(.deviceOwnerAuthentication, error: nil) }
}
