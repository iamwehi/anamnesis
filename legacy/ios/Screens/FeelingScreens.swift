import AnamnesisCore
import AnamnesisGlance
import Charts
import SwiftUI

/// "How do I feel?": the symptom, how strong it is, saved. Everything else is optional.
struct FeelingSheet: View {
    /// Set when it starts from the page of a symptom.
    var symptom: Record?
    /// Also called when something was noted.
    var onDone: () -> Void = {}
    @Environment(\.dismiss) private var dismiss
    @State private var chosen: FeelingChoice?
    @State private var isTyping = false

    var body: some View {
        NavigationStack {
            Group {
                if let symptom { StrengthPage(choice: FeelingChoice(name: symptom.title, record: symptom)) { close() } } else {
                    FeelingChoices(choose: { chosen = $0 }, type: { isTyping = true })
                        .navigationDestination(item: $chosen) { choice in StrengthPage(choice: choice) { close() } }
                        .navigationDestination(isPresented: $isTyping) { OtherFeeling { close() } }
                }
            }
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
        }
    }

    private func close() {
        onDone()
        dismiss()
    }
}

private struct FeelingChoices: View {
    let choose: (FeelingChoice) -> Void
    let type: () -> Void
    @Environment(\.dynamicTypeSize) private var size

    private struct Content: Sendable { var recent: [FeelingChoice]; var common: [FeelingChoice] }

    var body: some View {
        Loaded { core in
            let all = try await FeelingChoice.load(core)
            return Content(recent: all.recent, common: all.common)
        } content: { data in
            ScrollView {
                VStack(alignment: .leading, spacing: 24) {
                    if !data.recent.isEmpty { group("Lately", data.recent, isFilled: true) }
                    group("Often", data.common, isFilled: false)
                    Button(action: type) { Label("Something else", systemImage: "keyboard").font(.title3.weight(.semibold)).frame(maxWidth: .infinity, minHeight: 60) }.buttonStyle(.bordered)
                }
                .padding(20).readableWidth()
            }
        }
        .navigationTitle("How do you feel?")
    }

    private func group(_ title: LocalizedStringKey, _ choices: [FeelingChoice], isFilled: Bool) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(title).font(.headline).foregroundStyle(.secondary).accessibilityAddTraits(.isHeader)
            LazyVGrid(columns: size.isAccessibilitySize ? [GridItem(.flexible())] : [GridItem(.adaptive(minimum: 150), spacing: 12)], spacing: 12) {
                ForEach(choices) { choice in
                    Button { choose(choice) } label: {
                        Text(verbatim: choice.name).font(.title3.weight(.semibold)).multilineTextAlignment(.center).padding(12).frame(maxWidth: .infinity, minHeight: 68)
                            .foregroundStyle(.primary).background(.tint.opacity(isFilled ? 0.18 : 0.08), in: .rect(cornerRadius: 18)).contentShape(.rect(cornerRadius: 18))
                    }
                    .buttonStyle(.plain)
                }
            }
        }
    }
}

private struct OtherFeeling: View {
    let onDone: () -> Void
    @State private var name = ""
    @State private var chosen: FeelingChoice?
    @FocusState private var isTyping: Bool
    @Environment(AppModel.self) private var model
    @Environment(\.dynamicTypeSize) private var size

    private var isEmpty: Bool { name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    var body: some View {
        ActionPage(alwaysVisible: true) {
            VStack(alignment: .leading, spacing: 20) {
                // Above the keyboard is no room for a large title and the field.
                if !size.isAccessibilitySize { Text("What do you feel?").font(.title.bold()).accessibilityAddTraits(.isHeader) }
                TextField("For example: itching", text: $name).font(.title3).padding(16).background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 14))
                    .focused($isTyping).submitLabel(.continue).onSubmit { go() }
                EmergencyNote(text: name)
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(24).readableWidth()
        } actions: {
            Button(action: go) { Wide("Continue") }.buttonStyle(.main).disabled(isEmpty)
        }
        .navigationTitle(size.isAccessibilitySize ? Text("What do you feel?") : Text(verbatim: ""))
        .inlineTitle()
        .onAppear { isTyping = true }
        .navigationDestination(item: $chosen) { choice in StrengthPage(choice: choice, onDone: onDone) }
    }

