import AnamnesisCore
import SwiftUI

/// Off until the user turns it on. The permission is asked at that moment, for events and reminders separately.
struct CalendarScreen: View {
    @Environment(AppModel.self) private var model
    @State private var asking: Copying?
    @State private var turningOff: CalendarKind?
    @State private var refused: Set<CalendarKind> = []
    @State private var problem: Problem?
    @State private var isWorking = false

    private struct Copying: Identifiable { var kind: CalendarKind; var account: String; var id: String { kind.rawValue } }
    private var choices: CalendarChoices { model.settings.calendar }

    var body: some View {
        Form {
            Section {
                Toggle("Appointments in the calendar", isOn: main(.event))
                if refused.contains(.event) { denied("Anamnesis has no full access to your calendar.") }
            } footer: {
                Text("Anamnesis makes its own calendar and touches no other. iOS asks for full access, because an app cannot make or remove its own calendar without it. Appointments get an alert the day before and one hour before.")
            }
            Section {
                Toggle("Things to do in the Reminders app", isOn: main(.reminder))
                if refused.contains(.reminder) { denied("Anamnesis has no access to your reminders.") }
            } footer: {
                Text("Appointments that you still have to book, and advice with a date.")
            }
            if choices.any {
                Section {
                    Toggle("Show details", isOn: option(\.details)).disabled(choices.allowsCopies)
                } footer: {
                    if choices.allowsCopies { Text("Details stay hidden, because these entries are copied to an online account.") }
                    else { Text("Off: entries say only “Health appointment”. On: also the kind, the clinic, what to prepare and your questions. Other apps on this device may be able to read them. Diagnoses, reasons and notes are never added.") }
                }
                if !model.calendarReport.calendarDeleted.isEmpty {
                    Section {
                        Text("You deleted the Anamnesis calendar or list. Nothing is added until you turn this off and on again.")
                    }
                }
                Section { FootnoteRow("Changes go one way: from Anamnesis to the calendar. If you change or delete an entry there, it is left alone, and the appointment here shows it.") }
            }
        }
        .formStyle(.grouped).scrollDismissesKeyboard(.interactively)
        .disabled(isWorking)
        .navigationTitle("Reminders and calendar")
        .inlineTitle()
        .problemAlert($problem)
        .task(id: model.revision) { await look() }
        .alert("Copy entries to \(asking?.account ?? "")?", isPresented: Binding(get: { asking != nil }, set: { if !$0 { asking = nil } }), presenting: asking) { asking in
            Button("Go on with hidden details") { work { try await turnOn(asking.kind, allowingCopies: true) } }
            Button("Do not use the calendar", role: .cancel) {}
        } message: { asking in
            Text("This device has no calendar of its own. Every entry would be copied to your account “\(asking.account)” and to all devices that use it. Entries would only say “Health appointment”, with date and time.")
        }
        .confirmationDialog(turningOff == .reminder ? "Remove the Anamnesis list from Reminders?" : "Remove the Anamnesis calendar?", isPresented: Binding(get: { turningOff != nil }, set: { if !$0 { turningOff = nil } }), titleVisibility: .visible, presenting: turningOff) { kind in
            Button("Turn off and remove", role: .destructive) { work { try await model.turnOffCalendar([kind]) } }
        } message: { _ in Text("Everything in it is removed, also what you added there yourself. Your record does not change.") }
    }

    private func denied(_ text: LocalizedStringKey) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(text).font(.subheadline)
            Button("Open Settings") { Platform.openSettings() }
        }
    }

    private func look() async {
        var result: Set<CalendarKind> = []
        for kind in CalendarKind.allCases where choices.isOn(kind) || refused.contains(kind) {
            if await model.calendarAccess(kind) == .refused { result.insert(kind) }
        }
        refused = result
    }

    private func work(_ action: @escaping @MainActor () async throws -> Void) {
        isWorking = true
        Task {
            do { try await action() } catch { problem = Problem(error) }
            await look()
            isWorking = false
        }
    }

    private func main(_ kind: CalendarKind) -> Binding<Bool> {
        Binding(get: { choices.isOn(kind) }, set: { new in
            guard new else { turningOff = kind; return }
            work {
                try await turnOn(kind)
            }
        })
    }

    private func turnOn(_ kind: CalendarKind, allowingCopies: Bool = false) async throws {
        switch try await model.turnOnCalendar(kind, allowingCopies: allowingCopies) {
        case .done: break
        case .refused: refused.insert(kind)
        case .copied(let account): asking = Copying(kind: kind, account: account)
        }
    }

    private func option(_ key: WritableKeyPath<CalendarChoices, Bool>) -> Binding<Bool> {
        Binding(get: { choices[keyPath: key] }, set: { new in
            model.settings.calendar[keyPath: key] = new
            work { try await model.updateCalendar() }
        })
    }
}

