import SwiftUI

extension PersonInfo {
    var tint: Color { Self.tint(color) }
    static func tint(_ name: String) -> Color {
        switch name {
        case "orange": .orange
        case "green": .green
        case "purple": .purple
        case "red": .red
        case "teal": .teal
        case "pink": .pink
        case "brown": .brown
        default: .blue
        }
    }
    var initial: String { name.first.map { String($0).uppercased() } ?? "?" }
}

/// The colour helps to tell people apart, and the name always stands beside it.
struct PersonBadge: View {
    let person: PersonInfo
    var size: CGFloat = 30
    var body: some View {
        Circle().fill(person.tint.opacity(0.2)).overlay { Circle().strokeBorder(person.tint, lineWidth: 2) }
            .overlay { Text(verbatim: person.initial).font(.system(size: size * 0.5, weight: .bold)) }
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}
struct PersonLabel: View {
    let person: PersonInfo
    var body: some View {
        HStack(spacing: 10) {
            PersonBadge(person: person)
            Text(verbatim: person.name).font(.headline).multilineTextAlignment(.leading)
        }
    }
}

/// On top of every screen that writes: whose record this is.
struct ForPerson: View {
    let person: PersonInfo
    var body: some View {
        HStack(spacing: 10) {
            PersonBadge(person: person)
            Text("For \(person.name)").font(.title3.bold())
            Spacer(minLength: 0)
        }
        .padding(12)
        .background(person.tint.opacity(0.14), in: .rect(cornerRadius: 14))
        .accessibilityElement(children: .combine)
        .accessibilityIdentifier("for-person")
    }
}
struct ForPersonSection: View {
    let person: PersonInfo
    var body: some View {
        Section { ForPerson(person: person).listRowInsets(EdgeInsets()).listRowBackground(Color.clear) }
    }
}

enum Clock {
    /// "2027-01-10T08:00" on the clock of this phone.
    static func time(_ local: String) -> String {
        guard let date = parse(local) else { return local }
        return date.formatted(date: .omitted, time: .shortened)
    }
    static func moment(_ local: String) -> String {
        guard let date = parse(local) else { return local }
        return date.formatted(date: .abbreviated, time: .shortened)
    }
    static func day(_ text: String) -> String { parse(text + "T12:00").map { $0.formatted(date: .complete, time: .omitted) } ?? text }
    static func shortDay(_ text: String) -> String { parse(text + "T12:00").map { $0.formatted(date: .abbreviated, time: .omitted) } ?? text }

    private static func formatter(_ format: String) -> DateFormatter {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.dateFormat = format
        return formatter
    }
    static func parse(_ local: String) -> Date? { formatter("yyyy-MM-dd'T'HH:mm").date(from: String(local.prefix(16))) }
    static func local(_ date: Date) -> String { formatter("yyyy-MM-dd'T'HH:mm").string(from: date) }
    static func date(_ date: Date) -> String { formatter("yyyy-MM-dd").string(from: date) }
    static func hour(_ date: Date) -> String { formatter("HH:mm").string(from: date) }
    static func utc(_ date: Date) -> String { date.formatted(.iso8601) }
}

/// A line of the record in a list.
struct ShownRow: View {
    let shown: Shown
    var showsTitle = true
    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            if showsTitle { Text(verbatim: shown.title).font(.caption.weight(.semibold)).foregroundStyle(.secondary) }
            Text(verbatim: shown.line)
            HStack(spacing: 8) {
                Text(verbatim: shown.whenHere)
                if shown.isPrivate { Label("Private", systemImage: "lock") }
                if shown.isConflict { Label("Contradicting versions", systemImage: "exclamationmark.triangle") }
                else if shown.record.setAside == true { Text("Does not count") }
                else if shown.record.corrected { Text("Corrected") }
            }
            .font(.caption).foregroundStyle(.secondary)
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }
}
struct RecordLink: View {
    let person: PersonInfo
    let shown: Shown
    var showsTitle = true
    var body: some View { NavigationLink(value: Route.record(person: person.id, record: shown.id)) { ShownRow(shown: shown, showsTitle: showsTitle) } }
}

struct FootnoteRow: View {
    private let text: LocalizedStringKey
    init(_ text: LocalizedStringKey) { self.text = text }
    var body: some View { Text(text).font(.footnote).foregroundStyle(.secondary).listRowBackground(Color.clear) }
}
/// A label that fills its button.
struct Wide: View {
    private let text: LocalizedStringKey
    init(_ text: LocalizedStringKey) { self.text = text }
    var body: some View { Text(text).frame(maxWidth: .infinity).padding(.vertical, 4) }
}
