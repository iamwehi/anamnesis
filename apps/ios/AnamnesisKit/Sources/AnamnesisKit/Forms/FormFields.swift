import AnamnesisCore
import SwiftUI

/// One field of a form, and everything inside it. The form edits the data as JSON, so what it does not know stays as it is.
struct FieldEditor: View {
    let field: FormField
    let person: PersonInfo
    @Binding var value: Json?

    private var text: Binding<String> { Binding(get: { value?.string ?? "" }, set: { value = $0.isEmpty ? nil : .text($0) }) }
    private var title: String { field.required == true ? field.title : field.title + String(localized: " (optional)") }

    var body: some View {
        switch field.kind {
        case "text": Captioned(title, text) { TextField($0, text: text, axis: .vertical).lineLimit(1...8) }
        case "unit": UnitField(title: title, text: text)
        case "decimal": NumberField(title: title, text: text)
        case "whole":
            let whole = Binding(get: { value?.int.map(String.init) ?? "" }, set: { value = Int($0).map { .number(Double($0)) } })
            Captioned(title, whole) { TextField($0, text: whole).keyboard(.number) }
        case "bool": Toggle(field.title, isOn: Binding(get: { value == .bool(true) }, set: { value = .bool($0) }))
        case "choice": ChoicePicker(title: title, choices: field.choices ?? [], isRequired: field.required == true, text: text)
        case "open": OpenChoice(title: title, choices: field.choices ?? [], text: text)
        case "date": DateField(title: title, isRequired: field.required == true, parts: .date, text: text, write: Clock.date, read: { Clock.parse($0 + "T12:00") })
        case "time": DateField(title: title, isRequired: field.required == true, parts: .hourAndMinute, text: text, write: Clock.hour, read: { Clock.parse("2000-01-01T" + $0) })
        case "moment":
            MomentField(title: title, isRequired: field.required == true, value: $value)
        case "partial_date": PartialDateField(title: title, text: text)
        case "record": RecordPicker(title: title, types: field.types ?? [], isRequired: field.required == true, person: person, text: text)
        case "group": GroupEditor(field: field, person: person, value: $value)
        case "list": ListEditor(field: field, person: person, value: $value)
        case "schedule": ScheduleEditor(value: $value)
        default: EmptyView()
        }
    }
}

/// The placeholder is gone once something is typed, and with very large text it does not fit. Then the name stands above.
private struct Captioned<Content: View>: View {
    let title: String
    @Binding var text: String
    let content: (String) -> Content
    @Environment(\.dynamicTypeSize) private var size
    init(_ title: String, _ text: Binding<String>, @ViewBuilder content: @escaping (String) -> Content) {
        self.title = title
        _text = text
        self.content = content
    }
    var body: some View {
        let isLarge = size.isAccessibilitySize
        VStack(alignment: .leading, spacing: 2) {
            if isLarge || !text.isEmpty { Text(verbatim: title).font(.caption).foregroundStyle(.secondary).accessibilityHidden(true) }
            content(isLarge ? "" : title).accessibilityLabel(title)
        }
    }
}

/// A decimal comma is what many people type. One that can also stand for a thousand stays, and the core refuses it.
func plainNumber(_ typed: String) -> String {
    let text = typed.trimmingCharacters(in: .whitespaces)
    return isUnclear(number: text) ? text.replacingOccurrences(of: ".", with: ",") : text.replacingOccurrences(of: ",", with: ".")
}
private struct NumberField: View {
    let title: String
    @Binding var text: String
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Captioned(title, $text) { TextField($0, text: Binding(get: { text }, set: { text = plainNumber($0) })).keyboard(.signed) }
            if text.contains(","), isUnclear(number: text) {
                Text("This can mean two numbers. Write \(text.filter(\.isNumber)), or \(text.replacingOccurrences(of: ",", with: "."))0 for the smaller one.").font(.caption).foregroundStyle(.red)
            }
        }
    }
}

private struct UnitField: View {
    let title: String
    @Binding var text: String
    private static let common = ["mg", "g", "µg", "mL", "IU", "%", "°C", "kg", "cm", "mmHg", "/min", "mmol/L", "mg/dL"]
    var body: some View {
        HStack {
            Captioned(title, $text) { TextField($0, text: $text).plainTyping() }
            Menu { ForEach(Self.common, id: \.self) { unit in Button { text = unit } label: { Text(verbatim: unit) } } } label: { Image(systemName: "chevron.up.chevron.down") }
                .accessibilityLabel("Common units")
        }
    }
}

