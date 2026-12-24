import AnamnesisCore
import Foundation

/// The chat of docs/chat.md. Apart from the core, because the app offers it only when there is one.
public protocol ChatCore: Sendable {
    /// Set in the demo only: says that the answers are not from an AI.
    var notice: String? { get }
    /// Shown in an empty chat.
    var suggestions: [String] { get }
    func chats() async throws -> [ChatInfo]
    func startChat() async throws -> String
    func renameChat(chat: String, name: String) async throws
    func chatMessages(chat: String) async throws -> [ChatMessage]
    func deleteChat(chat: String) async throws
    func deleteAllChats() async throws
    /// Stores the message before anything is sent.
    func sendMessage(chat: String, text: String, listener: any ChatListener) async throws -> ChatTurn
    /// Answers the last message when it has no answer.
    func retryMessage(chat: String, listener: any ChatListener) async throws -> ChatTurn
    /// `allowed` holds version ids. Empty means "Don't share".
    func answerApproval(request: String, allowed: [String], scope: ApprovalScope) async throws -> ChatTurn
    func pendingApproval(chat: String) async throws -> ApprovalRequest?
    func stopMessage(chat: String) async
    /// Also ends every approval of the chat.
    func closeChat(chat: String) async
}

public extension HealthCore {
    /// Nil for a core without a chat. The app then does not offer one.
    var chat: (any ChatCore)? { nil }
}

extension ChatInfo: Identifiable {}
extension ChatMessage: Identifiable {}
extension ApprovalRequest: Identifiable {}
/// One record can be there twice: as it is now, and as an earlier version.
extension ApprovalItem: Identifiable { public var id: String { versionId } }

extension ApprovalItem {
    /// What this device knows about it: the kind, the date as exactly as it is known, and if it is an old version.
    var details: String {
        let day = date.map { date in
            let precision: Precision = switch date.count { case 4: .year; case 7: .month; default: .day }
            return FuzzyDate(start: date, end: nil, precision: precision, timeZone: nil).text
        }
        return [kind.name, day, earlier ? String(localized: "Earlier version") : nil].compactMap(\.self).joined(separator: " · ")
    }
}
