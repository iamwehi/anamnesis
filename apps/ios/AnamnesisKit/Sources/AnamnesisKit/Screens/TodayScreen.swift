import AnamnesisCore
import SwiftUI

/// The doses of everybody, and what needs attention.
struct TodayScreen: View {
    @Environment(AppModel.self) private var model
    @State private var day: Date?
    @State private var chosen: ChosenSlot?
    @State private var chosenPlan: ChosenPlan?
    @State private var path: [Route] = []
    @State private var asks = false
    @State private var scans = false

    private var date: String? { day.map(Clock.date) }

    var body: some View {
        NavigationStack(path: $path) {
            Loaded(date ?? "today") { [date] in try Read.json(try $0.day(date: date), as: DayPlan.self) } content: { plan in
                List {
                    if !model.readable.isEmpty { starts }
                    Notices()
                    ForEach(plan.people) { one in
                        Section {
                            ForEach(one.slots) { row in
                                Button { chosen = ChosenSlot(person: one.person, row: row) } label: { SlotRowView(row: row) }.foregroundStyle(.primary)
                                    .disabled(!one.person.canWrite && row.slot.entries.isEmpty)
                            }
                            ForEach(one.asNeeded) { row in
                                Button { chosenPlan = ChosenPlan(person: one.person, row: row) } label: { AsNeededRowView(row: row, day: day == nil ? nil : plan.date) }.foregroundStyle(.primary).disabled(!one.person.canWrite)
                            }
                            if one.slots.isEmpty, one.asNeeded.isEmpty { Text("No doses are planned.").foregroundStyle(.secondary) }
                        } header: {
                            NavigationLink(value: Route.person(one.person.id)) { PersonLabel(person: one.person) }.foregroundStyle(.primary).textCase(nil)
                        }
                    }
                    if plan.people.isEmpty {
                        ContentUnavailableView { Label("Who is this record for?", systemImage: "person.badge.plus") } description: { Text("Add yourself or someone you care for.") } actions: { AddPersonButton().buttonStyle(.main) }
                    }
                }
                .insetGroups()
                .navigationTitle(day == nil ? String(localized: "Today") : Clock.shortDay(plan.date))
            }
            .refreshable { await model.syncNow() }
            .inlineTitle()
            .routes()
            .toolbar {
                ToolbarItemGroup(placement: .cancellationAction) {
                    Button("Day before", systemImage: "chevron.left") { move(-1) }
                    Button("Day after", systemImage: "chevron.right") { move(1) }
                    if day != nil { Button("Today") { day = nil } }
                }
                ToolbarItem(placement: .primaryAction) {
                    Button("Log", systemImage: "plus") { model.isLogging = true }.disabled(model.writable.isEmpty).accessibilityIdentifier("log")
                }
            }
            .sheet(isPresented: $asks) { PickPersonSheet(people: model.readable) { path.append(.chat($0.id)) } }
            .sheet(isPresented: $scans) { AttachSheet(person: nil, about: nil) { path.append(.record(person: $0, record: $1)) } }
            .sheet(item: $chosen) { SlotSheet(person: $0.person, slot: $0.row.slot.id, first: $0.row) }
            .sheet(item: $chosenPlan) { TakeSheet(person: $0.person, medicine: $0.row.plan.medicine ?? "", name: $0.row.plan.medicineName, plan: $0.row.plan.regimen) }
        }
    }

    /// What begins with one tap.
    private var starts: some View {
        Section {
            Button {
                // With one person there is nobody to confuse them with.
                if model.readable.count == 1, let only = model.readable.first { path.append(.chat(only.id)) } else { asks = true }
            } label: { Label("Ask", systemImage: "bubble.left.and.text.bubble.right") }.accessibilityIdentifier("ask")
            if !model.writable.isEmpty { Button { scans = true } label: { Label("Scan a document", systemImage: "doc.viewfinder") }.accessibilityIdentifier("scan") }
        }
    }

    private func move(_ days: Int) {
        let next = Calendar.current.date(byAdding: .day, value: days, to: day ?? .now) ?? .now
        day = Calendar.current.isDateInToday(next) ? nil : next
    }
}
private struct ChosenSlot: Identifiable { var person: PersonInfo; var row: SlotRow; var id: String { person.id + row.id } }
private struct ChosenPlan: Identifiable { var person: PersonInfo; var row: AsNeededRow; var id: String { person.id + row.id } }

