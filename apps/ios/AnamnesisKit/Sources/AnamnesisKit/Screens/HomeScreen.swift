import AnamnesisCore
import AnamnesisGlance
import SwiftUI

struct HomeData: Sendable {
    var toCheck: Int
    var coming: [Record]
    var feelings: [SymptomGlance]
    /// Taken now.
    var medicines: [CourseView]

    /// Of each on Home.
    static let most = 3
    var hasMore: Bool { feelings.count > Self.most || medicines.count > Self.most }

    static func load(_ core: any HealthCore, now: Date = .now, zone: TimeZone = .current) async throws -> HomeData {
        HomeData(
            toCheck: try await CheckData.load(core).count,
            coming: coming(appointments: try await core.list(kind: .appointment), advice: try await core.list(kind: .recommendation), now: now, zone: zone),
            feelings: try await SymptomGlance.load(core, now: now, zone: zone),
            medicines: try await core.courses(today: Day.string(now, zone: zone)).filter { $0.status == .active })
    }

    /// The next booked appointment, then what still has to be booked or done, by date. At most three.
    static func coming(appointments: [Record], advice: [Record], now: Date, zone: TimeZone = .current) -> [Record] {
        func status(_ record: Record) -> AppointmentStatus? { if case .appointment(let value) = record.body { value.status } else { nil } }
        func byDate(_ a: Record, _ b: Record) -> Bool { (a.body.date ?? .distantFuture) < (b.body.date ?? .distantFuture) }
        let next = appointments.filter { status($0) == .booked && !isOver($0, now: now, zone: zone) }.sorted(by: byDate).first
        // "Come back if you faint" is a warning, not something to do.
        let todo = appointments.filter { status($0) == .toBook } + advice.filter {
            if case .recommendation(let value) = $0.body { value.status == .open && value.kind != .returnIf } else { false }
        }
        return Array(([next].compactMap { $0 } + todo.sorted(by: byDate)).prefix(3))
    }

    /// "In March" is over when March is over. An exact time counts until the end of its day.
    static func isOver(_ record: Record, now: Date, zone: TimeZone = .current) -> Bool {
        guard case .appointment(let appointment) = record.body, let planned = appointment.plannedFor, let date = planned.startDate else { return false }
        let calendar = Day.calendar(zone), start = calendar.startOfDay(for: date)
        let end = switch planned.precision {
        case .month: calendar.date(byAdding: .month, value: 1, to: start)
        case .season: calendar.date(byAdding: .month, value: 3, to: start)
        case .year: calendar.date(byAdding: .year, value: 1, to: start)
        default: calendar.date(byAdding: .day, value: 1, to: start)
        }
        return (end ?? start) <= now
    }
}

/// To read and open. Nothing to tick.
private struct HealthRows: View {
    let feelings: [SymptomGlance]
    let medicines: [CourseView]

    var body: some View {
        ForEach(feelings) { glance in NavigationLink(value: Route.symptom(glance.id)) { SymptomGlanceRow(glance: glance) } }
        ForEach(medicines, id: \.course.id) { view in NavigationLink(value: Route.course(view.course.id)) { CourseRow(view: view, showsBrand: false).padding(.vertical, 4) } }
    }
}

/// "Show all".
struct HealthNowScreen: View {
    var body: some View {
        Loaded { try await HomeData.load($0) } content: { data in
            List {
                if !data.feelings.isEmpty { Section("Symptoms") { HealthRows(feelings: data.feelings, medicines: []) } }
                if !data.medicines.isEmpty { Section("Medicines") { HealthRows(feelings: [], medicines: data.medicines) } }
            }
            .insetGroups()
        }
        .navigationTitle("My health now")
        .inlineTitle()
    }
}

struct HomeScreen: View {
    @Environment(AppModel.self) private var model
    @State private var isShowingSettings = false

    var body: some View {
        NavigationStack {
            Loaded { try await HomeData.load($0) } content: { data in
                List {
                    Section { HomeButtons().listRowInsets(EdgeInsets()).listRowBackground(Color.clear).listRowSeparator(.hidden) }
                    if model.standing != .normal { Section { StandingNotice(standing: model.standing) } }
                    if let problem = model.sync.problem, model.sync.waiting > 0 {
                        Section {
                            Label { Text("Your latest changes are only on this phone.") } icon: { Image(systemName: "exclamationmark.icloud").foregroundStyle(.orange) }
                            AsyncButton("Send them now") { await model.syncNow() }
                        } footer: { Text(verbatim: problem.asSentence) }
                    } else if let problem = model.sync.problem, model.standing == .normal {
                        Section { Label { Text(verbatim: problem.asSentence) } icon: { Image(systemName: "info.circle").foregroundStyle(.orange) } }
                    }
                    if model.medicines.states.values.contains { $0 != .on } {
                        Section { NavigationLink(value: Route.medicines) { Label { Text("Look at your medicine reminders") } icon: { Image(systemName: "bell.slash").foregroundStyle(.orange) }.padding(.vertical, 8) } }
                    }
                    if data.toCheck > 0 {
                        Section {
                            NavigationLink(value: Route.check) {
                                Label { Text("To check: \(data.toCheck)").font(.headline) } icon: { Image(systemName: "tray.full").foregroundStyle(.orange) }.padding(.vertical, 8)
                            }
                        }
                    }
                    if !data.feelings.isEmpty || !data.medicines.isEmpty {
                        Section("My health now") {
                            HealthRows(feelings: Array(data.feelings.prefix(HomeData.most)), medicines: Array(data.medicines.prefix(HomeData.most)))
                            if data.hasMore { NavigationLink(value: Route.health) { Text("Show all").foregroundStyle(.tint).padding(.vertical, 6) } }
                        }
                    }
                    if !data.coming.isEmpty { Section("Coming up") { ForEach(data.coming, id: \.id) { RecordLink(record: $0) } } }
                    if data.toCheck == 0, data.coming.isEmpty, data.feelings.isEmpty, data.medicines.isEmpty {
                        Section { Text("After a scan, we show you what we read. You check it, and we put it in order.").foregroundStyle(.secondary).listRowBackground(Color.clear) }
                    }
                }
                .insetGroups()
            }
            .refreshable { await model.syncNow() }
            .navigationTitle("Home")
            .inlineTitle()
            .routes()
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Button("Settings") { isShowingSettings = true }
                }
            }
            .sheet(isPresented: $isShowingSettings) { SettingsScreen() }
        }
    }
}

