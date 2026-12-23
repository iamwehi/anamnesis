import AnamnesisCore
import PDFKit
import PhotosUI
import SwiftUI

struct AddDocumentSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var files: [ScanFile] = []
    @State private var tooMuch: String?
    @State private var title = ""
    @State private var kind = ""
    @State private var isSensitive = false
    @State private var isUsingCamera = false
    @State private var isImporting = false
    @State private var photos: [PhotosPickerItem] = []
    @State private var problem: Problem?
    @State private var outcome: Outcome?

    fileprivate struct Outcome: Identifiable { var value: ScanOutcome; var id: String { value.document } }
    private var collection: RecordCollection { isSensitive ? .sensitive : .general }

    var body: some View {
        NavigationStack {
            Form {
                Section {
                    if DocumentCamera.isAvailable { Button("Scan with the camera", systemImage: "doc.viewfinder") { isUsingCamera = true } }
                    PhotosPicker(selection: $photos, maxSelectionCount: 20, matching: .images) { Label("Choose photos", systemImage: "photo") }
                    Button("Choose a file", systemImage: "folder") { isImporting = true }
                }
                if !files.isEmpty {
                    Section("Chosen") {
                        ForEach(Array(files.enumerated()), id: \.offset) { index, file in
                            LabeledContent(file.name, value: Int64(file.data.count).formatted(.byteCount(style: .file)))
                                .swipeActions { Button("Remove", role: .destructive) { files.remove(at: index) } }
                        }
                    }
                    SensitiveToggle(isOn: $isSensitive)
                    Section {
                        AsyncButton {
                            outcome = Outcome(value: try await model.core.scan(files: files, collection: collection))
                        } label: { Label("Read it and suggest records", systemImage: "sparkles") }
                        .disabled(tooMuch != nil)
                        if let tooMuch { Text(tooMuch).foregroundStyle(.red) }
                    } footer: {
                        Text("A private AI reads the document in a sealed computer that neither we nor its operator can look into. Nothing becomes part of your record until you check it.")
                    }
                    Section {
                        LabelledField("Title") { TextField("Optional", text: $title) }
                        LabelledField("Kind") { TextField("For example: prescription", text: $kind) }
                        AsyncButton {
                            let kind = kind.trimmingCharacters(in: .whitespaces)
                            let title = title.trimmingCharacters(in: .whitespaces)
                            _ = try await model.core.attachDocument(
                                title: title.isEmpty ? files[0].name : title, kind: kind.isEmpty ? String(localized: "Document") : kind, collection: collection, files: files)
                            dismiss()
                        } label: { Label("Only keep the document", systemImage: "tray.and.arrow.down") }
                    } footer: {
                        Text("Stored encrypted. No AI reads it now.")
                    }
                }
            }
            .formStyle(.grouped)
            .navigationTitle("Add a document")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
            .fileImporter(isPresented: $isImporting, allowedContentTypes: FileImport.types, allowsMultipleSelection: true) { result in
                guard case .success(let urls) = result else {
                    problem = Problem(title: String(localized: "The file could not be opened"), message: String(localized: "Please try again."))
                    return
                }
                add { try urls.map(FileImport.read) }
            }
            .fullScreen(isPresented: $isUsingCamera) {
                DocumentCamera { pages in
                    isUsingCamera = false
                    guard let pages else {
                        problem = Problem(title: String(localized: "The scan did not finish"), message: String(localized: "Please try again."))
                        return
                    }
                    let first = files.count
                    files += pages.enumerated().map { ScanFile(name: String(localized: "Page \(first + $0.offset + 1)"), mediaType: "image/jpeg", data: $0.element) }
                }
                .ignoresSafeArea()
            }
            .onChange(of: photos) { _, chosen in
                guard !chosen.isEmpty else { return }
                photos = []
                Task {
                    do {
                        for item in chosen {
                            guard let data = try await item.loadTransferable(type: Data.self) else { continue }
                            let name = String(localized: "Photo \(files.count + 1)")
                            files.append(try await Task.detached { try FileImport.prepare(name: name, data: data, type: .image) }.value)
                        }
                    } catch { problem = Problem(error) }
                }
            }
            .onChange(of: files) { tooMuch = ScanLimits.problem(files) }
            .problemAlert($problem)
            .navigationDestination(item: $outcome) { outcome in
                ReviewScreen(document: outcome.value.document, ids: outcome.value.proposals, unreadable: outcome.value.unreadable) { dismiss() }
            }
        }
        .interactiveDismissDisabled(!files.isEmpty)
    }

    private func add(_ read: @escaping @Sendable () throws -> [ScanFile]) {
        Task {
            do { files += try await Task.detached(operation: read).value } catch { problem = Problem(error) }
        }
    }
}

