import AnamnesisCore
import Charts
import SwiftUI

struct SymptomsScreen: View {
    @Environment(AppModel.self) private var model

    private struct Content: Sendable {
        var symptoms: [Record]
        var glances: [String: SymptomGlance]
        var known: Known
    }

    var body: some View {
        Loaded { core in
            let glances = Dictionary(uniqueKeysWithValues: try await SymptomGlance.load(core).map { ($0.id, $0) })
            // As on Home: the one noted last comes first.
            let symptoms = try await core.list(kind: .symptom).newestFirst().sorted { (glances[$0.id]?.last.date ?? .distantPast) > (glances[$1.id]?.last.date ?? .distantPast) }
            return Content(
                symptoms: symptoms, glances: glances,
                known: try await core.sectionKnown(section: .symptom))
        } content: { data in
            List {
                if data.symptoms.isEmpty { SectionAnswer(section: .symptom, known: data.known) }
                group("Now", data, isOver: false)
                group("Over", data, isOver: true)
            }
            .insetGroups()
        }
        .navigationTitle("Symptoms")
        .inlineTitle()
        .toolbar { ToolbarItem(placement: .primaryAction) { Button("Add") { model.isFeeling = true } } }
    }

    @ViewBuilder private func group(_ title: LocalizedStringKey, _ data: Content, isOver: Bool) -> some View {
        let shown = data.symptoms.filter { if case .symptom(let symptom) = $0.body { (symptom.ended != nil) == isOver } else { false } }
        if !shown.isEmpty {
            Section(title) {
                ForEach(shown, id: \.id) { record in
                    NavigationLink(value: Route.symptom(record.id)) {
                        if let glance = data.glances[record.id] { SymptomGlanceRow(glance: glance) } else { Text(verbatim: record.title).font(.headline).padding(.vertical, 6) }
                    }
                }
            }
        }
    }
}

struct SymptomScreen: View {
    enum Span: Int, CaseIterable, Identifiable {
        case week = 7, month = 30, year = 365
        var id: Self { self }
        var label: LocalizedStringKey {
            switch self {
            case .week: "Week"
            case .month: "Month"
            case .year: "Year"
            }
        }
    }

    let id: String
    @State private var span = Span.month
    @State private var isNoting = false
    @State private var isAsking = false
    @State private var isReminding = false
    @Environment(AppModel.self) private var model
    @Environment(\.isInChat) private var isInChat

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
                Section {
                    Button { isNoting = true } label: { Label("How strong is it now?", systemImage: "heart").font(.headline).padding(.vertical, 6) }
                }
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
                Section {
                    if !isInChat { Button("Ask about this", systemImage: "bubble.left.and.text.bubble.right") { isAsking = true } }
                    NavigationLink(value: Route.summary) { Label("Show to a doctor", systemImage: "doc.richtext") }
                    if model.medicines.asksFeeling {
                        AsyncButton("Remove the reminder “How do you feel?”", role: .destructive) { try await model.removeFeelingReminder() }
                    } else {
                        Button("Remind me to note this", systemImage: "bell.badge") { isReminding = true }
                    }
                }
                Section("About this symptom") { RecordFields(data.symptom.body, linked: data.linked) }
                Section("Your notes") {
                    if data.entries.isEmpty { Text("Nothing noted yet.").foregroundStyle(.secondary) }
                    ForEach(data.entries.prefix(100), id: \.id) { entry in NavigationLink(value: Route.record(entry.id)) { NoteRow(record: entry) } }
                }
            }
            .insetGroups()
            .navigationTitle(data.symptom.title)
            .toolbar {
                ToolbarItem(placement: .primaryAction) { RecordMenu(record: data.symptom) }
            }
            .sheet(isPresented: $isNoting) { FeelingSheet(symptom: data.symptom) }
            .sheet(isPresented: $isReminding) { FeelingReminderSheet() }
            // The name of a sensitive one is not filled in: what is typed is sent without another question.
            .sheet(isPresented: $isAsking) { ChatSheet(draft: data.symptom.isSensitive ? "" : String(localized: "How has this changed: \(data.symptom.title)?")) }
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
                Text("A gap means nothing was noted. It does not mean that it was gone.")
                if !data.series.changes.isEmpty { Text("Medicine changes are shown by date only. This does not mean a medicine was the cause.") }
                if data.series.notDrawn > 0 { Text("Not drawn, because the strength or the exact day is missing: \(data.series.notDrawn)") }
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
                        Text(verbatim: "\(index + 1)").font(.caption2.bold()).foregroundStyle(.primary)
                    }
                    .accessibilityLabel(change.date.formatted(date: .abbreviated, time: .omitted))
                    .accessibilityValue("\(change.medicine), \(change.text)")
            }
            // The line joins the highest entry of days that follow each other, and stops at a gap.
            ForEach(series.days) { day in
                LineMark(x: .value("Date", noon(day.date)), y: .value("Strength", day.highest), series: .value("Run", day.run))
                    .foregroundStyle(.tint).accessibilityHidden(true)
            }
            ForEach(series.points) { point in
                PointMark(x: .value("Date", noon(point.date)), y: .value("Strength", point.severity))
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
            if series.points.isEmpty { Text("Nothing noted in this period").foregroundStyle(.secondary) }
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
        item("Days noted", String(localized: "\(Int(stats.daysLogged)) of \(Int(stats.daysInRange))"))
    }

    private func item(_ label: LocalizedStringKey, _ value: String?) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(label).font(.caption).foregroundStyle(.secondary)
            Text(value ?? String(localized: "Nothing")).font(.headline).monospacedDigit()
        }
        .fixedSize()
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

/// The strength, the day, and what was written.
private struct NoteRow: View {
    let record: Record

    var body: some View {
        if case .symptomEntry(let entry) = record.body {
            VStack(alignment: .leading, spacing: 2) {
                Beside(spacing: 8) {
                    Text(verbatim: entry.severity.map { "\($0) · " + Strength.word(Int($0)) } ?? record.title).font(.headline)
                    Spacer(minLength: 0)
                    Text(verbatim: entry.happenedAt.text).font(.subheadline).foregroundStyle(.secondary)
                }
                if let note = record.envelope.note { Text(verbatim: note).font(.subheadline) }
                if !entry.triggers.isEmpty { Text(verbatim: entry.triggers.map(\.text).joined(separator: ", ")).font(.subheadline).foregroundStyle(.secondary) }
            }
            .accessibilityElement(children: .combine)
        }
    }
}
