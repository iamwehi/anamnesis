import AnamnesisCore
import PhotosUI
import SwiftUI

/// From the camera to the records. Opens the camera at once.
struct ScanSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var session: ScanSession?

    var body: some View {
        NavigationStack {
            Group {
                if let session { steps(session) } else { Color.clear }
            }
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { if isOpen { Button("Close") { session?.close(); dismiss() } } } }
        }
        .onAppear { if session == nil { session = ScanSession(model: model) } }
        .interactiveDismissDisabled()
    }

    private var isOpen: Bool { switch session?.step { case .found, .kept: false; default: true } }

    @ViewBuilder private func steps(_ session: ScanSession) -> some View {
        switch session.step {
        case .camera: CameraStep(session: session) { dismiss() }
        case .permission:
            AIConsent(decline: "Only keep the picture") { Task { await session.allow() } } refuse: { Task { await session.keep() } }
        case .reading:
            VStack(spacing: 24) {
                if let image = session.files.first.flatMap({ PlatformImage(data: $0.data) }) {
                    Image(platform: image).resizable().scaledToFit().frame(maxHeight: 360).clipShape(.rect(cornerRadius: 12)).shadow(radius: 4).accessibilityHidden(true)
                }
                ProgressView().controlSize(.large)
                Text("Reading your paper…").font(.title2.bold())
                Text("This can take a minute.").foregroundStyle(.secondary)
            }
            .padding(24).frame(maxWidth: .infinity, maxHeight: .infinity)
            .accessibilityElement(children: .combine)
        case .found(let outcome):
            FindingsFlow(source: .document(outcome.document), ids: Set(outcome.proposals), unreadable: outcome.unreadable) { dismiss() }
        case .kept:
            StepPage(title: "The picture is saved", symbol: "checkmark.circle", tint: .green) {
                Text("You find it in Records, under Documents.")
            } actions: { Button { dismiss() } label: { Wide("Done") }.buttonStyle(.main) }
        case .failed(let problem):
            StepPage(title: LocalizedStringKey(stringLiteral: problem.title), symbol: "exclamationmark.triangle", tint: .orange) {
                Text(verbatim: problem.message)
            } actions: {
                let canRetry = !session.files.isEmpty && ScanLimits.problem(session.files) == nil
                if canRetry { Button { Task { await session.read() } } label: { Wide("Try again") }.buttonStyle(.main) }
                let new = Button { session.startAgain() } label: { Wide("Take a new picture") }
                if canRetry { new.buttonStyle(.bordered) } else { new.buttonStyle(.main) }
                if !session.files.isEmpty { Button { Task { await session.keep() } } label: { Wide("Only keep the picture") }.buttonStyle(.bordered) }
            }
        }
    }
}

/// The camera, and below it the way to a photo or a file. The bar is not laid over the camera, which has buttons of its own there.
private struct CameraStep: View {
    @Bindable var session: ScanSession
    let cancel: () -> Void
    @Environment(\.samplePaper) private var samplePaper
    @State private var isChoosing = false
    @State private var isPickingPhotos = false
    @State private var isImporting = false
    @State private var photos: [PhotosPickerItem] = []
    @State private var problem: Problem?

