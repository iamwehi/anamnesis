import AnamnesisCore
import Foundation
import Observation

/// One chat about one person. It lives as long as its page, and its text is nowhere else unless the history is on.
@MainActor @Observable final class Talk {
    struct Line: Identifiable { let id = UUID(); let fromUser: Bool; let text: String; var cards: [String] = [] }
    private(set) var lines: [Line] = []
    private(set) var cards: [String: ChatCard] = [:]
    /// The data of the cards, with the exact names of the fields.
    private var data: [String: Json] = [:]
    /// What is being answered.
    private(set) var sending: String?
    private(set) var problem: Problem?
    private(set) var shared: [Shown] = []
    /// A document whose text waits here until the user sends it.
    struct Paper: Equatable { var name: String; var content: DocumentText }
    private(set) var paper: Paper?
    private(set) var isReading = false
    /// The entry of the document that this chat began with.
    private var document: String?
    var draft = ""
    private let model: AppModel
    private let person: String
    private let open = Held()
    /// The number of the newest message. A stopped one gets no answer, and Rust knows which one is meant.
    private var turn = 0
    /// Gives back what was not answered, to be sent again.
    private var giveBack: () -> Void = {}

    /// Lets go of the chat when the page is gone, even while an answer is on its way.
    private final class Held: @unchecked Sendable {
        private let lock = NSLock()
        private var chat: Conversation?
        func get() -> Conversation? { lock.withLock { chat } }
        func set(_ new: Conversation) { lock.withLock { chat = new } }
        deinit { chat?.stop(number: .max) }
    }

    init(model: AppModel, person: String) {
        self.model = model
        self.person = person
    }

    private func conversation() async throws -> Conversation {
        if let chat = open.get() { return chat }
        let (person, make, about) = (person, model.openChat, document != nil)
        let chat = try await model.load { try make($0, person, about) }
        // Stopped and sent again while it opened: both messages must be in one chat, or the cards of one are lost.
        if let first = open.get() { return first }
        open.set(chat)
        return chat
    }
    private func look() async throws {
        guard let chat = open.get() else { return }
        struct Exact: Decodable { struct Card: Decodable { var id: String; var data: Json }; var cards: [Card] }
        let (now, exact) = try await model.load { _ in
            let text = try chat.cards()
            return (try Read.json(text, as: ChatCards.self).cards, try Read.exact(text, as: Exact.self).cards.map { ($0.id, $0.data) })
        }
        cards = Dictionary(uniqueKeysWithValues: now.map { ($0.id, $0) })
        data = Dictionary(uniqueKeysWithValues: exact)
    }
    func data(of card: String) -> Json { data[card] ?? .object([:]) }

    func say() {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !text.isEmpty, sending == nil else { return }
        draft = ""
        send(text) { [weak self] in if self?.draft.isEmpty == true { self?.draft = text } } call: { try $0.say(number: $1, text: text) }
    }
    /// Reads a document of the record on this phone. Its text goes nowhere before `suggest`.
    func read(_ record: String) async {
        guard document == nil else { return }
        (document, isReading) = (record, true)
        defer { isReading = false }
        do {
            let person = person
            paper = try await model.load { health in
                let entry = try Read.exact(try health.record(person: person, record: record), as: RawRecord.self)
                return Paper(name: entry.record.data["name"]?.string ?? "", content: try DocumentText.read(try health.file(person: person, record: record)))
            }
        } catch is CancellationError { document = nil } catch { problem = Problem(error) }
    }
    /// The user has seen the text and wants entries from it.
    func suggest() {
        guard let paper, !paper.content.text.isEmpty, sending == nil else { return }
        self.paper = nil
        send(String(localized: "Suggest entries from “\(paper.name)”.")) { [weak self] in self?.paper = paper } call: {
            try $0.suggest(number: $1, name: paper.name, text: paper.content.text)
        }
    }
    private func send(_ text: String, giveBack: @escaping () -> Void, call: @escaping @Sendable (Conversation, UInt64) throws -> String) {
        turn += 1
        let (mine, model) = (turn, model)
        (sending, problem, self.giveBack) = (text, nil, giveBack)
        let finished = Platform.finishing()
        Task { [weak self] in
            defer { finished() }
            do {
                guard let chat = try await self?.conversation(), self?.turn == mine else { return }
                let said: Said = try await model.get { _ in try call(chat, UInt64(mine)) }
                guard let self, mine == turn else { return }
                try await look()
                lines += [Line(fromUser: true, text: text), Line(fromUser: false, text: said.text, cards: said.cards)]
                if let why = said.notKept { problem = Problem(title: String(localized: "This chat was not kept"), message: why.asSentence) }
                sending = nil
                await model.changed()
            } catch {
                guard let self, mine == turn else { return }
                problem = Problem(error)
                sending = nil
                giveBack()
            }
        }
    }
    func stop() {
        guard sending != nil else { return }
        let stopped = UInt64(turn)
        turn += 1
        sending = nil
        giveBack()
        guard let chat = open.get() else { return }
        Task { _ = try? await model.load { _ in chat.stop(number: stopped) } }
    }

    func save(_ card: String) async throws {
        guard let chat = open.get() else { return }
        do { try await model.write { _ in try chat.save(card: card) } } catch {
            // Something may have been logged since. The card says what, before the next try.
            _ = try? await model.load { _ in try chat.lookAgain(card: card) }
            try? await look()
            throw error
        }
        try await look()
    }
    func putAway(_ card: String) async throws {
        guard let chat = open.get() else { return }
        try await model.load { _ in try chat.putAway(card: card) }
        try await look()
    }
    func edit(_ card: String, data: Json, time: Date?) async throws {
        guard let chat = open.get() else { return }
        let (text, instant) = (data.pruned.encoded, time.map(Clock.utc))
        try await model.load { _ in try chat.edit(card: card, data: text, instant: instant) }
        try await look()
    }
    func share(_ entry: Shown) async throws {
        let (chat, id) = (try await conversation(), entry.id)
        try await model.load { _ in try chat.share(record: id) }
        shared.append(entry)
    }
}