extension AddDocumentSheet.Outcome: Hashable {
    static func == (left: Self, right: Self) -> Bool { left.value == right.value }
    func hash(into hasher: inout Hasher) { hasher.combine(value) }
}

/// The original beside each suggestion: side by side when there is room, otherwise one above the other.
struct ReviewScreen: View {
    let document: String
    let ids: [String]
    let unreadable: [String]
    let onDone: () -> Void

    var body: some View {
        GeometryReader { space in
            if space.size.width > 700 {
                HStack(spacing: 0) {
                    OriginalView(document: document).frame(width: space.size.width / 2)
                    Divider()
                    ProposalList(ids: ids, unreadable: unreadable)
                }
            } else {
                VStack(spacing: 0) {
                    OriginalView(document: document).frame(height: space.size.height * 0.4)
                    Divider()
                    ProposalList(ids: ids, unreadable: unreadable)
                }
            }
        }
        .navigationTitle("Check each suggestion")
        .inlineTitle()
        .navigationBarBackButtonHidden()
        .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done", action: onDone) } }
    }
}

struct ProposalsScreen: View {
    var body: some View {
        ProposalList(ids: nil, unreadable: [])
            .navigationTitle("Suggestions to check")
            .inlineTitle()
    }
}

/// Waiting suggestions. Linked ones are grouped, and each is still checked by itself.
struct ProposalList: View {
    /// Nil shows every waiting proposal.
    let ids: [String]?
    let unreadable: [String]
    @Environment(AppModel.self) private var model
    /// Both by version: a newer version of a suggestion starts unchecked, because the user has not seen it.
    @State private var checked: Set<String> = []
    @State private var corrections: [String: RecordBody] = [:]
    @State private var correcting: Record?
    @State private var attempt = 0

    private struct Content: Sendable {
        var proposals: [String: Proposal]
        var ids: [String]
        var needs: [String: [String]]
        var names: [String: String]

        /// A correction can point to other records than the suggestion did.
        func plan(_ corrections: [String: RecordBody]) -> ProposalPlan {
            var needs = needs
            for (id, proposal) in proposals {
                if let body = corrections[proposal.proposed.envelope.versionId] { needs[id] = RecordText(body).links.map(\.target) }
            }
            return ProposalPlan(ids: ids, needs: needs)
        }
    }

    var body: some View {
        let ids = ids
        Loaded(String(attempt)) { core in
            let waiting = try await core.proposals()
            let all = Dictionary(waiting.map { ($0.proposed.id, $0) }, uniquingKeysWith: { first, _ in first })
            let shown = ids.map { $0.filter { all[$0] != nil } } ?? waiting.map(\.proposed.id)
            var needs: [String: [String]] = [:]
            for id in shown { needs[id] = try await core.missingReferences(id: id) }
            // A link may point to a fact or to another suggestion.
            var names = try await core.linked(waiting.flatMap { [$0.proposed.body] + [$0.current?.body].compactMap { $0 } }).mapValues(\.title)
            for (id, proposal) in all { names[id] = names[id] ?? proposal.proposed.title }
            return Content(proposals: all.filter { shown.contains($0.key) }, ids: shown, needs: needs, names: names)
        } content: { data in
            let plan = data.plan(corrections)
            List {
                if !unreadable.isEmpty {
                    Section {
                        ForEach(unreadable, id: \.self) { Text($0) }
                    } header: {
                        Text("Could not be read")
                    } footer: {
                        Text("These parts were left empty. Nothing was guessed. Look at the original and fill them in yourself.")
                    }
                }
                ForEach(plan.groups, id: \.self) { group in
                    ForEach(group, id: \.self) { id in
                        if let proposal = data.proposals[id] { row(proposal, data, plan) }
                    }
                    accept(group, data, plan)
                }
            }
            .insetGroups()
            .overlay { if data.proposals.isEmpty && unreadable.isEmpty { ContentUnavailableView("Nothing to check", systemImage: "checkmark.circle") } }
        }
        .sheet(item: $correcting) { proposal in
            let version = proposal.envelope.versionId
            RecordEditor(correcting: corrections[version] ?? proposal.body) { body in
                corrections[version] = body == proposal.body ? nil : body
                // The user just went through it field by field.
                checked.insert(version)
            }
        }
    }

