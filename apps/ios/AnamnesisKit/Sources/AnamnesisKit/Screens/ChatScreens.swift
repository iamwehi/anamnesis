import AnamnesisCore
import SwiftUI

struct ChatScreen: View {
    let person: PersonInfo
    var document: String?
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        Group { if model.settings.chat { ChatPage(person: person, document: document, model: model) } else { ChatConsent() } }
            .navigationTitle("Chat")
            .inlineTitle()
            // Other pages wait behind their tab. A chat does not: it ends, with everything that it was allowed to see.
            .onChange(of: model.tab) { dismiss() }
    }
}

/// Before the first use on this phone.
private struct ChatConsent: View {
    @Environment(AppModel.self) private var model
    var body: some View {
        List {
            Section { Text("Ask about a record, or say what to log. The chat proposes entries, and only you save them.") }
            Section("Who can read it") {
                Text("When you use the built-in chat, the records it needs are decrypted inside a verified enclave run by Tinfoil.")
                Text("Our server passes the messages on and cannot read them. This phone checks the enclave before anything is sent. If the check fails, the chat stops.")
            }
            Section("What it leaves out") {
                Text("Private entries stay out, unless you add one to a chat.")
                Text("It gives no medical advice: nothing about doses, interactions, diagnoses or what a result means. It can make mistakes, so check what matters in the record itself.")
            }
            Section {
                Button { model.settings.chat = true } label: { Wide("Turn on the chat") }.buttonStyle(.main).listRowBackground(Color.clear).listRowInsets(EdgeInsets())
                    .accessibilityIdentifier("chat-on")
            }
        }
        .insetGroups()
    }
}

private struct ChatPage: View {
    let person: PersonInfo
    let document: String?
    @State private var talk: Talk
    @State private var editing: ChatCard?
    @State private var picks = false

    init(person: PersonInfo, document: String?, model: AppModel) {
        self.person = person
        self.document = document
        _talk = State(initialValue: Talk(model: model, person: person.id))
    }

    var body: some View {
        ScrollViewReader { scroll in
            List {
                ForPersonSection(person: person)
                // Always here, not only when a program thinks that it is needed.
                Section { Label("In an emergency, call your local emergency number. This chat gives no medical advice.", systemImage: "staroflife").foregroundStyle(.red) }
                if talk.lines.isEmpty, talk.sending == nil, document == nil {
                    FootnoteRow("Ask what is written down for \(person.name), or say what to log. Everything new is shown to you first, and only you save it.")
                }
                ForEach(talk.shared) { FootnoteRow("This chat may read the private entry “\($0.line)”.") }
                ForEach(talk.lines) { line in
                    Section { Bubble(fromUser: line.fromUser, text: line.text).id(line.id) }
                    ForEach(line.cards.compactMap { talk.cards[$0] }) { card in CardSection(card: card, talk: talk) { editing = card } }
                }
                if let text = talk.sending {
                    Section {
                        Bubble(fromUser: true, text: text)
                        ProgressView().frame(maxWidth: .infinity, alignment: .leading).listRowBackground(Color.clear).accessibilityLabel("Waiting for the answer")
                    }
                }
                if talk.isReading {
                    Section { HStack(spacing: 12) { ProgressView(); Text("Reading the text on this phone …") } }
                }
                if let paper = talk.paper { PaperSection(person: person, paper: paper, talk: talk) }
                if let problem = talk.problem {
                    Section { Label { VStack(alignment: .leading) { Text(problem.title).font(.headline); Text(problem.message) } } icon: { Image(systemName: "exclamationmark.triangle") } }
                }
                Color.clear.frame(height: 1).listRowBackground(Color.clear).id("end").accessibilityHidden(true)
            }
            .insetGroups()
            .scrollDismissesKeyboard(.interactively)
            // An answer is read from its beginning, and its cards are below it.
            .onChange(of: talk.sending) { withAnimation { if talk.sending == nil, let last = talk.lines.last { scroll.scrollTo(last.id, anchor: .top) } else { scroll.scrollTo("end") } } }
        }
        .safeAreaInset(edge: .bottom) { writing }
        .task { if let document { await talk.read(document) } }
        .toolbar {
            ToolbarItem(placement: .primaryAction) {
                Menu("More", systemImage: "ellipsis.circle") {
                    Button("Add a private entry", systemImage: "lock") { picks = true }
                    NavigationLink(value: Route.oldChats(person.id)) { Label("Kept chats", systemImage: "clock.arrow.circlepath") }
                }
            }
        }
        .sheet(item: $editing) { CardForm(person: person, card: $0, talk: talk) }
        .sheet(isPresented: $picks) { PrivatePicker(person: person, talk: talk) }
    }

