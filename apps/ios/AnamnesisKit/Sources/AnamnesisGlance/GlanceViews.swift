import SwiftUI
import WidgetKit

public enum GlanceSize: Sendable { case small, medium, large }

/// Next doses, and what is left today. `take` builds the button, because App Intents live in the app and extension targets.
public struct TodayGlance<Take: View>: View {
    private let reading: GlanceReading<GlanceSnapshot>
    private let now: Date
    private let size: GlanceSize
    private let take: ([DoseKey], Text) -> Take
    @Environment(\.dynamicTypeSize) private var typeSize

    public init(_ reading: GlanceReading<GlanceSnapshot>, now: Date, size: GlanceSize, @ViewBuilder take: @escaping ([DoseKey], Text) -> Take) {
        self.reading = reading
        self.now = now
        self.size = size
        self.take = take
    }

    /// Doses at one time. With names there is one for each medicine; without, one for each time.
    private struct Row: Identifiable {
        var doses: [GlanceSnapshot.Dose]
        var id: String { doses[0].id }
        var time: Date { doses[0].time }
        var open: [DoseKey] { doses.filter { $0.state == .open }.map(\.key) }
    }

    private func rows(_ snapshot: GlanceSnapshot) -> [Row] {
        let doses = snapshot.doses(on: now)
        if snapshot.showsNames { return doses.map { Row(doses: [$0]) } }
        return Dictionary(grouping: doses, by: \.time).values.map { Row(doses: $0) }.sorted { $0.time < $1.time }
    }

    public var body: some View {
        GlanceFrame("Today", symbol: "pills", reading: reading) { snapshot in
            let rows = rows(snapshot)
            let left = rows.flatMap(\.open).count
            if rows.isEmpty {
                message("Nothing is planned for today.")
            } else if size == .small {
                small(snapshot, rows, left)
            } else {
                Text(left == 0 ? "Nothing left for today" : "\(left) left today").font(.subheadline).foregroundStyle(.secondary)
                // Open ones first when they do not all fit.
                let sorted = rows.filter { !$0.open.isEmpty } + rows.filter(\.open.isEmpty)
                let most = size == .medium ? 2 : 6
                ViewThatFits(in: .vertical) {
                    ForEach((1...most).reversed(), id: \.self) { count in list(sorted.prefix(count).sorted { $0.time < $1.time }) }
                }
                Spacer(minLength: 0)
            }
        }
    }

    @ViewBuilder private func small(_ snapshot: GlanceSnapshot, _ rows: [Row], _ left: Int) -> some View {
        if let next = snapshot.next(at: now), let row = rows.first(where: { $0.doses.contains(next) }) {
            VStack(alignment: .leading, spacing: 1) {
                title(row).font(.headline).lineLimit(typeSize.isAccessibilitySize ? 1 : 2)
                detail(row).font(.caption).foregroundStyle(.secondary).lineLimit(2)
            }
            .accessibilityElement(children: .combine)
            Spacer(minLength: 0)
            HStack {
                button(row)
                Spacer(minLength: 0)
                if left > 1, !typeSize.isAccessibilitySize { Text("\(left) left").font(.caption).foregroundStyle(.secondary) }
            }
        } else {
            message(rows.contains { $0.doses.contains { $0.state == .waiting } } ? "Saved. Open Anamnesis to add it to your record." : "Nothing left for today")
        }
    }

