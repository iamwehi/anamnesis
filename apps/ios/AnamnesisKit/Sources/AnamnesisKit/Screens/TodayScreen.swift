import AnamnesisCore
import SwiftUI

struct DueCheckIn: Sendable, Identifiable {
    var symptom: Record
    var due: CheckIn
    var id: String { "\(due.symptom)/\(due.plannedFor)" }
}

struct TodayData: Sendable {
    var doses: [PlannedDose]
    var checkIns: [DueCheckIn]
    /// The version of each logged intake on screen, so that Undo cannot hit one that changed since.
    var intakes: [String: String]
    var appointments: [Record]
    var proposals: Int
    var conflicts: Int
    var asNeeded: [CourseView]

    static func load(_ core: any HealthCore, now: Date = .now, zone: TimeZone = .current) async throws -> TodayData {
        let today = Day.string(now, zone: zone)
        let appointments = try await core.list(kind: .appointment).filter { isUpcoming($0, now: now, zone: zone) }
        let doses = try await core.dosesForDay(day: today, timeZone: zone.identifier, now: now.timestamp)
        var intakes: [String: String] = [:]
        for id in doses.compactMap(\.intake) { intakes[id] = try await core.get(id: id)?.envelope.versionId }
        var checkIns: [DueCheckIn] = []
        for due in try await core.checkInsForDay(day: today, timeZone: zone.identifier, now: now.timestamp) {
            if let symptom = try await core.get(id: due.symptom) { checkIns.append(DueCheckIn(symptom: symptom, due: due)) }
        }
        return TodayData(
            doses: doses, checkIns: checkIns, intakes: intakes,
            appointments: appointments.sorted { ($0.body.date ?? .distantFuture) < ($1.body.date ?? .distantFuture) },
            proposals: try await core.proposals().count, conflicts: try await core.conflicts().count,
            asNeeded: try await core.courses(today: today).filter { view in
                guard view.status == .active, case .regimen(let regimen) = view.current?.body, case .asNeeded = regimen.schedule?.kind else { return false }
                return true
            })
    }

    /// Within 30 days. "In March" stays upcoming until March is over; an exact day until that day is over.
    static func isUpcoming(_ record: Record, now: Date, zone: TimeZone = .current) -> Bool {
        guard case .appointment(let appointment) = record.body, [.booked, .toBook].contains(appointment.status),
              let planned = appointment.plannedFor, let date = planned.startDate else { return false }
        let calendar = Day.calendar(zone), start = calendar.startOfDay(for: date)
        let end = switch planned.precision {
        case .month: calendar.date(byAdding: .month, value: 1, to: start)
        case .season: calendar.date(byAdding: .month, value: 3, to: start)
        case .year: calendar.date(byAdding: .year, value: 1, to: start)
        default: calendar.date(byAdding: .day, value: 1, to: start)
        }
        return (end ?? start) > now && date < Day.adding(30, to: now, zone: zone)
    }
}

struct TodayScreen: View {
    @Environment(AppModel.self) private var model
    @State private var isShowingSettings = false
    @State private var isAddingOneTime = false
    @State private var isCheckingWords = false
    @State private var partly: PlannedDose?
    @State private var skipping: PlannedDose?
    @State private var checkIn: DueCheckIn?
    @State private var extra: CourseView?
    /// Moves on at midnight and marks doses that have become due.
    @State private var clock = Date.now