/// What the app is for. The three beside each other on an iPad, and the quieter way in under them.
private struct HomeButtons: View {
    @Environment(AppModel.self) private var model
    @Environment(\.horizontalSizeClass) private var width
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        let layout = width == .regular ? AnyLayout(HStackLayout(spacing: 14)) : AnyLayout(VStackLayout(spacing: 12))
        VStack(spacing: 12) { layout {
            button("Scan a document", "Prescription, result or letter", "doc.viewfinder", isFilled: true) { model.isScanning = true }
            button("Ask a question", "About your own records", "bubble.left.and.text.bubble.right", isFilled: false) { model.isAsking = true }
            button("How do I feel?", "Note a symptom", "heart", isFilled: false) { model.isFeeling = true }
        }
        add }
        .padding(.vertical, 8)
    }

    private var add: some View {
        Button { model.isAdding = true } label: {
            HStack(spacing: 16) {
                Image(systemName: "square.and.pencil").font(.system(size: 24)).frame(width: 48)
                VStack(alignment: .leading, spacing: 2) {
                    Text("Add a record").font(.headline)
                    if !size.isAccessibilitySize { Text("Type it in yourself").font(.subheadline).foregroundStyle(.primary) }
                }
                Spacer(minLength: 0)
            }
            .multilineTextAlignment(.leading)
            .padding(.horizontal, 18).padding(.vertical, 8).frame(maxWidth: .infinity, minHeight: 60)
            .foregroundStyle(.tint)
            .overlay { RoundedRectangle(cornerRadius: 20).strokeBorder(.tint.opacity(0.5), lineWidth: 1.5) }
            .contentShape(.rect(cornerRadius: 20))
        }
        .buttonStyle(.plain)
        .dynamicTypeSize(...DynamicTypeSize.accessibility3)
    }

    private func button(_ title: LocalizedStringKey, _ text: LocalizedStringKey, _ symbol: String, isFilled: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 16) {
                Image(systemName: symbol).font(.system(size: 34)).frame(width: 48)
                VStack(alignment: .leading, spacing: 4) {
                    Text(title).font(.title2.bold())
                    // All three must fit on the screen.
                    if !size.isAccessibilitySize { Text(text).font(.body).foregroundStyle(isFilled ? AnyShapeStyle(.white) : AnyShapeStyle(.primary)) }
                }
                Spacer(minLength: 0)
            }
            .multilineTextAlignment(.leading)
            .padding(.horizontal, 18).padding(.vertical, 14).frame(maxWidth: .infinity, minHeight: 88)
            .foregroundStyle(isFilled ? AnyShapeStyle(.white) : AnyShapeStyle(.tint))
            .background(isFilled ? AnyShapeStyle(Brand.fill) : AnyShapeStyle(.tint.opacity(0.14)), in: .rect(cornerRadius: 24))
            .contentShape(.rect(cornerRadius: 24))
        }
        // Without this, a tap anywhere in a list row presses both.
        .buttonStyle(.plain)
        .dynamicTypeSize(...DynamicTypeSize.accessibility3)
    }
}

/// The one step after signing up.
struct FirstScanScreen: View {
    @Environment(AppModel.self) private var model
    @State private var isScanning = false

    var body: some View {
        StepPage(title: "Scan your first document", symbol: "doc.viewfinder") {
            Text("A prescription, a result or a letter. Whatever is on the table.")
            Text("We show you what we read. You check it before it goes into your records.").foregroundStyle(.secondary)
        } actions: {
            Button { isScanning = true } label: { Wide("Scan a document") }.buttonStyle(.main)
            AsyncButton { await model.enter() } label: { Wide("Later") }.buttonStyle(.bordered)
        }
        .fullScreen(isPresented: $isScanning) { ScanSheet() }
        .onChange(of: isScanning) { _, isShown in if !isShown { model.run(withoutCore: { await model.enter() }) } }
    }
}