private struct Notices: View {
    @Environment(AppModel.self) private var model
    var body: some View {
        let status = model.status
        Section {
            ForEach(model.people.filter(\.pending)) { person in PendingRow(person: person) }
            ForEach(status?.problems ?? [], id: \.self) { trouble in
                Label { Text(verbatim: [trouble.person.flatMap(model.person)?.name, trouble.text].compactMap { $0 }.joined(separator: ": ").asSentence) } icon: { Image(systemName: "exclamationmark.shield").foregroundStyle(.orange) }
            }
            ForEach(model.broken, id: \.self) { one in Label { Text(verbatim: one.why.asSentence) } icon: { Image(systemName: "exclamationmark.triangle").foregroundStyle(.red) } }
            ForEach(model.people.filter { $0.conflicts > 0 }) { person in
                NavigationLink(value: Route.conflicts(person.id)) { Label { Text("\(person.name): \(person.conflicts) entries contradict each other") } icon: { Image(systemName: "arrow.triangle.branch").foregroundStyle(.orange) } }
            }
            ForEach(model.people.filter(\.damaged)) { person in Label { Text("\(person.name): part of the record is damaged, so something may be missing here.") } icon: { Image(systemName: "exclamationmark.triangle").foregroundStyle(.red) } }
            // Someone else may have logged a dose that is still "not logged" here.
            if let status, status.server != nil, let problem = model.syncProblem {
                Label { VStack(alignment: .leading) { Text("What others wrote may be missing here."); if status.unsent > 0 { Text("\(status.unsent) changes are only on this phone.") }; Text(verbatim: problem.message).font(.footnote).foregroundStyle(.secondary) } } icon: { Image(systemName: "exclamationmark.icloud").foregroundStyle(.orange) }
            }
            if model.mayRemind != .allowed, !model.people.isEmpty {
                NavigationLink(value: Route.reminders) { Label { VStack(alignment: .leading) { Text("Reminders are off").font(.headline); Text("This phone cannot remind you until you allow notifications.").font(.footnote).foregroundStyle(.secondary) } } icon: { Image(systemName: "bell.slash").foregroundStyle(.orange) } }
            }
            if let status, !status.backedUp, !model.people.isEmpty {
                NavigationLink(value: Route.backup) { Label { VStack(alignment: .leading) { Text("Not backed up").font(.headline); Text("If you lose this phone, the records are gone.").font(.footnote).foregroundStyle(.secondary) } } icon: { Image(systemName: "externaldrive.badge.exclamationmark").foregroundStyle(.orange) } }
            }
        }
    }
}

private struct PendingRow: View {
    let person: PersonInfo
    @Environment(AppModel.self) private var model
    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Someone wants to share a record with you.").font(.headline)
            Text("Everyone in it can see who the others are and who wrote what.").font(.footnote).foregroundStyle(.secondary)
            Beside(spacing: 12) {
                AsyncButton("Accept") { let id = person.id; try await model.write { try $0.accept(person: id) } }.buttonStyle(.main)
                AsyncButton("Refuse", role: .destructive) { let id = person.id; try await model.write { try $0.leave(person: id) } }.buttonStyle(.bordered)
            }
        }
        .padding(.vertical, 6)
    }
}

struct SlotState: View {
    let state: String
    let text: String
    /// Always a symbol and words, never only a colour.
    static func symbol(_ state: String) -> (String, Color) {
        switch state {
        case "taken": ("checkmark.circle.fill", .green)
        case "skipped": ("minus.circle.fill", .secondary)
        case "upcoming": ("circle", .secondary)
        case "logged_twice": ("2.circle.fill", .orange)
        case "conflict": ("exclamationmark.triangle.fill", .orange)
        default: ("circle.dotted", .orange)
        }
    }
    var body: some View {
        let (symbol, color) = Self.symbol(state)
        HStack(spacing: 6) {
            Image(systemName: symbol).foregroundStyle(color).accessibilityHidden(true)
            Text(verbatim: text.prefix(1).uppercased() + text.dropFirst())
        }
        .font(.subheadline)
    }
}

