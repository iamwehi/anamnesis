import AnamnesisGlance
import SwiftUI
import WidgetKit

/// Lock Screen widget: the time of the next dose and a count, never a name.
///
/// It is an extension of its own because of file protection. The Home Screen extension hides everything while the phone
/// is locked, and a Lock Screen widget that is hidden then would be of no use. This one reads only `lock.json`.
@main
struct LockWidgets: WidgetBundle {
    var body: some Widget { NextDoseWidget() }
}

struct LockEntry: TimelineEntry {
    var date: Date
    var reading: GlanceReading<LockSnapshot>
}

private struct LockProvider: TimelineProvider {
    private var sample: LockEntry { LockEntry(date: .now, reading: .ready(.sample())) }
    private var entries: [LockEntry] {
        let now = Date.now
        guard let reading = GlanceStore.shared()?.readLock(at: now) else { return [LockEntry(date: now, reading: .empty)] }
        guard case .ready(let lock) = reading else { return [LockEntry(date: now, reading: reading)] }
        return lock.changes(after: now).map { LockEntry(date: $0, reading: lock.isCurrent(at: $0) ? .ready(lock) : .old) }
    }
    func placeholder(in context: Context) -> LockEntry { sample }
    func getSnapshot(in context: Context, completion: @escaping (LockEntry) -> Void) { completion(context.isPreview ? sample : entries[0]) }
    func getTimeline(in context: Context, completion: @escaping (Timeline<LockEntry>) -> Void) { completion(Timeline(entries: entries, policy: .never)) }
}

struct NextDoseWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "next-dose", provider: LockProvider()) { NextDoseView(entry: $0).containerBackground(.clear, for: .widget).widgetURL(URL(string: "anamnesis://today")) }
            .configurationDisplayName("Next dose")
            .description("The time and how many are left. No names.")
            .supportedFamilies([.accessoryCircular, .accessoryRectangular, .accessoryInline])
    }
}

private struct NextDoseView: View {
    let entry: LockEntry
    @Environment(\.widgetFamily) private var family
    var body: some View {
        switch family {
        case .accessoryCircular: ZStack { AccessoryWidgetBackground(); LockGlance(entry.reading, now: entry.date, shape: .circle) }
        case .accessoryInline: LockGlance(entry.reading, now: entry.date, shape: .line)
        default: LockGlance(entry.reading, now: entry.date, shape: .rectangle)
        }
    }
}