    var body: some View {
        VStack(spacing: 0) {
            // Only the demo has a sample. The simulator says it has a camera, but it takes no pictures.
            if let samplePaper {
                SampleCamera(paper: samplePaper) { take([samplePaper]) }
            } else if DocumentCamera.isAvailable {
                DocumentCamera { pages in
                    guard let pages else {
                        problem = Problem(title: String(localized: "The scan did not finish"), message: String(localized: "Please try again."))
                        return
                    }
                    if pages.isEmpty { cancel() } else { take(pages.enumerated().map { ScanFile(name: String(localized: "Page \($0.offset + 1)"), mediaType: "image/jpeg", data: $0.element) }) }
                }
            } else {
                ContentUnavailableView("No camera here", systemImage: "camera", description: Text("Choose a photo or a file instead."))
            }
            VStack(spacing: 8) {
                Button { isChoosing = true } label: { Label("Choose a photo or file", systemImage: "photo.on.rectangle").frame(maxWidth: .infinity) }
                    .buttonStyle(.bordered).controlSize(.large)
                    .confirmationDialog("Choose a photo or file", isPresented: $isChoosing) {
                        Button("Photo") { isPickingPhotos = true }
                        Button("File") { isImporting = true }
                    }
                Toggle("Private: ask me before the AI uses it later", isOn: $session.isSensitive).font(.subheadline).frame(minHeight: 48)
            }
            // The camera needs the room.
            .dynamicTypeSize(...DynamicTypeSize.accessibility1)
            .padding(.horizontal, 20).padding(.top, 12).readableWidth().background(.bar)
        }
        .navigationTitle("Scan a document")
        .toolbar(DocumentCamera.isAvailable && samplePaper == nil ? .hidden : .automatic, for: .automatic)
        .photosPicker(isPresented: $isPickingPhotos, selection: $photos, maxSelectionCount: ScanLimits.files, matching: .images)
        .onChange(of: photos) { _, chosen in
            guard !chosen.isEmpty else { return }
            photos = []
            Task {
                do {
                    var files: [ScanFile] = []
                    for item in chosen {
                        guard let data = try await item.loadTransferable(type: Data.self) else { continue }
                        let name = String(localized: "Photo \(files.count + 1)")
                        files.append(try await Task.detached { try FileImport.prepare(name: name, data: data, type: .image) }.value)
                    }
                    take(files)
                } catch { problem = Problem(error) }
            }
        }
        .fileImporter(isPresented: $isImporting, allowedContentTypes: FileImport.types, allowsMultipleSelection: true) { result in
            guard case .success(let urls) = result else {
                problem = Problem(title: String(localized: "The file could not be opened"), message: String(localized: "Please try again."))
                return
            }
            Task {
                do { take(try await Task.detached { try urls.map(FileImport.read) }.value) } catch { problem = Problem(error) }
            }
        }
        .problemAlert($problem)
    }

    private func take(_ files: [ScanFile]) { Task { await session.take(files) } }
}

public extension EnvironmentValues {
    /// Only the demo sets this: an invented paper, where there is no camera.
    @Entry var samplePaper: ScanFile?
}

private struct SampleCamera: View {
    let paper: ScanFile
    let take: () -> Void

    var body: some View {
        VStack(spacing: 20) {
            if let image = PlatformImage(data: paper.data) {
                Image(platform: image).resizable().scaledToFit().padding(12)
                    .overlay { RoundedRectangle(cornerRadius: 8).stroke(.yellow, lineWidth: 3) }
                    .rotationEffect(.degrees(-2)).padding(.top, 16)
                    .accessibilityLabel("Sample paper")
            }
            Button(action: take) {
                Label("Take the picture", systemImage: "camera.fill").font(.headline).padding(.horizontal, 24).padding(.vertical, 14)
            }
            .buttonBorderShape(.capsule).buttonStyle(.main).padding(.bottom, 16).dynamicTypeSize(...DynamicTypeSize.accessibility1)
        }
        .padding(.horizontal, 24).frame(maxWidth: .infinity, maxHeight: .infinity).background(.black)
    }
}

// MARK: What was found

struct FindingsData: Sendable {
    var findings: [Finding]
    var names: [String: String]

    /// `ids` nil: everything that still waits from this source.
    static func load(_ core: any HealthCore, source: FindingSource, ids: Set<String>? = nil) async throws -> FindingsData {
        let waiting = try await core.proposals()
        let shown = waiting.filter { FindingSource($0) == source && ids?.contains($0.proposed.id) ?? true }
        var needs: [String: [String]] = [:]
        for proposal in shown { needs[proposal.proposed.id] = try await core.missingReferences(id: proposal.proposed.id) }
        var names = try await core.linked(shown.flatMap { [$0.proposed.body] + [$0.current?.body].compactMap { $0 } }).mapValues(\.title)
        for proposal in waiting { names[proposal.proposed.id] = names[proposal.proposed.id] ?? proposal.proposed.title }
        return FindingsData(findings: Finding.make(shown, needs: needs), names: names)
    }
}

/// Everything that is clear in one list with one button. Then what is unclear, one thing at a time. Then what was saved.
struct FindingsFlow: View {
    let source: FindingSource
    var ids: Set<String>?
    var unreadable: [String] = []
    let onDone: () -> Void
    @Environment(AppModel.self) private var model
    @Environment(\.dynamicTypeSize) private var size
    @State private var isAsking = false
    @State private var saved: [SavedItem] = []
    /// By version, so a correction never lands on a newer suggestion.
    @State private var edits: [String: RecordBody] = [:]
    @State private var open: Finding?
    @State private var attempt = 0


    private var document: String? { if case .document(let id) = source { id } else { nil } }

