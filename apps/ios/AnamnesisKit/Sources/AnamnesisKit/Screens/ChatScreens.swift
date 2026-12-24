import AnamnesisCore
import AnamnesisGlance
import SwiftUI

/// The whole chat in one sheet. Closing it closes the chat, and with it every "For this chat" approval.
struct ChatSheet: View {
    var draft = ""
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        if model.settings.aiChoice == true, let core = (try? model.core)?.chat { ChatFlow(core: core, draft: draft) } else {
            NavigationStack { AIConsent { model.settings.aiChoice = true } refuse: { dismiss() } }
        }
    }
}

/// Before anything is sent for the first time, by a scan or a question. App Review 5.1.2(i): says what is shared and with whom, and asks for permission.
struct AIConsent: View {
    var decline: LocalizedStringKey = "Not now"
    let allow: @MainActor () -> Void
    let refuse: @MainActor () -> Void

    var body: some View {
        ActionPage {
            VStack(alignment: .leading, spacing: 24) {
                Text("May the private AI read this?").font(.title.bold()).accessibilityAddTraits(.isHeader)
                AIPoints()
            }
            .frame(maxWidth: .infinity, alignment: .leading).padding(24).readableWidth()
        } actions: {
            Button(action: allow) { Wide("Yes, allow") }.buttonStyle(.main)
            Button(action: refuse) { Wide(decline) }.buttonStyle(.bordered)
        }
        .inlineTitle()
    }
}

struct AIPoints: View {
    @ScaledMetric(relativeTo: .title3) private var iconWidth = 32

    var body: some View {
        point("arrow.up.doc", "What it gets", "The papers you scan, your questions, and the parts of your records that are needed to answer them.")
        point("building.2", "Where it runs", "On a sealed computer of the company Tinfoil. Everything travels encrypted, through our server.")
        point("lock.shield", "Who can look", "Nobody. Not we, and not Tinfoil. Your phone checks the seal every time, and sends nothing if it is not right.")
        point("stethoscope", "It is not a doctor", "It can be wrong. Ask your doctor before you change anything. In an emergency, call your local emergency number.")
    }

    private func point(_ symbol: String, _ title: LocalizedStringKey, _ text: LocalizedStringKey) -> some View {
        Label {
            VStack(alignment: .leading, spacing: 4) {
                Text(title).font(.headline)
                Text(text).foregroundStyle(.secondary)
            }
        } icon: { Image(systemName: symbol).font(.title3).foregroundStyle(.tint).frame(width: iconWidth) }
            .accessibilityElement(children: .combine)
    }
}

private struct ChatFlow: View {
    @State private var session: ChatSession
    @Environment(\.dismiss) private var dismiss
    @State private var showsChats = false

    init(core: any ChatCore, draft: String) { _session = State(initialValue: ChatSession(core: core, draft: draft)) }

    var body: some View {
        NavigationStack {
            Conversation(session: session)
                .navigationTitle("Ask")
                .inlineTitle()
                .routes()
                .navigationDestination(isPresented: $showsChats) { ChatList(session: session) { showsChats = false } }
                .toolbar {
                    ToolbarItem(placement: .cancellationAction) { Button("Close") { dismiss() } }
                    ToolbarItem(placement: .primaryAction) {
                        Menu("More") {
                            Button("New chat", systemImage: "plus.bubble") { Task { await session.open(nil) } }.disabled(session.id == nil)
                            Button("Your chats", systemImage: "clock") { showsChats = true }
                        }
                    }
                }
        }
        .environment(\.isInChat, true)
        .sheet(item: $session.approval) { request in ApprovalSheet(request: request) { session.answer(request, allowed: $0, scope: $1) } }
        .onDisappear { session.close() }
    }
}

private struct Conversation: View {
    @Bindable var session: ChatSession
    @Environment(AppModel.self) private var model
    @FocusState private var isTyping: Bool

