import AnamnesisGlance
import AppIntents

// In the app and in the Home Screen extension: WidgetKit needs both to know the type.
//
// `LiveActivityIntent` makes the system run `perform()` in the app's process, in the background and without opening it.
// Only the app has the key of the record, so only there can a tap become an entry at once. The extension never can.

struct TakeDosesIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Log planned medicines as taken"
    static let isDiscoverable = false
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    /// `DoseKey.text`: which doses, and which version of their instructions was on screen.
    @Parameter(title: "Doses") var doses: [String]

    init() {}
    init(_ doses: [DoseKey]) { self.doses = doses.map(\.text) }

    func perform() async throws -> some IntentResult {
        await GlanceActions.perform(.take(doses.compactMap(DoseKey.init)))
        return .result()
    }
}

struct LogSymptomIntent: LiveActivityIntent {
    static let title: LocalizedStringResource = "Log a symptom"
    static let isDiscoverable = false
    static let authenticationPolicy: IntentAuthenticationPolicy = .requiresAuthentication

    @Parameter(title: "Symptom") var symptom: String
    @Parameter(title: "Severity") var severity: Int

    init() {}
    init(symptom: String, severity: Int) {
        self.symptom = symptom
        self.severity = severity
    }

    func perform() async throws -> some IntentResult {
        await GlanceActions.perform(.symptom(symptom, severity))
        return .result()
    }
}
