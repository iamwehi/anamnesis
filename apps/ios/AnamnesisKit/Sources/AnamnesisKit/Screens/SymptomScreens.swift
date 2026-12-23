import AnamnesisCore
import Charts
import SwiftUI

struct SymptomsScreen: View {
    @State private var isAdding = false
    @State private var logging: Record?

    private struct Content: Sendable {
        var symptoms: [Record]
        var stats: [String: SymptomStats]
        var known: Known
    }

    var body: some View {
        NavigationStack {
            Loaded { core in
                let symptoms = try await core.list(kind: .symptom)
                var stats: [String: SymptomStats] = [:]
                for symptom in symptoms {
                    stats[symptom.id] = try await core.symptomStats(symptom: symptom.id, from: Day.string(Day.adding(-29, to: .now)), to: Day.string(.now))
                }
                return Content(symptoms: symptoms.newestFirst(), stats: stats, known: try await core.sectionKnown(section: .symptom))
            } content: { data in
                List {
                    if data.symptoms.isEmpty { SectionAnswer(section: .symptom, known: data.known) }
                    group("Now", data, isOver: false)
                    group("Over", data, isOver: true)
                }
                .insetGroups()
            }
            .navigationTitle("Symptoms")
            .routes()
            .toolbar {
                ToolbarItem(placement: .primaryAction) { Button("Add a symptom", systemImage: "plus") { isAdding = true } }
            }
            .sheet(isPresented: $isAdding) { RecordEditor(adding: .symptom) }
            .sheet(item: $logging) { SymptomEntrySheet(symptom: $0) }
        }
    }

    @ViewBuilder private func group(_ title: LocalizedStringKey, _ data: Content, isOver: Bool) -> some View {
        let shown = data.symptoms.filter { if case .symptom(let symptom) = $0.body { (symptom.ended != nil) == isOver } else { false } }
        if !shown.isEmpty {
            Section(title) {
                ForEach(shown, id: \.id) { record in
                    NavigationLink(value: Route.symptom(record.id)) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(record.title).font(.headline)
                            if let stats = data.stats[record.id] { Text(line(stats)).font(.subheadline).foregroundStyle(.secondary) }
                        }
                    }
                    .swipeActions(edge: .leading, allowsFullSwipe: true) { Button("Log", systemImage: "square.and.pencil") { logging = record }.tint(.accentColor) }
                    .contextMenu { Button("Log an entry", systemImage: "square.and.pencil") { logging = record } }
                }
            }
        }
    }

    private func line(_ stats: SymptomStats) -> String {
        let logged = String(localized: "Logged \(Int(stats.daysLogged)) of the last \(Int(stats.daysInRange)) days")
        return stats.current.map { String(localized: "Last: \(Int($0)) of 10") + " · " + logged } ?? logged
    }
}

struct SymptomScreen: View {
    enum Span: Int, CaseIterable, Identifiable {
        case twoWeeks = 14, month = 30, quarter = 91, year = 365
        var id: Self { self }
        var label: LocalizedStringKey {
            switch self {
            case .twoWeeks: "2 weeks"
            case .month: "30 days"
            case .quarter: "3 months"
            case .year: "Year"
            }
        }
    }

    let id: String
    @State private var span = Span.month
    @State private var isLogging = false

    private struct Content: Sendable {
        var symptom: Record
        var linked: [String: Record]
        var stats: SymptomStats
        var series: SymptomSeries
        var entries: [Record]
        var from: Date
        var to: Date
    }

    var body: some View {
        let id = id, days = span.rawValue
        Loaded("\(id)/\(days)") { core in
            let to = Date.now, from = Day.adding(1 - days, to: to)
            let symptom = try await core.required(id)
            let entries = try await core.list(kind: .symptomEntry).filter { if case .symptomEntry(let entry) = $0.body { entry.symptom == id } else { false } }
            return Content(
                symptom: symptom, linked: try await core.linked([symptom.body]),
                stats: try await core.symptomStats(symptom: id, from: Day.string(from), to: Day.string(to)),
                series: SymptomSeries.make(symptom: id, entries: entries, courses: try await core.courses(today: Day.string(to)), from: from, to: to),
                entries: entries.newestFirst(), from: from, to: to)
        } content: { data in
            List {
                chart(data)
                if !data.series.changes.isEmpty {
                    Section("Medicine changes in this period") {
                        ForEach(Array(data.series.changes.enumerated()), id: \.element.id) { index, change in
                            LabeledContent {
                                Text(change.date, format: .dateTime.day().month())
                            } label: {
                                Text(verbatim: "\(index + 1). \(change.medicine)")
                                Text(change.text)
                            }
                        }
                    }
                }
                Section("Entries") {
                    if data.entries.isEmpty { Text("Nothing logged yet.").foregroundStyle(.secondary) }
                    ForEach(data.entries.prefix(100), id: \.id) { entry in NavigationLink(value: Route.record(entry.id)) { RecordRow(record: entry) } }
                }
                Section("About this symptom") { RecordFields(data.symptom.body, linked: data.linked) }
            }
            .insetGroups()
            .navigationTitle(data.symptom.title)
            .toolbar {
                ToolbarItem(placement: .primaryAction) { Button("Log an entry", systemImage: "square.and.pencil") { isLogging = true } }
                ToolbarItem(placement: .primaryAction) { RecordMenu(record: data.symptom) }
            }
            .sheet(isPresented: $isLogging) { SymptomEntrySheet(symptom: data.symptom) }
        }
        .inlineTitle()
    }

