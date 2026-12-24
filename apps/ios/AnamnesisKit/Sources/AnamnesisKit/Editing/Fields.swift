import AnamnesisCore
import SwiftUI

/// Fields whose typed text cannot be stored yet. Saving waits for them, so a dose is never dropped without a word.
@MainActor @Observable final class FormChecks {
    private var unreadable: Set<UUID> = []
    var isReady: Bool { unreadable.isEmpty }
    func set(_ field: UUID, isReadable: Bool) {
        if isReadable { unreadable.remove(field) } else { unreadable.insert(field) }
    }
}

extension Binding where Value: Sendable {
    /// Shows "" for nothing and stores nothing for "".
    @MainActor static func optionalText(_ source: Binding<String?>) -> Binding<String> where Value == String {
        Binding<String>(get: { source.wrappedValue ?? "" }, set: { source.wrappedValue = $0.isEmpty ? nil : $0 })
    }

    /// Editing the words drops the codes: they described the old words.
    @MainActor static func text(_ source: Binding<Term>) -> Binding<String> where Value == String {
        Binding<String>(get: { source.wrappedValue.text }, set: { text in
            guard text != source.wrappedValue.text else { return }
            source.wrappedValue = Term(text: text, language: source.wrappedValue.language, codes: [])
        })
    }

    @MainActor static func optionalText(_ source: Binding<Term?>) -> Binding<String> where Value == String {
        Binding<String>(get: { source.wrappedValue?.text ?? "" }, set: { text in
            guard text != source.wrappedValue?.text ?? "" else { return }
            source.wrappedValue = text.isEmpty ? nil : Term(text: text, language: source.wrappedValue?.language, codes: [])
        })
    }
}

extension EnvironmentValues {
    /// Set by the forms for something new, not by corrections.
    @Entry var isNewRecord = false
}

/// The one thing that a form needs. In a new record it is ready for typing, and it says that the rest can wait.
struct NeededField<Field: View>: View {
    let label: LocalizedStringKey
    var hint: LocalizedStringKey?
    let field: Field
    init(_ label: LocalizedStringKey, hint: LocalizedStringKey? = "This is enough. The rest is optional.", @ViewBuilder field: () -> Field) { self.label = label; self.hint = hint; self.field = field() }
    init(_ label: LocalizedStringKey, hint: LocalizedStringKey? = "This is enough. The rest is optional.", _ term: Binding<Term>) where Field == TextField<Text> {
        self.init(label, hint: hint) { TextField(label, text: .text(term), axis: .vertical) }
    }
    @Environment(\.isNewRecord) private var isNew
    @FocusState private var isTyping: Bool

    var body: some View {
        LabelledField(label) {
            field.focused($isTyping)
            if isNew, let hint { Text(hint).font(.footnote).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true) }
        }
        .onAppear { if isNew { isTyping = true } }
    }
}

struct TermField: View {
    let label: LocalizedStringKey
    @Binding var term: Term
    init(_ label: LocalizedStringKey, _ term: Binding<Term>) { self.label = label; _term = term }
    var body: some View { LabelledField(label) { TextField(label, text: .text($term), axis: .vertical) } }
}

struct OptionalField: View {
    let label: LocalizedStringKey
    let text: Binding<String>
    @MainActor init(_ label: LocalizedStringKey, _ text: Binding<String?>) { self.label = label; self.text = .optionalText(text) }
    @MainActor init(_ label: LocalizedStringKey, _ term: Binding<Term?>) { self.label = label; text = .optionalText(term) }
    var body: some View { LabelledField(label) { TextField("Optional", text: text, axis: .vertical).accessibilityLabel(label) } }
}

/// A caption above its field, so the meaning stays visible once something is typed.
struct LabelledField<Content: View>: View {
    let label: LocalizedStringKey
    let content: Content
    init(_ label: LocalizedStringKey, @ViewBuilder content: () -> Content) { self.label = label; self.content = content() }

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label).font(.caption).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true).accessibilityHidden(true)
            content
        }
    }
}

struct ChoicePicker<Value: Choice>: View {
    let label: LocalizedStringKey
    @Binding var selection: Value
    var choices = Value.choices
    init(_ label: LocalizedStringKey, _ selection: Binding<Value>, choices: [Value] = Value.choices) {
        self.label = label; _selection = selection; self.choices = choices
    }
    var body: some View {
        Picker(label, selection: $selection) { ForEach(choices, id: \.self) { Text($0.label).tag($0) } }
    }
}

