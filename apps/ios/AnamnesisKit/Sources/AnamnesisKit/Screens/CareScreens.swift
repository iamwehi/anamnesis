import AnamnesisCore
import SwiftUI

struct CareScreen: View {
    @State private var adding: RecordKind?

    private struct Content: Sendable {
        var upcoming: [Record] = []
        var toBook: [Record] = []
        var past: [Record] = []
        var visits: [Record]
        var openAdvice: [Record]
    }

    var body: some View {
        NavigationStack {
            Loaded { core in
                let advice = try await core.list(kind: .recommendation).filter { if case .recommendation(let advice) = $0.body { advice.status == .open } else { false } }
                var content = Content(visits: try await core.list(kind: .visit).newestFirst(), openAdvice: advice)
                for record in try await core.list(kind: .appointment) {
                    guard case .appointment(let appointment) = record.body else { continue }
                    switch appointment.status {
                    case .booked: content.upcoming.append(record)
                    case .toBook: content.toBook.append(record)
                    case .done, .cancelled, .missed: content.past.append(record)
                    }
                }
                content.upcoming.sort { ($0.body.date ?? .distantFuture) < ($1.body.date ?? .distantFuture) }
                content.toBook.sort { ($0.body.date ?? .distantFuture) < ($1.body.date ?? .distantFuture) }
                content.past = content.past.newestFirst()
                return content
            } content: { data in
                List {
                    Section { NavigationLink(value: Route.advice) { LabeledContent { Text(verbatim: data.openAdvice.count.formatted()) } label: { Label("Open advice", systemImage: "text.bubble") } } }
                    list("Booked", data.upcoming)
                    list("To book", data.toBook)
                    list("Visits", data.visits)
                    list("Earlier appointments", data.past)
                }
                .insetGroups()
                .overlay {
                    if data.upcoming.isEmpty && data.toBook.isEmpty && data.visits.isEmpty && data.past.isEmpty {
                        ContentUnavailableView("No appointments or visits yet", systemImage: "calendar", description: Text("Add one with the plus button."))
                    }
                }
            }
            .navigationTitle("Care")
            .routes()
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Menu("Add", systemImage: "plus") {
                        ForEach([RecordKind.appointment, .visit, .recommendation, .provider], id: \.self) { kind in
                            Button { adding = kind } label: { Label { Text(kind.label) } icon: { Image(systemName: kind.symbol) } }
                        }
                    }
                }
            }
            .sheet(item: $adding) { RecordEditor(adding: $0) }
        }
    }

    @ViewBuilder private func list(_ title: LocalizedStringKey, _ records: [Record]) -> some View {
        if !records.isEmpty { Section(title) { ForEach(records, id: \.id) { RecordLink(record: $0) } } }
    }
}

struct AppointmentScreen: View {
    let id: String
    @Environment(AppModel.self) private var model
    @State private var answering: Int?
    @State private var newQuestion = ""
    @State private var isFinishing = false
    @State private var isPreparing = false

    private struct Content: Sendable { var record: Record; var linked: [String: Record] }

    var body: some View {
        let id = id
        Loaded(id) { core in
            let record = try await core.required(id)
            return Content(record: record, linked: try await core.linked([record.body]))
        } content: { data in
            if case .appointment(let appointment) = data.record.body {
                List {
                    CalendarDifference(record: data.record)
                    Section { RecordFields(withoutQuestions(appointment), linked: data.linked) }
                    questions(data.record, appointment)
                    if [.booked, .toBook].contains(appointment.status) {
                        Section {
                            Button("Prepare a summary", systemImage: "sparkles") { isPreparing = true }
                            Button("It took place", systemImage: "checkmark") { isFinishing = true }
                            Button("It was missed", systemImage: "xmark") { set(data.record, .missed) }
                            Button("It was cancelled", systemImage: "calendar.badge.minus") { set(data.record, .cancelled) }
                        }
                    }
                }
                .insetGroups()
                .navigationTitle(data.record.title)
                .toolbar { RecordMenu(record: data.record) }
                .sheet(isPresented: $isFinishing) { VisitFromAppointment(record: data.record, appointment: appointment) }
                .sheet(isPresented: $isPreparing) { VisitSummarySheet(appointment: data.record.id) }
                .sheet(item: Binding(get: { answering.map(Index.init) }, set: { answering = $0?.id })) { index in
                    AnswerSheet(record: data.record, index: index.id)
                }
            }
        }
        .inlineTitle()
    }