    private func go() {
        guard !isEmpty else { return }
        model.run { core in chosen = FeelingChoice(name: name, record: FeelingChoice.find(name, in: try await core.list(kind: .symptom))) }
    }
}

/// A fixed sentence from this phone under words of an emergency. The AI has no part in it.
struct EmergencyNote: View {
    let text: String
    var body: some View {
        if let note = emergencyNote(message: text) {
            Label { Text(verbatim: note).font(.headline) } icon: { Image(systemName: "phone.fill").foregroundStyle(.red) }
                .padding(14).frame(maxWidth: .infinity, alignment: .leading).background(.red.opacity(0.12), in: .rect(cornerRadius: 14))
        }
    }
}

struct StrengthPage: View {
    let choice: FeelingChoice
    let onDone: () -> Void
    @Environment(AppModel.self) private var model
    @State private var note: FeelingNote?

    var body: some View {
        Group { if let note { StrengthForm(note: note, onDone: onDone) } else { Color.clear } }
            .onAppear { if note == nil, let core = try? model.core { note = FeelingNote(core: core, choice: choice) } }
    }
}

private struct StrengthForm: View {
    let note: FeelingNote
    let onDone: () -> Void
    @Environment(AppModel.self) private var model
    @State private var text = ""
    @State private var date = Date.now
    @FocusState private var isTyping: Bool

    var body: some View {
        // "Saved" and "Undo" are in view with every text size and on a small phone.
        ActionPage(alwaysVisible: true) {
            VStack(alignment: .leading, spacing: 18) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: note.name).font(.title.bold()).accessibilityAddTraits(.isHeader)
                    Text("How strong is it now?").font(.title3).foregroundStyle(.secondary)
                }
                EmergencyNote(text: note.name)
                StrengthScale(value: note.strength) { value in
                    model.run { _ in
                        let isNew = note.entry == nil
                        try await note.choose(value)
                        if isNew { date = note.date }
                        Platform.announce(String(localized: "Saved"))
                    }
                }
                if note.entry != nil { saved }
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(.horizontal, 24).padding(.vertical, 8).readableWidth()
        } actions: {
            if note.entry != nil {
                // The keyboard leaves little room on a small phone. What is typed must stay in view.
                if !isTyping { HStack {
                    Label("Saved", systemImage: "checkmark.circle.fill").font(.title3.bold()).foregroundStyle(.green)
                    Spacer(minLength: 0)
                    AsyncButton("Undo") { try await note.undo(); text = "" }.buttonStyle(.bordered).controlSize(.large)
                } }
                AsyncButton { try await note.change(note: text, date: date); onDone() } label: { Wide("Done") }.buttonStyle(.main)
            }
        }
        .inlineTitle()
        // Closed in another way: what was typed is kept.
        .onDisappear { if note.entry != nil { model.run { _ in try await note.change(note: text, date: date) } } }
    }

    private var saved: some View {
        VStack(alignment: .leading, spacing: 12) {
            TextField("Add a note, if you like", text: $text, axis: .vertical).lineLimit(1...6).focused($isTyping).padding(14).background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 14))
            EmergencyNote(text: text)
            DatePicker("When", selection: $date, in: ...Date.now).frame(minHeight: 48)
            Toggle("It is gone", isOn: Binding(get: { note.isGone }, set: { gone in model.run { _ in try await note.setGone(gone) } })).frame(minHeight: 48)
        }
    }
}

/// One tap. Every group has its word, and the numbers are large enough to hit.
struct StrengthScale: View {
    let value: Int?
    let choose: (Int) -> Void
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Strength.groups, id: \.lowerBound) { group in
                let layout = size.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 6)) : AnyLayout(HStackLayout(spacing: 12))
                layout {
                    Text(verbatim: Strength.word(group.lowerBound)).font(.headline).frame(width: size.isAccessibilitySize ? nil : 92, alignment: .leading).accessibilityHidden(true)
                    HStack(spacing: 8) { ForEach(Array(group), id: \.self) { button($0) } }
                }
            }
        }
    }

    private func button(_ number: Int) -> some View {
        let isChosen = number == value
        return Button { choose(number) } label: {
            Text(number, format: .number).font(.title2.weight(.semibold)).monospacedDigit().minimumScaleFactor(0.5).lineLimit(1)
                .frame(maxWidth: .infinity, minHeight: 52)
                .foregroundStyle(isChosen ? AnyShapeStyle(.white) : AnyShapeStyle(.primary))
                .background(isChosen ? AnyShapeStyle(Brand.fill) : AnyShapeStyle(.tint.opacity(0.08 + Double(number) * 0.025)), in: .rect(cornerRadius: 14))
                .contentShape(.rect(cornerRadius: 14))
        }
        .buttonStyle(.plain)
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
        .accessibilityLabel("\(number) of 10, \(Strength.word(number))")
        .accessibilityAddTraits(isChosen ? .isSelected : [])
    }
}