struct OptionalChoicePicker<Value: Choice>: View {
    let label: LocalizedStringKey
    @Binding var selection: Value?
    init(_ label: LocalizedStringKey, _ selection: Binding<Value?>) { self.label = label; _selection = selection }
    var body: some View {
        Picker(label, selection: $selection) {
            Text("Not set").tag(Value?.none)
            ForEach(Value.choices, id: \.self) { Text($0.label).tag(Value?.some($0)) }
        }
    }
}

struct QuantityField: View {
    let label: LocalizedStringKey
    @Binding var quantity: Quantity?
    let suggestedUnits: [String]
    let allowsNegative: Bool
    /// For results that can be a plain number. The user has to say so: a forgotten unit must not pass for "none".
    let allowsNoUnit: Bool
    @State private var hasNoUnit: Bool
    @Environment(FormChecks.self) private var checks
    @State private var id = UUID()
    @State private var number: String
    @State private var unit: String

    init(_ label: LocalizedStringKey, _ quantity: Binding<Quantity?>, units: [String] = [], allowsNegative: Bool = false, allowsNoUnit: Bool = false) {
        self.label = label
        self.allowsNegative = allowsNegative
        self.allowsNoUnit = allowsNoUnit
        let startsWithout = allowsNoUnit && quantity.wrappedValue?.unit == Quantity.noUnit
        _hasNoUnit = State(initialValue: startsWithout)
        _quantity = quantity
        suggestedUnits = units
        _number = State(initialValue: quantity.wrappedValue.map { DecimalText.display($0.value) } ?? "")
        _unit = State(initialValue: startsWithout ? "" : quantity.wrappedValue?.unit ?? "")
    }

    private var isEmpty: Bool { number.trimmingCharacters(in: .whitespaces).isEmpty }
    private var value: String? { DecimalText.normalise(number, allowsNegative: allowsNegative) }
    private var trimmedUnit: String {
        let text = unit.trimmingCharacters(in: .whitespaces)
        return text.isEmpty && hasNoUnit ? Quantity.noUnit : text
    }
    private var isReadable: Bool { isEmpty || (value != nil && !trimmedUnit.isEmpty) }

    var body: some View {
        LabelledField(label) {
            HStack {
                TextField("Amount", text: $number).keyboard(allowsNegative ? .signed : .decimal).frame(maxWidth: 120).accessibilityLabel(label)
                TextField(hasNoUnit ? "No unit" : "Unit", text: $unit).autocorrectionDisabled()
                if !suggestedUnits.isEmpty {
                    Menu {
                        ForEach(suggestedUnits, id: \.self) { suggestion in Button(suggestion) { unit = suggestion } }
                        if allowsNoUnit { Button("No unit") { hasNoUnit = true; unit = "" } }
                    } label: {
                        Label("Choose a unit", systemImage: "chevron.up.chevron.down").labelStyle(.iconOnly)
                    }
                }
            }
            if !isEmpty, value == nil {
                Text("Write a plain number, such as 2 or 0\(DecimalText.display("."))5.").font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            } else if !isEmpty, trimmedUnit.isEmpty {
                Text(allowsNoUnit ? "Add the unit, or choose No unit." : "Add a unit, such as mg or tablet.").font(.caption).foregroundStyle(.red).fixedSize(horizontal: false, vertical: true)
            }
        }
        .onChange(of: number) { store() }
        .onChange(of: unit) {
            if !unit.isEmpty { hasNoUnit = false }
            store()
        }
        .onChange(of: hasNoUnit) { store() }
        // A proposal can arrive with a number and no unit. The stored value is left alone until it is edited.
        .onAppear { checks.set(id, isReadable: quantity?.unit.isEmpty != true) }
        .onDisappear { checks.set(id, isReadable: true) }
    }

    private func store() {
        checks.set(id, isReadable: isReadable)
        let next = value.map { Quantity(value: $0, unit: trimmedUnit, comparator: quantity?.comparator) }
        if quantity != next { quantity = next }
    }
}

extension QuantityField {
    static let doseUnits = ["mg", "µg", "g", "mL", "tablet", "capsule", "drop", "puff", "IU"]
}

/// A date that can be as vague as the user's memory.
struct DateField: View {
    let label: LocalizedStringKey
    @Binding var value: FuzzyDate?
    let isRequired: Bool
    let choices: [Precision]

    init(_ label: LocalizedStringKey, _ value: Binding<FuzzyDate?>, choices: [Precision] = [.minute, .day, .month, .season, .year]) {
        self.label = label; _value = value; isRequired = false; self.choices = choices
    }
    init(_ label: LocalizedStringKey, _ value: Binding<FuzzyDate>, choices: [Precision] = Precision.choices) {
        self.label = label
        _value = Binding(get: { value.wrappedValue }, set: { if let new = $0 { value.wrappedValue = new } })
        isRequired = true
        self.choices = choices
    }

