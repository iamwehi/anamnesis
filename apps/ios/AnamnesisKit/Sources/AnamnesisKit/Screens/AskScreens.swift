import AnamnesisCore
import SwiftUI
import UniformTypeIdentifiers

struct AskScreen: View {
    @Environment(AppModel.self) private var model
    @State private var question = ""
    @State private var includesSensitive = false
    @State private var asked = ""
    @State private var answer: Answer?

    var body: some View {
        List {
            Section {
                TextField("For example: why was my dose lowered?", text: $question, axis: .vertical).lineLimit(2...6)
                Toggle("Include sensitive records", isOn: $includesSensitive)
                AsyncButton {
                    let text = question.trimmingCharacters(in: .whitespacesAndNewlines)
                    answer = nil
                    answer = try await model.core.ask(question: text, includeSensitive: includesSensitive)
                    asked = text
                    Platform.announce(String(localized: "The answer is ready"))
                } label: { Label("Ask", systemImage: "sparkles") }
                .disabled(question.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            } footer: {
                Text("A private AI answers from your record in a sealed computer that neither we nor its operator can look into. It does not give medical advice.")
            }
            if let answer { AnswerView(title: asked, answer: answer) }
        }
        .insetGroups()
        .navigationTitle("Ask")
        .inlineTitle()
    }
}

/// The text with the records it relies on, so every statement can be checked.
struct AnswerView: View {
    let title: String
    let answer: Answer

    var body: some View {
        let cites = answer.cites
        Section {
            if !answer.supported {
                Label("Your records do not answer this.", systemImage: "questionmark.folder").font(.headline)
            }
            if !answer.complete {
                Label("This may be incomplete. Some records did not fit, or a statement was removed because it could not be checked.", systemImage: "exclamationmark.triangle").foregroundStyle(.orange)
            }
            if answer.supported { MarkdownText(text: answer.text).textSelection(.enabled) }
        } header: {
            Text(title).textCase(nil)
        } footer: {
            Text("Written by AI. It can be wrong. Check the records below.")
        }
        if answer.supported || !cites.isEmpty { Section("From these records") {
            if cites.isEmpty, answer.supported { Text("It names no record, so there is nothing to check it against.").foregroundStyle(.secondary) }
            Loaded(cites.joined()) { core in
                var records: [Record] = []
                for id in cites { if let record = try await core.get(id: id) { records.append(record) } }
                return records
            } content: { records in
                ForEach(records, id: \.id) { RecordLink(record: $0, showsKind: true) }
            }
        } }
    }
}

struct VisitSummarySheet: View {
    let appointment: String?
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var includesSensitive = false
    @State private var answer: Answer?

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Toggle("Include sensitive records", isOn: $includesSensitive)
                    AsyncButton {
                        answer = try await model.core.visitSummary(appointment: appointment, includeSensitive: includesSensitive)
                    } label: { Label("Write the summary", systemImage: "sparkles") }
                } footer: {
                    Text("A private AI writes a short text for this appointment from your record. Read it before you share it.")
                }
                if let answer {
                    AnswerView(title: String(localized: "Summary"), answer: answer)
                    if answer.supported { Section { ShareLink(item: answer.complete ? answer.text : answer.text + "\n\n" + String(localized: "This summary may be incomplete.")) { Label("Share", systemImage: "square.and.arrow.up") } } }
                }
            }
            .insetGroups()
            .navigationTitle("Before the visit")
            .inlineTitle()
            .routes()
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}

/// Headings, bullets and bold text: all that the summaries use.
struct MarkdownText: View {
    let text: String

    enum Line: Equatable {
        case heading(Int, String), bullet(Int, String), plain(String)

        init?(_ raw: Substring) {
            let indent = raw.prefix { $0 == " " }.count
            let line = raw.trimmingCharacters(in: .whitespaces)
            guard !line.isEmpty else { return nil }
            let marks = line.prefix { $0 == "#" }.count
            if (1...6).contains(marks), line.dropFirst(marks).first == " " { self = .heading(marks, String(line.dropFirst(marks + 1))) }
            else if line.hasPrefix("- ") || line.hasPrefix("* ") { self = .bullet(indent / 2, String(line.dropFirst(2))) }
            else { self = .plain(line) }
        }
    }

