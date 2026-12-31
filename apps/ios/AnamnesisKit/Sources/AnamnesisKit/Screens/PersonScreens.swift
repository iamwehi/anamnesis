import AnamnesisCore
import SwiftUI
import UniformTypeIdentifiers

struct AddPersonButton: View {
    @Environment(AppModel.self) private var model
    @State private var asks = false
    @State private var name = ""
    var body: some View {
        Button("Add a person", systemImage: "person.badge.plus") { name = ""; asks = true }
            .accessibilityIdentifier("add-person")
            .alert("Who is it?", isPresented: $asks) {
                TextField("Name", text: $name)
                Button("Add") { let name = name; Task { do { _ = try await model.write { try $0.addPerson(name: name) } } catch { model.problem = Problem(error) } } }
                Button("Cancel", role: .cancel) {}
            } message: { Text("The name is encrypted like everything else.") }
    }
}

/// The person switcher: every record has its own page.
struct PeopleScreen: View {
    @Environment(AppModel.self) private var model
    var body: some View {
        NavigationStack {
            List {
                Section {
                    ForEach(model.people.filter { !$0.pending }) { person in
                        NavigationLink(value: Route.person(person.id)) {
                            VStack(alignment: .leading, spacing: 4) {
                                PersonLabel(person: person)
                                if person.members.count > 1 { Text("Shared, \(person.members.count) accounts").font(.subheadline).foregroundStyle(.secondary) }
                            }
                            .padding(.vertical, 4)
                        }
                    }
                }
                Section { AddPersonButton() }
            }
            .insetGroups()
            .navigationTitle("People")
            .inlineTitle()
            .routes()
            .refreshable { await model.syncNow() }
        }
    }
}

struct PersonScreen: View {
    let person: PersonInfo
    @Environment(AppModel.self) private var model
    @State private var task: FormTask?
    @State private var picks = false

    var body: some View {
        Loaded { [id = person.id] health in
            (try Read.json(try health.allergies(person: id), as: AllergyList.self), try Read.json(try health.openItems(person: id), as: OpenItems.self),
             try Read.json(try health.appointments(person: id), as: Appointments.self), try Read.json(try health.records(person: id, types: [], private: false, limit: 5), as: RecordList.self))
        } content: { allergies, open, appointments, latest in
            List {
                ForPersonSection(person: person)
                if person.conflicts > 0 { Section { NavigationLink(value: Route.conflicts(person.id)) { Label("\(person.conflicts) entries contradict each other", systemImage: "arrow.triangle.branch") } } }
                Section {
                    NavigationLink(value: Route.allergies(person.id)) { LabeledContent { Text(verbatim: allergies.state == "active" ? allergies.records.map(\.line).joined(separator: ", ") : allergies.headline).lineLimit(3) } label: { Label("Allergies", systemImage: "allergens") } }
                    NavigationLink(value: Route.medicines(person.id)) { Label("Medicines", systemImage: "pills") }
                    let coming = appointments.appointments.filter { $0.status == "planned" }.count
                    NavigationLink(value: Route.appointments(person.id)) { LabeledContent { if coming > 0 { Text(verbatim: "\(coming)") } } label: { Label("Appointments", systemImage: "calendar") } }
                    NavigationLink(value: Route.timeline(person.id)) { Label("Timeline", systemImage: "clock.arrow.circlepath") }
                    NavigationLink(value: Route.chat(person.id)) { Label("Chat", systemImage: "bubble.left.and.text.bubble.right") }.accessibilityIdentifier("chat")
                }
                items("Symptoms that go on", open.symptoms)
                items("Diagnoses", open.diagnoses)
                items("Still to do", open.recommendations)
                items("Implants", open.implants)
                if !latest.records.isEmpty { Section("Latest entries") { ForEach(latest.records) { RecordLink(person: person, shown: $0) } } }
                Section {
                    NavigationLink(value: Route.sharing(person.id)) { Label("Sharing", systemImage: "person.2") }
                    NavigationLink(value: Route.export(person.id)) { Label("Export", systemImage: "square.and.arrow.up") }
                }
            }
            .insetGroups()
        }
        .navigationTitle(person.name)
        .inlineTitle()
        .toolbar { if person.canWrite { ToolbarItem(placement: .primaryAction) { Button("Add", systemImage: "plus") { picks = true } } } }
        .sheet(isPresented: $picks) { PersonLogSheet(person: person) }
    }
    @ViewBuilder private func items(_ title: LocalizedStringKey, _ list: [Shown]) -> some View {
        if !list.isEmpty { Section(title) { ForEach(list) { RecordLink(person: person, shown: $0, showsTitle: false) } } }
    }
}

