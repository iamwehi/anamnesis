import Foundation

/// The answers of the core, as `hl --json` gives them too.
public struct Member: Decodable, Sendable, Hashable, Identifiable {
    public var account: String
    public var role: String
    public var me: Bool
    public var id: String { account }
}
public struct PersonInfo: Decodable, Sendable, Hashable, Identifiable {
    public var id: String
    public var name: String
    public var color: String
    public var role: String?
    public var members: [Member]
    public var pending: Bool
    public var damaged: Bool
    public var conflicts: Int

    var canWrite: Bool { !pending && role != nil && role != "viewer" }
    var canEdit: Bool { !pending && (role == "owner" || role == "editor") }
    func canAdd(_ form: EntryForm) -> Bool { canEdit || (canWrite && form.logger) }
    var isOwner: Bool { role == "owner" }
}
struct Broken: Decodable, Sendable, Hashable { var id: String; var why: String }
struct People: Decodable, Sendable { var people: [PersonInfo]; var broken: [Broken]; var account: String; var names: [String: String] }

struct Dose: Decodable, Sendable, Hashable { var amount: String; var unit: String }
struct SlotEntry: Decodable, Sendable, Hashable, Identifiable {
    var id: String
    var taken: Bool
    var dose: Dose?
    var otherMedicine: String?
    var at: String
    var local: String
}
struct Slot: Decodable, Sendable, Hashable, Identifiable {
    var id: String
    var regimen: String
    var medicine: String?
    var medicineName: String?
    var local: String
    var doses: [Dose]
    var state: String
    var entries: [SlotEntry]
    var regimenConflict: Bool
    var isOpen: Bool { state == "upcoming" || state == "not_logged" }
}
struct SlotRow: Decodable, Sendable, Hashable, Identifiable {
    var slot: Slot
    /// In words. Never "missed".
    var state: String
    var dose: String
    var authors: [String]
    var amounts: [String]
    var id: String { slot.id }
}
struct AsNeeded: Decodable, Sendable, Hashable {
    var regimen: String
    var medicine: String?
    var medicineName: String?
    var loggedToday: Int
    var maxPerDay: String?
}
struct AsNeededRow: Decodable, Sendable, Hashable, Identifiable { var dose: String; var plan: AsNeeded; var id: String { plan.regimen } }
struct PersonDay: Decodable, Sendable, Identifiable {
    var person: PersonInfo
    var slots: [SlotRow]
    var asNeeded: [AsNeededRow]
    var id: String { person.id }
}
struct DayPlan: Decodable, Sendable { var date: String; var people: [PersonDay] }
struct SlotNow: Decodable, Sendable { var slot: Slot?; var dose: String; var authors: [String]; var amounts: [String] }

struct Moment: Decodable, Sendable, Hashable {
    var instant: String; var local: String; var zone: String
    /// With the zone only if it is another one than here.
    var here: String { Clock.moment(local) + (TimeZone.current.identifier == zone ? "" : " (\(zone))") }
}
struct ShownField: Decodable, Sendable, Hashable { var name: String; var value: String }
/// An entry in words.
struct Shown: Decodable, Sendable, Hashable, Identifiable {
    struct Record: Decodable, Sendable, Hashable {
        var id: String
        var type: String
        var at: Moment
        var recorded: String
        var source: String
        var collection: String
        var corrected: Bool
        var retracted: Bool
        var setAside: Bool?
        var refs: [String]?
    }
    var record: Record
    var title: String
    var line: String
    var when: String
    var author: String
    /// More than one while corrections contradict each other.
    var fields: [[ShownField]]
    var id: String { record.id }
    var isPrivate: Bool { record.collection == "private" }
    /// With the zone only if it is another one than here.
    var whenHere: String { TimeZone.current.identifier == record.at.zone ? Clock.moment(record.at.local) : when }
    var isConflict: Bool { fields.count > 1 }
}
/// The same answer read once more, for its data with the exact names.
struct RawRecord: Decodable, Sendable {
    struct Inner: Decodable, Sendable { var data: Json; var type: String }
    var record: Inner
}
struct RecordList: Decodable, Sendable { var records: [Shown]; var more: Bool }

