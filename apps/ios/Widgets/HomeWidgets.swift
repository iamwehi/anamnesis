import AnamnesisGlance
import SwiftUI
import WidgetKit

/// This extension has complete file protection, so iOS hides the widget while the phone is locked.
@main
struct HomeWidgets: WidgetBundle {
    var body: some Widget { AnamnesisWidget() }
}

private struct Entry: TimelineEntry {
    var date: Date
    var reading: GlanceReading
}

private struct Provider: TimelineProvider {
    /// The gallery and placeholders show invented data only.
    private var sample: Entry { Entry(date: .now, reading: .ready(.sample())) }
    private var entries: [Entry] {
        let now = Date.now, reading = GlanceStore.shared()?.read(at: now) ?? .empty
        guard case .ready(let snapshot) = reading else { return [Entry(date: now, reading: reading)] }
        return snapshot.changes(after: now).map { Entry(date: $0, reading: snapshot.isCurrent(at: $0) ? reading : .old) }
    }

    func placeholder(in context: Context) -> Entry { sample }
    func getSnapshot(in context: Context, completion: @escaping (Entry) -> Void) { completion(context.isPreview ? sample : entries[0]) }
    func getTimeline(in context: Context, completion: @escaping (Timeline<Entry>) -> Void) { completion(Timeline(entries: entries, policy: .never)) }
}

struct AnamnesisWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "anamnesis", provider: Provider()) { WidgetView(entry: $0).containerBackground(.background, for: .widget) }
            .configurationDisplayName("Scan, ask and note")
            .description("Scan a document, ask a question, note how you feel, and see your next appointment.")
            .supportedFamilies([.systemSmall, .systemMedium])
    }
}

private struct WidgetView: View {
    let entry: Entry
    @Environment(\.widgetFamily) private var family

    var body: some View {
        doors.tint(Brand.accent)
    }

    private var doors: some View {
        Glance(entry.reading, now: entry.date, isSmall: family == .systemSmall) { door, label in
            switch door {
            case .scan: Button(intent: OpenScanIntent()) { label }
            case .ask: Button(intent: OpenAskIntent()) { label }
            case .feel: Button(intent: OpenFeelIntent()) { label }
            }
        }
    }
}