    private func list(_ rows: [Row]) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(rows) { row in
                HStack(spacing: 8) {
                    VStack(alignment: .leading, spacing: 0) {
                        title(row).font(.subheadline.weight(.semibold)).lineLimit(1)
                        detail(row).font(.caption).foregroundStyle(.secondary).lineLimit(typeSize.isAccessibilitySize ? 2 : 1)
                    }
                    .accessibilityElement(children: .combine)
                    Spacer(minLength: 0)
                    if row.open.isEmpty { state(row).font(.caption) } else { button(row) }
                }
                .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private func title(_ row: Row) -> Text {
        if let name = row.doses[0].name { return Text(verbatim: name) }
        return Text("\(row.doses.count) medicines")
    }

    private func detail(_ row: Row) -> Text {
        let dose = row.doses[0], clock = dose.time.formatted(date: .omitted, time: .shortened)
        var parts = [dose.approximate ? String(localized: "Around \(clock)") : clock]
        if dose.name != nil { parts.append(dose.amount ?? String(localized: "Dose not known")) }
        // Said plainly: nobody knows whether it was skipped.
        if !row.open.isEmpty, dose.time < now { parts.append(String(localized: "Not logged")) }
        return Text(verbatim: parts.joined(separator: " · "))
    }

    private func button(_ row: Row) -> some View {
        let time = row.time.formatted(date: .omitted, time: .shortened)
        let label = row.doses[0].name.map { Text("Take \($0), planned for \(time)") } ?? Text("Take the medicines planned for \(time)")
        return take(row.open, label).buttonStyle(.bordered).buttonBorderShape(.capsule).font(.subheadline.weight(.semibold)).widgetAccentable()
    }

    @ViewBuilder private func state(_ row: Row) -> some View {
        let states = Set(row.doses.map(\.state))
        if states.count > 1, !states.contains(.waiting) { Label("Logged", systemImage: "checkmark.circle") } else {
            switch states.contains(.waiting) ? .waiting : row.doses[0].state {
            case .open: EmptyView()
            case .taken: Label("Taken", systemImage: "checkmark.circle.fill").foregroundStyle(.green)
            case .partlyTaken: Label("Partly taken", systemImage: "circle.lefthalf.filled").foregroundStyle(.indigo)
            case .skipped: Label("Skipped", systemImage: "forward.circle").foregroundStyle(.orange)
            case .waiting: Label("Open the app to save", systemImage: "clock").foregroundStyle(.secondary)
            }
        }
    }
}

/// Logs one symptom from 0 to 10.
public struct SymptomGlance<Rate: View>: View {
    private let reading: GlanceReading<GlanceSnapshot>
    private let symptom: String?
    private let now: Date
    private let rate: (String, Int) -> Rate
    @Environment(\.dynamicTypeSize) private var typeSize

    /// Without a chosen symptom it shows the first one.
    public init(_ reading: GlanceReading<GlanceSnapshot>, symptom: String?, now: Date, @ViewBuilder rate: @escaping (String, Int) -> Rate) {
        self.reading = reading
        self.symptom = symptom
        self.now = now
        self.rate = rate
    }

    public var body: some View {
        GlanceFrame("Symptom", symbol: "waveform.path.ecg", reading: reading) { snapshot in
            if let chosen = symptom.map({ id in snapshot.symptoms.first { $0.id == id } }) ?? snapshot.symptoms.first {
                HStack(alignment: .firstTextBaseline) {
                    (chosen.name.map { Text(verbatim: $0) } ?? Text("Symptom \(chosen.number)")).font(.headline).lineLimit(1)
                    Spacer(minLength: 4)
                    if !typeSize.isAccessibilitySize { Text("0 is none, 10 is worst").font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                }
                if chosen.justLogged(at: now), let at = chosen.loggedAt {
                    logged(chosen, at)
                } else {
                    buttons(chosen)
                }
            } else {
                message(symptom == nil ? "No symptom is followed yet. Add one in Anamnesis." : "This symptom has ended. Hold the widget to choose another one.")
            }
        }
    }

    private func buttons(_ symptom: GlanceSnapshot.Symptom) -> some View {
        Grid(horizontalSpacing: 6, verticalSpacing: 6) {
            GridRow { ForEach(0..<6, id: \.self) { cell(symptom, $0) } }
            GridRow { ForEach(6..<11, id: \.self) { cell(symptom, $0) }; Color.clear.gridCellUnsizedAxes([.horizontal, .vertical]) }
        }
        .frame(maxHeight: .infinity)
    }

    private func cell(_ symptom: GlanceSnapshot.Symptom, _ value: Int) -> some View {
        rate(symptom.id, value).buttonStyle(SeverityStyle())
    }

    @ViewBuilder private func logged(_ symptom: GlanceSnapshot.Symptom, _ at: Date) -> some View {
        Spacer(minLength: 0)
        let time = at.formatted(date: .omitted, time: .shortened)
        Label {
            if let severity = symptom.severity { Text("Logged \(severity) of 10 at \(time)") } else { Text("Logged at \(time)") }
        } icon: { Image(systemName: "checkmark.circle.fill").foregroundStyle(.green) }
            .font(.subheadline.weight(.semibold))
        Text(symptom.isWaiting ? "Open Anamnesis to add it to your record." : "To correct it, open Anamnesis.").font(.caption).foregroundStyle(.secondary)
        Spacer(minLength: 0)
    }
}

private struct SeverityStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label.font(.headline).monospacedDigit().minimumScaleFactor(0.5).lineLimit(1)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(.tint.opacity(configuration.isPressed ? 0.35 : 0.15), in: .rect(cornerRadius: 10))
            .contentShape(.rect).widgetAccentable()
    }
}

public struct AppointmentGlance: View {
    private let reading: GlanceReading<GlanceSnapshot>
    private let now: Date
    private let size: GlanceSize
    @Environment(\.dynamicTypeSize) private var typeSize

