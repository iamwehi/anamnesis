import AnamnesisCore
import Foundation
import Security

/// The core's keys, in the Keychain. Readable only while the device is unlocked, never synced and never in a backup.
public final class KeychainStore: SecureStore {
    private let service: String

    public init(service: String = "anamnesis.core") { self.service = service }

    static func query(service: String, name: String?) -> [CFString: Any] {
        var query: [CFString: Any] = [
            kSecClass: kSecClassGenericPassword,
            kSecAttrService: service,
            kSecAttrSynchronizable: false,
            kSecUseDataProtectionKeychain: true,
        ]
        if let name { query[kSecAttrAccount] = name }
        return query
    }

    static func attributes(_ value: Data) -> [CFString: Any] {
        [kSecValueData: value, kSecAttrAccessible: kSecAttrAccessibleWhenUnlockedThisDeviceOnly]
    }

    /// Nil only when the item is not there. Anything else, such as a locked device, is a failure that may pass:
    /// taking it for "no key" would make a healthy record look lost.
    static func value(_ status: OSStatus, _ result: CFTypeRef?) throws -> Data? {
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = result as? Data else { throw SecureStoreError.Failed }
        return data
    }

    public func get(name: String) throws -> Data? {
        var query = Self.query(service: service, name: name)
        query[kSecReturnData] = true
        query[kSecMatchLimit] = kSecMatchLimitOne
        var result: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &result)
        return try Self.value(status, result)
    }

    public func set(name: String, value: Data) throws {
        let query = Self.query(service: service, name: name)
        let attributes = Self.attributes(value)
        var status = SecItemUpdate(query as CFDictionary, attributes as CFDictionary)
        if status == errSecItemNotFound { status = SecItemAdd(query.merging(attributes) { _, new in new } as CFDictionary, nil) }
        guard status == errSecSuccess else { throw SecureStoreError.Failed }
    }

    public func remove(name: String) throws { try delete(name) }

    /// Keychain items outlive an uninstalled app. Without its database an old key is useless, so start clean.
    func removeAll() throws { try delete(nil) }

    private func delete(_ name: String?) throws {
        let status = SecItemDelete(Self.query(service: service, name: name) as CFDictionary)
        guard status == errSecSuccess || status == errSecItemNotFound else { throw SecureStoreError.Failed }
    }
}

/// Where the encrypted database lives. During a move the core keeps the second account in `second` inside this folder, and
/// its keys under names that begin with "second.". Files there get the same protection and stay out of backups too. The keys
/// are cleaned up only when the whole folder is missing, so never while a move is under way.
enum DataDirectory {
    /// Creates the folder if needed. It is left out of backups: its key never leaves this device, so a copy could not be opened.
    static func prepare(_ keychain: KeychainStore) throws -> URL {
        var folder = URL.applicationSupportDirectory.appending(path: "Records", directoryHint: .isDirectory)
        let files = FileManager.default
        if try !exists(folder) {
            try keychain.removeAll()
            var attributes: [FileAttributeKey: Any] = [:]
            #if os(iOS)
            attributes[.protectionKey] = FileProtectionType.complete
            #endif
            try files.createDirectory(at: folder, withIntermediateDirectories: true, attributes: attributes)
        }
        var values = URLResourceValues()
        values.isExcludedFromBackup = true
        try folder.setResourceValues(values)
        return folder
    }

    /// `fileExists` also says no when it cannot look. The keys are removed on this answer, so only "no such file" counts.
    static func exists(_ url: URL) throws -> Bool {
        do { return try url.checkResourceIsReachable() } catch let error as CocoaError where error.code == .fileReadNoSuchFile || error.code == .fileNoSuchFile { return false }
    }
}
