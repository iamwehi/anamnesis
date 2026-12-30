import Foundation
import SwiftUI
#if canImport(WidgetKit)
import WidgetKit
#endif

/// What anyone who holds the phone may read. The app writes it; the widget never opens the record itself.
/// This module knows nothing of the Rust core or the Keychain, so a widget extension cannot reach them.
public struct EmergencyCard: Codable, Equatable, Sendable {
    public struct Line: Codable, Equatable, Sendable, Hashable {
        public var section: String
        public var text: String
        public init(section: String, text: String) { self.section = section; self.text = text }
    }
    public var name: String?
    public var lines: [Line]
    public init(name: String?, lines: [Line]) { self.name = name; self.lines = lines }

    /// Invented. For the widget gallery, which must never show real data.
    public static let sample = EmergencyCard(name: "Name", lines: [Line(section: "allergies", text: "Allergies you choose"), Line(section: "medicines", text: "Medicines you choose"), Line(section: "contacts", text: "A contact you choose")])
}

/// Whose card, and which lines. The keys name entries of the record and say nothing about them.
public struct CardChoice: Codable, Equatable, Sendable {
    public var person: String
    public var showsName: Bool
    public var lines: Set<String>
    public init(person: String, showsName: Bool, lines: Set<String>) { self.person = person; self.showsName = showsName; self.lines = lines }
}

/// Files in the App Group. The card is readable while the phone is locked: that is what it is for.
public struct CardStore: Sendable {
    private let folder: URL
    private var card: URL { folder.appending(path: "card.json") }
    private var chosen: URL { folder.appending(path: "choice.json") }

    public init(folder: URL) { self.folder = folder }
    /// Nil when the build has no App Group, for example without signing.
    public static func shared(bundle: Bundle = .main) -> CardStore? {
        guard let group = bundle.object(forInfoDictionaryKey: "AnamnesisAppGroup") as? String,
              let folder = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group) else { return nil }
        return CardStore(folder: folder.appending(path: "card", directoryHint: .isDirectory))
    }

    private func write(_ value: some Encodable, to file: URL) {
        try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var folder = folder, values = URLResourceValues()
        values.isExcludedFromBackup = true
        try? folder.setResourceValues(values)
        try? JSONEncoder().encode(value).write(to: file, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }
    private func read<T: Decodable>(_ file: URL) -> T? { (try? Data(contentsOf: file)).flatMap { try? JSONDecoder().decode(T.self, from: $0) } }

    public var choice: CardChoice? {
        get { read(chosen) }
        nonmutating set { if let newValue { write(newValue, to: chosen) } else { try? FileManager.default.removeItem(at: chosen) } }
    }
    public func load() -> EmergencyCard? { read(card) }
    public func save(_ value: EmergencyCard) {
        guard load() != value else { return }
        write(value, to: card)
        reload()
    }
    public func clear() {
        guard FileManager.default.fileExists(atPath: card.path) else { return }
        try? FileManager.default.removeItem(at: card)
        reload()
    }
    private func reload() {
        #if canImport(WidgetKit)
        WidgetCenter.shared.reloadAllTimelines()
        #endif
    }
}

public struct CardView: View {
    private let card: EmergencyCard?
    private let most: Int
    public init(_ card: EmergencyCard?, most: Int) { self.card = card; self.most = most }

    static func symbol(_ section: String) -> String {
        switch section {
        case "allergies": "allergens"
        case "medicines": "pills"
        case "diagnoses": "stethoscope"
        case "implants": "waveform.path.ecg"
        case "contacts": "phone"
        default: "drop"
        }
    }
    public static func name(_ section: String) -> Text {
        switch section {
        case "allergies": Text("Allergies")
        case "medicines": Text("Medicines")
        case "diagnoses": Text("Diagnoses")
        case "implants": Text("Implants")
        case "contacts": Text("Contacts")
        default: Text("Blood type")
        }
    }

    public var body: some View {
        if let card {
            VStack(alignment: .leading, spacing: 2) {
                if let name = card.name { Text(verbatim: name).font(.headline).lineLimit(1) }
                ForEach(card.lines.prefix(most), id: \.self) { line in
                    HStack(alignment: .firstTextBaseline, spacing: 5) {
                        Image(systemName: Self.symbol(line.section)).font(.caption2).accessibilityLabel(Self.name(line.section))
                        Text(verbatim: line.text).font(.caption).minimumScaleFactor(0.75)
                    }
                    .lineLimit(1)
                }
                // Never let a short list look complete.
                if card.lines.count > most { Text("\(card.lines.count - most) more in the app").font(.caption2).foregroundStyle(.secondary) }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
        } else {
            Label("Choose the lines in the app", systemImage: "cross.case").font(.caption).foregroundStyle(.secondary).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }
}