    var body: some View {
        let source = source, ids = ids
        Loaded(String(attempt)) { try await FindingsData.load($0, source: source, ids: ids) } content: { data in
            let clear = document == nil ? [] : data.findings.filter(\.isClear)
            if !isAsking, !clear.isEmpty { overview(data, clear) }
            else if let next = data.findings.first { question(next, data) }
            else { finished }
        }
        .navigationBarBackButtonHidden()
        .sheet(item: $open) { finding in
            NavigationStack {
                Loaded(String(attempt)) { try await FindingsData.load($0, source: source, ids: ids) } content: { data in
                    if let shown = data.findings.first(where: { $0.id == finding.id }) {
                        FindingPage(finding: shown, data: data, document: nil, edits: $edits, isWaiting: false) { open = nil } leaveOut: { try await leaveOut(shown, data); open = nil }
                    }
                }
                .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { open = nil } } }
            }
        }
    }

    // MARK: Everything that is clear

    private func overview(_ data: FindingsData, _ clear: [Finding]) -> some View {
        BesidePicture(document: document) {
            List {
                Section {
                    ForEach(clear) { finding in
                        Button { open = finding } label: {
                            // Below each other at the largest text, or the words break in the middle.
                            let layout = size.isAccessibilitySize ? AnyLayout(VStackLayout(alignment: .leading, spacing: 8)) : AnyLayout(HStackLayout(spacing: 8))
                            layout {
                                FindingRow(finding: finding, names: data.names, edits: edits).frame(maxWidth: .infinity, alignment: .leading)
                                Text("Change").font(.subheadline).foregroundStyle(.tint)
                            }
                        }
                        .foregroundStyle(.primary)
                    }
                } header: { Text("This is what we read").font(.title3.bold()).foregroundStyle(.primary).textCase(nil) } footer: { Text("Compare it with your paper.") }
                let rest = data.findings.count - clear.count
                if rest > 0 { Section { Label("\(rest) more to check with you, one at a time", systemImage: "questionmark.circle") } }
                Unreadable(parts: unreadable)
            }
            .insetGroups()
        } actions: {
            AsyncButton {
                try await save(clear, data)
                isAsking = true
            } label: { (clear.count == 1 ? Text("Save it") : Text("Save these \(clear.count)")).frame(maxWidth: .infinity) }.buttonStyle(.main)
        }
        .navigationTitle("Check and save")
        .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Later", action: onDone) } }
    }

    // MARK: One at a time

    private func question(_ finding: Finding, _ data: FindingsData) -> some View {
        FindingPage(finding: finding, data: data, document: document, edits: $edits, isWaiting: true) {
            try await save([finding], data)
        } leaveOut: { try await leaveOut(finding, data) }
        .id(finding.version)
        .navigationTitle(data.findings.count == 1 ? Text("Last one") : Text("\(data.findings.count) to check"))
        .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Later", action: onDone) } }
    }

    // MARK: Done

    private var finished: some View {
        StepPage(title: saved.isEmpty ? "Nothing more to check" : "Saved", symbol: "checkmark.circle", tint: .green) {
            SavedItems(items: saved)
            if saved.isEmpty, document != nil { Text("Your paper is in Records, under Documents.") }
            if !unreadable.isEmpty { Unreadable(parts: unreadable) }
        } actions: {
            Button(action: onDone) { Wide("Done") }.buttonStyle(.main)
        }
    }

    private func save(_ findings: [Finding], _ data: FindingsData) async throws {
        let reviewed = findings.flatMap(\.records).map { Reviewed(id: $0.id, versionId: $0.envelope.versionId, edited: edits[$0.envelope.versionId]) }
        let records = try await decide { try await $0.acceptAll(reviewed: reviewed) }
        saved += findings.map { finding in
            let ids = Set(finding.records.map(\.id))
            return SavedItem(id: finding.id, title: finding.title(data.names), detail: finding.detail(edited: edits), kind: finding.kind, course: records.lazy.filter { ids.contains($0.id) }.compactMap { record in
                switch record.body {
                case .course: record.id
                case .regimen(let regimen): regimen.course
                default: nil
                }
            }.first)
        }
    }

    /// Also leaves out what needs it. The page says so before the tap.
    private func leaveOut(_ finding: Finding, _ data: FindingsData) async throws {
        for record in (Finding.dependents(of: finding, in: data.findings).reversed() + [finding]).flatMap({ $0.records.reversed() }) {
            try await decide { try await $0.reject(id: record.id, versionId: record.envelope.versionId) }
        }
    }

    /// A newer version may have arrived while the user was looking. Then nothing is saved and the new one is shown.
    private func decide<T: Sendable>(_ work: (any HealthCore) async throws -> T) async throws -> T {
        do { return try await work(model.core) } catch AppError.Conflict {
            attempt += 1
            throw Problem.suggestionChanged
        }
    }
}

