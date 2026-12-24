import AnamnesisCore
import Foundation
import Observation

/// One open chat. It is created with the first message, so looking around leaves no empty chats.
@MainActor @Observable final class ChatSession {
    private(set) var id: String?
    private(set) var messages: [ChatMessage] = []
    /// The question on its way, until the core has stored it.
    private(set) var asked: String?
    private(set) var progress: ChatProgress?
    private(set) var problem: Problem?
    var approval: ApprovalRequest?
    var draft: String

    let core: any ChatCore
    private var work: Task<Void, Never>?

    init(core: any ChatCore, draft: String = "") {
        self.core = core
        self.draft = draft
    }

    var isWorking: Bool { work != nil }
    var canSend: Bool { !isWorking && approval == nil && !draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }
    /// The last question was stopped or failed. It is kept, and can be tried again.
    var isUnanswered: Bool { !isWorking && approval == nil && messages.last?.fromUser == true }

    func send() {
        let text = draft.trimmingCharacters(in: .whitespacesAndNewlines)
        guard canSend else { return }
        draft = ""
        asked = text
        // On the screen at once, without waiting for the network. The view shows it under the question.
        if let note = emergencyNote(message: text) { Platform.announce(note) }
        run { [core] in try await core.sendMessage(chat: $0, text: text, listener: $1) }
    }

    func retry() {
        guard isUnanswered else { return }
        run { [core] in try await core.retryMessage(chat: $0, listener: $1) }
    }

    /// `allowed` holds version ids. Nothing ticked is the same as "Don't share".
    func answer(_ request: ApprovalRequest, allowed: [String], scope: ApprovalScope) {
        guard approval == request else { return }
        approval = nil
        run { [core] _, _ in try await core.answerApproval(request: request.id, allowed: allowed, scope: scope) }
    }

    private func run(_ turn: @escaping @Sendable (String, any ChatListener) async throws -> ChatTurn) {
        problem = nil
        progress = .thinking
        let listener = Listener { [weak self] step in if self?.isWorking == true { self?.progress = step } }
        work = Task {
            defer { work = nil; progress = nil }
            var request: ApprovalRequest?
            do {
                let chat: String
                if let id { chat = id } else { chat = try await core.startChat(); id = chat }
                switch try await turn(chat, listener) {
                case .needsApproval(let waiting): if !Task.isCancelled { request = waiting }
                case .answer: Platform.announce(String(localized: "The answer is ready"))
                case .stopped: break
                }
            } catch AppError.Conflict {
                problem = Problem(title: String(localized: "Your records changed meanwhile"), message: String(localized: "Try again. You are asked again before anything sensitive is shared."))
            } catch { problem = Problem(error) }
            await load()
            // A message the core did not store returns to the field, so nothing typed is lost.
            if let asked, messages.last(where: \.fromUser)?.text != asked, draft.isEmpty { draft = asked }
            asked = nil
            approval = request
        }
    }

    private func load() async {
        guard let id else { return }
        do { messages = try await core.chatMessages(chat: id) } catch { problem = problem ?? Problem(error) }
    }

    /// Deleting a record also deletes the answers that used it.
    func refresh() async { if !isWorking { await load() } }

    func stop() {
        work?.cancel()
        guard let id else { return }
        Task { await core.stopMessage(chat: id) }
    }

    /// Ends every "For this chat" approval.
    func close() {
        work?.cancel()
        guard let id else { return }
        Task { await core.closeChat(chat: id) }
    }

    func open(_ other: String?) async {
        guard other != id || other == nil else { return }
        work?.cancel()
        if let id { await core.closeChat(chat: id) }
        await work?.value
        id = other
        approval = nil
        problem = nil
        draft = ""
        messages = []
        await load()
        if let other, isUnanswered { approval = try? await core.pendingApproval(chat: other) }
    }

    private final class Listener: ChatListener {
        private let report: @MainActor @Sendable (ChatProgress) -> Void
        init(_ report: @escaping @MainActor @Sendable (ChatProgress) -> Void) { self.report = report }
        func onProgress(progress: ChatProgress) { Task { @MainActor [report] in report(progress) } }
    }
}