    private var precision: Binding<Precision?> {
        Binding(get: { value?.precision }, set: { new in
            value = new.map { FuzzyDate.make(value?.startDate ?? .now, precision: $0) }
        })
    }

    private var date: Binding<Date> {
        Binding(get: { value?.startDate ?? .now }, set: { value = .make($0, precision: value?.precision ?? .day) })
    }

    var body: some View {
        Picker(label, selection: precision) {
            if !isRequired { Text("Not set").tag(Precision?.none) }
            ForEach(choices, id: \.self) { Text($0.label).tag(Precision?.some($0)) }
        }
        switch value?.precision {
        case .minute: DatePicker("When", selection: date).environment(\.timeZone, value?.zone ?? .current)
        case .day: DatePicker("When", selection: date, displayedComponents: .date)
        case .month: HStack { monthPicker; yearPicker }
        case .season: HStack { seasonPicker; yearPicker }
        case .year: yearPicker
        case .unknown, nil: EmptyView()
        }
    }

    private var calendar: Calendar { Day.calendar(value?.zone ?? .current) }

    private func part(_ component: Calendar.Component) -> Binding<Int> {
        Binding(get: { calendar.component(component, from: date.wrappedValue) }, set: { new in
            var parts = calendar.dateComponents([.year, .month], from: date.wrappedValue)
            if component == .year { parts.year = new } else { parts.month = new }
            parts.day = 1
            if let changed = calendar.date(from: parts) { date.wrappedValue = changed }
        })
    }

    private var yearPicker: some View {
        let last = calendar.component(.year, from: .now) + 10
        return Picker("Year", selection: part(.year)) {
            ForEach((1900...last).reversed(), id: \.self) { Text(verbatim: String($0)).tag($0) }
        }
    }
    private var monthPicker: some View {
        Picker("Month", selection: part(.month)) {
            ForEach(1...12, id: \.self) { Text(verbatim: calendar.standaloneMonthSymbols[$0 - 1]).tag($0) }
        }
    }
    private var seasonPicker: some View {
        Picker("Season", selection: part(.month)) {
            ForEach([3, 6, 9, 12], id: \.self) { first in
                Text(verbatim: calendar.shortStandaloneMonthSymbols[first - 1] + "–" + calendar.shortStandaloneMonthSymbols[(first + 1) % 12]).tag(first)
            }
        }
    }
}

struct CountField: View {
    let label: LocalizedStringKey
    @Binding var value: UInt32?
    @Environment(FormChecks.self) private var checks
    @State private var id = UUID()
    @State private var text: String

    init(_ label: LocalizedStringKey, _ value: Binding<UInt32?>) {
        self.label = label; _value = value
        _text = State(initialValue: value.wrappedValue.map(String.init) ?? "")
    }

    var body: some View {
        LabelledField(label) { TextField("Optional", text: $text).keyboard(.number).accessibilityLabel(label) }
            .onChange(of: text) {
                value = DecimalText.normalise(text).flatMap(UInt32.init)
                checks.set(id, isReadable: text.isEmpty || value != nil)
            }
            .onDisappear { checks.set(id, isReadable: true) }
    }
}

/// Lines of text, such as triggers or things to bring.
struct LinesField: View {
    let label: LocalizedStringKey
    let add: LocalizedStringKey
    @Binding var lines: [String]
    init(_ label: LocalizedStringKey, add: LocalizedStringKey, _ lines: Binding<[String]>) { self.label = label; self.add = add; _lines = lines }

    var body: some View {
        ForEach(lines.indices, id: \.self) { index in
            TextField(label, text: Binding(get: { lines.indices.contains(index) ? lines[index] : "" }, set: { if lines.indices.contains(index) { lines[index] = $0 } }), axis: .vertical)
        }
        .onDelete { lines.remove(atOffsets: $0) }
        Button(add, systemImage: "plus") { lines.append("") }
    }
}

extension Binding where Value == [Term] {
    @MainActor var lines: Binding<[String]> {
        let source = self
        return Binding<[String]>(get: { source.wrappedValue.map(\.text) }, set: { lines in
            let old = source.wrappedValue
            source.wrappedValue = lines.enumerated().map { index, text in
                if old.indices.contains(index), old[index].text == text { return old[index] }
                return old.first { $0.text == text } ?? Term(text: text, language: nil, codes: [])
            }
        })
    }
}

// MARK: Links to other records