    var body: some View {
        NavigationStack {
            Loaded(Day.minuteString(clock)) { try await TodayData.load($0) } content: { data in
                List {
                    notices(data)
                    doses(data)
                    if !data.checkIns.isEmpty { checkIns(data.checkIns) }
                    if !data.appointments.isEmpty {
                        Section("Coming up") { ForEach(data.appointments, id: \.id) { RecordLink(record: $0) } }
                    }
                }
                .insetGroups()
            }
            .refreshable { await model.syncNow() }
            .navigationTitle("Today")
            .routes()
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button("Log a one-time medicine", systemImage: "plus") { isAddingOneTime = true }
                }
                ToolbarItem(placement: .primaryAction) {
                    Button("Settings", systemImage: "gearshape") { isShowingSettings = true }
                }
            }
            .sheet(isPresented: $isShowingSettings) { SettingsScreen() }
            .sheet(isPresented: $isAddingOneTime) { OneTimeSheet() }
            .sheet(isPresented: $isCheckingWords) { WordsCheckSheet() }
            .sheet(item: $partly) { DoseSheet(dose: $0, status: .partlyTaken) }
            .sheet(item: $skipping) { DoseSheet(dose: $0, status: .skipped) }
            .sheet(item: $checkIn) { SymptomEntrySheet(symptom: $0.symptom) }
            .sheet(item: $extra) { AsNeededSheet(view: $0) }
            .task {
                while !Task.isCancelled {
                    try? await Task.sleep(for: .seconds(60))
                    clock = .now
                }
            }
        }
    }

    @ViewBuilder private func notices(_ data: TodayData) -> some View {
        if model.standing != .normal { Section { StandingNotice(standing: model.standing) } }
        if model.reconnect != nil || model.hasOldAccount || model.isWordsCheckDue || model.settings.recoveryNotSaved || data.conflicts > 0 || data.proposals > 0 || model.sync.problem != nil {
            Section {
                if model.settings.recoveryNotSaved {
                    VStack(alignment: .leading, spacing: 8) {
                        Label("Your recovery words were not checked", systemImage: "exclamationmark.triangle").font(.headline)
                        Text("They cannot be shown again. Check them now, or get new ones if you do not have them.")
                        Button("Check my words") { isCheckingWords = true }
                    }
                } else if model.isWordsCheckDue {
                    Button { isCheckingWords = true } label: { Label("Do you still have your recovery words?", systemImage: "list.number") }
                }
                if model.reconnect != nil || model.hasOldAccount {
                    NavigationLink(value: Route.reconnect) { Label(model.reconnect == nil ? "Decide about your old account" : "Add your other devices and agents again", systemImage: "laptopcomputer.and.iphone") }
                }
                if data.conflicts > 0 {
                    NavigationLink(value: Route.conflicts) { Label("Changed in two places: \(data.conflicts)", systemImage: "arrow.triangle.branch") }
                }
                if data.proposals > 0 {
                    NavigationLink(value: Route.proposals) { Label("Suggestions to check: \(data.proposals)", systemImage: "tray.full") }
                }
                if model.sync.problem != nil {
                    NavigationLink(value: Route.syncStatus) { Label("Sync needs attention", systemImage: "exclamationmark.icloud") }
                }
            }
        }
    }

    @ViewBuilder private func doses(_ data: TodayData) -> some View {
        Section("Medicines") {
            if data.doses.isEmpty { Text("Nothing is planned for today.").foregroundStyle(.secondary) }
            ForEach(data.doses) { dose in
                DoseRow(dose: dose, take: { take(dose, at: .now) })
                    .swipeActions(edge: .leading, allowsFullSwipe: true) {
                        if dose.intake == nil { Button("Take", systemImage: "checkmark") { take(dose, at: .now) }.tint(.green) }
                    }
                    .swipeActions(edge: .trailing) {
                        if dose.intake == nil {
                            Button("Skip", systemImage: "forward") { skipping = dose }.tint(.orange)
                            Button("Partly", systemImage: "circle.lefthalf.filled") { partly = dose }.tint(.indigo)
                        } else {
                            Button("Undo", systemImage: "arrow.uturn.backward") { undo(dose, data) }
                        }
                    }
                    .contextMenu {
                        if dose.intake == nil {
                            Button("Taken now", systemImage: "checkmark") { take(dose, at: .now) }
                            if Date(timestamp: dose.plannedFor) <= .now {
                                Button("Taken at the planned time", systemImage: "clock") { take(dose, at: Date(timestamp: dose.plannedFor)) }
                            }
                            Button("Partly taken", systemImage: "circle.lefthalf.filled") { partly = dose }
                            Button("Skip", systemImage: "forward") { skipping = dose }
                        } else {
                            Button("Undo", systemImage: "arrow.uturn.backward") { undo(dose, data) }
                        }
                    }
            }
            ForEach(data.asNeeded) { view in
                Button { extra = view } label: {
                    LabeledContent {
                        Text("Log").foregroundStyle(.tint)
                    } label: {
                        Text(view.course.title)
                        if case .regimen(let regimen) = view.current?.body, let schedule = regimen.schedule { Text(schedule.text) }
                    }
                }
                .foregroundStyle(.primary)
            }
        }
    }

    private func checkIns(_ items: [DueCheckIn]) -> some View {
        Section("How are you?") {
            ForEach(items) { item in
                Button { checkIn = item } label: {
                    HStack {
                        Label {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(item.due.name)
                                Text(clockText(item.due.plannedFor, approximate: item.due.approximate)).font(.subheadline).foregroundStyle(.secondary)
                            }
                        } icon: { Image(systemName: "waveform.path.ecg") }
                        Spacer()
                        if item.due.logged { Label("Logged", systemImage: "checkmark.circle.fill").foregroundStyle(.green) } else { Text("Log").foregroundStyle(.tint) }
                    }
                }
                .foregroundStyle(.primary)
            }
        }
    }

    private func take(_ dose: PlannedDose, at date: Date) {
        model.run { core in
            try await core.log(dose, status: .taken, amount: dose.dose, at: date)
            Platform.announce(String(localized: "Logged as taken"))
        }
    }

    private func undo(_ dose: PlannedDose, _ data: TodayData) {
        guard let intake = dose.intake, let version = data.intakes[intake] else { return }
        model.run { try await $0.markError(id: intake, versionId: version) }
    }
}