    var body: some View {
        ScrollViewReader { reader in
            ScrollView {
                VStack(alignment: .leading, spacing: 20) {
                    if let notice = session.core.notice {
                        Label { Text(verbatim: notice) } icon: { Image(systemName: "theatermasks") }.font(.footnote).foregroundStyle(.secondary)
                    }
                    if session.messages.isEmpty, session.asked == nil { empty }
                    ForEach(session.messages) { message in
                        if message.fromUser { Question(text: message.text) } else { AnswerBlock(message: message) }
                    }
                    if let asked = session.asked { Question(text: asked) }
                    if session.isWorking { ProgressRow(step: session.progress ?? .thinking) }
                    if let problem = session.problem { problemRow(problem) }
                    if session.isUnanswered {
                        if session.problem == nil { Text("This question has no answer yet.").foregroundStyle(.secondary) }
                        Button("Try again", systemImage: "arrow.clockwise") { session.retry() }.buttonStyle(.bordered)
                    }
                    Color.clear.frame(height: 1).id("end")
                }
                .padding(.horizontal, 20).padding(.vertical, 16).readableWidth()
            }
            .scrollDismissesKeyboard(.interactively)
            .onChange(of: session.messages.count) { withAnimation { reader.scrollTo("end", anchor: .bottom) } }
            .task(id: model.revision) { await session.refresh() }
            .onChange(of: session.asked) { withAnimation { reader.scrollTo("end", anchor: .bottom) } }
        }
        .safeAreaInset(edge: .bottom) { field }
    }

    private var empty: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("What do you want to know?").font(.title2.bold())
            Text("You get an answer from your own records, with links to check it.").foregroundStyle(.secondary)
            ForEach(session.core.suggestions, id: \.self) { question in
                Button { session.draft = question; session.send() } label: {
                    Text(verbatim: question).frame(maxWidth: .infinity, alignment: .leading).multilineTextAlignment(.leading).padding(14)
                        .background(.quaternary.opacity(0.5), in: .rect(cornerRadius: 14))
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.top, 12)
    }

    private func problemRow(_ problem: Problem) -> some View {
        Label {
            VStack(alignment: .leading, spacing: 4) {
                Text(verbatim: problem.title).font(.headline)
                Text(verbatim: problem.message).foregroundStyle(.secondary)
            }
        } icon: { Image(systemName: "exclamationmark.triangle").foregroundStyle(.orange) }
            .accessibilityElement(children: .combine)
    }

    private var field: some View {
        VStack(spacing: 6) {
            HStack(alignment: .bottom, spacing: 10) {
                TextField("Your question", text: $session.draft, axis: .vertical).lineLimit(1...5).focused($isTyping)
                    .padding(.horizontal, 14).padding(.vertical, 10).background(.quaternary.opacity(0.6), in: .rect(cornerRadius: 20))
                if session.isWorking {
                    Button("Stop", systemImage: "stop.circle.fill") { session.stop() }.labelStyle(.iconOnly).font(.largeTitle)
                } else {
                    Button("Send", systemImage: "arrow.up.circle.fill") { isTyping = false; session.send() }.labelStyle(.iconOnly).font(.largeTitle).disabled(!session.canSend)
                }
            }
            Text("Written by AI. It can be wrong and is not medical advice.").font(.caption).foregroundStyle(.secondary).dynamicTypeSize(...DynamicTypeSize.accessibility1)
        }
        .padding(.horizontal, 16).padding(.vertical, 8).readableWidth().background(.bar)
    }
}

/// The question, with a fixed sentence from this device under words of an emergency.
private struct Question: View {
    let text: String
    var body: some View {
        Bubble(text: text)
        EmergencyNote(text: text)
    }
}

private struct Bubble: View {
    let text: String
    var body: some View {
        Text(verbatim: text).textSelection(.enabled).padding(.horizontal, 14).padding(.vertical, 10).foregroundStyle(.white).background(Brand.fill, in: .rect(cornerRadius: 18))
            .frame(maxWidth: .infinity, alignment: .trailing).padding(.leading, 40)
            .accessibilityLabel("You asked: \(text)")
    }
}

