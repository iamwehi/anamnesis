import AnamnesisCore
import SwiftUI

enum ScheduleChoice: Hashable, CaseIterable {
    case none, daily, meals, once, everyHours, everyDays, weekly, cycle, steps, asNeeded

    var label: LocalizedStringKey {
        switch self {
        case .none: "Not set"
        case .daily: "Daily, set times"
        case .meals: "Daily, with meals"
        case .once: "Once"
        case .everyHours: "Every few hours"
        case .everyDays: "Every few days"
        case .weekly: "On certain weekdays"
        case .cycle: "Days on, days off"
        case .steps: "Changing dose in steps"
        case .asNeeded: "Only when needed"
        }
    }

    init(_ schedule: Schedule?) {
        self = switch schedule?.kind {
        case nil: .none
        case .once: .once
        case .daily(let times, let meals): times.isEmpty && !meals.isEmpty ? .meals : .daily
        case .intervalHours: .everyHours
        case .intervalDays: .everyDays
        case .weekly: .weekly
        case .cycle: .cycle
        case .steps: .steps
        case .asNeeded: .asNeeded
        }
    }

    /// Starts empty wherever a guess could be mistaken for the prescription.
    var starter: ScheduleKind? {
        switch self {
        case .none: nil
        case .daily: .daily(times: ["08:00"], meals: [])
        case .meals: .daily(times: [], meals: [.breakfast])
        case .once: .once(time: nil)
        case .everyHours: .intervalHours(every: 8)
        case .everyDays: .intervalDays(every: 2, times: ["08:00"])
        case .weekly: .weekly(days: [.monday], times: ["08:00"])
        case .cycle: .cycle(daysOn: 21, daysOff: 7, times: ["08:00"])
        case .steps: .steps(steps: [], times: ["08:00"])
        case .asNeeded: .asNeeded(condition: "", minimumGapHours: nil, dailyMaximum: nil)
        }
    }
}

struct ScheduleFields: View {
    @Binding var schedule: Schedule?
    var choices = ScheduleChoice.allCases

    var body: some View {
        Picker("When", selection: Binding(get: { ScheduleChoice(schedule) }, set: { new in
            schedule = new.starter.map { Schedule(kind: $0, end: schedule?.end) }
        })) {
            ForEach(choices, id: \.self) { Text($0.label).tag($0) }
        }
        if let current = schedule {
            details(current.kind)
            if case .once = current.kind {} else { EndFields(end: Binding(get: { schedule?.end }, set: { schedule?.end = $0 })) }
        }
    }

    private func set(_ kind: ScheduleKind) { schedule?.kind = kind }

    @ViewBuilder private func details(_ kind: ScheduleKind) -> some View {
        switch kind {
        case .once(let time):
            TimesField(times: Binding(get: { time.map { [$0] } ?? [] }, set: { set(.once(time: $0.first)) }), limit: 1)
        case .daily(let times, let meals):
            if times.isEmpty && !meals.isEmpty {
                ForEach(Meal.choices, id: \.self) { meal in
                    Toggle(isOn: Binding(get: { meals.contains(meal) }, set: { isOn in
                        let next = Meal.choices.filter { $0 == meal ? isOn : meals.contains($0) }
                        if !next.isEmpty { set(.daily(times: [], meals: next)) }
                    })) { Text(meal.label) }
                }
            } else {
                TimesField(times: Binding(get: { times }, set: { set(.daily(times: $0, meals: meals)) }))
            }
        case .intervalHours(let every):
            Stepper("Every \(Int(every)) hours", value: Binding(get: { Int(every) }, set: { set(.intervalHours(every: UInt32($0))) }), in: 1...72)
        case .intervalDays(let every, let times):
            Stepper("Every \(Int(every)) days", value: Binding(get: { Int(every) }, set: { set(.intervalDays(every: UInt32($0), times: times)) }), in: 2...365)
            TimesField(times: Binding(get: { times }, set: { set(.intervalDays(every: every, times: $0)) }))
        case .weekly(let days, let times):
            ForEach(Weekday.choices, id: \.self) { day in
                Toggle(isOn: Binding(get: { days.contains(day) }, set: { isOn in
                    let next = Weekday.choices.filter { $0 == day ? isOn : days.contains($0) }
                    if !next.isEmpty { set(.weekly(days: next, times: times)) }
                })) { Text(day.label) }
            }
            TimesField(times: Binding(get: { times }, set: { set(.weekly(days: days, times: $0)) }))
        case .cycle(let on, let off, let times):
            Stepper("\(Int(on)) days on", value: Binding(get: { Int(on) }, set: { set(.cycle(daysOn: UInt32($0), daysOff: off, times: times)) }), in: 1...365)
            Stepper("\(Int(off)) days off", value: Binding(get: { Int(off) }, set: { set(.cycle(daysOn: on, daysOff: UInt32($0), times: times)) }), in: 1...365)
            TimesField(times: Binding(get: { times }, set: { set(.cycle(daysOn: on, daysOff: off, times: $0)) }))
        case .steps(let steps, let times):
            StepsField(steps: Binding(get: { steps }, set: { set(.steps(steps: $0, times: times)) }))
            TimesField(times: Binding(get: { times }, set: { set(.steps(steps: steps, times: $0)) }))
        case .asNeeded(let condition, let gap, let most):
            LabelledField("When is it needed?") {
                TextField("For example: for pain", text: Binding(get: { condition }, set: { set(.asNeeded(condition: $0, minimumGapHours: gap, dailyMaximum: most)) }))
            }
            CountField("Hours to leave between doses", Binding(get: { gap }, set: { set(.asNeeded(condition: condition, minimumGapHours: $0, dailyMaximum: most)) }))
            QuantityField("Most in one day, from the label", Binding(get: { most }, set: { set(.asNeeded(condition: condition, minimumGapHours: gap, dailyMaximum: $0)) }), units: QuantityField.doseUnits)
        }
    }
}