struct ChoicePicker: View {
    let title: String
    let choices: [FormField.Choice]
    let isRequired: Bool
    @Binding var text: String
    var body: some View {
        Picker(title, selection: $text) {
            Text(isRequired ? "Choose" : "Not said").tag("")
            ForEach(choices, id: \.value) { Text(verbatim: $0.label).tag($0.value) }
        }
    }
}
/// Suggestions, and any other word.
private struct OpenChoice: View {
    let title: String
    let choices: [FormField.Choice]
    @Binding var text: String
    var body: some View {
        HStack {
            Captioned(title, $text) { TextField($0, text: $text) }
            Menu { ForEach(choices, id: \.value) { choice in Button { text = choice.value } label: { Text(verbatim: choice.label) } } } label: { Image(systemName: "chevron.up.chevron.down") }
                .accessibilityLabel("Suggestions")
        }
    }
}

/// Never fills in a date by itself unless the field needs one.
private struct DateField: View {
    let title: String
    let isRequired: Bool
    let parts: DatePickerComponents
    @Binding var text: String
    let write: (Date) -> String
    let read: (String) -> Date?
    var body: some View {
        if let date = read(text), !text.isEmpty {
            HStack {
                DatePicker(title, selection: Binding(get: { date }, set: { text = write($0) }), displayedComponents: parts)
                if !isRequired { Button("Remove", systemImage: "xmark.circle.fill") { text = "" }.labelStyle(.iconOnly).foregroundStyle(.secondary).buttonStyle(.borderless) }
            }
        } else {
            Button { text = write(.now) } label: { LabeledContent(title) { Text("Choose") } }.foregroundStyle(.primary)
                .onAppear { if isRequired { text = write(.now) } }
        }
    }
}

/// The time on the clock where it was entered, and it stays so.
private struct MomentField: View {
    let title: String
    let isRequired: Bool
    @Binding var value: Json?
    @State private var zone: String?
    init(title: String, isRequired: Bool, value: Binding<Json?>) {
        self.title = title
        self.isRequired = isRequired
        _value = value
        _zone = State(initialValue: value.wrappedValue?["zone"]?.string)
    }
    var body: some View {
        // A stored moment has more than the local time. It stays whole unless it is changed here.
        let local = Binding(get: { value?.string ?? value?["local"]?.string ?? "" }, set: { value = $0.isEmpty ? nil : .text($0) })
        let name = zone.flatMap { $0 == TimeZone.current.identifier ? nil : "\(title), \($0)" } ?? title
        DateField(title: name, isRequired: isRequired, parts: [.date, .hourAndMinute], text: local, write: Clock.local, read: Clock.parse)
    }
}

/// "2019", "2019-04" or a whole day: only what is known.
private struct PartialDateField: View {
    let title: String
    @Binding var text: String
    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Captioned(title, $text) { TextField($0, text: $text).keyboard(.signed) }
            Text("A year, a month or a day: 2019, 2019-04 or 2019-04-27").font(.caption).foregroundStyle(.secondary)
        }
    }
}

private struct RecordPicker: View {
    let title: String
    let types: [String]
    let isRequired: Bool
    let person: PersonInfo
    @Binding var text: String
    @Environment(AppModel.self) private var model
    @State private var list: [Shown] = []
    var body: some View {
        Picker(title, selection: $text) {
            Text(isRequired ? "Choose" : "None").tag("")
            ForEach(list) { Text(verbatim: $0.line).tag($0.id) }
        }
        .task(id: model.revision) {
            let (person, types) = (person.id, types)
            let found: RecordList? = try? await model.get { try $0.records(person: person, types: types, private: false, limit: 500) }
            list = found?.records ?? []
            // With one there is nothing to choose.
            if isRequired, text.isEmpty, list.count == 1 { text = list[0].id }
        }
    }
}

private struct GroupEditor: View {
    let field: FormField
    let person: PersonInfo
    @Binding var value: Json?
    var body: some View {
        if let name = field.label { Text(field.required == true ? name : name + String(localized: " (optional)")).font(.subheadline.weight(.semibold)) }
        ForEach(field.fields ?? []) { part in
            FieldEditor(field: part, person: person, value: Binding(get: { value?[part.id] }, set: { new in
                var next = value ?? .object([:])
                next[part.id] = new
                // An empty group was not filled in.
                value = next.fields?.isEmpty == true ? nil : next
            }))
            .padding(.leading, field.label == nil ? 0 : 12)
        }
    }
}

private struct ListEditor: View {
    let field: FormField
    let person: PersonInfo
    @Binding var value: Json?
    private var items: [Json] { value?.items ?? [] }
    private var blank: Json { field.item?.first?.kind == "group" ? .object([:]) : .text("") }
    var body: some View {
        Text(verbatim: field.title).font(.subheadline.weight(.semibold))
        ForEach(items.indices, id: \.self) { i in
            if let item = field.item?.first {
                VStack(alignment: .leading, spacing: 12) {
                    FieldEditor(field: item, person: person, value: Binding(
                        get: { items.indices.contains(i) ? items[i] : nil },
                        set: { new in
                            var all = items
                            guard all.indices.contains(i) else { return }
                            all[i] = new ?? blank
                            value = .list(all)
                        }))
                    if items.count > (field.min ?? 0) {
                        Button("Remove", role: .destructive) {
                            var all = items
                            all.remove(at: i)
                            value = all.isEmpty ? nil : .list(all)
                        }
                        .font(.footnote).buttonStyle(.borderless)
                    }
                }
                .padding(.leading, 12)
            }
        }
        Button("Add one more", systemImage: "plus.circle") { value = .list(items + [blank]) }
            .buttonStyle(.borderless)
            .onAppear { if items.isEmpty, (field.min ?? 0) > 0 { value = .list([blank]) } }
    }
}