private struct AnswerBlock: View {
    let message: ChatMessage

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            // Links in the text are dropped here. Only records from this device can be opened.
            MarkdownText(text: message.text).textSelection(.enabled)
            if message.usedSensitive { Label("Uses sensitive records that you shared", systemImage: "lock.open").font(.footnote).foregroundStyle(.secondary) }
            // One reason only, and it comes from this device.
            if message.withheld {
                Label("You kept some records private, so this may be incomplete.", systemImage: "hand.raised").font(.footnote).foregroundStyle(.secondary)
            } else if !message.complete {
                Label("This may be incomplete. A statement could not be checked and was removed, or there was too much to read.", systemImage: "exclamationmark.triangle").font(.footnote).foregroundStyle(.secondary)
            }
            if !message.cites.isEmpty { Sources(ids: message.cites) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// The records behind an answer. Titles are read here and now, so a deleted record shows nothing.
private struct Sources: View {
    let ids: [String]
    @Environment(AppModel.self) private var model
    @State private var records: [Record] = []

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text("From your records").font(.subheadline.weight(.semibold)).foregroundStyle(.secondary).padding(.bottom, 6)
            ForEach(records, id: \.id) { record in
                NavigationLink(value: Route(record)) {
                    HStack {
                        Label { Text(verbatim: record.title).multilineTextAlignment(.leading) } icon: { Image(systemName: record.isSensitive ? "lock" : record.kind.symbol).foregroundStyle(.tint) }
                        Spacer(minLength: 8)
                        Image(systemName: "chevron.forward").font(.footnote).foregroundStyle(.tertiary).accessibilityHidden(true)
                    }
                    .frame(minHeight: 44).contentShape(.rect)
                }
                .buttonStyle(.plain)
                if record.id != records.last?.id { Divider() }
            }
        }
        .padding(.horizontal, 14).padding(.vertical, 10).background(.quaternary.opacity(0.4), in: .rect(cornerRadius: 14))
        .task(id: "\(model.revision)") {
            guard let core = try? model.core else { return }
            var found: [Record] = []
            for id in ids { if let record = try? await core.get(id: id) { found.append(record) } }
            records = found
        }
    }
}

private struct ProgressRow: View {
    let step: ChatProgress
    var body: some View {
        HStack(spacing: 10) { ProgressView(); Text(text).foregroundStyle(.secondary) }.accessibilityElement(children: .combine)
    }
    private var text: LocalizedStringKey {
        switch step {
        case .thinking: "Working on your question"
        case .searching(let kinds): Self.place(kinds)
        case .readingRecord: "Reading a record"
        case .readingHistory: "Reading what changed"
        case .readingDocument: "Reading a document"
        case .readingMeasurements: "Reading your measurements"
        case .checkingAnswer: "Checking the answer against your records"
        }
    }

    /// Names one place only when all kinds belong to it.
    private static func place(_ kinds: [RecordKind]) -> LocalizedStringKey {
        func all(_ places: Set<RecordKind>) -> Bool { !kinds.isEmpty && places.isSuperset(of: kinds) }
        if all([.course, .regimen, .product, .intake]) { return "Looking through your medicines" }
        if all([.condition]) { return "Looking through your conditions" }
        if all([.symptom, .symptomEntry]) { return "Looking through your symptoms" }
        if all([.appointment, .visit, .recommendation]) { return "Looking through your visits and appointments" }
        if all([.document]) { return "Looking through your documents" }
        return "Looking through your records"
    }
}

/// The gate for sensitive records. It shows only what this device knows, never words of the AI.
struct ApprovalSheet: View {
    let request: ApprovalRequest
    let decide: ([String], ApprovalScope) -> Void
    @Environment(AppModel.self) private var model
    @Environment(AppLock.self) private var lock
    @State private var ticked: Set<String>

    init(request: ApprovalRequest, decide: @escaping ([String], ApprovalScope) -> Void) {
        self.request = request
        self.decide = decide
        _ticked = State(initialValue: Set(request.items.map(\.versionId)))
    }

    var body: some View {
        NavigationStack {
            ActionPage(alwaysVisible: true) {
                VStack(alignment: .leading, spacing: 20) {
                    Image(systemName: "lock.shield").font(.system(size: 40)).foregroundStyle(.tint).accessibilityHidden(true)
                    Text("Share these sensitive records with the AI?").font(.title2.bold()).accessibilityAddTraits(.isHeader)
                    Text("They match your question. Nothing from them was sent yet. Untick what you want to keep to yourself.").foregroundStyle(.secondary)
                    if request.items.count > 1 {
                        HStack {
                            Text("\(ticked.count) of \(request.items.count) ticked").foregroundStyle(.secondary).monospacedDigit()
                            Spacer(minLength: 12)
                            Button(ticked.isEmpty ? "Tick all" : "Untick all") { ticked = ticked.isEmpty ? Set(request.items.map(\.versionId)) : [] }.frame(minHeight: 44)
                        }
                    }
                    LazyVStack(spacing: 0) {
                        ForEach(request.items) { item in
                            row(item)
                            if item.id != request.items.last?.id { Divider().padding(.leading, 52) }
                        }
                    }
                    .background(.quaternary.opacity(0.4), in: .rect(cornerRadius: 14))
                    Text("“For this chat” ends when you close the chat or the app, or after an hour without a message.").font(.footnote).foregroundStyle(.secondary)
                }
                .frame(maxWidth: .infinity, alignment: .leading).padding(24).readableWidth()
            } actions: {
                // The three look the same on purpose: no choice is pushed.
                choice("Just this answer") { await share(.thisAnswer) }.disabled(ticked.isEmpty)
                choice("For this chat") { await share(.thisChat) }.disabled(ticked.isEmpty)
                choice("Don’t share") { decide([], .thisAnswer) }
            }
            .inlineTitle()
        }
        .interactiveDismissDisabled()
    }

