#if DEBUG
import CryptoKit
import Foundation

/// A passkey in software, for tests of the real app against a server on this Mac: system passkeys need a public domain.
/// Only in Debug builds. `scripts/check-release.sh` proves that a Release build does not contain it.
@MainActor public final class DebugPasskeys: PasskeyPerforming {
    /// When this passkey gives its PRF output, like the password managers in the field.
    public enum Kind: String, Sendable { case atCreation = "at-creation", atSignIn = "at-sign-in", never }
    /// `check-release.sh` looks for this text.
    static let marker = "anamnesis-debug-passkey"

    private let origin: String
    private let kind: Kind
    private let key: P256.Signing.PrivateKey
    private let id: Data
    private let secret: SymmetricKey
    private let userFile: URL

    /// The same seed gives the same passkey, as if it had been synced to another phone.
    init(seed: String, user: String? = nil, kind: Kind, server: URL, folder: URL) throws {
        func derive(_ use: String) -> Data { Data(SHA256.hash(data: Data("\(Self.marker)/\(use)/\(seed)".utf8))) }
        origin = server.absoluteString
        self.kind = kind
        key = try P256.Signing.PrivateKey(rawRepresentation: derive("key"))
        id = derive("id")
        secret = SymmetricKey(data: derive("prf"))
        userFile = folder.appending(path: "debug-passkey-user")
        if let user = user.flatMap(WebAuthn.data(base64URL:)) { try user.write(to: userFile) }
    }

    /// From the launch arguments `-debug-passkey SEED`, `-debug-passkey-user HANDLE` and `-debug-passkey-kind KIND`.
    public static func fromArguments(server: URL) -> DebugPasskeys? {
        let defaults = UserDefaults.standard
        guard let seed = defaults.string(forKey: "debug-passkey") else { return nil }
        let kind = defaults.string(forKey: "debug-passkey-kind").flatMap(Kind.init(rawValue:)) ?? .atCreation
        return try? DebugPasskeys(seed: seed, user: defaults.string(forKey: "debug-passkey-user"), kind: kind, server: server, folder: .temporaryDirectory)
    }

    public func register(optionsJSON: String) async throws -> String {
        let options = try WebAuthn.options(optionsJSON)
        guard let user = options.userID else { throw WebAuthn.Failure.unreadableOptions }
        try user.write(to: userFile)
        let point = key.publicKey.x963Representation
        // COSE key: {1: 2, 3: -7, -1: 1, -2: x, -3: y}
        var cose = Data([0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32])
        cose += point[1..<33]
        cose += [0x22, 0x58, 32]
        cose += point[33...]
        var data = authenticatorData(options, flags: 0x45)
        for part in [Data(count: 16), Self.length(id), id, cose] { data += part }
        // {"fmt": "none", "attStmt": {}, "authData": …}
        var attestation = Data([0xa3, 0x63]) + Data("fmt".utf8)
        attestation += Data([0x64]) + Data("none".utf8)
        attestation += Data([0x67]) + Data("attStmt".utf8)
        attestation += Data([0xa0, 0x68]) + Data("authData".utf8)
        attestation += Data([0x59]) + Self.length(data)
        attestation += data
        let prf = kind == .never ? WebAuthn.PRF(enabled: false) : WebAuthn.PRF(enabled: true, first: kind == .atCreation ? output(options) : nil)
        return try WebAuthn.registration(id: id, clientData: clientData("webauthn.create", options), attestation: attestation, attachment: "platform", prf: prf)
    }

    public func signIn(optionsJSON: String) async throws -> String {
        let options = try WebAuthn.options(optionsJSON)
        let client = try clientData("webauthn.get", options), data = authenticatorData(options, flags: 0x05)
        let signature = try key.signature(for: data + Data(SHA256.hash(data: client)))
        return try WebAuthn.assertion(
            id: id, clientData: client, authenticatorData: data, signature: signature.derRepresentation, user: try? Data(contentsOf: userFile), attachment: "platform",
            prf: kind == .never ? nil : output(options).map { WebAuthn.PRF(first: $0) })
    }

    private func output(_ options: WebAuthn.Options) -> Data? {
        options.prfFirst.map { salt in
            Data(HMAC<SHA256>.authenticationCode(for: Data(SHA256.hash(data: Data("WebAuthn PRF\0".utf8) + salt)), using: secret))
        }
    }
    private func authenticatorData(_ options: WebAuthn.Options, flags: UInt8) -> Data {
        Data(SHA256.hash(data: Data(options.relyingParty.utf8))) + Data([flags, 0, 0, 0, 0])
    }
    private func clientData(_ type: String, _ options: WebAuthn.Options) throws -> Data {
        try JSONSerialization.data(withJSONObject: ["type": type, "challenge": WebAuthn.base64URL(options.challenge), "origin": origin, "crossOrigin": false], options: [.sortedKeys, .withoutEscapingSlashes])
    }
    private static func length(_ data: Data) -> Data { Data([UInt8(data.count >> 8), UInt8(data.count & 0xff)]) }
}
#endif