/// Like the quick log, but the person is known from the page it was opened on.
private struct PersonLogSheet: View {
    let person: PersonInfo
    @Environment(\.dismiss) private var dismiss
    @State private var path: [LogStep] = []
    var body: some View {
        NavigationStack(path: $path) {
            KindList(person: person) { path.append($0) }
                .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } } }
                .navigationDestination(for: LogStep.self) { step in
                    switch step {
                    case .form(let task): FormScreen(task: task) { path.append(.saved(task, $0)) }
                    case .saved(let task, let shown): SavedPage(task: task, shown: shown, next: { path.append($0) }, close: { dismiss() }).navigationBarBackButtonHidden()
                    case .doses, .kinds: DosePicker(person: person) { dismiss() }
                    }
                }
        }
    }
}

struct AllergiesScreen: View {
    let person: PersonInfo
    @Environment(AppModel.self) private var model
    @State private var task: FormTask?
    @State private var asksNone = false
    var body: some View {
        Loaded { [id = person.id] in try Read.json(try $0.allergies(person: id), as: AllergyList.self) } content: { list in
            List {
                ForPersonSection(person: person)
                Section {
                    // Always one of three statements. An empty list would look like "none".
                    Text(verbatim: list.headline).font(.headline)
                    ForEach(list.records) { RecordLink(person: person, shown: $0, showsTitle: false) }
                } footer: { if list.state == "not_recorded" { Text("Nobody has written down yet whether there are allergies. That does not mean that there are none.") } }
                if person.canWrite {
                    Section {
                        Button("Add an allergy", systemImage: "plus") { task = FormTask(person: person.id, type: "AllergyRecorded") }
                        if list.state == "not_recorded" { Button("There are no known allergies", systemImage: "checkmark") { asksNone = true } }
                    }
                }
            }
            .insetGroups()
        }
        .navigationTitle("Allergies")
        .inlineTitle()
        .sheet(item: $task) { FormSheet(task: $0) }
        .confirmationDialog("Write down for \(person.name) that no allergies are known?", isPresented: $asksNone, titleVisibility: .visible) {
            Button("No known allergies") { let id = person.id; Task { do { _ = try await model.write { try $0.add(person: id, kind: "NoKnownAllergies", data: "{}", instant: nil, refs: []) } } catch { model.problem = Problem(error) } } }
        }
    }
}

struct AppointmentsScreen: View {
    let person: PersonInfo
    @State private var task: FormTask?
    var body: some View {
        Loaded { [id = person.id] in try Read.json(try $0.appointments(person: id), as: Appointments.self) } content: { all in
            List {
                ForPersonSection(person: person)
                section("Planned", all.appointments.filter { $0.status == "planned" })
                section("Before", all.appointments.filter { $0.status != "planned" })
                if all.appointments.isEmpty { Text("Nothing is planned.").foregroundStyle(.secondary) }
                if person.canWrite { Section { Button("Add an appointment", systemImage: "plus") { task = FormTask(person: person.id, type: "AppointmentPlanned") } } }
            }
            .insetGroups()
        }
        .navigationTitle("Appointments")
        .inlineTitle()
        .sheet(item: $task) { FormSheet(task: $0) }
    }
    @ViewBuilder private func section(_ title: LocalizedStringKey, _ list: [Appointments.Item]) -> some View {
        if !list.isEmpty {
            Section(title) {
                ForEach(list) { item in
                    NavigationLink(value: Route.record(person: person.id, record: item.id)) {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(verbatim: item.starts.map(\.here).joined(separator: String(localized: " or "))).font(.headline)
                            if item.starts.count > 1 { Text("Moved to different times on different devices").font(.footnote) }
                            Text(verbatim: [item.appointment.data.clinician?.name, item.appointment.data.purpose].compactMap { $0 }.joined(separator: ", ")).foregroundStyle(.secondary)
                            if item.status != "planned" { Text(verbatim: item.status.replacingOccurrences(of: "_", with: " ").asSentence).font(.footnote) }
                        }
                    }
                }
            }
        }
    }
}