    static func lines(_ text: String) -> [Line] { text.split(separator: "\n").compactMap(Line.init) }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(Self.lines(text).enumerated()), id: \.offset) { _, line in
                switch line {
                case .heading(let level, let text): inline(text).font(level <= 1 ? .title2.bold() : level == 2 ? .title3.bold() : .headline).padding(.top, 8).accessibilityAddTraits(.isHeader)
                case .bullet(let level, let text):
                    HStack(alignment: .firstTextBaseline) { Text(verbatim: "•").accessibilityHidden(true); inline(text) }.padding(.leading, CGFloat(level) * 16)
                case .plain(let text): inline(text)
                }
            }
        }
    }

    private func inline(_ text: String) -> Text {
        // Links are dropped: text from a scan or an AI must not lead anywhere.
        guard var result = try? AttributedString(markdown: text, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace)) else { return Text(verbatim: text) }
        result.link = nil
        return Text(result)
    }
}

struct SummaryScreen: View {
    @State private var isExporting = false

    var body: some View {
        Loaded { try await $0.clinicianSummary(today: Day.string(.now)) } content: { text in
            ActionPage {
                MarkdownText(text: text).textSelection(.enabled).padding().frame(maxWidth: 700, alignment: .leading).frame(maxWidth: .infinity)
            } actions: {
                Text("What you share leaves the encryption of this app. Send it only to people you trust.").font(.footnote).foregroundStyle(.secondary)
            }
            .toolbar {
                ToolbarItem(placement: .primaryAction) {
                    Menu("Share", systemImage: "square.and.arrow.up") {
                        ShareLink(item: text) { Label("Share as text", systemImage: "text.alignleft") }
                        Button("Export for a hospital system", systemImage: "curlybraces") { isExporting = true }
                    }
                }
            }
        }
        .navigationTitle("Summary for a doctor")
        .inlineTitle()
        .sheet(isPresented: $isExporting) { ExportSheet() }
    }
}

/// Handed over in memory. The system writes a file only where the user sends it.
struct HealthExport: Transferable {
    let json: String
    static var transferRepresentation: some TransferRepresentation {
        DataRepresentation(exportedContentType: .json) { Data($0.json.utf8) }.suggestedFileName("health-summary.json")
    }
}

private struct ExportSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var name = ""
    @State private var hasBirthDate = false
    @State private var birthDate = Day.adding(-365 * 40, to: .now)
    @State private var export: HealthExport?

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    LabelledField("Name") { TextField("Optional", text: $name).textContentType(.name) }
                    Toggle("Add the birth date", isOn: $hasBirthDate)
                    if hasBirthDate { DatePicker("Birth date", selection: $birthDate, in: ...Date.now, displayedComponents: .date) }
                } header: {
                    Text("Who is this about?")
                } footer: {
                    Text("Used only in this file. The app does not store your name or birth date.")
                }
                Section {
                    if let export {
                        ShareLink(item: export, preview: SharePreview("Health summary")) { Label("Share the file", systemImage: "square.and.arrow.up") }
                    } else {
                        AsyncButton {
                            let name = name.trimmingCharacters(in: .whitespacesAndNewlines)
                            let patient = IpsPatient(name: name.isEmpty ? nil : name, birthDate: hasBirthDate ? Day.string(birthDate) : nil)
                            export = HealthExport(json: try await model.core.exportIpsFor(now: Date.now.timestamp, patient: patient))
                        } label: { Label("Make the file", systemImage: "doc.badge.gearshape") }
                    }
                } footer: {
                    Text("An International Patient Summary (FHIR). It leaves out symptoms, measurements, imaging, implants and medicines taken once.")
                }
            }
            .formStyle(.grouped)
            .navigationTitle("Export")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
            .onChange(of: name) { export = nil }
            .onChange(of: hasBirthDate) { export = nil }
            .onChange(of: birthDate) { export = nil }
        }
    }
}