struct ReferenceField: View {
    let label: LocalizedStringKey
    let kinds: [RecordKind]
    @Binding var selection: String?
    init(_ label: LocalizedStringKey, _ kinds: [RecordKind], _ selection: Binding<String?>) { self.label = label; self.kinds = kinds; _selection = selection }

    var body: some View {
        NavigationLink {
            ReferenceList(title: label, kinds: kinds, isSingle: true, selection: Binding(get: { selection.map { [$0] } ?? [] }, set: { selection = $0.last }))
        } label: {
            LabeledContent(label) { ReferenceNames(ids: selection.map { [$0] } ?? []) }
        }
    }
}

struct ReferencesField: View {
    let label: LocalizedStringKey
    let kinds: [RecordKind]
    @Binding var selection: [String]
    init(_ label: LocalizedStringKey, _ kinds: [RecordKind], _ selection: Binding<[String]>) { self.label = label; self.kinds = kinds; _selection = selection }

    var body: some View {
        NavigationLink {
            ReferenceList(title: label, kinds: kinds, isSingle: false, selection: $selection)
        } label: {
            LabeledContent(label) { ReferenceNames(ids: selection) }
        }
    }
}

private struct ReferenceNames: View {
    let ids: [String]
    @Environment(AppModel.self) private var model
    @State private var names: [String] = []

    private struct Trigger: Equatable { var ids: [String]; var revision: Int }

    var body: some View {
        Text(ids.isEmpty ? String(localized: "None") : names.formatted(.list(type: .and)))
            .task(id: Trigger(ids: ids, revision: model.revision)) {
                guard let core = try? model.core else { return }
                var result: [String] = []
                for id in ids { if let record = try? await core.get(id: id) { result.append(record.title) } }
                names = result
            }
    }
}

struct ReferenceList: View {
    let title: LocalizedStringKey
    let kinds: [RecordKind]
    let isSingle: Bool
    @Binding var selection: [String]
    @Environment(\.dismiss) private var dismiss
    @State private var adding: RecordKind?

    var body: some View {
        let kinds = kinds
        Loaded { core in
            var groups: [[Record]] = []
            for kind in kinds { groups.append(try await core.list(kind: kind).newestFirst()) }
            return groups
        } content: { groups in
            List {
                if isSingle {
                    Button("None") { selection = []; dismiss() }.foregroundStyle(.primary)
                }
                ForEach(Array(zip(kinds, groups)), id: \.0) { kind, records in
                    Section {
                        ForEach(records, id: \.id) { row($0) }
                        if RecordBody.blank(kind) != nil {
                            Button("Add new", systemImage: "plus") { adding = kind }
                        }
                    } header: {
                        Text(kind.plural)
                    }
                }
            }
        }
        .navigationTitle(title)
        .inlineTitle()
        .sheet(item: $adding) { kind in
            RecordEditor(adding: kind) { record in choose(record.id) }
        }
    }

    private func row(_ record: Record) -> some View {
        let isChosen = selection.contains(record.id)
        return Button { choose(record.id) } label: {
            HStack {
                RecordRow(record: record)
                Spacer()
                if isChosen { Image(systemName: "checkmark").foregroundStyle(.tint).accessibilityHidden(true) }
            }
        }
        .foregroundStyle(.primary)
        .accessibilityAddTraits(isChosen ? .isSelected : [])
    }

    private func choose(_ id: String) {
        if isSingle { selection = [id]; dismiss() }
        else if let index = selection.firstIndex(of: id) { selection.remove(at: index) }
        else { selection.append(id) }
    }
}

extension RecordKind: Identifiable { public var id: Self { self } }

struct DeciderField: View {
    @Binding var decider: Decider
    private enum Who: Hashable { case myself, provider, unknown }
    @State private var asksProvider = false

    private var who: Binding<Who> {
        Binding(get: {
            switch decider {
            case .myself: .myself
            case .provider: .provider
            case .unknown: asksProvider ? .provider : .unknown
            }
        }, set: { new in
            asksProvider = new == .provider
            switch new {
            case .myself: decider = .myself
            case .unknown: decider = .unknown
            case .provider: if case .provider = decider {} else { decider = .unknown }
            }
        })
    }

    var body: some View {
        Picker("Decided by", selection: who) {
            Text("Me").tag(Who.myself)
            Text("A clinician").tag(Who.provider)
            Text("Not known").tag(Who.unknown)
        }
        if who.wrappedValue == .provider {
            ReferenceField("Who", [.provider], Binding(
                get: { if case .provider(let id) = decider { id } else { nil } },
                set: { decider = $0.map { .provider(id: $0) } ?? .unknown }))
        }
    }
}