    private struct Index: Identifiable { var id: Int }

    private func withoutQuestions(_ appointment: Appointment) -> RecordBody {
        var appointment = appointment
        appointment.questions = []
        return .appointment(value: appointment)
    }

    private func questions(_ record: Record, _ appointment: Appointment) -> some View {
        Section {
            ForEach(appointment.questions.indices, id: \.self) { index in
                Button { answering = index } label: {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(appointment.questions[index].question)
                        if let answer = appointment.questions[index].answer { Text(answer).foregroundStyle(.secondary) }
                        else { Text("Add the answer").font(.subheadline).foregroundStyle(.tint) }
                    }
                }
                .foregroundStyle(.primary)
            }
            HStack {
                TextField("A question to ask", text: $newQuestion, axis: .vertical)
                Button("Add question", systemImage: "plus.circle.fill") {
                    var changed = appointment
                    changed.questions.append(Question(question: newQuestion.trimmingCharacters(in: .whitespacesAndNewlines), answer: nil))
                    model.run { core in
                        _ = try await core.update(id: record.id, baseVersionId: record.envelope.versionId, draft: Draft(changing: record, to: .appointment(value: changed)))
                        newQuestion = ""
                    }
                }
                .labelStyle(.iconOnly)
                .disabled(newQuestion.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        } header: {
            Text("Questions to ask")
        }
    }

    private func set(_ record: Record, _ status: AppointmentStatus) {
        guard case .appointment(var appointment) = record.body else { return }
        appointment.status = status
        let draft = Draft(changing: record, to: .appointment(value: appointment))
        model.run { _ = try await $0.update(id: record.id, baseVersionId: record.envelope.versionId, draft: draft) }
    }
}

private struct AnswerSheet: View {
    let record: Record
    let index: Int
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var text = ""

    private var appointment: Appointment? {
        if case .appointment(let appointment) = record.body, appointment.questions.indices.contains(index) { appointment } else { nil }
    }

    var body: some View {
        NavigationStack {
            Form {
                if let appointment { Section { Text(appointment.questions[index].question) } }
                Section("What they said") { TextField("Answer", text: $text, axis: .vertical).lineLimit(3...12) }
            }
            .formStyle(.grouped)
            .navigationTitle("Answer")
            .inlineTitle()
            .onAppear { text = appointment?.questions[index].answer ?? "" }
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    AsyncButton("Save") {
                        guard var changed = appointment else { return }
                        changed.questions[index].answer = text.isEmpty ? nil : text
                        _ = try await model.core.update(id: record.id, baseVersionId: record.envelope.versionId, draft: Draft(changing: record, to: .appointment(value: changed)))
                        dismiss()
                    }
                }
            }
        }
        .presentationDetents([.medium, .large])
    }
}

/// Writes the visit, then links the appointment to it.
private struct VisitFromAppointment: View {
    let record: Record
    let appointment: Appointment
    @Environment(AppModel.self) private var model

    var body: some View {
        RecordEditor(adding: .visit, starting: .visit(value: Visit(
            happenedAt: appointment.plannedFor.flatMap { [.minute, .day].contains($0.precision) ? $0 : nil } ?? .day(.now),
            provider: appointment.provider, mode: .inPerson, endedAt: nil, reasons: [], summary: nil, diagnoses: [])), isSensitive: record.isSensitive
        ) { visit in
            var done = appointment
            done.status = .done
            done.visit = visit.id
            let draft = Draft(changing: record, to: .appointment(value: done))
            model.run { _ = try await $0.update(id: record.id, baseVersionId: record.envelope.versionId, draft: draft) }
        }
    }
}

struct VisitScreen: View {
    let id: String
    @State private var adding: RecordKind?