extension PlannedDose: Identifiable { public var id: String { regimen + "/" + String(plannedFor) } }
extension CourseView: Identifiable { public var id: String { course.envelope.id } }

extension Problem {
    static var noProduct: Problem {
        Problem(title: String(localized: "Which product is it?"), message: String(localized: "This medicine has no product yet. Open it, correct its instructions and choose a product. Then log the dose."))
    }
}

extension HealthCore {
    /// Writes the intake into the same collection as its medicine.
    func log(_ dose: PlannedDose, status: IntakeStatus, amount: Quantity?, at date: Date, reason: String? = nil) async throws {
        guard let intake = Writing.intake(dose, status: status, amount: amount, at: date, reason: reason) else { throw Problem.noProduct }
        let course = try await required(dose.course)
        _ = try await create(draft: Draft(.intake(value: intake), collection: course.envelope.collection))
    }
}

/// "Around" when the time is only a stand-in for a meal or a missing time.
func clockText(_ time: Int64, approximate: Bool) -> String {
    let text = Date(timestamp: time).formatted(date: .omitted, time: .shortened)
    return approximate ? String(localized: "Around \(text)") : text
}

struct DoseRow: View {
    let dose: PlannedDose
    let take: () -> Void
    @Environment(\.dynamicTypeSize) private var size

    private var time: String { clockText(dose.plannedFor, approximate: dose.approximate) }