private struct FindingRow: View {
    let finding: Finding
    let names: [String: String]
    let edits: [String: RecordBody]

    var body: some View {
        Label {
            VStack(alignment: .leading, spacing: 2) {
                Text(finding.kind.label).font(.caption).foregroundStyle(.secondary)
                Text(verbatim: finding.title(names)).font(.headline)
                if let detail = finding.detail(edited: edits) { Text(verbatim: detail) }
            }
        } icon: { Image(systemName: finding.kind.symbol) }
            .accessibilityElement(children: .combine)
    }
}

/// One thing with all that would be saved about it.
private struct FindingPage: View {
    let finding: Finding
    let data: FindingsData
    let document: String?
    @Binding var edits: [String: RecordBody]
    /// False when it is opened from the list, where one button saves everything.
    let isWaiting: Bool
    let accept: @MainActor () async throws -> Void
    let leaveOut: @MainActor () async throws -> Void
    @State private var correcting: Record?
    @State private var isChoosing = false

    private var others: [Finding] { Finding.dependents(of: finding, in: data.findings) }
    private var lacksDose: Bool {
        var shown = finding
        for index in shown.proposals.indices {
            if let body = edits[shown.proposals[index].proposed.envelope.versionId] { shown.proposals[index].proposed.body = body }
        }
        return shown.lacksDose
    }

    var body: some View {
        BesidePicture(document: document) {
            List {
                Section {
                    VStack(alignment: .leading, spacing: 4) {
                        Text(finding.kind.label).font(.subheadline).foregroundStyle(.secondary)
                        Text(verbatim: finding.title(data.names)).font(.title.bold())
                        if let detail = finding.detail(edited: edits) { Text(verbatim: detail).font(.title3) }
                    }
                    .accessibilityElement(children: .combine)
                    ForEach(finding.notes, id: \.self) { note in
                        Label { Text(verbatim: note) } icon: { Image(systemName: "exclamationmark.bubble.fill").foregroundStyle(.orange) }
                            .listRowBackground(Color.orange.opacity(0.15))
                            .accessibilityElement(children: .combine).accessibilityLabel("Please check: \(note)")
                    }
                } header: { if isWaiting { Text("Is this right?").font(.title3.bold()).foregroundStyle(.primary).textCase(nil) } } footer: {
                    if let name = finding.proposals.first?.agentName { Text("Suggested by the AI agent \(name)") }
                }
                // All of it, because all of it is saved.
                ForEach(finding.proposals, id: \.proposed.id) { proposal in
                    Section(proposal.proposed.kind.name) {
                        ForEach(FieldChange.compare(old: proposal.current?.body, new: edits[proposal.proposed.envelope.versionId] ?? proposal.proposed.body, names: data.names)) {
                            ChangeLine(change: $0, showsOld: proposal.current != nil)
                        }
                        if !isWaiting { Button("Change it") { correcting = proposal.proposed } }
                    }
                }
                if !isWaiting { Section { leaveOutButton } }
            }
            .insetGroups()
        } actions: {
            if isWaiting {
                AsyncButton(action: accept) { lacksDose ? Wide("Save without the dose") : Wide("Yes, save it") }.buttonStyle(.main)
                Button { if finding.records.count == 1 { correcting = finding.records.first } else { isChoosing = true } } label: { Wide("Change it") }.buttonStyle(.bordered)
                    .confirmationDialog("What do you want to change?", isPresented: $isChoosing, titleVisibility: .visible) {
                        ForEach(finding.records) { record in Button(record.kind.name) { correcting = record } }
                    }
                leaveOutButton
            }
        }
        .sheet(item: $correcting) { record in
            let version = record.envelope.versionId
            RecordEditor(correcting: edits[version] ?? record.body) { edits[version] = $0 == record.body ? nil : $0 }
        }
    }

    private var leaveOutButton: some View {
        VStack(spacing: 4) {
            AsyncButton(role: .destructive, action: leaveOut) { Wide("Leave it out").frame(minHeight: 36) }.buttonStyle(.borderless)
            if !others.isEmpty { Text("This also leaves out: \(others.map { $0.title(data.names) }.formatted(.list(type: .and)))").font(.footnote).foregroundStyle(.secondary) }
        }
    }
}

private struct Unreadable: View {
    let parts: [String]
    var body: some View {
        if !parts.isEmpty {
            Section {
                ForEach(parts, id: \.self) { part in Label { Text(verbatim: part) } icon: { Image(systemName: "eye.slash").foregroundStyle(.orange) } }
            } header: { Text("We could not read this") } footer: { Text("We left it empty and did not guess. Look at your paper and add it yourself.") }
        }
    }
}

