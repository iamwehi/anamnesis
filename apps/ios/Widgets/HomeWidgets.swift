import AnamnesisGlance
import AppIntents
import SwiftUI
import WidgetKit

/// Home Screen widgets. This extension has complete file protection, so iOS hides them while the phone is locked,
/// also in the Today View beside the Lock Screen and in StandBy.
@main
struct HomeWidgets: WidgetBundle {
    var body: some Widget {
        TodayWidget()
        SymptomWidget()
        AppointmentWidget()
    }
}

struct GlanceEntry: TimelineEntry {
    var date: Date
    var reading: GlanceReading<GlanceSnapshot>
    var symptom: String?
}

private enum Source {
    static func read(at now: Date) -> GlanceReading<GlanceSnapshot> {
        guard let store = GlanceStore.shared() else { return .empty }
        guard case .ready(let snapshot) = store.read(at: now) else { return store.read(at: now) }
        return .ready(snapshot.adding((try? store.pending()) ?? []))
    }

    static func entries(symptom: String? = nil) -> [GlanceEntry] {
        let now = Date.now
        guard case .ready(let snapshot) = read(at: now) else { return [GlanceEntry(date: now, reading: read(at: now), symptom: symptom)] }
        return snapshot.changes(after: now).map { GlanceEntry(date: $0, reading: snapshot.isCurrent(at: $0) ? .ready(snapshot) : .old, symptom: symptom) }
    }

    /// The gallery and placeholders show invented data only.
    static func sample() -> GlanceEntry { GlanceEntry(date: .now, reading: .ready(.sample())) }
}

private struct GlanceProvider: TimelineProvider {
    func placeholder(in context: Context) -> GlanceEntry { Source.sample() }
    func getSnapshot(in context: Context, completion: @escaping (GlanceEntry) -> Void) { completion(context.isPreview ? Source.sample() : Source.entries()[0]) }
    func getTimeline(in context: Context, completion: @escaping (Timeline<GlanceEntry>) -> Void) { completion(Timeline(entries: Source.entries(), policy: .never)) }
}

private extension View {
    func glanceBackground() -> some View { containerBackground(.background, for: .widget) }
}

struct TodayWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "today", provider: GlanceProvider()) { TodayWidgetView(entry: $0).glanceBackground().widgetURL(URL(string: "anamnesis://today")) }
            .configurationDisplayName("Today")
            .description("Your next medicines, with a button to log them.")
            .supportedFamilies([.systemSmall, .systemMedium, .systemLarge])
    }
}

private struct TodayWidgetView: View {
    let entry: GlanceEntry
    @Environment(\.widgetFamily) private var family

    var body: some View {
        TodayGlance(entry.reading, now: entry.date, size: family == .systemSmall ? .small : family == .systemMedium ? .medium : .large) { doses, label in
            Button(intent: TakeDosesIntent(doses)) { Text("Take") }.accessibilityLabel(label)
        }
    }
}

struct AppointmentWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "appointment", provider: GlanceProvider()) { AppointmentWidgetView(entry: $0).glanceBackground().widgetURL(URL(string: "anamnesis://care")) }
            .configurationDisplayName("Next appointment")
            .description("When, where, and what to prepare.")
            .supportedFamilies([.systemSmall, .systemMedium])
    }
}

private struct AppointmentWidgetView: View {
    let entry: GlanceEntry
    @Environment(\.widgetFamily) private var family
    var body: some View { AppointmentGlance(entry.reading, now: entry.date, size: family == .systemSmall ? .small : .medium) }
}

// MARK: One symptom, chosen by the user

struct SymptomChoice: AppEntity {
    static let typeDisplayRepresentation = TypeDisplayRepresentation(name: "Symptom")
    static let defaultQuery = SymptomQuery()
    var id: String
    var name: String
    var displayRepresentation: DisplayRepresentation { DisplayRepresentation(title: "\(name)") }
}

struct SymptomQuery: EntityQuery {
    private var all: [SymptomChoice] {
        guard case .ready(let snapshot) = GlanceStore.shared()?.read() else { return [] }
        return snapshot.symptoms.map { SymptomChoice(id: $0.id, name: $0.name ?? String(localized: "Symptom \($0.number)")) }
    }
    func entities(for identifiers: [String]) async throws -> [SymptomChoice] {
        // An old file must not reset the choice.
        identifiers.map { id in all.first { $0.id == id } ?? SymptomChoice(id: id, name: String(localized: "Symptom")) }
    }
    func suggestedEntities() async throws -> [SymptomChoice] { all }
    func defaultResult() async -> SymptomChoice? { all.first }
}

struct ChooseSymptomIntent: WidgetConfigurationIntent {
    static let title: LocalizedStringResource = "Choose a symptom"
    static let description = IntentDescription("The symptom this widget logs.")
    @Parameter(title: "Symptom") var symptom: SymptomChoice?
}

private struct SymptomProvider: AppIntentTimelineProvider {
    func placeholder(in context: Context) -> GlanceEntry { Source.sample() }
    func snapshot(for configuration: ChooseSymptomIntent, in context: Context) async -> GlanceEntry {
        context.isPreview ? Source.sample() : Source.entries(symptom: configuration.symptom?.id)[0]
    }
    func timeline(for configuration: ChooseSymptomIntent, in context: Context) async -> Timeline<GlanceEntry> {
        Timeline(entries: Source.entries(symptom: configuration.symptom?.id), policy: .never)
    }
}

struct SymptomWidget: Widget {
    var body: some WidgetConfiguration {
        AppIntentConfiguration(kind: "symptom", intent: ChooseSymptomIntent.self, provider: SymptomProvider()) { entry in
            SymptomGlance(entry.reading, symptom: entry.symptom, now: entry.date) { symptom, severity in
                Button(intent: LogSymptomIntent(symptom: symptom, severity: severity)) { Text(verbatim: severity.formatted()) }
                    .accessibilityLabel(Text("Log \(severity) of 10"))
            }
            .glanceBackground().widgetURL(URL(string: "anamnesis://symptoms"))
        }
        .configurationDisplayName("Log a symptom")
        .description("One tap, from 0 to 10.")
        .supportedFamilies([.systemMedium])
    }
}