    private func chart(_ data: Content) -> some View {
        Section {
            Picker("Period", selection: $span) { ForEach(Span.allCases) { Text($0.label).tag($0) } }.pickerStyle(.segmented).labelsHidden()
            SymptomChart(series: data.series, from: data.from, to: data.to)
            StatsRow(stats: data.stats)
        } footer: {
            VStack(alignment: .leading, spacing: 6) {
                Text("A gap means nothing was logged. It does not mean the symptom was absent.")
                if !data.series.changes.isEmpty { Text("Medicine changes are shown by date only. This does not mean a medicine was the cause.") }
                if data.series.notDrawn > 0 { Text("Not drawn, because the severity or the exact day is missing: \(data.series.notDrawn)") }
            }
        }
    }
}

struct SymptomChart: View {
    let series: SymptomSeries
    let from: Date
    let to: Date

    var body: some View {
        Chart {
            ForEach(Array(series.changes.enumerated()), id: \.element.id) { index, change in
                RuleMark(x: .value("Date", change.date))
                    .foregroundStyle(.orange)
                    .lineStyle(StrokeStyle(lineWidth: 1.5, dash: [4, 3]))
                    .annotation(position: .top, spacing: 2, overflowResolution: .init(x: .fit(to: .chart), y: .disabled)) {
                        Text(verbatim: "\(index + 1)").font(.caption2.bold()).foregroundStyle(.orange)
                    }
                    .accessibilityLabel(change.date.formatted(date: .abbreviated, time: .omitted))
                    .accessibilityValue("\(change.medicine), \(change.text)")
            }
            // The line joins the highest entry of days that follow each other, and stops at a gap.
            ForEach(series.days) { day in
                LineMark(x: .value("Date", noon(day.date)), y: .value("Severity", day.highest), series: .value("Run", day.run))
                    .foregroundStyle(.tint).accessibilityHidden(true)
            }
            ForEach(series.points) { point in
                PointMark(x: .value("Date", noon(point.date)), y: .value("Severity", point.severity))
                    .foregroundStyle(.tint).symbolSize(36)
                    .accessibilityLabel(point.date.formatted(date: .abbreviated, time: .omitted))
                    .accessibilityValue("\(point.severity) of 10")
            }
        }
        .chartXScale(domain: Day.calendar(.current).startOfDay(for: from)...Day.adding(1, to: Day.calendar(.current).startOfDay(for: to)))
        .chartYScale(domain: 0...10)
        .chartYAxis { AxisMarks(values: [0, 5, 10]) }
        .frame(minHeight: 200)
        // Axis labels have no room to grow. The list below repeats every value at full size.
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
        .padding(.top, 20)
        .overlay {
            if series.points.isEmpty { Text("Nothing logged in this period").foregroundStyle(.secondary) }
        }
    }

    private func noon(_ date: Date) -> Date { Day.calendar(.current).startOfDay(for: date).addingTimeInterval(12 * 3600) }
}

private struct StatsRow: View {
    let stats: SymptomStats

    var body: some View { Beside(spacing: 8) { items } }

    @ViewBuilder private var items: some View {
        item("Last", stats.current.map { Int($0).formatted() })
        item("Average", stats.average.map { $0.formatted(.number.precision(.fractionLength(1))) })
        item("Worst", stats.worst.map { Int($0).formatted() })
        item("Days logged", String(localized: "\(Int(stats.daysLogged)) of \(Int(stats.daysInRange))"))
    }

    private func item(_ label: LocalizedStringKey, _ value: String?) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label).font(.caption).foregroundStyle(.secondary)
            Text(value ?? String(localized: "Not logged")).font(.headline).monospacedDigit()
        }
        .fixedSize()
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

struct SymptomEntrySheet: View {
    let symptom: Record
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var entry: SymptomEntry
    @State private var checks = FormChecks()

    init(symptom: Record) {
        self.symptom = symptom
        _entry = State(initialValue: SymptomEntry(symptom: symptom.envelope.id, happenedAt: .minute(.now), severity: nil, count: nil, triggers: [], related: []))
    }

    var body: some View {
        NavigationStack {
            Form { SymptomEntryFields(entry: $entry) }
                .formStyle(.grouped)
                .environment(checks)
                .navigationTitle(symptom.title)
                .inlineTitle()
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                    ToolbarItem(placement: .confirmationAction) {
                        AsyncButton("Save") {
                            _ = try await model.core.create(draft: Draft(RecordBody.symptomEntry(value: entry).tidied, collection: symptom.envelope.collection))
                            dismiss()
                        }
                        .disabled(!RecordBody.symptomEntry(value: entry).isNamed || !checks.isReady)
                    }
                }
        }
        .presentationDetents([.medium, .large])
    }
}