    var body: some View {
        // The state goes below the name when the text is very large.
        let layout = size.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 12)) : AnyLayout(HStackLayout(spacing: 12))
        layout {
            VStack(alignment: .leading, spacing: 2) {
                Text(dose.name).font(.headline)
                Text([time, dose.dose?.text ?? String(localized: "Dose not known")].joined(separator: " · ")).font(.subheadline).foregroundStyle(.secondary)
            }
            if !size.isAccessibilitySize { Spacer(minLength: 0) }
            switch dose.state {
            case .upcoming, .notLogged:
                if dose.state == .notLogged { Text(dose.state.label).font(.caption).foregroundStyle(.secondary) }
                Button("Take", action: take).buttonStyle(.bordered).buttonBorderShape(.capsule).accessibilityLabel("Take \(dose.name)")
            case .taken: state("checkmark.circle.fill", .green)
            case .partlyTaken: state("circle.lefthalf.filled", .indigo)
            case .skipped: state("forward.circle", .orange)
            }
        }
        .alignmentGuide(.listRowSeparatorLeading) { _ in 0 }
        .accessibilityElement(children: .contain)
    }

    private func state(_ symbol: String, _ color: Color) -> some View {
        Label(dose.state.name, systemImage: symbol).font(.subheadline).foregroundStyle(color)
    }
}

/// Skipped or partly taken: how much, and why.
struct DoseSheet: View {
    let dose: PlannedDose
    let status: IntakeStatus
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var amount: Quantity?
    @State private var reason = ""
    @State private var checks = FormChecks()

    init(dose: PlannedDose, status: IntakeStatus) {
        self.dose = dose
        self.status = status
        // Only the unit is filled in. The amount is what this sheet asks.
        _amount = State(initialValue: status == .partlyTaken ? dose.dose.map { Quantity(value: "", unit: $0.unit, comparator: nil) } : nil)
    }

    var body: some View {
        NavigationStack {
            Form {
                if status == .partlyTaken {
                    Section {
                        QuantityField("How much did you take?", $amount, units: QuantityField.doseUnits)
                    } footer: {
                        if let planned = dose.dose { Text("Planned: \(planned.text)") }
                    }
                }
                Section { LabelledField("Why") { TextField("Optional", text: $reason, axis: .vertical) } }
            }
            .formStyle(.grouped)
            .environment(checks)
            .navigationTitle(status == .skipped ? Text("Skip \(dose.name)") : Text("Partly taken"))
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    AsyncButton("Save") {
                        let taken = amount?.value.isEmpty == false ? amount : nil
                        try await model.core.log(dose, status: status, amount: taken, at: .now, reason: reason)
                        dismiss()
                    }
                    .disabled(!checks.isReady)
                }
            }
        }
        .presentationDetents([.medium, .large])
    }
}

/// A dose of a medicine taken only when needed. The label's own limits are shown word for word, not judged.
struct AsNeededSheet: View {
    let view: CourseView
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var amount: Quantity?
    @State private var date = FuzzyDate.minute(.now)
    @State private var reason = ""
    @State private var checks = FormChecks()

    private var regimen: Regimen? { if case .regimen(let regimen) = view.current?.body { regimen } else { nil } }

    init(view: CourseView) {
        self.view = view
        if case .regimen(let regimen) = view.current?.body { _amount = State(initialValue: regimen.dose) } else { _amount = State(initialValue: nil) }
    }

    var body: some View {
        NavigationStack {
            Form {
                if let schedule = regimen?.schedule { Section("Instructions") { Text(schedule.text) } }
                Section {
                    QuantityField("Amount", $amount, units: QuantityField.doseUnits)
                    DateField("When", $date, choices: [.minute, .day])
                    LabelledField("Why") { TextField("Optional", text: $reason, axis: .vertical) }
                }
            }
            .formStyle(.grouped)
            .environment(checks)
            .navigationTitle(view.course.title)
            .inlineTitle()
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    AsyncButton("Save") {
                        guard let product = regimen?.product ?? view.product?.envelope.id else { throw Problem.noProduct }
                        let intake = Intake(
                            product: product, course: view.id, regimen: view.current?.envelope.id, plannedFor: nil, happenedAt: date, status: .taken,
                            amount: amount, reason: reason.isEmpty ? nil : .text(term: Term(reason)), effect: nil)
                        _ = try await model.core.create(draft: Draft(.intake(value: intake), collection: view.course.envelope.collection))
                        dismiss()
                    }
                    .disabled(!checks.isReady)
                }
            }
        }
    }
}
