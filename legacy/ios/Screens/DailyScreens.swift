import AnamnesisCore
import Charts
import SwiftUI

/// One switch, when it was last updated, what is read, and who can see it. Off until the user turns it on.
struct AppleHealthScreen: View {
    @Environment(AppModel.self) private var model
    @State private var isWorking = false
    @State private var problem: Problem?
    private struct Content: Sendable { var agents: [String]?; var otherPhone: Bool }

    var body: some View {
        Loaded { core in
            let agents = try? await core.agents().filter { !$0.ended && $0.grants.contains { $0.collection == .general } }.map(\.name)
            return Content(agents: agents, otherPhone: try await core.importer()?.isThisDevice == false)
        } content: { data in
            Form {
                Section { Toggle("Use Apple Health", isOn: isOn) } footer: { if model.settings.health { Text(state) } }
                HealthObstacle()
                if !model.settings.health, data.otherPhone { Section { Text("Another phone imports now. If you turn this on, this phone does it instead.") } }
                Section {
                    Text("Anamnesis reads your steps, sleep, resting pulse and weight from Apple Health, and keeps one value a day. Only you can read them.")
                    if let agents = data.agents { if !agents.isEmpty { Text("These AI agents will see them too: \(agents.formatted(.list(type: .and)))") } }
                    else { Text("AI agents that may read your general records will see them too.") }
                    Text("It starts with the last 30 days. Later it reads new days when you open the app. It never changes anything in Apple Health.")
                    Text("You can turn it off at any time. What is already saved stays in your records until you delete it.")
                }
            }
            .formStyle(.grouped)
            .disabled(isWorking)
        }
        .navigationTitle("Apple Health")
        .inlineTitle()
        .problemAlert($problem)
    }

    private var state: String {
        let status = model.health.status
        guard let done = status.lastDone else { return String(localized: "Not updated yet. It tries again when you open the app.") }
        let updated = String(localized: "Last updated \(done.formatted(date: .abbreviated, time: .shortened)).")
        // Apple does not say when reading is no longer allowed. An old day shows it.
        guard let newest = status.newest else { return updated }
        return updated + " " + String(localized: "The newest value is from \(FuzzyDate(start: newest, end: nil, precision: .day, timeZone: nil).text).")
    }

    private var isOn: Binding<Bool> {
        Binding(get: { model.settings.health }, set: { new in
            isWorking = true
            Task {
                do { if new { try await model.turnOnHealth() } else { await model.turnOffHealth() } } catch { problem = Problem(error) }
                isWorking = false
            }
        })
    }
}

/// One sentence and one button. Nothing when all is well.
struct HealthObstacle: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        if model.settings.health, let obstacle = model.health.status.obstacle {
            Section {
                switch obstacle {
                case .notAsked:
                    Text("Anamnesis has not asked to read Apple Health on this phone yet.")
                    AsyncButton("Go on") { try await model.turnOnHealth() }
                case .otherPhone:
                    Text("Another phone imports now.")
                    AsyncButton("Import on this phone") { try await model.turnOnHealth() }
                case .askAgain:
                    Text("You signed in again, so the import has stopped. Import on this phone again?")
                    AsyncButton("Import on this phone") { try await model.turnOnHealth() }
                case .nothingYet:
                    Text("No finished day has come from Apple Health yet. If there are values, Anamnesis may not be allowed to read them. In the Health app, tap your picture, then Apps, then Anamnesis.")
                    Button("Open the Health app") { Platform.openHealth() }
                }
            }
        }
    }
}

/// One chart for each kind. A day without a value stays empty.
struct DailyScreen: View {
    enum Span: Int, CaseIterable, Identifiable {
        case month = 30, year = 365
        var id: Self { self }
        var label: LocalizedStringKey { self == .month ? "Month" : "Year" }
    }
    @State private var span = Span.month
    private struct Content: Sendable { var series: [DailySeries]; var values: [Daily: [String: Daily.Value]]; var from: Date; var to: Date }

