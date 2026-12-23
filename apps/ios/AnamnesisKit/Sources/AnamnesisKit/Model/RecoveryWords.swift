import Foundation

/// The recovery words, and the check that they were written down.
struct RecoveryWords: Equatable {
    let words: [String]
    /// Zero-based places to ask about, in order.
    let asked: [Int]

    init(_ text: String, asking count: Int = 3) {
        var generator = SystemRandomNumberGenerator()
        self.init(text, asking: count, using: &generator)
    }

    init(_ text: String, asking count: Int, using generator: inout some RandomNumberGenerator) {
        words = Self.split(text)
        asked = words.indices.shuffled(using: &generator).prefix(count).sorted()
    }

    func matches(_ answers: [Int: String]) -> Bool {
        !asked.isEmpty && asked.allSatisfy { Self.split(answers[$0] ?? "") == [words[$0].lowercased()] }
    }

    static func split(_ text: String) -> [String] { text.lowercased().split(whereSeparator: \.isWhitespace).map(String.init) }
    static func normalise(_ text: String) -> String { split(text).joined(separator: " ") }
}