    private func row(_ proposal: Proposal, _ data: Content, _ plan: ProposalPlan) -> some View {
        let id = proposal.proposed.id
        let version = proposal.proposed.envelope.versionId
        let corrected = corrections[version]
        let waitsFor = plan.needs[id] ?? []
        return Section {
            // First, because it says what was assumed or is unsure.
            if let note = proposal.proposed.envelope.note {
                Label { Text(note).font(.callout.weight(.medium)) } icon: { Image(systemName: "exclamationmark.bubble.fill").foregroundStyle(.orange) }
                    .listRowBackground(Color.orange.opacity(0.15))
                    .accessibilityElement(children: .combine)
                    .accessibilityLabel("Please check: \(note)")
            }
            ForEach(FieldChange.compare(old: proposal.current?.body, new: corrected ?? proposal.proposed.body, names: data.names)) { change in
                ChangeLine(change: change, showsOld: proposal.current != nil)
            }
            if corrected != nil {
                Button("Undo my correction", systemImage: "arrow.uturn.backward") { corrections[version] = nil; checked.remove(version) }
            }
            Toggle(isOn: Binding(get: { checked.contains(version) }, set: { if $0 { checked.insert(version) } else { checked.remove(version) } })) {
                Label("I checked this and it is right", systemImage: "checkmark.seal")
            }
            Button("Correct it", systemImage: "pencil") { correcting = proposal.proposed }
            AsyncButton(role: .destructive) { try await decide { try await $0.reject(id: id, versionId: version) } } label: { Label("Reject", systemImage: "xmark") }
        } header: {
            HStack {
                Label { Text(proposal.proposed.kind.label) } icon: { Image(systemName: proposal.proposed.kind.symbol) }
                if proposal.current != nil { Text("(a change)") }
            }
        } footer: {
            VStack(alignment: .leading, spacing: 4) {
                Text(proposal.authorIsAgent ? "Suggested by the AI agent \(proposal.authorName)" : "From \(proposal.authorName)")
                if !waitsFor.isEmpty { Text("Uses: \(waitsFor.compactMap { data.names[$0] }.formatted(.list(type: .and))). Add that together with this one, or before it.") }
            }
        }
    }

    /// A newer version may have arrived while the user was looking. Then nothing happens and the new one is shown.
    private func decide(_ work: (any HealthCore) async throws -> Void) async throws {
        do { try await work(model.core) } catch AppError.Conflict {
            attempt += 1
            throw Problem.suggestionChanged
        }
    }

    private func accept(_ group: [String], _ data: Content, _ plan: ProposalPlan) -> some View {
        let chosen = Set(group.filter { id in data.proposals[id].map { checked.contains($0.proposed.envelope.versionId) } ?? false })
        let order = plan.order(chosen)
        return Section {
            AsyncButton {
                guard let order else { return }
                let reviewed = order.compactMap { data.proposals[$0]?.proposed }.map { Reviewed(id: $0.id, versionId: $0.envelope.versionId, edited: corrections[$0.envelope.versionId]) }
                try await decide { _ = try await $0.acceptAll(reviewed: reviewed) }
            } label: {
                Text(group.count == 1 ? "Add to my record" : "Add the checked ones to my record").frame(maxWidth: .infinity)
            }
            .buttonStyle(.borderedProminent)
            .disabled(chosen.isEmpty || order == nil)
        } footer: {
            if !chosen.isEmpty, order == nil { Text("A checked suggestion uses another one that is not checked yet.").foregroundStyle(.red) }
        }
    }
}