    public init(_ reading: GlanceReading<GlanceSnapshot>, now: Date, size: GlanceSize) {
        self.reading = reading
        self.now = now
        self.size = size
    }

    public var body: some View {
        GlanceFrame("Appointment", symbol: "calendar", reading: reading) { snapshot in
            if let next = snapshot.appointment(at: now) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: next.when).font(.headline).lineLimit(3).minimumScaleFactor(0.8)
                    if let title = next.title { Text(verbatim: title).font(.subheadline).lineLimit(1) }
                    if let place = next.place { Text(verbatim: place).font(.subheadline).foregroundStyle(.secondary).lineLimit(1) }
                    if !next.prepare.isEmpty, size != .small, !typeSize.isAccessibilitySize {
                        Text("To prepare").font(.caption.weight(.semibold)).foregroundStyle(.secondary).padding(.top, 4)
                        ForEach(next.prepare.prefix(2), id: \.self) { Text(verbatim: "• " + $0).font(.caption).lineLimit(1) }
                        if next.prepare.count > 2 { Text("and \(next.prepare.count - 2) more").font(.caption).foregroundStyle(.secondary) }
                    }
                }
                .accessibilityElement(children: .combine)
                Spacer(minLength: 0)
            } else {
                message("No appointment is booked.")
            }
        }
    }
}

/// On the Lock Screen. It cannot show a name, because its file has none.
public struct LockGlance: View {
    public enum Shape: Sendable { case circle, rectangle, line }
    private let reading: GlanceReading<LockSnapshot>
    private let now: Date
    private let shape: Shape

    public init(_ reading: GlanceReading<LockSnapshot>, now: Date, shape: Shape) {
        self.reading = reading
        self.now = now
        self.shape = shape
    }

    private var left: Int? { if case .ready(let lock) = reading, lock.hasPlan(on: now) { lock.left(on: now).count } else { nil } }
    private var next: String? { if case .ready(let lock) = reading { lock.next(at: now)?.formatted(date: .omitted, time: .shortened) } else { nil } }

    private var headline: Text {
        if let next { return Text("Next dose \(next)") }
        switch reading {
        case .ready: return left == nil ? Text("Nothing planned today") : left == 0 ? Text("Nothing left today") : Text("Doses not logged")
        case .locked: return Text("Unlock to see")
        case .empty, .old: return Text("Open Anamnesis")
        }
    }

    public var body: some View {
        switch shape {
        case .line: Label { headline } icon: { Image(systemName: "pills") }
        case .circle:
            VStack(spacing: 0) {
                Image(systemName: left == 0 ? "checkmark" : "pills").font(.caption).widgetAccentable()
                if let next { Text(verbatim: next).font(.caption2.weight(.semibold)).minimumScaleFactor(0.6).lineLimit(1) }
                else { Text(verbatim: left.map { $0.formatted() } ?? "–").font(.headline) }
            }
            .padding(4)
            .accessibilityElement(children: .ignore).accessibilityLabel(headline)
        case .rectangle:
            VStack(alignment: .leading, spacing: 0) {
                Label("Medicines", systemImage: "pills").font(.caption).widgetAccentable()
                headline.font(.headline).minimumScaleFactor(0.7).lineLimit(1)
                if let left, left > 0 { Text("\(left) left today").font(.caption) }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
        }
    }
}

/// The heading, and one plain sentence when there is nothing honest to show.
private struct GlanceFrame<Content: View>: View {
    let title: LocalizedStringKey
    let symbol: String
    let reading: GlanceReading<GlanceSnapshot>
    let content: (GlanceSnapshot) -> Content

    init(_ title: LocalizedStringKey, symbol: String, reading: GlanceReading<GlanceSnapshot>, @ViewBuilder content: @escaping (GlanceSnapshot) -> Content) {
        self.title = title
        self.symbol = symbol
        self.reading = reading
        self.content = content
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Label(title, systemImage: symbol).font(.caption.weight(.semibold)).foregroundStyle(.tint).lineLimit(1).widgetAccentable().accessibilityAddTraits(.isHeader)
            switch reading {
            case .ready(let snapshot): content(snapshot)
            case .empty: message("Open Anamnesis to fill this widget.")
            case .old: message("Open Anamnesis to update.")
            case .locked: message("Unlock to see this.")
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
    }
}

private func message(_ text: LocalizedStringKey) -> some View {
    Text(text).font(.subheadline).foregroundStyle(.secondary).minimumScaleFactor(0.7).frame(maxHeight: .infinity)
}