struct TimelineScreen: View {
    let person: PersonInfo
    let types: [String]
    let title: String
    @Environment(AppModel.self) private var model
    @State private var type = ""
    @State private var showsPrivate = false
    @State private var limit: UInt32 = 100

    var body: some View {
        let types = type.isEmpty ? types : [type]
        Loaded("\(type) \(showsPrivate) \(limit)") { [id = person.id, showsPrivate, limit] in try Read.json(try $0.records(person: id, types: types, private: showsPrivate, limit: limit), as: RecordList.self) } content: { list in
            List {
                ForPersonSection(person: person)
                Section { ForEach(list.records) { RecordLink(person: person, shown: $0) } }
                if list.records.isEmpty { Text("Nothing is written down here yet.").foregroundStyle(.secondary) }
                if list.more { Button("Show older entries") { limit += 200 } }
            }
            .insetGroups()
        }
        .navigationTitle(title)
        .inlineTitle()
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu("Filter", systemImage: type.isEmpty && !showsPrivate ? "line.3.horizontal.decrease.circle" : "line.3.horizontal.decrease.circle.fill") {
                    Toggle("Show private entries", isOn: $showsPrivate)
                    Picker("Kind", selection: $type) {
                        Text("Everything").tag("")
                        Text("Dose").tag("DoseTaken")
                        ForEach(model.book.groups.flatMap(\.forms)) { Text(verbatim: $0.title).tag($0.type) }
                    }
                    .pickerStyle(.menu)
                }
            }
        }
    }
}

struct RecordScreen: View {
    let person: PersonInfo
    let record: String
    @Environment(AppModel.self) private var model
    @State private var task: FormTask?
    @State private var asksRetract = false
    @State private var reason = ""
    @State private var opened: OpenFile?
    @State private var adds = false

    private struct Content: Sendable { var shown: Shown?; var raw: RawRecord?; var history: History }

    var body: some View {
        Loaded { [id = person.id, record] health in
            let text = try health.record(person: id, record: record)
            return Content(shown: try Read.json(text), raw: try Read.exact(text), history: try Read.json(try health.history(person: id, record: record)))
        } content: { content in
            if let shown = content.shown {
                List {
                    ForPersonSection(person: person)
                    if shown.isConflict { Section { NavigationLink(value: Route.conflicts(person.id)) { Label("This was corrected in different ways. Choose what is right.", systemImage: "arrow.triangle.branch") } } }
                    ForEach(Array(shown.fields.enumerated()), id: \.offset) { i, fields in
                        Section(shown.isConflict ? String(localized: "Version \(i + 1)") : shown.title) {
                            if fields.isEmpty { Text(verbatim: shown.line) }
                            ForEach(fields, id: \.self) { field in VStack(alignment: .leading, spacing: 2) { Text(verbatim: field.name).font(.caption).foregroundStyle(.secondary); Text(verbatim: field.value).textSelection(.enabled) }.accessibilityElement(children: .combine) }
                        }
                    }
                    Section {
                        LabeledContent("When", value: shown.whenHere)
                        LabeledContent("Written by", value: shown.author)
                        if shown.isPrivate { Label("Private", systemImage: "lock") }
                    }
                    if shown.record.type == "AttachmentAdded" {
                        Section {
                            AsyncButton("Open the file") { try await open(shown) }
                            if person.canWrite, !shown.record.retracted {
                                NavigationLink(value: Route.chat(person.id, document: record)) { Label("Suggest entries from it", systemImage: "text.viewfinder") }.accessibilityIdentifier("read-document")
                            }
                        } footer: { if person.canWrite, !shown.record.retracted { Text("Its text is read on this phone. You see it before anything is sent to the chat.") } }
                    }
                    if !shown.record.retracted { actions(shown, content.raw) }
                    if content.history.history.count > 1 { Section("History") { ForEach(content.history.history) { ShownRow(shown: $0) } } }
                }
                .insetGroups()
            } else { ContentUnavailableView("This entry is gone", systemImage: "trash") }
        }
        .navigationTitle("Entry")
        .inlineTitle()
        .sheet(item: $task) { FormSheet(task: $0) }
        .sheet(item: $opened) { FileSheet(file: $0) }
        .sheet(isPresented: $adds) { AttachSheet(person: person, about: record) }
        .alert("Mark this as entered by mistake?", isPresented: $asksRetract) {
            TextField("Reason (optional)", text: $reason)
            Button("Mark as a mistake", role: .destructive) { retract() }
            Button("Cancel", role: .cancel) {}
        } message: { Text("It no longer counts, but stays in the history.") }
    }