/// When a medicine is taken. The core turns it into slots.
struct ScheduleEditor: View {
    @Binding var value: Json?
    private static let days = [1, 2, 3, 4, 5, 6, 7]

    private var kind: String { value?["rule"]?["kind"]?.string ?? "" }
    private func change(_ edit: (inout Json) -> Void) {
        var next = value ?? .object(["zone": .text(TimeZone.current.identifier), "follow": .text("zone"), "times": .list([])])
        edit(&next)
        value = next
    }
    private func setKind(_ kind: String) {
        change {
            var rule = ["kind": Json.text(kind)]
            if kind == "weekdays" { rule["days"] = .list([]) }
            if kind == "every_n_days" { rule["n"] = .number(2); rule["anchor"] = .text(Clock.date(.now)) }
            $0["rule"] = .object(rule)
            if kind == "as_needed" { $0["times"] = .list([]) } else if times.isEmpty { $0["times"] = .list([.object(["at": .text("08:00")])]) }
        }
    }
    private var times: [Json] { value?["times"]?.items ?? [] }
    private func setRule(_ name: String, _ new: Json?) { change { var rule = $0["rule"] ?? .object([:]); rule[name] = new; $0["rule"] = rule } }

    var body: some View {
        // Not `set: setKind`: with that, the compiler of Swift 6.3 crashes.
        Picker("How often", selection: Binding(get: { kind }, set: { setKind($0) })) {
            if kind.isEmpty { Text("Choose").tag("") }
            Text("Every day").tag("daily")
            Text("On some weekdays").tag("weekdays")
            Text("Every few days").tag("every_n_days")
            Text("When needed").tag("as_needed")
        }
        if kind == "weekdays" {
            let chosen = Set((value?["rule"]?["days"]?.items ?? []).compactMap(\.int))
            ForEach(Self.days, id: \.self) { day in
                Toggle(Self.name(day), isOn: Binding(get: { chosen.contains(day) }, set: { on in
                    setRule("days", .list((on ? chosen.union([day]) : chosen.subtracting([day])).sorted().map { .number(Double($0)) }))
                }))
            }
        }
        if kind == "every_n_days" {
            let n = value?["rule"]?["n"]?.int ?? 2
            Stepper("Every \(n) days", value: Binding(get: { n }, set: { setRule("n", .number(Double($0))) }), in: 2...365)
            let anchor = value?["rule"]?["anchor"]?.string ?? Clock.date(.now)
            DatePicker("Counted from", selection: Binding(get: { Clock.parse(anchor + "T12:00") ?? .now }, set: { setRule("anchor", .text(Clock.date($0))) }), displayedComponents: .date)
        }
        if kind == "as_needed" {
            NumberField(title: String(localized: "At most so many a day, as prescribed (optional)"), text: Binding(get: { value?["rule"]?["max_per_day"]?.string ?? "" }, set: { setRule("max_per_day", $0.isEmpty ? nil : .text($0)) }))
        } else if !kind.isEmpty {
            ForEach(times.indices, id: \.self) { i in
                HStack {
                    DatePicker("Time", selection: Binding(get: { Clock.parse("2000-01-01T" + (times.indices.contains(i) ? times[i]["at"]?.string ?? "" : "")) ?? .now }, set: { new in
                        change { var all = times; all[i]["at"] = .text(Clock.hour(new)); $0["times"] = .list(all) }
                    }), displayedComponents: .hourAndMinute)
                    if times.count > 1 { Button("Remove", systemImage: "minus.circle") { change { var all = times; all.remove(at: i); $0["times"] = .list(all) } }.labelStyle(.iconOnly).buttonStyle(.borderless) }
                }
            }
            Button("Add a time", systemImage: "plus.circle") { change { $0["times"] = .list(times + [.object(["at": .text("20:00")])]) } }.buttonStyle(.borderless)
            Picker("When travelling", selection: Binding(get: { value?["follow"]?.string ?? "zone" }, set: { new in change { $0["follow"] = .text(new) } })) {
                Text("Keep the times of home").tag("zone")
                Text("Use the local time").tag("traveller")
            }
        }
    }
    static func name(_ day: Int) -> String { Calendar.current.standaloneWeekdaySymbols[day % 7] }
}
