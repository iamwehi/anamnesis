import Foundation

/// The data of an entry whose shape only its form knows.
public enum Json: Codable, Equatable, Sendable {
    case null, bool(Bool), number(Double), text(String), list([Json]), object([String: Json])

    public init(from decoder: any Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { self = .null }
        else if let v = try? c.decode(Bool.self) { self = .bool(v) }
        else if let v = try? c.decode(Double.self) { self = .number(v) }
        else if let v = try? c.decode(String.self) { self = .text(v) }
        else if let v = try? c.decode([Json].self) { self = .list(v) }
        else { self = .object(try c.decode([String: Json].self)) }
    }
    public func encode(to encoder: any Encoder) throws {
        var c = encoder.singleValueContainer()
        switch self {
        case .null: try c.encodeNil()
        case .bool(let v): try c.encode(v)
        // Decimals are text in the record, so every number is whole.
        case .number(let v): if let whole = Int64(exactly: v) { try c.encode(whole) } else { try c.encode(v) }
        case .text(let v): try c.encode(v)
        case .list(let v): try c.encode(v)
        case .object(let v): try c.encode(v)
        }
    }

    var string: String? { if case .text(let v) = self { v } else { nil } }
    var items: [Json]? { if case .list(let v) = self { v } else { nil } }
    var fields: [String: Json]? { if case .object(let v) = self { v } else { nil } }
    var int: Int? { if case .number(let v) = self { Int(exactly: v) } else { nil } }
    subscript(_ name: String) -> Json? {
        get { fields?[name] }
        set {
            var all = fields ?? [:]
            all[name] = newValue
            self = .object(all)
        }
    }
    var encoded: String {
        let encoder = JSONEncoder()
        encoder.outputFormatting = [.sortedKeys]
        return (try? encoder.encode(self)).map { String(decoding: $0, as: UTF8.self) } ?? "null"
    }
}

enum Read {
    static func json<T: Decodable>(_ text: String, as type: T.Type = T.self) throws -> T {
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return try decoder.decode(T.self, from: Data(text.utf8))
    }
    /// Without changing the names of fields: for what goes back into the record.
    static func exact<T: Decodable>(_ text: String, as type: T.Type = T.self) throws -> T {
        try JSONDecoder().decode(T.self, from: Data(text.utf8))
    }
}