    /// What can follow an entry of this kind: a plan ends, a symptom is over, an appointment moves.
    @ViewBuilder private func actions(_ shown: Shown, _ raw: RawRecord?) -> some View {
        let follow = model.book.actions.compactMap { form -> (EntryForm, String)? in
            form.fields.first { $0.kind == "record" && $0.types == [shown.record.type] && $0.required == true && form.type != "DoseTaken" }.map { (form, $0.id) }
        }
        if person.canWrite {
            Section {
                ForEach(follow, id: \.0.type) { form, field in Button(form.title) { task = FormTask(person: person.id, type: form.type, data: .object([field: .text(shown.id)])) } }
                Button("Add a file", systemImage: "paperclip") { adds = true }
                if let raw, model.book.form(shown.record.type) != nil, !shown.isConflict { Button("Correct", systemImage: "pencil") { task = FormTask(person: person.id, type: shown.record.type, data: raw.record.data, correcting: shown.id) }.accessibilityIdentifier("correct") }
                Button("Entered by mistake", systemImage: "arrow.uturn.backward", role: .destructive) { asksRetract = true }.accessibilityIdentifier("retract")
            }
        }
    }
    private func retract() {
        let (id, record, why) = (person.id, record, reason.isEmpty ? nil : reason)
        Task { do { try await model.write { try $0.retract(person: id, record: record, reason: why) } } catch { model.problem = Problem(error) } }
    }
    private func open(_ shown: Shown) async throws {
        let (id, record) = (person.id, record)
        opened = OpenFile(name: shown.line, data: try await model.read { try $0.file(person: id, record: record) })
    }
}

struct OpenFile: Identifiable { var name: String; var data: Data; var id: Int { data.hashValue } }
/// Only in memory: nothing readable is written to the disk.
private struct FileSheet: View {
    let file: OpenFile
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            Group {
                if let image = PlatformImage(data: file.data) { ScrollView([.horizontal, .vertical]) { Image(platform: image).resizable().scaledToFit().containerRelativeFrame(.horizontal) } }
                else if file.data.starts(with: Data("%PDF-".utf8)) { PDFPages(data: file.data) }
                else { ContentUnavailableView("This file cannot be shown here", systemImage: "doc") }
            }
            .navigationTitle(file.name)
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }
}