/// After a scan that found an appointment.
struct CalendarOffer: View {
    @Environment(AppModel.self) private var model
    @State private var account: String?
    @State private var isRefused = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if model.settings.calendar.events {
                Label("It is in your calendar too.", systemImage: "calendar.badge.checkmark").font(.body)
            } else {
                AsyncButton { try await turnOn() } label: { Label("Add to calendar", systemImage: "calendar.badge.plus").labelStyle(RowLabels()).frame(maxWidth: .infinity) }.buttonStyle(.bordered).buttonBorderShape(.roundedRectangle(radius: 20)).controlSize(.large)
                Text("Your calendar then shows “Health appointment” for this one and later ones.").font(.footnote).foregroundStyle(.secondary)
            }
            if isRefused {
                Text("Anamnesis has no full access to your calendar.").font(.footnote)
                Button("Open Settings") { Platform.openSettings() }
            }
        }
        .alert("Copy entries to \(account ?? "")?", isPresented: Binding(get: { account != nil }, set: { if !$0 { account = nil } })) {
            Button("Go on with hidden details") { model.run(withoutCore: { try await turnOn(allowingCopies: true) }) }
            Button("Do not use the calendar", role: .cancel) {}
        } message: { Text("This phone has no calendar of its own, so your account gets a copy of every entry. Entries only say “Health appointment”.") }
    }

    private func turnOn(allowingCopies: Bool = false) async throws {
        switch try await model.turnOnCalendar(.event, allowingCopies: allowingCopies) {
        case .done: isRefused = false
        case .refused: isRefused = true
        case .copied(let name): account = name
        }
    }
}

/// On an appointment that the user changed or deleted in the Calendar app. Nothing happens without a tap.
struct CalendarDifference: View {
    let record: Record
    @Environment(AppModel.self) private var model

    private var found: (key: String, touch: CalendarTouch)? {
        CalendarKind.allCases.lazy.map { CalendarPlan.appointmentKey(record.id, $0) }.compactMap { key in model.calendarReport.touched[key].map { (key, $0) } }.first
    }

    var body: some View {
        if let (key, touch) = found {
            Section {
                switch touch {
                case .deleted:
                    Text("You deleted this appointment in your calendar. It is still booked here.")
                    AsyncButton("Put it back in the calendar") { try await model.restoreInCalendar(key) }
                case .edited(let stored):
                    if stored.isCompleted { Text("You ticked this off in the Reminders app. It is still open here.") }
                    else { Text("You changed this appointment in your calendar.") }
                    if stored.item.kind == .event, let planned = planned(stored.item.when), planned != current {
                        AsyncButton("Change it here to \(planned.text)") {
                            guard case .appointment(var appointment) = record.body else { return }
                            appointment.plannedFor = planned
                            _ = try await model.core.update(id: record.id, baseVersionId: record.envelope.versionId, draft: Draft(changing: record, to: .appointment(value: appointment)))
                            try await model.restoreInCalendar(key)
                        }
                    }
                    AsyncButton("Use the appointment as it is here") { try await model.restoreInCalendar(key) }
                }
            } header: { Text("Different in your calendar") }
        }
    }

    private var current: FuzzyDate? { if case .appointment(let appointment) = record.body { appointment.plannedFor } else { nil } }

    private func planned(_ when: CalendarItem.When) -> FuzzyDate? {
        switch when {
        case .none: nil
        case .day(let day): FuzzyDate(start: day, end: nil, precision: .day, timeZone: nil)
        case .time(let start, _, let zone): .minute(start, zone: zone)
        }
    }
}