    private func choice(_ title: LocalizedStringKey, _ action: @escaping @MainActor () async -> Void) -> some View {
        AsyncButton(action: action) { Text(title).frame(maxWidth: .infinity) }.buttonStyle(.bordered)
    }

    private func share(_ scope: ApprovalScope) async {
        if model.settings.faceLock { guard await lock.confirm() else { return } }
        decide(request.items.map(\.versionId).filter(ticked.contains), scope)
    }

    private func row(_ item: ApprovalItem) -> some View {
        let isOn = ticked.contains(item.versionId)
        return Button { if isOn { ticked.remove(item.versionId) } else { ticked.insert(item.versionId) } } label: {
            HStack(spacing: 14) {
                Image(systemName: isOn ? "checkmark.circle.fill" : "circle").font(.title2).foregroundStyle(isOn ? AnyShapeStyle(.tint) : AnyShapeStyle(.secondary))
                VStack(alignment: .leading, spacing: 2) {
                    Text(verbatim: item.title).multilineTextAlignment(.leading)
                    Text(verbatim: item.details).font(.subheadline).foregroundStyle(.secondary)
                }
                Spacer(minLength: 0)
            }
            .padding(14).contentShape(.rect)
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(isOn ? [.isButton, .isSelected] : .isButton)
    }
}

private struct ChatList: View {
    let session: ChatSession
    let done: () -> Void
    @State private var chats: [ChatInfo]?
    @State private var renaming: ChatInfo?
    @State private var name = ""
    @State private var asksDeleteAll = false
    @State private var problem: Problem?

    var body: some View {
        List {
            if let chats {
                if chats.isEmpty { ContentUnavailableView("No chats yet", systemImage: "bubble.left.and.bubble.right") }
                ForEach(chats) { chat in
                    Button { Task { await session.open(chat.id); done() } } label: { Text(verbatim: Self.title(chat)).frame(maxWidth: .infinity, alignment: .leading).contentShape(.rect) }
                        .buttonStyle(.plain)
                        .swipeActions {
                            Button("Delete", systemImage: "trash", role: .destructive) { change { try await leave(chat.id); try await session.core.deleteChat(chat: chat.id) } }
                            Button("Rename", systemImage: "pencil") { name = chat.name ?? ""; renaming = chat }
                        }
                        .contextMenu {
                            Button("Rename", systemImage: "pencil") { name = chat.name ?? ""; renaming = chat }
                            Button("Delete", systemImage: "trash", role: .destructive) { change { try await leave(chat.id); try await session.core.deleteChat(chat: chat.id) } }
                        }
                }
                if !chats.isEmpty { Section { Button("Delete all chats", role: .destructive) { asksDeleteAll = true } } footer: { Text("Chats are kept only on this device.") } }
            }
        }
        .insetGroups()
        .navigationTitle("Your chats")
        .inlineTitle()
        .problemAlert($problem)
        .task { await load() }
        .alert("Name this chat", isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } }), presenting: renaming) { chat in
            TextField("Name", text: $name)
            Button("Save") { let name = name; change { try await session.core.renameChat(chat: chat.id, name: name) } }
            Button("Cancel", role: .cancel) {}
        }
        .confirmationDialog("Delete all chats?", isPresented: $asksDeleteAll, titleVisibility: .visible) {
            Button("Delete all chats", role: .destructive) { change { await session.open(nil); try await session.core.deleteAllChats() } }
        } message: { Text("Your records do not change.") }
    }

    private static func title(_ chat: ChatInfo) -> String {
        if let name = chat.name, !name.isEmpty { return name }
        return String(localized: "Chat of \(Date(timestamp: chat.createdAt).formatted(date: .abbreviated, time: .shortened))")
    }

    private func leave(_ id: String) async throws { if session.id == id { await session.open(nil) } }
    private func load() async { do { chats = try await session.core.chats() } catch { problem = Problem(error) } }
    private func change(_ work: @escaping @MainActor () async throws -> Void) {
        Task {
            do { try await work() } catch { problem = Problem(error) }
            await load()
        }
    }
}