// MARK: My health now

struct SymptomGlanceRow: View {
    let glance: SymptomGlance
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let layout = size.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8)) : AnyLayout(HStackLayout(spacing: 12))
        layout {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: glance.symptom.title).font(.headline)
                Text(verbatim: line).font(.subheadline).foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            SmallChart(series: glance.series).frame(width: 110, height: 40).accessibilityHidden(true)
        }
        .padding(.vertical, 4)
        .accessibilityElement(children: .combine)
    }

    private var line: String {
        let day = glance.last.date.formatted(Date.RelativeFormatStyle(presentation: .named, unitsStyle: .wide, capitalizationContext: .unknown))
        let isToday = Day.string(glance.last.date) == Day.string(.now), ago = Day.between(glance.last.date, .now)
        let when = isToday ? String(localized: "today") : ago == 1 ? String(localized: "yesterday") : day
        return String(localized: "\(glance.last.severity) of 10, \(Strength.word(glance.last.severity).lowercased())") + ", " + when
    }
}

/// The last 30 days. A day without a note stays empty and is never bridged by the line.
struct SmallChart: View {
    let series: SymptomSeries

    var body: some View {
        let today = Day.calendar(.current).startOfDay(for: .now)
        Chart {
            // Zero, so that a small line is not read as a strong one.
            RuleMark(y: .value("Strength", 0)).foregroundStyle(.gray.opacity(0.35)).lineStyle(StrokeStyle(lineWidth: 1))
            ForEach(series.days) { day in
                LineMark(x: .value("Date", day.date), y: .value("Strength", day.highest), series: .value("Run", day.run)).lineStyle(StrokeStyle(lineWidth: 2, lineCap: .round))
                PointMark(x: .value("Date", day.date), y: .value("Strength", day.highest)).symbolSize(10)
            }
            .foregroundStyle(.tint)
        }
        .chartXScale(domain: Day.adding(1 - SymptomGlance.days, to: today)...today)
        .chartYScale(domain: 0...10)
        .chartXAxis(.hidden).chartYAxis(.hidden)
    }
}

// MARK: A reminder to note it

struct FeelingReminderSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var time = Day.date(.now, at: "19:00") ?? .now
    @State private var isRefused = false
    @State private var account: String?

    var body: some View {
        NavigationStack {
            ActionPage(alwaysVisible: true) {
                VStack(alignment: .leading, spacing: 20) {
                    Text("Your phone will say").font(.title2.bold()).accessibilityAddTraits(.isHeader)
                    Label { Text(verbatim: MedicineReminder.feeling(at: Day.timeString(time)).line).font(.headline) } icon: { Image(systemName: "bell").foregroundStyle(.tint) }
                    DatePicker("Every day at", selection: $time, displayedComponents: .hourAndMinute).frame(minHeight: 48)
                    Label("Tick the reminder each time. If you do not, your phone may stay quiet the next day.", systemImage: "checkmark.circle")
                    if let account { Text("Apple may copy your reminders to your account \(account) and to your other devices.").font(.footnote).foregroundStyle(.secondary) }
                    if isRefused {
                        Text("Anamnesis has no access to your reminders.").font(.headline)
                        Button("Open Settings") { Platform.openSettings() }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(24).readableWidth()
            } actions: {
                AsyncButton { if try await model.addFeelingReminder(at: Day.timeString(time)) { dismiss() } else { isRefused = true } } label: { Wide("Add to reminders") }.buttonStyle(.main)
            }
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
        .task { account = await model.remindersAccount() }
    }
}