    var body: some View {
        let days = span.rawValue
        Loaded(String(days)) { core in
            let today = Day.string(.now), from = Day.adding(1 - days, to: today)
            let values = try await Daily.load(core)
            let series = Daily.allCases.compactMap { daily in values[daily].map { DailySeries.make(daily, $0, from: from, days: days) } }
            return Content(series: series, values: values, from: Day.date(from) ?? .now, to: Day.adding(1, to: Day.date(today) ?? .now))
        } content: { data in
            List {
                HealthObstacle()
                if data.series.isEmpty { Text("Nothing here yet.").foregroundStyle(.secondary) } else {
                    Section {
                        Picker("Period", selection: $span) { ForEach(Span.allCases) { Text($0.label).tag($0) } }.pickerStyle(.segmented).labelsHidden()
                    } footer: { Text("A gap means that there is no value for that day. Tap a day to read it.") }
                    ForEach(data.series, id: \.daily) { series in
                        DailySection(series: series, records: data.values[series.daily, default: [:]].mapValues(\.record), from: data.from, to: data.to).id("\(series.daily)/\(days)")
                    }
                }
            }
            .insetGroups()
        }
        .navigationTitle("Steps, sleep and weight")
        .inlineTitle()
    }
}

private struct DailySection: View {
    let series: DailySeries
    let records: [String: String]
    let from: Date
    let to: Date
    @State private var picked: String?

    var body: some View {
        Section {
            if let summary = series.summary {
                Text(summary).font(.headline)
                DailyChart(series: series, from: from, to: to, picked: $picked)
                if let picked { reading(picked) }
            } else { Text("No values in this period").foregroundStyle(.secondary) }
        } header: { Text(series.daily.title) } footer: { if series.daily == .sleep { Text("A night counts for the day on which it ends.") } }
    }

    @ViewBuilder private func reading(_ day: String) -> some View {
        let name = FuzzyDate(start: day, end: nil, precision: .day, timeZone: nil).text
        if let point = series.points.first(where: { $0.day == day }), let record = records[day] {
            NavigationLink(value: Route.record(record)) { LabeledContent(name, value: series.daily.text(point.value)) }
        } else { LabeledContent(name) { Text("No value") } }
    }
}

struct DailyChart: View {
    let series: DailySeries
    let from: Date
    let to: Date
    @Binding var picked: String?

    /// Hours for the sleep, so that the marks on the side are round.
    private func height(_ value: Double) -> Double { series.daily == .sleep ? value / 60 : value }

    var body: some View {
        Chart(series.points) { point in
            if series.daily.isAmount {
                BarMark(x: .value("Date", point.date, unit: .day), y: .value(Text(series.daily.title), height(point.value)))
                    .foregroundStyle(.tint).opacity(picked == nil || picked == point.day ? 1 : 0.5)
                    .accessibilityLabel(point.date.formatted(date: .abbreviated, time: .omitted)).accessibilityValue(series.daily.text(point.value))
            } else {
                // The line joins days that follow each other, and stops at a gap.
                LineMark(x: .value("Date", point.date, unit: .day), y: .value(Text(series.daily.title), height(point.value)), series: .value("Run", point.run))
                    .foregroundStyle(.tint).accessibilityHidden(true)
                PointMark(x: .value("Date", point.date, unit: .day), y: .value(Text(series.daily.title), height(point.value)))
                    .foregroundStyle(.tint).symbolSize(picked == point.day ? 100 : series.days > 100 ? 12 : 30)
                    .accessibilityLabel(point.date.formatted(date: .abbreviated, time: .omitted)).accessibilityValue(series.daily.text(point.value))
            }
        }
        .chartXScale(domain: from...to)
        .chartYScale(domain: .automatic(includesZero: series.daily.isAmount))
        .chartYAxis {
            AxisMarks(values: .automatic(desiredCount: 3)) { value in
                AxisGridLine()
                AxisValueLabel { if let number = value.as(Double.self) { if series.daily == .sleep { Text("\(number.formatted()) h") } else { Text(verbatim: number.formatted()) } } }
            }
        }
        // The finger lifts, and the day stays.
        .chartXSelection(value: Binding(get: { nil as Date? }, set: { if let date = $0 { picked = Day.string(date) } }))
        .frame(minHeight: 160)
        // The labels have no room to grow. The line below repeats the value at full size.
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
        .padding(.vertical, 6)
    }
}
