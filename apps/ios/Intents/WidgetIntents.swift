import AnamnesisGlance
import AppIntents

/// The buttons of the widget. They open the app and carry nothing but which button it was.
struct OpenScanIntent: AppIntent {
    static let title: LocalizedStringResource = "Scan a document"
    static let openAppWhenRun = true
    @MainActor func perform() async throws -> some IntentResult { GlanceDoors.handler?(.scan); return .result() }
}

struct OpenFeelIntent: AppIntent {
    static let title: LocalizedStringResource = "How do I feel?"
    static let openAppWhenRun = true
    @MainActor func perform() async throws -> some IntentResult { GlanceDoors.handler?(.feel); return .result() }
}

struct OpenAskIntent: AppIntent {
    static let title: LocalizedStringResource = "Ask a question"
    static let openAppWhenRun = true
    @MainActor func perform() async throws -> some IntentResult { GlanceDoors.handler?(.ask); return .result() }
}
