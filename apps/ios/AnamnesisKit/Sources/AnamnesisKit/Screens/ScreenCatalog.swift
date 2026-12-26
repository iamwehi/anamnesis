#if DEBUG
import AnamnesisCore
import SwiftUI

/// Every screen by name, so previews and tests can show each one with demo data.
package enum ScreenCatalog: String, CaseIterable, Sendable {
    case welcome, firstScan, confirmPasskey, offerPasskey, othersMustSignOut, serverRestored
    case home, medicines, newMedicine, course, changeDose
    case add, addAllergy, saved, feeling, lateEntries, symptoms, symptom, symptomEntry, care, appointment, visit, advice
    case records, allergies, implants, measurements, results, scan, document, found, check
    case appleHealth, daily
    case summary, agents, approve, agentConsent, settings, privateAI, appLock, editor, history
    case standing, account, addPasskey, signOutElsewhere, signOut, deleteAccount, calendar, aiConsent, chat, approval

    @MainActor package func view(model: AppModel, lock: AppLock = AppLock(isOn: { false }, authenticate: { true })) -> some View {
        content.environment(model).environment(lock)
    }

    @MainActor @ViewBuilder private var content: some View {
        switch self {
        case .welcome: WelcomeScreen()
        case .firstScan: NavigationStack { FirstScanScreen() }
        case .confirmPasskey: ConfirmPasskeyScreen {}
        case .offerPasskey: OfferPasskeyScreen()
        case .othersMustSignOut: SignOutElsewhereScreen(reason: .needsRepair)
        case .serverRestored: SignOutElsewhereScreen(reason: .serverRestored)
        case .home: HomeScreen()
        case .medicines: stack { MedicinesScreen() }
        case .newMedicine: NewMedicineSheet()
        case .course: first(.course) { CourseScreen(id: $0.id) }
        case .changeDose: FirstCourse { ChangeSheet(view: $0, change: .decrease) }
        case .add: AddSheet()
        case .addAllergy: RecordEditor(adding: .allergy)
        case .saved: first(.allergy) { SavedPage(records: [$0], onUndone: {}, onDone: {}) }
        case .feeling: FeelingSheet()
        case .lateEntries: stack { LateEntriesScreen() }
        case .symptoms: stack { SymptomsScreen() }
        case .symptom: first(.symptom) { SymptomScreen(id: $0.id) }
        case .symptomEntry: first(.symptom) { FeelingSheet(symptom: $0) }
        case .care: stack { CareScreen() }
        case .appointment: first(.appointment) { AppointmentScreen(id: $0.id) }
        case .visit: first(.visit) { VisitScreen(id: $0.id) }
        case .advice: stack { AdviceScreen() }
        case .records: RecordsScreen()
        case .allergies: stack { SectionScreen(kind: .allergy) }
        case .implants: stack { SectionScreen(kind: .implant) }
        case .measurements: stack { SectionScreen(kind: .measurement) }
        case .results: stack { GroupScreen(group: .results) }
        case .scan: ScanSheet()
        case .document: first(.document) { DocumentScreen(id: $0.id) }
        case .found: NavigationStack {
                Loaded { try await $0.list(kind: .document).first?.id } content: { id in
                    if let id { FindingsFlow(source: .document(id), unreadable: ["The second dose is smudged."]) {} }
                }
            }
        case .check: stack { CheckScreen() }
        case .summary: stack { SummaryScreen() }
        case .agents: stack { AgentsScreen() }
        case .approve: ApproveSheet()
        case .agentConsent: stack { ApprovalScreen(preview: PairingPreview(pairing: "demo", name: "Example assistant", code: "DEMO-0000-DEMO-0000")) {} }
        case .settings: SettingsScreen()
        case .privateAI: stack { PrivateAIScreen() }
        case .appLock: stack { AppLockScreen() }
        case .appleHealth: stack { AppleHealthScreen() }
        case .daily: stack { DailyScreen() }
        case .editor: RecordEditor(adding: .labResult)
        case .history: first(.condition) { HistoryScreen(id: $0.id) }
        case .standing: stack { StandingScreen() }
        case .account: stack { AccountScreen() }
        case .addPasskey: stack { AddPasskeyScreen() }
        case .signOutElsewhere: stack { SignOutElsewhereScreen() }
        case .signOut: stack { SignOutScreen() }
        case .deleteAccount: stack { DeleteAccountScreen() }
        case .calendar: stack { CalendarScreen() }
        case .aiConsent: NavigationStack { AIConsent {} refuse: {} }
        case .chat: ChatSheet()
        case .approval: ApprovalSheet(request: ApprovalRequest(id: "a", items: (1...100).map { ApprovalItem(record: "r\($0 / 2)", versionId: "v\($0)", title: "Condition \($0 / 2)", kind: .condition, date: ["2025", "2025-02", "2025-02-03", nil][$0 % 4], earlier: $0 % 2 == 1) })) { _, _ in }
        }
    }

    @MainActor private func stack(@ViewBuilder _ content: @escaping () -> some View) -> some View { NavigationStack { content().routes() } }
    @MainActor private func first(_ kind: RecordKind, @ViewBuilder _ content: @escaping (Record) -> some View) -> some View {
        NavigationStack {
            Loaded { try await $0.list(kind: kind).first } content: { record in if let record { content(record) } }.routes()
        }
    }
}

private struct FirstCourse<Content: View>: View {
    @ViewBuilder let content: (CourseView) -> Content
    var body: some View { Loaded { try await $0.courses(today: Day.string(.now)).first } content: { if let view = $0 { content(view) } } }
}
#endif
