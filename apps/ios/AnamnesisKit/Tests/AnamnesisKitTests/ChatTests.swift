import AnamnesisCore
import AnamnesisDemo
import Foundation
import Testing
@testable import AnamnesisKit

@MainActor struct ChatTests {
    private let core = DemoCore()
    private let conditions = "Which conditions are in my record?"

    private func session() throws -> ChatSession { ChatSession(core: try #require(core.chat)) }

    private func ask(_ session: ChatSession, _ text: String) async throws {
        session.draft = text
        session.send()
        try await settle(session)
    }

    private func settle(_ session: ChatSession) async throws {
        for _ in 0..<500 where session.isWorking { try await Task.sleep(for: .milliseconds(10)) }
        try #require(!session.isWorking)
    }

    private func answer(_ session: ChatSession, _ titles: [String], _ scope: ApprovalScope) async throws -> ChatMessage {
        let request = try #require(session.approval)
        session.answer(request, allowed: request.items.filter { titles.contains($0.title) }.map(\.versionId), scope: scope)
        try await settle(session)
        return try #require(session.messages.last)
    }

    @Test func lookingAroundLeavesNoEmptyChat() async throws {
        let session = try session()
        #expect(session.id == nil)
        #expect(!session.canSend)
        session.draft = "  \n"
        session.send()
        #expect(!session.isWorking)
        #expect(try await session.core.chats().isEmpty)
    }

    @Test func aGeneralQuestionNeedsNoApproval() async throws {
        let session = try session()
        try await ask(session, "What am I taking now?")
        #expect(session.approval == nil)
        #expect(session.messages.map(\.fromUser) == [true, false])
        let last = try #require(session.messages.last)
        #expect(!last.usedSensitive && last.complete && !last.withheld)
        for id in last.cites { #expect(try await core.get(id: id) != nil) }
        #expect(!last.cites.isEmpty)
    }

    @Test func nothingSensitiveIsNamedBeforeTheChoice() async throws {
        let session = try session()
        try await ask(session, conditions)
        #expect(session.approval?.items.map(\.title) == ["Condition Y", "Condition Z"])
        #expect(session.messages.map(\.text) == [conditions], "only the question")
        #expect(!session.canSend && !session.isUnanswered)
        #expect(try await session.core.pendingApproval(chat: try #require(session.id)) == session.approval)
    }

    @Test func justThisAnswerAsksAgain() async throws {
        let session = try session()
        try await ask(session, conditions)
        let message = try await answer(session, ["Condition Y", "Condition Z"], .thisAnswer)
        #expect(message.text.contains("Condition Y") && message.text.contains("Condition Z"))
        #expect(message.usedSensitive && !message.withheld)
        try await ask(session, conditions)
        #expect(session.approval != nil)
    }

    @Test func forThisChatEndsWhenTheChatCloses() async throws {
        let session = try session()
        try await ask(session, conditions)
        _ = try await answer(session, ["Condition Y", "Condition Z"], .thisChat)
        try await ask(session, conditions)
        #expect(session.approval == nil)
        let id = try #require(session.id)
        await session.open(nil)
        #expect(session.messages.isEmpty)
        try await ask(session, conditions)
        #expect(session.approval != nil, "another chat has no approval")
        await session.core.closeChat(chat: id)
        await session.open(id)
        #expect(session.messages.count == 4)
        try await ask(session, conditions)
        #expect(session.approval != nil, "an opened chat starts closed again")
    }

    @Test func anUntickedRecordStaysPrivate() async throws {
        let session = try session()
        try await ask(session, conditions)
        let message = try await answer(session, ["Condition Y"], .thisChat)
        #expect(message.text.contains("Condition Y") && !message.text.contains("Condition Z"))
        #expect(message.withheld)
        try await ask(session, conditions)
        #expect(session.approval?.items.map(\.title) == ["Condition Z"])
    }

    /// The note under the answer says that something was kept private. The answer itself does not know.
    @Test func dontShareSendsNothingSensitive() async throws {
        let session = try session()
        try await ask(session, conditions)
        let message = try await answer(session, [], .thisAnswer)
        #expect(message.text.contains("Condition X"))
        #expect(!message.text.contains("Condition Y") && !message.text.contains("Condition Z"))
        #expect(!message.text.localizedCaseInsensitiveContains("not available") && !message.text.localizedCaseInsensitiveContains("private"))
        #expect(message.withheld && !message.usedSensitive)
    }

    @Test func anApprovalIsForOneVersion() async throws {
        let session = try session()
        try await ask(session, conditions)
        _ = try await answer(session, ["Condition Y", "Condition Z"], .thisChat)
        let record = try #require(try await core.list(kind: .condition).first { $0.title == "Condition Z" })
        _ = try await core.update(id: record.id, baseVersionId: record.envelope.versionId, draft: Draft(record.body, collection: record.envelope.collection))
        try await ask(session, conditions)
        #expect(session.approval?.items.map(\.title) == ["Condition Z"])
    }

    @Test func anOldApprovalSheetDoesNothing() async throws {
        let session = try session()
        try await ask(session, conditions)
        let request = try #require(session.approval)
        _ = try await answer(session, [], .thisAnswer)
        session.answer(request, allowed: request.items.map(\.versionId), scope: .thisChat)
        #expect(!session.isWorking)
        #expect(session.messages.count == 2)
    }

    @Test func aStoppedQuestionCanBeTriedAgain() async throws {
        let session = try session()
        try await ask(session, "What is my blood type?")
        session.draft = "What am I taking now?"
        session.send()
        try await Task.sleep(for: .milliseconds(100))
        session.stop()
        try await settle(session)
        #expect(session.isUnanswered && session.problem == nil && session.asked == nil)
        #expect(session.messages.map(\.fromUser) == [true, false, true])
        session.retry()
        try await settle(session)
        #expect(session.messages.map(\.fromUser) == [true, false, true, false])
        #expect(!session.isUnanswered)
    }

    @Test func wordsOfAnEmergencyGetAFixedSentence() {
        #expect(emergencyNote(message: "I have chest pain") != nil)
        #expect(emergencyNote(message: conditions) == nil)
    }

    @Test func anItemSaysNoMoreThanIsKnown() {
        func details(_ date: String?, earlier: Bool = false) -> String { ApprovalItem(record: "r", versionId: "v", title: "T", kind: .condition, date: date, earlier: earlier).details }
        #expect(details(nil) == "Condition")
        #expect(details("2025") == "Condition · 2025")
        #expect(details("2025-02") == "Condition · February 2025")
        #expect(details(nil, earlier: true) == "Condition · Earlier version")
    }

    @Test func chatsAreNamedAndDeleted() async throws {
        let session = try session()
        try await ask(session, "What is my blood type?")
        let id = try #require(session.id)
        try await session.core.renameChat(chat: id, name: "Blood")
        #expect(try await session.core.chats().map(\.name) == ["Blood"])
        try await session.core.deleteChat(chat: id)
        #expect(try await session.core.chats().isEmpty)
        #expect(try await session.core.chatMessages(chat: id).isEmpty)
    }

    @Test func offlineTheQuestionIsKeptAndCanBeTriedAgain() async throws {
        let offline = DemoCore(failures: .init(isOffline: true))
        let session = ChatSession(core: try #require(offline.chat))
        try await ask(session, conditions)
        let problem = try #require(session.problem)
        // It stays while the records on the page are loaded again.
        await session.refresh()
        await session.refresh()
        #expect(session.problem == problem && session.isUnanswered)
        #expect(session.isUnanswered && session.asked == nil)
    }

    @Test func theAIIsOffUntilAllowed() throws {
        let defaults = try #require(UserDefaults(suiteName: "chat-tests-\(UUID().uuidString)")), server = try #require(URL(string: "https://example.org"))
        #expect(AppSettings(defaults: defaults, server: server).aiChoice == nil)
        AppSettings(defaults: defaults, server: server).aiChoice = false
        #expect(AppSettings(defaults: defaults, server: server).aiChoice == false)
    }
}