struct Medicines: Decodable, Sendable {
    struct Words: Decodable, Sendable, Hashable {
        var from: String
        var until: String?
        var dose: String
        var schedule: String
        var stopped: Bool
        var reason: String?
    }
    struct Plan: Decodable, Sendable, Hashable, Identifiable {
        struct Regimen: Decodable, Sendable, Hashable {
            struct Conflict: Decodable, Sendable, Hashable {}
            var id: String
            var medicine: String?
            var medicineName: String?
            var start: String
            var conflict: Conflict?
        }
        var current: Bool
        /// Which of the words counts today. Nil before the plan begins.
        var now: Int?
        var words: [Words]
        var plan: Regimen
        var id: String { plan.id }
        var today: Words? { now.flatMap { words.indices.contains($0) ? words[$0] : nil } ?? words.first }
        var next: Words? { let i = (now ?? 0) + 1; return words.indices.contains(i) ? words[i] : nil }
    }
    var medicines: [Shown]
    var plans: [Plan]
}
struct AllergyList: Decodable, Sendable { var state: String; var headline: String; var records: [Shown] }
struct Appointments: Decodable, Sendable {
    struct Item: Decodable, Sendable, Hashable, Identifiable {
        struct Record: Decodable, Sendable, Hashable { var id: String; var data: Data }
        struct Data: Decodable, Sendable, Hashable { var purpose: String?; var clinician: Clinician? }
        struct Clinician: Decodable, Sendable, Hashable { var name: String? }
        var appointment: Record
        var starts: [Moment]
        var status: String
        var id: String { appointment.id }
    }
    var appointments: [Item]
}
struct OpenItems: Decodable, Sendable { var diagnoses, implants, symptoms, recommendations: [Shown] }
struct Conflicts: Decodable, Sendable {
    struct Item: Decodable, Sendable, Identifiable { var about: String; var choices: [Shown]; var id: String { choices.map(\.id).joined() } }
    var conflicts: [Item]
}
struct History: Decodable, Sendable { var history: [Shown] }
struct CardLines: Decodable, Sendable {
    struct Line: Decodable, Sendable, Hashable, Identifiable { var section: String; var key: String; var text: String; var id: String { section + key } }
    var name: String
    var lines: [Line]
}
public struct Status: Decodable, Sendable, Equatable {
    public struct Trouble: Decodable, Sendable, Equatable, Hashable { public var person: String?; public var text: String }
    public var server: String?
    public var unsent: Int
    public var problems: [Trouble]
    public var backedUp: Bool
    public var account: String
}
struct DeviceList: Decodable, Sendable {
    struct Device: Decodable, Sendable, Hashable, Identifiable { var id: String; var kind: String; var label: String; var this: Bool }
    var devices: [Device]
}
struct Alert: Decodable, Sendable { var graceMinutes: Int; var accounts: [String] }

/// The forms, made from the type table in the core.
struct FormField: Decodable, Sendable, Hashable, Identifiable {
    struct Choice: Decodable, Sendable, Hashable { var value: String; var label: String }
    var name: String?
    var label: String?
    var kind: String
    var required: Bool?
    var choices: [Choice]?
    var types: [String]?
    var fields: [FormField]?
    /// What a list holds. In an array because a struct cannot hold itself.
    var item: [FormField]?
    var min: Int?
    var id: String { name ?? kind }
    var title: String { label ?? "" }

    private enum Key: String, CodingKey { case name, label, kind, required, choices, types, fields, item, min }
    init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: Key.self)
        name = try c.decodeIfPresent(String.self, forKey: .name)
        label = try c.decodeIfPresent(String.self, forKey: .label)
        kind = try c.decode(String.self, forKey: .kind)
        required = try c.decodeIfPresent(Bool.self, forKey: .required)
        choices = try c.decodeIfPresent([Choice].self, forKey: .choices)
        types = try c.decodeIfPresent([String].self, forKey: .types)
        fields = try c.decodeIfPresent([FormField].self, forKey: .fields)
        item = try c.decodeIfPresent(FormField.self, forKey: .item).map { [$0] }
        min = try c.decodeIfPresent(Int.self, forKey: .min)
    }
}
struct EntryForm: Decodable, Sendable, Hashable, Identifiable {
    var type: String
    var title: String
    var `private`: Bool
    /// Whether someone who may only log can add it.
    var logger: Bool
    var fields: [FormField]
    var id: String { type }
}
struct FormBook: Decodable, Sendable {
    struct Group: Decodable, Sendable, Identifiable { var title: String; var forms: [EntryForm]; var id: String { title } }
    var groups: [Group]
    var actions: [EntryForm]
    func form(_ type: String) -> EntryForm? { (groups.flatMap(\.forms) + actions).first { $0.type == type } }
}

/// What the chat answered, and the IDs of its new cards.
struct Said: Decodable, Sendable { var text: String; var cards: [String]; var notKept: String? }
/// An entry that waits for a yes.
struct ChatCard: Decodable, Sendable, Identifiable {
    var id: String
    var personName: String
    var type: String
    var title: String
    var fields: [ShownField]
    var notes: [String]
    var `private`: Bool
    var when: String?
    var state: String
}
struct ChatCards: Decodable, Sendable { var cards: [ChatCard] }
struct SavedChat: Decodable, Sendable, Identifiable {
    struct Message: Decodable, Sendable, Identifiable { var id: String; var from: String; var text: String }
    var id: String
    var began: String
    var messages: [Message]
}
struct SavedChats: Decodable, Sendable { var chats: [SavedChat] }
