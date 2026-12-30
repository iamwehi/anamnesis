#if DEMO || SWIFT_PACKAGE
import AnamnesisCore
import AnamnesisKit
import Foundation

/// Scripted answers from the invented record. No AI and no network. The gate for sensitive records is real:
/// it is decided here from the records, and an answer names only what was allowed.
public actor DemoChat: ChatCore {
    public nonisolated let notice: String? = "Demo: these answers are scripted. No AI is used and nothing is sent."
    public nonisolated let suggestions = [
        "What am I taking now?", "Which conditions are in my record?", "What is my blood type?", "Should I stop taking Medicine A?",
    ]

    private weak var record: DemoCore?
    private let delay: Duration
    private var infos: [ChatInfo] = []
    private var messages: [String: [ChatMessage]] = [:]
    /// Exact versions, for as long as a chat is open.
    private var granted: [String: Set<String>] = [:]
    private var waiting: [String: (chat: String, text: String, listener: any ChatListener, request: ApprovalRequest)] = [:]
    private struct Gone: Error {}

    init(_ record: DemoCore, delay: Duration) {
        self.record = record
        self.delay = delay
    }

    public func chats() -> [ChatInfo] { infos.reversed() }
    public func startChat() -> String {
        let info = ChatInfo(id: UUID().uuidString, name: nil, createdAt: Date.now.timestamp, usedAt: Date.now.timestamp)
        infos.append(info)
        messages[info.id] = []
        return info.id
    }
    public func renameChat(chat: String, name: String) { if let index = infos.firstIndex(where: { $0.id == chat }) { infos[index].name = name } }
    public func chatMessages(chat: String) -> [ChatMessage] { messages[chat] ?? [] }
    public func deleteChat(chat: String) { infos.removeAll { $0.id == chat }; messages[chat] = nil; closeChat(chat: chat) }
    public func deleteAllChats() { infos = []; messages = [:]; granted = [:]; waiting = [:] }
    public func stopMessage(chat: String) { waiting = waiting.filter { $0.value.chat != chat } }
    public func pendingApproval(chat: String) -> ApprovalRequest? { waiting.values.first { $0.chat == chat }?.request }
    public func closeChat(chat: String) { granted[chat] = nil; stopMessage(chat: chat) }

    public func sendMessage(chat: String, text: String, listener: any ChatListener) async throws -> ChatTurn {
        guard messages[chat] != nil else { throw Gone() }
        messages[chat]?.append(Self.message(fromUser: true, text))
        return try await answer(chat, text, listener)
    }

    public func retryMessage(chat: String, listener: any ChatListener) async throws -> ChatTurn {
        guard let last = messages[chat]?.last, last.fromUser else { throw Gone() }
        return try await answer(chat, last.text, listener)
    }

    private func answer(_ chat: String, _ text: String, _ listener: any ChatListener) async throws -> ChatTurn {
        guard let record else { throw Gone() }
        guard await !record.isOffline else { throw AppError.Offline }
        if Self.asks(text, "condition", "diagnos", "sensitive", "illness") {
            listener.onProgress(progress: .searching(kinds: [.condition]))
            try await Task.sleep(for: delay)
            let open = granted[chat] ?? []
            let closed = try await record.list(kind: .condition).filter { $0.envelope.collection != .general && !open.contains($0.envelope.versionId) }
            if !closed.isEmpty {
                let id = UUID().uuidString
                let request = ApprovalRequest(id: id, items: closed.map { ApprovalItem(record: $0.id, versionId: $0.envelope.versionId, title: $0.title, kind: $0.kind, date: Self.date($0), earlier: false) })
                waiting[id] = (chat, text, listener, request)
                return .needsApproval(request: request)
            }
            return try await conditions(chat, allowed: open, scope: .thisChat, withheld: 0, listener)
        }
        return try await finish(chat, try await script(text, record, listener), listener)
    }

    public func answerApproval(request: String, allowed: [String], scope: ApprovalScope) async throws -> ChatTurn {
        guard let record, let (chat, _, listener, _) = waiting.removeValue(forKey: request) else { throw Gone() }
        let closed = try await record.list(kind: .condition).filter { $0.envelope.collection != .general }
        var versions = Set(closed.filter { allowed.contains($0.envelope.versionId) }.map(\.envelope.versionId))
        if scope == .thisChat { granted[chat, default: []].formUnion(versions) }
        versions.formUnion(granted[chat] ?? [])
        return try await conditions(chat, allowed: versions, scope: scope, withheld: closed.filter { !versions.contains($0.envelope.versionId) }.count, listener)
    }

    private func conditions(_ chat: String, allowed: Set<String>, scope: ApprovalScope, withheld: Int, _ listener: any ChatListener) async throws -> ChatTurn {
        guard let record else { throw Gone() }
        let shown = try await record.list(kind: .condition).filter { $0.envelope.collection == .general || allowed.contains($0.envelope.versionId) }
        let lines = shown.compactMap { found -> String? in
            guard case .condition(let condition) = found.body else { return nil }
            return "- **\(condition.name.text)**: \(condition.status.name.lowercased())"
        }
        let used = shown.contains { $0.envelope.collection != .general }
        var answer = "Your record lists:\n" + lines.joined(separator: "\n")
        if used { answer += scope == .thisAnswer ? "\n\nThe sensitive records were used for this answer only. The next question will ask you again." : "\n\nThe sensitive records you shared can be used until you close this chat." }
        return try await finish(chat, Self.message(fromUser: false, answer, shown, withheld: withheld > 0, usedSensitive: used), listener)
    }

    private func script(_ text: String, _ record: DemoCore, _ listener: any ChatListener) async throws -> ChatMessage {
        func reply(_ text: String, _ cites: [Record] = []) -> ChatMessage { Self.message(fromUser: false, text, cites) }
        listener.onProgress(progress: .searching(kinds: [.course]))
        try await Task.sleep(for: delay)
        let courses = try await record.courses(today: Day.string(.now)), first = courses.first { $0.course.title.contains("Medicine A") }
        if Self.asks(text, "should i", "stop taking", "can i take", "safe") {
            listener.onProgress(progress: .searching(kinds: [.appointment]))
            try await Task.sleep(for: delay)
            let visit = try await record.list(kind: .appointment).first { if case .appointment(let value) = $0.body { value.status == .booked } else { false } }
            return reply("I cannot advise on that. Please do not change a medicine without your doctor.\n\nWhat your records say: Medicine A is planned for three months, then a review. A follow-up with Dr Example is booked.\n\nYou could ask there:\n- Is it still needed?\n- If it stops, does the dose go down in steps?", [first?.course, visit].compactMap(\.self))
        }
        if Self.asks(text, "why", "lowered", "dose") {
            return reply("The dose of **Medicine A** went from 20 mg to 10 mg. The reason noted is “Dizzy since the start”. Dr Example decided it in a phone call.", [first?.current, try await record.list(kind: .symptom).first].compactMap(\.self))
        }
        if Self.asks(text, "taking", "medicine", "medication") {
            let active = courses.filter { $0.status == .active }
            return reply("You are taking:\n- **Medicine A**, 10 mg, every day at 8:00 and 20:00\n- **Medicine C**, every day with lunch. The dose is not in your records.", active.map(\.course))
        }
        if Self.asks(text, "blood type", "blood group") { return reply("Your records do not say what your blood type is. A laboratory or your doctor can tell you, and you can add it here.") }
        return reply("This demo knows only a few questions. Start a new chat and try one of the examples.")
    }

    private func finish(_ chat: String, _ answer: ChatMessage, _ listener: any ChatListener) async throws -> ChatTurn {
        listener.onProgress(progress: .checkingAnswer)
        try await Task.sleep(for: delay)
        messages[chat]?.append(answer)
        return .answer(message: answer)
    }

    private static func asks(_ text: String, _ words: String...) -> Bool { words.contains { text.localizedCaseInsensitiveContains($0) } }
    private static func date(_ record: Record) -> String? { if case .condition(let value) = record.body { value.began?.start } else { nil } }
    private static func message(fromUser: Bool, _ text: String, _ cites: [Record] = [], withheld: Bool = false, usedSensitive: Bool = false) -> ChatMessage {
        ChatMessage(id: UUID().uuidString, fromUser: fromUser, text: text, cites: cites.map(\.id), complete: !withheld, withheld: withheld, usedSensitive: usedSensitive, at: Date.now.timestamp)
    }
}
#endif