struct DocumentScreen: View {
    let id: String
    private struct Content: Sendable { var record: Record; var linked: [String: Record] }

    var body: some View {
        let id = id
        Loaded(id) { core in
            let record = try await core.required(id)
            return Content(record: record, linked: try await core.linked([record.body]))
        } content: { data in
            List {
                Section { OriginalView(document: id).frame(height: 420).listRowInsets(EdgeInsets()) }
                Section { RecordFields(data.record.body, linked: data.linked) }
                if case .document(let document) = data.record.body, let text = document.text {
                    Section("Text that was read") { DisclosureGroup("Show the text") { Text(text).textSelection(.enabled) } }
                }
            }
            .insetGroups()
            .navigationTitle(data.record.title)
            .toolbar { RecordMenu(record: data.record) }
        }
        .inlineTitle()
    }
}

/// The stored file itself. It is decrypted into memory only and never written to disk by the app.
struct OriginalView: View {
    let document: String
    @State private var page = 0

    var body: some View {
        let document = document, page = page
        VStack(spacing: 0) {
            Loaded("\(document)/\(page)") { core in
                guard case .document(let record) = try await core.required(document).body, !record.files.isEmpty else {
                    throw Problem(title: String(localized: "No file"), message: String(localized: "This document has no stored pages."))
                }
                return Page(count: record.files.count, isPDF: record.files[min(page, record.files.count - 1)].mediaType == "application/pdf", data: try await core.documentFile(document: document, index: UInt32(page)))
            } content: { content in
                VStack(spacing: 0) {
                    if content.isPDF { PDFPages(data: content.data).id(page) }
                    else if let image = PlatformImage(data: content.data) { ZoomableImage(image: image) }
                    else { ContentUnavailableView("This file cannot be shown", systemImage: "doc.questionmark") }
                    if content.count > 1 {
                        HStack {
                            Button("Previous page", systemImage: "chevron.left") { self.page -= 1 }.disabled(page == 0)
                            Spacer()
                            Text("Page \(page + 1) of \(content.count)").monospacedDigit()
                            Spacer()
                            Button("Next page", systemImage: "chevron.right") { self.page += 1 }.disabled(page >= content.count - 1)
                        }
                        .labelStyle(.iconOnly).buttonStyle(.borderless).padding(12)
                    }
                }
            }
        }
        .background(.quaternary.opacity(0.4))
    }

    private struct Page: Sendable { var count: Int; var isPDF: Bool; var data: Data }
}

private struct ZoomableImage: View {
    let image: PlatformImage
    @State private var zoom = 1.0
    @GestureState private var pinch = 1.0

    var body: some View {
        GeometryReader { space in
            ScrollView([.horizontal, .vertical]) {
                Image(platform: image).resizable().scaledToFit()
                    .frame(width: space.size.width * min(max(zoom * pinch, 1), 5))
                    .frame(minHeight: space.size.height)
            }
            .gesture(MagnifyGesture().updating($pinch) { value, state, _ in state = value.magnification }.onEnded { zoom = min(max(zoom * $0.magnification, 1), 5) })
            .onTapGesture(count: 2) { withAnimation { zoom = zoom > 1 ? 1 : 2.5 } }
        }
        .accessibilityElement()
        .accessibilityLabel("The original document")
        .accessibilityAddTraits(.isImage)
        .accessibilityZoomAction { action in zoom = min(max(zoom * (action.direction == .zoomIn ? 1.5 : 1 / 1.5), 1), 5) }
    }
}

#if os(iOS)
private struct PDFPages: UIViewRepresentable {
    let data: Data
    func makeUIView(context: Context) -> PDFView { let view = PDFView(); view.autoScales = true; view.document = PDFDocument(data: data); return view }
    func updateUIView(_ view: PDFView, context: Context) {}
}
#else
private struct PDFPages: NSViewRepresentable {
    let data: Data
    func makeNSView(context: Context) -> PDFView { let view = PDFView(); view.autoScales = true; view.document = PDFDocument(data: data); return view }
    func updateNSView(_ view: PDFView, context: Context) {}
}
#endif
