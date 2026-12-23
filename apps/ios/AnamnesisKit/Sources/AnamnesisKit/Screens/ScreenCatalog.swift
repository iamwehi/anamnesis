#if DEBUG
import AnamnesisCore
import SwiftUI

/// Every screen by name, so previews and tests can show each one with demo data.
package enum ScreenCatalog: String, CaseIterable, Sendable {
    case welcome, recoveryWords, locked, recoveryUnlock, join, compareWords
    case today, medicines, newMedicine, oneTime, course, changeDose
    case symptoms, symptom, symptomEntry, care, appointment, visit, advice
    case records, allergies, implants, measurements, addDocument, document, review, proposals
    case ask, summary, conflicts, devices, approve, agentConsent, sync, settings, editor, history
    case standing, stolen, replacing, replaced, theftReview, move, moving, moved, reconnect, wordsCheck, passkeys, calendar, delete

    @MainActor package func view(model: AppModel, lock: AppLock = AppLock(isOn: { false }, authenticate: { true })) -> some View {
        content.environment(model).environment(lock)
    }

    @MainActor @ViewBuilder private var content: some View {
        switch self {
        case .welcome: WelcomeScreen()
        case .recoveryWords: RecoveryWordsScreen(words: Self.words, title: "Recovery words", intro: "Write these words on paper, in this order. They open your record if you lose this device.", doneLabel: "Done") {} extra: {}
        case .locked: LockedScreen()
        case .recoveryUnlock: RecoveryUnlockScreen()
        case .join: JoinScreen()
        case .compareWords: CompareWordsScreen(words: "copper willow anchor violet marble otter")
        case .today: TodayScreen()
        case .medicines: MedicinesScreen()
        case .newMedicine: NewMedicineSheet()
        case .oneTime: OneTimeSheet()
        case .course: first(.course) { CourseScreen(id: $0.id) }
        case .changeDose: FirstCourse { ChangeSheet(view: $0, change: .decrease) }
        case .symptoms: SymptomsScreen()
        case .symptom: first(.symptom) { SymptomScreen(id: $0.id) }
        case .symptomEntry: first(.symptom) { SymptomEntrySheet(symptom: $0) }
        case .care: CareScreen()
        case .appointment: first(.appointment) { AppointmentScreen(id: $0.id) }
        case .visit: first(.visit) { VisitScreen(id: $0.id) }
        case .advice: stack { AdviceScreen() }
        case .records: RecordsScreen()
        case .allergies: stack { SectionScreen(kind: .allergy) }
        case .implants: stack { SectionScreen(kind: .implant) }
        case .measurements: stack { SectionScreen(kind: .measurement) }
        case .addDocument: AddDocumentSheet()
        case .document: first(.document) { DocumentScreen(id: $0.id) }
        case .review: NavigationStack {
                Loaded { core in (try await core.list(kind: .document).first?.id, try await core.proposals().map(\.proposed.id)) } content: { data in
                    if let document = data.0 { ReviewScreen(document: document, ids: Array(data.1.suffix(1)), unreadable: ["The second dose is smudged."]) {} }
                }
            }
        case .proposals: stack { ProposalsScreen() }
        case .ask: stack { AskScreen() }
        case .summary: stack { SummaryScreen() }
        case .conflicts: stack { ConflictsScreen() }
        case .devices: stack { DevicesScreen() }
        case .approve: ApproveSheet()
        case .agentConsent: stack { ApprovalScreen(preview: PairingPreview(pairing: "demo", isAgent: true, name: "Example assistant", code: "DEMO-0000-DEMO-0000")) {} }
        case .sync: stack { SyncScreen() }
        case .settings: SettingsScreen()
        case .editor: RecordEditor(adding: .labResult)
        case .history: first(.condition) { HistoryScreen(id: $0.id) }
        case .standing: stack { StandingScreen() }
        case .stolen: StolenDeviceFlow()
        case .replacing: ReplacingScreen(pending: PendingReplacement(newWords: Self.words, sent: false))
        case .replaced: ReplacedScreen(reconnect: Reconnect(devices: [], agents: []))
        case .theftReview: stack { TheftReviewScreen() }
        case .move: MoveFlow()
        case .moving: MovingScreen(pending: PendingMove(newWords: nil))
        case .moved: MovedScreen(result: MoveResult(reconnect: Reconnect(devices: [], agents: []), missingFiles: ["Example scan"]))
        case .reconnect: stack { ReconnectScreen() }
        case .wordsCheck: WordsCheckSheet()
        case .passkeys: stack { PasskeysScreen() }
        case .calendar: stack { CalendarScreen() }
        case .delete: DeleteAccountSheet()
        }
    }

    private static let words = "amber river canoe lantern meadow violin copper basil orbit thunder velvet pillow"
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