private struct SlotRowView: View {
    let row: SlotRow
    var body: some View {
        Beside(spacing: 12) {
            Text(verbatim: Clock.time(row.slot.local)).font(.headline.monospacedDigit()).frame(minWidth: 62, alignment: .leading)
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: row.slot.medicineName ?? String(localized: "Unknown medicine")).font(.headline)
                if !row.dose.isEmpty { Text(verbatim: row.dose).foregroundStyle(.secondary) }
                if row.slot.regimenConflict { Text("The plans contradict each other").font(.footnote).foregroundStyle(.secondary) }
                SlotState(state: row.slot.state, text: row.state)
            }
            Spacer(minLength: 0)
        }
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
    }
}
private struct AsNeededRowView: View {
    let row: AsNeededRow
    /// Nil today.
    let day: String?
    var body: some View {
        Beside(spacing: 12) {
            Image(systemName: "hand.raised").frame(minWidth: 62, alignment: .leading).accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: row.plan.medicineName ?? String(localized: "Unknown medicine")).font(.headline)
                Text("When needed: \(row.dose)").foregroundStyle(.secondary)
                Counted(plan: row.plan, day: day)
            }
            Spacer(minLength: 0)
        }
        .contentShape(.rect)
        .accessibilityElement(children: .combine)
    }
}
/// Two numbers next to each other, and no conclusion.
private struct Counted: View {
    let plan: AsNeeded
    var day: String?
    var body: some View {
        let logged = day.map { String(localized: "Logged on \(Clock.shortDay($0)): \(plan.loggedToday)") } ?? String(localized: "Logged today: \(plan.loggedToday)")
        Text(plan.maxPerDay.map { logged + String(localized: ". Prescribed at most: \($0) a day") } ?? logged).font(.subheadline)
    }
}

/// One dose: what is logged already, then what to add.
struct SlotSheet: View {
    let person: PersonInfo
    let slot: String
    let first: SlotRow
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var now: SlotNow?
    @State private var asksAgain = false
    @State private var differs = false
    @State private var amount = ""
    @State private var time = Date.now
    @State private var isOtherTime = false
    @State private var reason = ""
    @State private var skips = false

    private var current: Slot { now?.slot ?? first.slot }
    /// Of the plan as it is now, not as it was when the sheet opened.
    private var dose: String { now?.slot == nil ? first.dose : now?.dose ?? "" }
    private var authors: [String] { now?.authors ?? first.authors }
    private func amount(_ i: Int) -> String {
        let all = now?.amounts ?? first.amounts
        return all.indices.contains(i) && !all[i].isEmpty ? ": " + all[i] : ""
    }

    var body: some View {
        NavigationStack {
            Form {
                ForPersonSection(person: person)
                Section {
                    LabeledContent("Medicine", value: current.medicineName ?? String(localized: "Unknown medicine"))
                    LabeledContent("Planned", value: Clock.moment(current.local))
                    if !dose.isEmpty { LabeledContent("Dose", value: dose) }
                }
                if !current.entries.isEmpty {
                    Section("Logged already") {
                        ForEach(Array(current.entries.enumerated()), id: \.offset) { i, entry in
                            NavigationLink(value: Route.record(person: person.id, record: entry.id)) {
                                VStack(alignment: .leading, spacing: 2) {
                                    Text(verbatim: entry.taken ? String(localized: "Taken") + amount(i) : String(localized: "Skipped")).font(.headline)
                                    if let other = entry.otherMedicine { Text("Another medicine: \(other)") }
                                    Text(verbatim: Clock.moment(entry.local) + " · " + (authors.indices.contains(i) ? authors[i] : "")).font(.subheadline).foregroundStyle(.secondary)
                                }
                            }
                        }
                    }
                }
                if person.canWrite {
                    if !skips {
                        Section {
                            Toggle("Another amount than planned", isOn: $differs)
                            if differs { TextField("Such as 25 mg", text: $amount).accessibilityIdentifier("amount") }
                            Toggle("Taken at another time", isOn: $isOtherTime)
                            if isOtherTime { DatePicker("Time", selection: $time, in: ...Date.now) }
                        }
                        Section {
                            AsyncButton { try await take() } label: { Wide(current.entries.isEmpty ? "Taken" : "Log one more dose") }.buttonStyle(.main).accessibilityIdentifier("take")
                            Button { skips = true } label: { Wide("Not taken") }.buttonStyle(.bordered)
                        }
                        .listRowBackground(Color.clear).listRowInsets(EdgeInsets()).listRowSeparator(.hidden)
                    } else {
                        Section { TextField("Reason (optional)", text: $reason, axis: .vertical) }
                        Section {
                            AsyncButton { try await skip() } label: { Wide("Save as skipped") }.buttonStyle(.main)
                            Button { skips = false } label: { Wide("Back") }.buttonStyle(.bordered)
                        }
                        .listRowBackground(Color.clear).listRowInsets(EdgeInsets()).listRowSeparator(.hidden)
                    }
                }
            }
            .formStyle(.grouped)
            .navigationTitle("Dose")
            .inlineTitle()
            .routes()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
            .task(id: model.revision) { await load() }
        }
    }

