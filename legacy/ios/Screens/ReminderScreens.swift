import AnamnesisCore
import SwiftUI

/// Shows the exact text before anything is added.
struct AddRemindersSheet: View {
    let course: String
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var isPrivate = false
    @State private var isRefused = false
    @State private var account: String?

    var body: some View {
        let course = course
        NavigationStack {
            Loaded(course) { try await $0.course(id: course, today: Day.string(.now)) } content: { view in
                if let view { page(view) }
            }
            .navigationTitle("Add to reminders")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
        .task { account = await model.remindersAccount() }
    }

    @ViewBuilder private func page(_ view: CourseView) -> some View {
        let plan = Result { try MedicinePlan.make(view, isPrivate: isPrivate, now: .now) }
        switch plan {
        case .failure(let error):
            StepPage(title: "No reminder is possible", symbol: "bell.slash", tint: .orange) { Text(why(error as? MedicinePlan.Obstacle)) } actions: {
                Button { dismiss() } label: { Wide("Done") }.buttonStyle(.main)
            }
        case .success(let reminders):
            ActionPage(alwaysVisible: true) {
                VStack(alignment: .leading, spacing: 20) {
                    Text("Your phone will say").font(.title2.bold()).accessibilityAddTraits(.isHeader)
                    ForEach(Array(reminders.enumerated()), id: \.offset) { _, reminder in
                        Label {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(verbatim: reminder.line).font(.headline)
                                Text(verbatim: reminder.when).font(.subheadline).foregroundStyle(.secondary)
                            }
                        } icon: { Image(systemName: "bell").foregroundStyle(.tint) }
                            .accessibilityElement(children: .combine)
                    }
                    if !isPrivate, reminders.contains(where: { $0.lacksDose }) { Label("The dose is not known, so the reminder does not name one.", systemImage: "questionmark.circle").foregroundStyle(.orange) }
                    Label("Tick the reminder each time. If you do not, your phone may stay quiet the next day.", systemImage: "checkmark.circle")
                    Toggle("Only say: take your medicine", isOn: $isPrivate).frame(minHeight: 48)
                    VStack(alignment: .leading, spacing: 8) {
                        if let account { Text("Apple may copy your reminders to your account \(account) and to your other devices.") }
                        Text("Anamnesis does not keep a list of what you ticked.")
                        Text("A change made on another phone can take a while to arrive here. Open Anamnesis to be sure.")
                    }
                    .font(.footnote).foregroundStyle(.secondary)
                    if isRefused {
                        Text("Anamnesis has no access to your reminders.").font(.headline)
                        Button("Open Settings") { Platform.openSettings() }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(24).readableWidth()
            } actions: {
                AsyncButton {
                    if try await model.addReminders(course, isPrivate: isPrivate) { dismiss() } else { isRefused = true }
                } label: { Wide("Add to reminders") }.buttonStyle(.main)
            }
        }
    }

    private func why(_ obstacle: MedicinePlan.Obstacle?) -> LocalizedStringKey {
        switch obstacle {
        case .asNeeded: "You take this medicine only when you need it."
        case .noTimes: "We do not know at what time you take it. Open the medicine, tap “Different times” and add the times. Then try again."
        case .tooIrregular: "The Reminders app cannot repeat this plan exactly. A wrong reminder is worse than none."
        case .vagueDates: "We do not know the exact day on which it starts or changes. Open the medicine and correct the date. Then try again."
        case .notTaken, nil: "You do not take this medicine now."
        }
    }
}

extension MedicineReminder {
    /// "Every day, until 3 May 2026"
    var when: String {
        let often = switch rule {
        case .once: String(localized: "Once")
        case .days(1): String(localized: "Every day")
        case .days(let every): String(localized: "Every \(every) days")
        case .weekly(let days): days.map(\.name).formatted(.list(type: .and))
        }
        func text(_ day: String?) -> String? { day.flatMap { Day.date($0) }?.formatted(date: .abbreviated, time: .omitted) }
        let isLater = first.map { $0 > Day.string(.now) } ?? false
        return [often, isLater ? text(first).map { String(localized: "from \($0)") } : nil, rule == .once ? nil : text(last).map { String(localized: "until \($0)") }].compactMap { $0 }.joined(separator: ", ")
    }
}

/// On the page of a medicine.
struct RemindersSection: View {
    let view: CourseView
    @Environment(AppModel.self) private var model
    @State private var isAdding = false

    var body: some View {
        let state = model.medicines.states[view.course.id]
        if state != nil || [.active, .planned, .unknown].contains(view.status) {
            Section {
                switch state {
                case .on:
                    Label("In your Reminders app", systemImage: "bell.badge").font(.headline)
                    ForEach(Array(lines.enumerated()), id: \.offset) { _, line in Text(verbatim: line) }
                    AsyncButton("Remove the reminders", role: .destructive) { try await model.removeReminders(view.course.id) }
                case .missing:
                    Label("A reminder for this medicine is missing", systemImage: "bell.slash").foregroundStyle(.orange)
                    Button("Add it") { isAdding = true }
                    AsyncButton("I do not need it") { try await model.removeReminders(view.course.id) }
                case .newer:
                    Label("The Reminders app has a newer plan than this page", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
                    Text("It was changed on another phone. The change has not arrived here yet.")
                    AsyncButton("Look for changes now") { await model.syncNow(); try await model.updateMedicines() }
                    Button("Use the plan on this page") { isAdding = true }
                case nil:
                    Button { isAdding = true } label: { Label("Add to reminders", systemImage: "bell.badge").font(.headline).padding(.vertical, 6) }
                }
            } footer: {
                if state == .on { Text("A change made on another phone can take a while to arrive here. Open Anamnesis to be sure.") }
            }
            .sheet(isPresented: $isAdding) { AddRemindersSheet(course: view.course.id) }
        }
    }

    private var lines: [String] { ((try? MedicinePlan.make(view, isPrivate: false, now: .now)) ?? []).map { $0.line + ". " + $0.when } }
}