struct AttachSheet: View {
    /// Nil: the sheet asks for whom.
    let person: PersonInfo?
    /// Nil: the file is an entry of its own.
    let about: String?
    /// Gets the person and the new entry.
    var saved: (String, String) -> Void = { _, _ in }
    @State private var chosen: String?
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var file: ScanFile?
    @State private var picks = false
    @State private var scans = false
    var body: some View {
        NavigationStack {
            Group {
                if let whose { form(whose) } else { PersonPicker(people: model.writable) { chosen = $0.id } }
            }
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
    private var whose: PersonInfo? {
        if let person { return person }
        // With one person there is nobody to confuse them with.
        return chosen.flatMap(model.person) ?? (model.writable.count == 1 ? model.writable.first : nil)
    }
    private func form(_ person: PersonInfo) -> some View {
        Form {
            ForPersonSection(person: person)
            Section {
                Button("Choose a file", systemImage: "folder") { picks = true }
                if DocumentCamera.isAvailable { Button("Take a picture", systemImage: "camera") { scans = true } }
                if let file { Label(file.name, systemImage: "doc") }
            }
            if let file {
                Section { AsyncButton { try await save(file, for: person.id) } label: { Wide("Save for \(person.name)") }.buttonStyle(.main) }
                    .listRowBackground(Color.clear).listRowInsets(EdgeInsets())
            }
        }
        .formStyle(.grouped)
        .navigationTitle(about == nil ? "Add a document" : "Add a file")
        .inlineTitle()
        .fileImporter(isPresented: $picks, allowedContentTypes: FileImport.types) { result in
            do { file = try FileImport.read(try result.get()) } catch { model.problem = Problem(error) }
        }
        .fullScreen(isPresented: $scans) {
            DocumentCamera { pages in
                scans = false
                do { if let scan = try FileImport.scan(pages) { file = scan } } catch { model.problem = Problem(error) }
            }
            .ignoresSafeArea()
        }
    }
    private func save(_ file: ScanFile, for id: String) async throws {
        let about = about
        let text = try await model.write { try $0.attach(person: id, name: file.name, mediaType: file.mediaType, data: file.data, about: about) }
        let record = try Read.json(text, as: Shown.self).id
        dismiss()
        saved(id, record)
    }
}

struct ConflictsScreen: View {
    let person: PersonInfo
    @Environment(AppModel.self) private var model
    var body: some View {
        Loaded { [id = person.id] in try Read.json(try $0.conflicts(person: id), as: Conflicts.self) } content: { all in
            List {
                ForPersonSection(person: person)
                if all.conflicts.isEmpty { Text("Nothing contradicts itself.").foregroundStyle(.secondary) }
                ForEach(all.conflicts) { conflict in
                    Section {
                        ForEach(conflict.choices) { choice in
                            VStack(alignment: .leading, spacing: 8) {
                                ShownRow(shown: choice)
                                Text("Written by \(choice.author)").font(.caption).foregroundStyle(.secondary)
                                if person.canEdit { AsyncButton("This one is right") { try await keep([choice.id], of: conflict) }.buttonStyle(.bordered) }
                            }
                        }
                        if person.canEdit { AsyncButton("All of them are right") { try await keep(conflict.choices.map(\.id), of: conflict) } }
                    } footer: { Text("They were written on different devices at the same time. We do not choose for you.") }
                }
            }
            .insetGroups()
        }
        .navigationTitle("Contradictions")
        .inlineTitle()
    }
    private func keep(_ ids: [String], of conflict: Conflicts.Item) async throws {
        let (person, events) = (person.id, conflict.choices.map(\.id))
        try await model.write { try $0.resolve(person: person, events: events, keep: ids) }
    }
}

struct ExportScreen: View {
    let person: PersonInfo
    @Environment(AppModel.self) private var model
    @State private var format = "json"
    @State private var asks = false
    @State private var withPrivate = false
    @State private var file: TextFile?
    @State private var showsPlaces = false
    var body: some View {
        Form {
            ForPersonSection(person: person)
            Section {
                Picker("Format", selection: $format) { Text("Everything (JSON)").tag("json"); Text("For clinics (FHIR R4)").tag("fhir") }
                if format == "json" { Toggle("With private entries", isOn: $withPrivate) }
            }
            Section { Button("Export") { asks = true } } footer: { Text("The file is not encrypted. Whoever gets it can read it.") }
        }
        .formStyle(.grouped)
        .navigationTitle("Export")
        .inlineTitle()
        .confirmationDialog("Make a readable file with the record of \(person.name)?", isPresented: $asks, titleVisibility: .visible) {
            Button("Export without encryption") { export() }
        } message: { Text("Anyone who gets the file can read it.") }
        .fileExporter(isPresented: $showsPlaces, document: file, contentType: .json, defaultFilename: "record") { result in
            if case .failure(let error) = result { model.problem = Problem.unsaved(error) }
            file = nil
        }
    }
    private func export() {
        let (id, format, all) = (person.id, format, withPrivate)
        Task { do { (file, showsPlaces) = (TextFile(text: try await model.read { try $0.export(person: id, format: format, private: all) }), true) } catch { model.problem = Problem(error) } }
    }
}
struct TextFile: FileDocument {
    static let readableContentTypes = [UTType.json]
    var text: String
    init(text: String) { self.text = text }
    init(configuration: ReadConfiguration) throws { text = "" }
    func fileWrapper(configuration: WriteConfiguration) throws -> FileWrapper { FileWrapper(regularFileWithContents: Data(text.utf8)) }
}