    private func load() async {
        let (person, slot) = (person.id, slot)
        now = try? await model.get { try $0.slot(person: person, slot: slot) }
    }
    /// The entries on this screen go along. If there are more by now, the core refuses and the screen shows them.
    private func take() async throws {
        guard let medicine = current.medicine else { throw Problem(title: String(localized: "Unknown medicine"), message: String(localized: "This plan points to a medicine that is not here yet.")) }
        let (person, slot, known) = (person.id, slot, current.entries.map(\.id))
        let amount = amount.trimmingCharacters(in: .whitespaces)
        if differs, amount.isEmpty { throw Problem(title: String(localized: "Write the amount"), message: String(localized: "Or turn off “Another amount than planned”.")) }
        let other = differs ? amount : nil, shown = dose.isEmpty ? nil : dose, at = isOtherTime ? Clock.utc(time) : nil
        do { _ = try await model.write { try $0.take(person: person, medicine: medicine, slot: slot, dose: other, shown: shown, instant: at, note: nil, known: known) } } catch { await load(); throw error }
        dismiss()
    }
    private func skip() async throws {
        let (person, slot, known, why) = (person.id, slot, current.entries.map(\.id), reason.isEmpty ? nil : reason)
        do { _ = try await model.write { try $0.skip(person: person, slot: slot, reason: why, known: known) } } catch { await load(); throw error }
        dismiss()
    }
}

/// A dose without a slot.
struct TakeSheet: View {
    let person: PersonInfo
    let medicine: String
    let name: String?
    /// The plan it was chosen from. Without one, any plan of this medicine that is taken when needed.
    var plan: String?
    var saved: (() -> Void)?
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var amount = ""
    @State private var time = Date.now
    @State private var isOtherTime = false
    @State private var note = ""
    @State private var row: AsNeededRow?
    private var dose: String { row?.dose ?? "" }

    var body: some View {
        NavigationStack {
            Form {
                ForPersonSection(person: person)
                Section {
                    LabeledContent("Medicine", value: name ?? String(localized: "Unknown medicine"))
                    if let row { Counted(plan: row.plan) }
                    TextField(dose.isEmpty ? String(localized: "Amount, such as 25 mg") : String(localized: "Amount: \(dose), or type another"), text: $amount).accessibilityIdentifier("amount")
                    Toggle("Taken at another time", isOn: $isOtherTime)
                    if isOtherTime { DatePicker("Time", selection: $time, in: ...Date.now) }
                    TextField("Note (optional)", text: $note, axis: .vertical)
                }
                Section {
                    AsyncButton {
                        let (person, medicine) = (person.id, medicine)
                        let other = amount.trimmingCharacters(in: .whitespaces), shown = dose.isEmpty ? nil : dose, at = isOtherTime ? Clock.utc(time) : nil, note = note.isEmpty ? nil : note
                        _ = try await model.write { try $0.take(person: person, medicine: medicine, slot: nil, dose: other.isEmpty ? nil : other, shown: shown, instant: at, note: note, known: []) }
                        dismiss()
                        saved?()
                    } label: { Wide("Taken") }.buttonStyle(.main).accessibilityIdentifier("take")
                }
                .listRowBackground(Color.clear).listRowInsets(EdgeInsets())
            }
            .formStyle(.grouped)
            .navigationTitle("Dose")
            .inlineTitle()
            .task(id: model.revision) {
                // Always of today, because the dose is.
                let day: DayPlan? = try? await model.get { try $0.day(date: nil) }
                guard let day else { return }
                row = day.people.first { $0.id == person.id }?.asNeeded.first { plan == nil ? $0.plan.medicine == medicine : $0.plan.regimen == plan }
            }
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
        }
    }
}
