import SwiftUI
import WidgetKit

/// The three things the app is for, and the next appointment. The buttons work whatever the file says.
public struct Glance<Door: View>: View {
    private let reading: GlanceReading
    private let now: Date
    private let isSmall: Bool
    private let door: (GlanceDoor, GlanceDoorLabel) -> Door

    /// `door` wraps the label in a button. The widget uses an app intent, and the pictures for the tests a plain one.
    public init(_ reading: GlanceReading, now: Date, isSmall: Bool, @ViewBuilder door: @escaping (GlanceDoor, GlanceDoorLabel) -> Door) {
        self.reading = reading
        self.now = now
        self.isSmall = isSmall
        self.door = door
    }

    private var next: GlanceSnapshot.Appointment? { if case .ready(let snapshot) = reading { snapshot.appointment(at: now) } else { nil } }

    public var body: some View {
        let layout = isSmall ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8)) : AnyLayout(HStackLayout(spacing: 10))
        VStack(alignment: .leading, spacing: 8) {
            layout {
                door(.scan, GlanceDoorLabel(door: .scan, isRow: isSmall))
                door(.ask, GlanceDoorLabel(door: .ask, isRow: isSmall))
                door(.feel, GlanceDoorLabel(door: .feel, isRow: isSmall))
            }
            .buttonStyle(.plain)
            // In a small widget the three buttons need all the room.
            if !isSmall { appointment }
        }
        .dynamicTypeSize(...DynamicTypeSize.accessibility2)
    }

    @ViewBuilder private var appointment: some View {
        if let next {
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: next.when).font(.subheadline.weight(.semibold))
                Text(verbatim: [next.title, next.place].compactMap { $0 }.joined(separator: ", ")).font(.caption).foregroundStyle(.secondary)
            }
            .lineLimit(1).minimumScaleFactor(0.7)
            .accessibilityElement(children: .combine)
        } else if case .ready = reading {
            Text("No appointment is booked.").font(.caption).foregroundStyle(.secondary)
        }
    }
}

public struct GlanceDoorLabel: View {
    let door: GlanceDoor
    /// Icon and word in one row. Otherwise the word is below and may take two lines.
    let isRow: Bool
    @Environment(\.dynamicTypeSize) private var size
    @Environment(\.widgetRenderingMode) private var rendering
    private var name: Text {
        switch door {
        case .scan: Text("Scan")
        case .ask: Text("Ask")
        case .feel: Text("How do I feel?")
        }
    }
    private var symbol: String {
        switch door {
        case .scan: "doc.viewfinder"
        case .ask: "bubble.left.and.text.bubble.right"
        case .feel: "heart"
        }
    }
    public var body: some View {
        // iOS draws a tinted widget in one colour, so there a filled button would hide its word.
        let isFilled = door == .scan && rendering == .fullColor
        let layout = isRow ? AnyLayout(HStackLayout(spacing: 8)) : AnyLayout(VStackLayout(spacing: 4))
        layout {
            // At the largest text the word needs all the room.
            if !size.isAccessibilitySize { Image(systemName: symbol).font(.title3).accessibilityHidden(true) }
            name.font(.headline).lineLimit(2).multilineTextAlignment(.center).minimumScaleFactor(0.5)
        }
        .padding(.horizontal, 6)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .foregroundStyle(isFilled ? AnyShapeStyle(.white) : AnyShapeStyle(.tint))
        .background(isFilled ? AnyShapeStyle(Brand.fill) : AnyShapeStyle(.tint.opacity(door == .scan ? 0.35 : 0.18)), in: .rect(cornerRadius: 14))
        .contentShape(.rect(cornerRadius: 14))
        .accessibilityElement(children: .combine)
    }
}