struct TimesField: View {
    @Binding var times: [String]
    var limit = 12

    var body: some View {
        ForEach(times.indices, id: \.self) { index in
            DatePicker("Time", selection: Binding(
                get: { (times.indices.contains(index) ? Day.date(.now, at: times[index]) : nil) ?? .now },
                set: { if times.indices.contains(index) { times[index] = Day.timeString($0) } }
            ), displayedComponents: .hourAndMinute)
            .swipeActions { Button("Remove", role: .destructive) { times.remove(at: index) } }
        }
        if times.count < limit {
            Button("Add a time", systemImage: "plus") { times.append("20:00") }
        }
    }
}

private struct StepsField: View {
    @Binding var steps: [DoseStep]
    @State private var dose: Quantity?
    @State private var days = 7

    var body: some View {
        ForEach(steps.indices, id: \.self) { index in
            Text(verbatim: steps[index].dose.text + " " + String(localized: "for \(Int(steps[index].days)) days"))
        }
        .onDelete { steps.remove(atOffsets: $0) }
        QuantityField("Dose of the next step", $dose, units: QuantityField.doseUnits).id(steps.count)
        Stepper("For \(days) days", value: $days, in: 1...365)
        Button("Add this step", systemImage: "plus") {
            guard let step = dose else { return }
            steps.append(DoseStep(dose: step, days: UInt32(days)))
            dose = nil
        }
        .disabled(dose == nil || dose?.unit.isEmpty == true)
    }
}

private struct EndFields: View {
    @Binding var end: ScheduleEnd?
    private enum Kind: Hashable { case none, date, days, doses }

    private var kind: Kind {
        switch end {
        case nil: .none
        case .on: .date
        case .afterDays: .days
        case .afterDoses: .doses
        }
    }

    var body: some View {
        Picker("Ends", selection: Binding(get: { kind }, set: { new in
            end = switch new {
            case .none: nil
            case .date: .on(date: Day.string(Day.adding(7, to: .now)))
            case .days: .afterDays(days: 7)
            case .doses: .afterDoses(doses: 10)
            }
        })) {
            Text("No end set").tag(Kind.none)
            Text("On a date").tag(Kind.date)
            Text("After some days").tag(Kind.days)
            Text("After some doses").tag(Kind.doses)
        }
        switch end {
        case .on(let day):
            DatePicker("Last day", selection: Binding(get: { Day.date(day) ?? .now }, set: { end = .on(date: Day.string($0)) }), displayedComponents: .date)
        case .afterDays(let days):
            Stepper("For \(Int(days)) days", value: Binding(get: { Int(days) }, set: { end = .afterDays(days: UInt32($0)) }), in: 1...3650)
        case .afterDoses(let doses):
            Stepper("For \(Int(doses)) doses", value: Binding(get: { Int(doses) }, set: { end = .afterDoses(doses: UInt32($0)) }), in: 1...3650)
        case nil: EmptyView()
        }
    }
}