    private struct Content: Sendable {
        var record: Record
        var linked: [String: Record]
        var decisions: [Record]
        var advice: [Record]
        var results: [Record]
    }

    var body: some View {
        let id = id
        Loaded(id) { core in
            let record = try await core.required(id)
            return Content(
                record: record, linked: try await core.linked([record.body]),
                decisions: try await core.list(kind: .regimen).filter { if case .regimen(let regimen) = $0.body { regimen.decidedIn == id } else { false } },
                advice: try await core.list(kind: .recommendation).filter { if case .recommendation(let advice) = $0.body { advice.givenIn == id } else { false } },
                results: try await core.list(kind: .labResult).filter { if case .labResult(let result) = $0.body { result.visit == id } else { false } })
        } content: { data in
            List {
                Section { RecordFields(data.record.body, linked: data.linked) }
                if !data.decisions.isEmpty { Section("Medicine changes decided here") { ForEach(data.decisions, id: \.id) { RecordLink(record: $0) } } }
                Section("Advice given here") {
                    ForEach(data.advice, id: \.id) { RecordLink(record: $0) }
                    Button("Add advice", systemImage: "plus") { adding = .recommendation }
                }
                if !data.results.isEmpty { Section("Results") { ForEach(data.results, id: \.id) { RecordLink(record: $0) } } }
            }
            .insetGroups()
            .navigationTitle("Visit")
            .toolbar { RecordMenu(record: data.record) }
            .sheet(item: $adding) { kind in
                RecordEditor(adding: kind, starting: advice(for: data.record), isSensitive: data.record.isSensitive)
            }
        }
        .inlineTitle()
    }

    private func advice(for record: Record) -> RecordBody? {
        guard case .visit(let visit) = record.body, case .recommendation(var advice) = RecordBody.blank(.recommendation) else { return nil }
        advice.givenIn = record.id
        advice.givenBy = visit.provider
        return .recommendation(value: advice)
    }
}

/// Advice in the clinician's own words. Warning signs come first and are never interpreted.
struct AdviceScreen: View {
    @Environment(AppModel.self) private var model
    @State private var isAdding = false

    var body: some View {
        Loaded { try await $0.list(kind: .recommendation).newestFirst() } content: { records in
            List {
                let open = records.filter { status($0) == .open }
                group("Come back if", open.filter(isWarning))
                group("Open", open.filter { !isWarning($0) })
                group("Planned", records.filter { status($0) == .planned })
                group("Closed", records.filter { [.done, .declined, .replaced].contains(status($0)) })
            }
            .insetGroups()
            .overlay { if records.isEmpty { ContentUnavailableView("No advice noted yet", systemImage: "text.bubble") } }
        }
        .navigationTitle("Advice")
        .toolbar { ToolbarItem(placement: .primaryAction) { Button("Add advice", systemImage: "plus") { isAdding = true } } }
        .sheet(isPresented: $isAdding) { RecordEditor(adding: .recommendation) }
    }

    private func status(_ record: Record) -> RecommendationStatus? { if case .recommendation(let advice) = record.body { advice.status } else { nil } }
    private func isWarning(_ record: Record) -> Bool { if case .recommendation(let advice) = record.body { advice.kind == .returnIf } else { false } }

    @ViewBuilder private func group(_ title: LocalizedStringKey, _ records: [Record]) -> some View {
        if !records.isEmpty {
            Section(title) {
                ForEach(records, id: \.id) { record in
                    RecordLink(record: record)
                        .swipeActions(edge: .leading) { Button("Done", systemImage: "checkmark") { set(record, .done) }.tint(.green) }
                        .contextMenu {
                            ForEach([RecommendationStatus.open, .planned, .done, .declined], id: \.self) { status in
                                Button { set(record, status) } label: { Text(status.label) }
                            }
                        }
                }
            }
        }
    }

    private func set(_ record: Record, _ status: RecommendationStatus) {
        guard case .recommendation(var advice) = record.body, advice.status != status else { return }
        advice.status = status
        let draft = Draft(changing: record, to: .recommendation(value: advice))
        model.run { _ = try await $0.update(id: record.id, baseVersionId: record.envelope.versionId, draft: draft) }
    }
}
