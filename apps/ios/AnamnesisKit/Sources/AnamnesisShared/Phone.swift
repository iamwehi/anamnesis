import AnamnesisCore
import Foundation
import Security

/// The key of this phone: one item of 64 bytes, never synced and never in a backup. It is readable after the first unlock,
/// so that the notification extension can find out what a reminder is about while the phone is locked.
public final class KeychainKeeper: SecretKeeper {
    private let service: String
    private let group: String?

    public init(service: String = "health.vault", group: String? = nil) {
        self.service = service
        self.group = group
    }

    func query() -> [CFString: Any] {
        var query: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecAttrAccount: "device",
            kSecAttrSynchronizable: false,
            kSecUseDataProtectionKeychain: true,
        ]
        if let group { query[kSecAttrAccessGroup] = group }
        return query
    }
    func attributes(_ secret: Data) -> [CFString: Any] {
        [kSecValueData: secret, kSecAttrAccessible: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly]
    }

    /// Nil only when the item is not there. Anything else, such as a locked phone, is a failure that may pass:
    /// taking it for "no key" would make a healthy record look lost.
    static func value(_ status: OSStatus, _ result: CFTypeRef?) throws -> Data? {
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = result as? Data else { throw KeeperError.Unavailable }
        return data
    }

    public func load() throws -> Data? {
        var query = query()
        query[kSecReturnData] = true
        query[kSecMatchLimit] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        return try Self.value(status, result)
    }
    /// Fails if there is one already.
    public func save(secret: Data) throws {
        let status = SecItemAdd(query().merging(attributes(secret)) { _, new in new } as CFDictionary, nil)
        guard status == errSecSuccess else { throw KeeperError.Unavailable }
    }
    public func delete() throws {
        let status = SecItemDelete(query() as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw KeeperError.Unavailable }
    }
}

/// Where the record of this phone is. The app and its notification extension open the same one.
public struct Phone: Sendable {
    public let folder: URL
    public let server: URL
    public let keeper: any SecretKeeper

    public init(folder: URL, server: URL, keeper: any SecretKeeper) {
        self.folder = folder
        self.server = server
        self.keeper = keeper
    }

    /// From Info.plist: the server, the App Group and the Keychain group.
    public static func shared(bundle: Bundle = .main, server other: URL? = nil) -> Phone? {
        func text(_ key: String) -> String? { bundle.object(forInfoDictionaryKey: key) as? String }
        guard let server = other ?? text("AnamnesisServerURL").flatMap(URL.init(string:)), let group = text("AnamnesisAppGroup") else { return nil }
        // Without signing there is no group. Then only the app itself can open the record.
        let shared = FileManager.default.containerURL(forSecurityApplicationGroupIdentifier: group)
        let base = shared ?? URL.applicationSupportDirectory
        let prefix = text("AnamnesisKeychainPrefix") ?? ""
        return Phone(folder: base.appending(path: "Health", directoryHint: .isDirectory), server: server,
                     keeper: KeychainKeeper(group: shared == nil || prefix.isEmpty ? nil : prefix + group))
    }

    /// Left out of backups: its key never leaves this phone, so a copy could not be opened.
    private func prepare() throws {
        var folder = folder
        var attributes: [FileAttributeKey: Any] = [:]
        #if os(iOS)
        attributes[.protectionKey] = FileProtectionType.completeUntilFirstUserAuthentication
        #endif
        if try !Self.exists(folder) {
            // Keychain items outlive an app that was deleted. Without its database an old key is useless.
            try keeper.delete()
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true, attributes: attributes)
        }
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
    }

    /// `fileExists` also says no when it cannot look. The key is removed on this answer, so only "no such file" counts.
    static func exists(_ url: URL) throws -> Bool {
        do { return try url.checkResourceIsReachable() } catch let error as CocoaError where error.code == .fileReadNoSuchFile || error.code == .fileNoSuchFile { return false }
    }

    /// For the app. The extension must never make a folder or remove a key.
    public func place() throws -> Place {
        try prepare()
        return try existing()
    }
    public func existing() throws -> Place {
        try Place(directory: folder.path(percentEncoded: false), server: address, zone: TimeZone.current.identifier, keeper: keeper)
    }
    public var address: String {
        let text = server.absoluteString
        return text.hasSuffix("/") ? String(text.dropLast()) : text
    }

    /// Whether reminders name the medicines. Kept here too, because the extension cannot read the settings of the app.
    public var namesMedicines: Bool {
        get { FileManager.default.fileExists(atPath: folder.appending(path: "names").path(percentEncoded: false)) }
        nonmutating set {
            let file = folder.appending(path: "names")
            if newValue { try? Data().write(to: file) } else { try? FileManager.default.removeItem(at: file) }
        }
    }

    /// Removes everything from this phone. What was not sent is lost.
    public func erase() throws {
        if try Self.exists(folder) { try FileManager.default.removeItem(at: folder) }
        try keeper.delete()
    }
}

/// Calls into the core block, so they run here and never on the main thread.
public enum Work {
    private static let queue = DispatchQueue(label: "health.work", qos: .userInitiated, attributes: .concurrent)
    public static func run<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
        try await withCheckedThrowingContinuation { done in queue.async { done.resume(with: Result(catching: work)) } }
    }
}
