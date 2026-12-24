import Foundation

public enum GlanceReading: Equatable, Sendable {
    case ready(GlanceSnapshot)
    /// Nobody is signed in, or the app has not written anything yet.
    case empty
    /// Too old, or from another time zone.
    case old
    /// The phone is locked, so the file cannot be opened.
    case locked
}

/// The one file that the app and its widget share, in the App Group. It has full file protection: unreadable while the phone is locked.
public struct GlanceStore: Sendable {
    private let folder: URL
    private var file: URL { folder.appending(path: "glance.json") }

    public init(folder: URL) { self.folder = folder }

    /// Nil when the build has no App Group, for example without signing.
    public static func shared(bundle: Bundle = .main) -> GlanceStore? {
        guard let group = bundle.object(forInfoDictionaryKey: "AnamnesisAppGroup") as? String,
              let folder = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group) else { return nil }
        return GlanceStore(folder: folder.appending(path: "glance", directoryHint: .isDirectory))
    }

    public func save(_ snapshot: GlanceSnapshot) throws {
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        var folder = folder, values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
        try JSONEncoder().encode(snapshot).write(to: file, options: [.atomic, .completeFileProtection])
    }

    /// At sign-out, erase and access ended.
    public func clear() throws {
        do { try FileManager.default.removeItem(at: folder) } catch CocoaError.fileNoSuchFile {}
    }

    public func read(at now: Date = .now, zone: TimeZone = .current) -> GlanceReading {
        let data: Data
        do { data = try Data(contentsOf: file) } catch CocoaError.fileReadNoSuchFile { return .empty } catch { return .locked }
        guard let value = try? JSONDecoder().decode(GlanceSnapshot.self, from: data), value.isCurrent(at: now, zone: zone) else { return .old }
        return .ready(value)
    }
}

/// What a button on the widget opens.
public enum GlanceDoor: String, Sendable { case scan, ask, feel }

/// The app sets `handler` when it starts.
@MainActor public enum GlanceDoors {
    public static var handler: (@MainActor (GlanceDoor) -> Void)?
}