/// The paper beside what was read from it: at the side when there is room, otherwise above.
private struct BesidePicture<Content: View, Actions: View>: View {
    let document: String?
    @ViewBuilder let content: () -> Content
    @ViewBuilder let actions: () -> Actions
    @Environment(\.dynamicTypeSize) private var size

    var body: some View {
        GeometryReader { space in
            let isWide = space.size.width > 700
            let layout = isWide ? AnyLayout(HStackLayout(spacing: 0)) : AnyLayout(VStackLayout(spacing: 0))
            layout {
                if let document {
                    OriginalView(source: .document(document))
                        .frame(width: isWide ? space.size.width / 2 : nil, height: isWide ? nil : space.size.height * (size.isAccessibilitySize ? 0.2 : 0.3))
                    Divider()
                }
                content().safeAreaInset(edge: .bottom) {
                    VStack(spacing: 8, content: actions).controlSize(.large).dynamicTypeSize(...DynamicTypeSize.accessibility1)
                        .padding(.horizontal, 24).padding(.vertical, 10).readableWidth().background(.bar)
                }
            }
        }
        .inlineTitle()
    }
}

// MARK: To check

/// Everything that waits for the user, from any source.
struct CheckData: Sendable {
    struct Group: Identifiable, Sendable { var source: FindingSource; var title: String; var titles: [String]; var id: FindingSource { source } }
    var groups: [Group] = []
    var conflicts: [RecordConflict] = []
    var late: [LateEntry] = []
    var problems: [(problem: RecordProblem, record: Record?)] = []
    /// As many as there are lines to tap.
    var count: Int { groups.count + conflicts.count + problems.count + (late.isEmpty ? 0 : 1) }

    static func load(_ core: any HealthCore) async throws -> CheckData {
        var data = CheckData(), sources: [FindingSource] = []
        for proposal in try await core.proposals() where !sources.contains(FindingSource(proposal)) { sources.append(FindingSource(proposal)) }
        for source in sources {
            let found = try await FindingsData.load(core, source: source)
            let title: String = switch source {
            case .document(let id): try await core.get(id: id)?.title ?? String(localized: "A scan")
            case .agent(let name): String(localized: "From \(name)")
            case .other: String(localized: "From one of your phones")
            }
            data.groups.append(Group(source: source, title: title, titles: found.findings.map { $0.title(found.names) }))
        }
        data.late = try await core.lateEntries()
        data.conflicts = try await core.conflicts()
        for problem in try await core.problems() { data.problems.append((problem, try await core.get(id: problem.record))) }
        return data
    }
}

struct CheckScreen: View {
    @State private var source: Source?
    private struct Source: Identifiable { var value: FindingSource; var id: FindingSource { value } }

    var body: some View {
        Loaded { try await CheckData.load($0) } content: { data in
            List {
                if !data.late.isEmpty {
                    NavigationLink(value: Route.late) { row(String(localized: "Added while the server was out of date"), String(localized: "Please look at each one."), "clock.badge.exclamationmark") }
                }
                ForEach(data.groups) { group in
                    Button { source = Source(value: group.source) } label: {
                        row(group.title, group.titles.formatted(.list(type: .and)), "tray.full")
                    }
                    .foregroundStyle(.primary)
                }
                ForEach(data.conflicts, id: \.record) { conflict in
                    NavigationLink(value: Route.conflict(conflict.record)) { row(conflict.mine.title, String(localized: "Changed in two places. Choose which one to keep."), "arrow.triangle.branch") }
                }
                ForEach(data.problems, id: \.problem.versionId) { item in
                    if let record = item.record { NavigationLink(value: Route(record)) { row(record.title, item.problem.message, "exclamationmark.triangle") } }
                    else { row(String(localized: "A record"), item.problem.message, "exclamationmark.triangle") }
                }
            }
            .insetGroups()
            .overlay { if data.count == 0 { ContentUnavailableView("Nothing to check", systemImage: "checkmark.circle") } }
        }
        .navigationTitle("To check")
        .inlineTitle()
        .fullScreen(item: $source) { source in NavigationStack { FindingsFlow(source: source.value) { self.source = nil } } }
    }

    private func row(_ title: String, _ detail: String, _ symbol: String) -> some View {
        Label {
            VStack(alignment: .leading, spacing: 2) {
                Text(verbatim: title).font(.headline)
                Text(verbatim: detail).font(.subheadline).foregroundStyle(.secondary)
            }
        } icon: { Image(systemName: symbol) }
            .padding(.vertical, 6).accessibilityElement(children: .combine)
    }
}
