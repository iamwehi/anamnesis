import AnamnesisGlance
import SwiftUI
import WidgetKit

@main
struct HomeWidgets: WidgetBundle {
    var body: some Widget { EmergencyWidget() }
}

private struct Entry: TimelineEntry { var date: Date; var card: EmergencyCard? }

private struct Provider: TimelineProvider {
    /// The gallery and placeholders show invented lines only.
    func placeholder(in context: Context) -> Entry { Entry(date: .now, card: .sample) }
    func getSnapshot(in context: Context, completion: @escaping (Entry) -> Void) { completion(context.isPreview ? Entry(date: .now, card: .sample) : now) }
    func getTimeline(in context: Context, completion: @escaping (Timeline<Entry>) -> Void) { completion(Timeline(entries: [now], policy: .never)) }
    private var now: Entry { Entry(date: .now, card: CardStore.shared()?.load()) }
}

/// Shows only lines that the user picked for everyone to see, so iOS need not hide them while the phone is locked.
struct EmergencyWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "emergency-card", provider: Provider()) { CardWidgetView(entry: $0).containerBackground(.background, for: .widget) }
            .configurationDisplayName("Emergency card")
            .description("The lines you picked in the app. Anyone who holds the phone can read them.")
            .supportedFamilies([.accessoryRectangular, .systemSmall, .systemMedium, .systemLarge])
    }
}

private struct CardWidgetView: View {
    let entry: Entry
    @Environment(\.widgetFamily) private var family
    var body: some View {
        CardView(entry.card, most: family == .accessoryRectangular ? 2 : family == .systemLarge ? 16 : 6).tint(Brand.accent).dynamicTypeSize(...DynamicTypeSize.accessibility1)
    }
}