    private var writing: some View {
        HStack(alignment: .bottom, spacing: 10) {
            TextField("Message", text: $talk.draft, axis: .vertical).lineLimit(1...6).textFieldStyle(.roundedBorder).accessibilityIdentifier("message")
            if talk.sending != nil {
                Button("Stop", systemImage: "stop.circle.fill") { talk.stop() }.labelStyle(.iconOnly).font(.title2)
            } else {
                Button("Send", systemImage: "arrow.up.circle.fill") { talk.say() }.labelStyle(.iconOnly).font(.title2)
                    .disabled(talk.draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
        }
        .padding(.horizontal, 16).padding(.vertical, 10)
        .background(.bar)
    }
}

/// Everything that would be sent, before it is.
private struct PaperSection: View {
    let person: PersonInfo
    let paper: Talk.Paper
    let talk: Talk
    var body: some View {
        if paper.content.text.isEmpty {
            Section { Label("No text was found in “\(paper.name)”. A sharper picture can help.", systemImage: "text.viewfinder") }
        } else {
            Section {
                Text("Only the text below is sent, and only when you tap the button. The file itself is not sent to the chat.")
                Button { talk.suggest() } label: { Wide("Suggest entries for \(person.name)") }.buttonStyle(.main).disabled(talk.sending != nil).accessibilityIdentifier("suggest")
            } footer: { Text("Is this the right person? You check every suggestion, and only you save it.") }
            if paper.content.left > 0 {
                Section { Label("The document is long. Its last \(paper.content.left) pages were not read.", systemImage: "exclamationmark.triangle") }
            }
            Section("Text of “\(paper.name)”") {
                Text(verbatim: paper.content.text).font(.callout).textSelection(.enabled).accessibilityIdentifier("paper")
            }
        }
    }
}

private struct Bubble: View {
    let fromUser: Bool
    let text: String
    var body: some View {
        Text(verbatim: text).textSelection(.enabled)
            .padding(.horizontal, 14).padding(.vertical, 10)
            .background(fromUser ? AnyShapeStyle(.tint.opacity(0.18)) : AnyShapeStyle(.fill.tertiary), in: .rect(cornerRadius: 16))
            .frame(maxWidth: .infinity, alignment: fromUser ? .trailing : .leading)
            .padding(fromUser ? .leading : .trailing, 32)
            .listRowBackground(Color.clear).listRowInsets(EdgeInsets())
    }
}

/// Everything that would be saved, and for whom.
private struct CardSection: View {
    let card: ChatCard
    let talk: Talk
    let change: () -> Void
    @Environment(AppModel.self) private var model
    var body: some View {
        Section {
            ForEach(Array(card.fields.enumerated()), id: \.offset) { _, field in
                LabeledContent { Text(verbatim: field.value) } label: { Text(verbatim: field.name) }
            }
            LabeledContent("When") { if let when = card.when { Text(verbatim: when) } else { Text("Now") } }
            if card.private { Label("It will be a private entry", systemImage: "lock") }
            switch card.state {
            case "open":
                ForEach(card.notes, id: \.self) { note in Label { Text(verbatim: note) } icon: { Image(systemName: "exclamationmark.triangle") } }
                AsyncButton { try await talk.save(card.id) } label: { Wide("Save for \(card.personName)") }.buttonStyle(.main).accessibilityIdentifier("card-save")
                if model.book.form(card.type) != nil { Button("Change", action: change).accessibilityIdentifier("card-change") }
                AsyncButton("Do not save") { try await talk.putAway(card.id) }
            case "saved": Label("Saved", systemImage: "checkmark")
            default: Text("Not saved").foregroundStyle(.secondary)
            }
        } header: { Text("\(card.title) for \(card.personName)") }
    }
}

private struct CardForm: View {
    let person: PersonInfo
    let card: ChatCard
    let talk: Talk
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var data: Json
    @State private var hasTime = false
    @State private var time = Date.now

    init(person: PersonInfo, card: ChatCard, talk: Talk) {
        self.person = person
        self.card = card
        self.talk = talk
        _data = State(initialValue: talk.data(of: card.id))
    }

    var body: some View {
        NavigationStack {
            Form {
                ForPersonSection(person: person)
                Section { ForEach(model.book.form(card.type)?.fields ?? []) { FieldEditor(field: $0, person: person, value: $data[$0.id]) } }
                Section {
                    Toggle(card.when == nil ? "It was at another time" : "Change the time", isOn: $hasTime)
                    if hasTime { DatePicker("Time", selection: $time) }
                }
                Section {
                    AsyncButton { try await talk.edit(card.id, data: data, time: hasTime ? time : nil); dismiss() } label: { Wide("Done") }.buttonStyle(.main)
                        .listRowBackground(Color.clear).listRowInsets(EdgeInsets()).accessibilityIdentifier("card-done")
                } footer: { Text("Nothing is saved yet.") }
            }
            .formStyle(.grouped).scrollDismissesKeyboard(.interactively)
            .navigationTitle(card.title)
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}

/// One entry for this one chat. The next chat does not see it.
private struct PrivatePicker: View {
    let person: PersonInfo
    let talk: Talk
    @Environment(\.dismiss) private var dismiss
    var body: some View {
        NavigationStack {
            Loaded { [id = person.id] in try Read.json(try $0.records(person: id, types: [], private: true, limit: 500), as: RecordList.self).records.filter(\.isPrivate) } content: { list in
                List {
                    ForPersonSection(person: person)
                    Section {
                        if list.isEmpty { Text("There are no private entries.") }
                        ForEach(list) { one in AsyncButton { try await talk.share(one); dismiss() } label: { ShownRow(shown: one) } }
                    } footer: { Text("The one you choose can be read in this chat only.") }
                }
                .insetGroups()
            }
            .navigationTitle("Add a private entry")
            .inlineTitle()
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}

/// Everybody's chats. A kept one can be read, but not continued.
struct ChatsScreen: View {
    @Environment(AppModel.self) private var model
    var body: some View {
        NavigationStack {
            Loaded(model.readable.map(\.id).joined(separator: ",")) { [ids = model.readable.map(\.id)] health in
                try Dictionary(uniqueKeysWithValues: ids.map { ($0, try Read.json(try health.chats(person: $0), as: SavedChats.self).chats) })
            } content: { kept in
                List {
                    ForEach(model.readable) { person in
                        let chats = kept[person.id] ?? []
                        Section {
                            NavigationLink(value: Route.chat(person.id)) { Label("New chat", systemImage: "square.and.pencil") }.accessibilityIdentifier("new-chat")
                            ForEach(chats.prefix(3)) { chat in
                                NavigationLink(value: Route.oldChats(person.id)) {
                                    VStack(alignment: .leading, spacing: 3) {
                                        Text(verbatim: chat.messages.first?.text ?? "").lineLimit(2)
                                        Text(verbatim: Clock.moment(chat.began)).font(.caption).foregroundStyle(.secondary)
                                    }
                                }
                            }
                            NavigationLink(value: Route.oldChats(person.id)) {
                                LabeledContent { if !chats.isEmpty { Text(verbatim: "\(chats.count)") } } label: { Label("Kept chats", systemImage: "clock.arrow.circlepath") }
                            }
                        } header: { PersonLabel(person: person).foregroundStyle(.primary).textCase(nil) }
                    }
                    if model.readable.isEmpty {
                        ContentUnavailableView { Label("Who is this record for?", systemImage: "person.badge.plus") } description: { Text("Add yourself or someone you care for.") } actions: { AddPersonButton().buttonStyle(.main) }
                    }
                }
                .insetGroups()
            }
            .navigationTitle("Chats")
            .inlineTitle()
            .routes()
        }
    }
}

struct OldChatsScreen: View {
    let person: PersonInfo
    @Environment(AppModel.self) private var model
    @State private var deletes: SavedChat?
    var body: some View {
        Loaded { [id = person.id] health in (try health.keepsChats(person: id), try Read.json(try health.chats(person: id), as: SavedChats.self).chats) } content: { keeps, chats in
            List {
                ForPersonSection(person: person)
                if person.canEdit {
                    Section {
                        Toggle("Keep new chats", isOn: Binding(get: { keeps }, set: { on in
                            Task { [id = person.id] in do { try await model.write { try $0.keepChats(person: id, on: on) } } catch { model.problem = Problem(error) } }
                        }))
                    } footer: { Text("Without this, a chat is gone when you leave it. Kept chats are encrypted like everything else. Everyone who can read this record can read them.") }
                }
                if chats.isEmpty { FootnoteRow("No chats are kept.") }
                ForEach(chats) { chat in
                    Section {
                        ForEach(chat.messages) { Bubble(fromUser: $0.from == "user", text: $0.text) }
                        if person.canWrite { Button("Delete this chat", role: .destructive) { deletes = chat } }
                    } header: { Text(verbatim: Clock.moment(chat.began)) }
                }
            }
            .insetGroups()
        }
        .navigationTitle("Kept chats")
        .inlineTitle()
        .confirmationDialog("Delete this chat?", isPresented: Binding(get: { deletes != nil }, set: { if !$0 { deletes = nil } }), titleVisibility: .visible, presenting: deletes) { chat in
            Button("Delete this chat", role: .destructive) {
                Task { [id = person.id] in do { try await model.write { try $0.deleteChat(person: id, chat: chat.id) } } catch { model.problem = Problem(error) } }
            }
        } message: { _ in Text("Its text is deleted from our server and from the devices of everyone who shares this record, as soon as they sync.") }
    }
}
