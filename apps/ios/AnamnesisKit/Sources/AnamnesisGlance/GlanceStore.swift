import Foundation

public enum GlanceReading<Value: Sendable>: Sendable {
    case ready(Value)
    /// Nobody is signed in, or the app has not written anything yet.
    case empty
    /// Too old, or from another time zone.
    case old
    /// The phone is locked, so the file cannot be opened.
    case locked
}

/// The files that the app and its widgets share, in the App Group.
///
/// - `glance.json`: full file protection, unreadable while the phone is locked.
/// - `lock.json`: times and counts only. The Lock Screen needs it while locked, so it opens after the first unlock.
/// - `actions/`: one new file for each tap. "Unless open" protection lets a locked phone add one that it cannot read back.
public struct GlanceStore: Sendable {
    private let folder: URL
    private var main: URL { folder.appending(path: "glance.json") }
    private var lock: URL { folder.appending(path: "lock.json") }
    private var actions: URL { folder.appending(path: "actions", directoryHint: .isDirectory) }

    public init(folder: URL) { self.folder = folder }

    /// Nil when the build has no App Group, for example without signing. The widgets then say "Open Anamnesis".
    public static func shared(bundle: Bundle = .main) -> GlanceStore? {
        guard let group = bundle.object(forInfoDictionaryKey: "AnamnesisAppGroup") as? String,
              let folder = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group) else { return nil }
        return GlanceStore(folder: folder.appending(path: "glance", directoryHint: .isDirectory))
    }

    private func prepare() throws {
        try FileManager.default.createDirectory(at: actions, withIntermediateDirectories: true)
        var folder = folder, values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
    }

    public func save(_ snapshot: GlanceSnapshot) throws {
        try prepare()
        try JSONEncoder().encode(snapshot).write(to: main, options: [.atomic, .completeFileProtection])
        try JSONEncoder().encode(LockSnapshot(snapshot)).write(to: lock, options: [.atomic, .completeFileProtectionUntilFirstUserAuthentication])
    }

    /// At sign-out, erase and access ended. Taps that were not written yet go too: they belong to that record.
    public func clear() throws {
        do { try FileManager.default.removeItem(at: folder) } catch CocoaError.fileNoSuchFile {}
    }

    public func read(at now: Date = .now, zone: TimeZone = .current) -> GlanceReading<GlanceSnapshot> {
        read(GlanceSnapshot.self, main) { $0.isCurrent(at: now, zone: zone) }
    }

    public func readLock(at now: Date = .now, zone: TimeZone = .current) -> GlanceReading<LockSnapshot> {
        read(LockSnapshot.self, lock) { $0.isCurrent(at: now, zone: zone) }
    }

    private func read<Value: Decodable & Sendable>(_ type: Value.Type, _ url: URL, isCurrent: (Value) -> Bool) -> GlanceReading<Value> {
        let data: Data
        do { data = try Data(contentsOf: url) } catch CocoaError.fileReadNoSuchFile { return .empty } catch { return .locked }
        guard let value = try? JSONDecoder().decode(type, from: data), isCurrent(value) else { return .old }
        return .ready(value)
    }

    // MARK: Taps

    public func add(_ action: GlanceAction) throws {
        try prepare()
        try JSONEncoder().encode(action).write(to: file(action), options: [.atomic, .completeFileProtectionUnlessOpen])
    }

    /// In the order of the taps. Throws while the phone is locked.
    public func pending() throws -> [GlanceAction] {
        let files: [URL]
        do { files = try FileManager.default.contentsOfDirectory(at: actions, includingPropertiesForKeys: nil) } catch CocoaError.fileReadNoSuchFile { return [] }
        return try files.filter { $0.pathExtension == "json" }.map { try JSONDecoder().decode(GlanceAction.self, from: Data(contentsOf: $0)) }.sorted { $0.at < $1.at }
    }

    public func remove(_ action: GlanceAction) throws {
        do { try FileManager.default.removeItem(at: file(action)) } catch CocoaError.fileNoSuchFile {}
    }

    private func file(_ action: GlanceAction) -> URL { actions.appending(path: action.id.uuidString + ".json") }
}

/// The one door for taps. The app sets `handler` when it starts; without it a tap is kept for later.
@MainActor public enum GlanceActions {
    public static var handler: (@MainActor (GlanceAction) async -> Void)?

    public static func perform(_ kind: GlanceAction.Kind) async {
        let action = GlanceAction(kind)
        if let handler { await handler(action) } else { try? GlanceStore.shared()?.add(action) }
    }
}
