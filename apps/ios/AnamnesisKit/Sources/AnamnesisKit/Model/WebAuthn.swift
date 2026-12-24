import Foundation

/// Reads WebAuthn options and writes credentials in the standard JSON form.
public enum WebAuthn {
    struct Options: Equatable {
        var challenge: Data
        var relyingParty: String
        var userID: Data?
        var userName: String?
        /// Credentials to exclude when registering, or to allow when signing in.
        var credentials: [Data]
        var userVerification: String?
        var attestation: String?
        var prfFirst: Data?
        var prfSecond: Data?
    }

    enum Failure: Error { case unreadableOptions }

    static func options(_ json: String) throws -> Options {
        guard let root = try? JSONSerialization.jsonObject(with: Data(json.utf8)) as? [String: Any] else { throw Failure.unreadableOptions }
        let key = root["publicKey"] as? [String: Any] ?? root
        let party = (key["rp"] as? [String: Any])?["id"] as? String ?? key["rpId"] as? String
        guard let challenge = (key["challenge"] as? String).flatMap(data(base64URL:)), let party else { throw Failure.unreadableOptions }
        let user = key["user"] as? [String: Any]
        let listed = (key["excludeCredentials"] ?? key["allowCredentials"]) as? [[String: Any]] ?? []
        let selection = key["authenticatorSelection"] as? [String: Any]
        let salts = ((key["extensions"] as? [String: Any])?["prf"] as? [String: Any])?["eval"] as? [String: Any]
        return Options(
            challenge: challenge, relyingParty: party,
            userID: (user?["id"] as? String).flatMap(data(base64URL:)), userName: user?["name"] as? String,
            credentials: listed.compactMap { ($0["id"] as? String).flatMap(data(base64URL:)) },
            userVerification: key["userVerification"] as? String ?? selection?["userVerification"] as? String,
            attestation: key["attestation"] as? String,
            prfFirst: (salts?["first"] as? String).flatMap(data(base64URL:)), prfSecond: (salts?["second"] as? String).flatMap(data(base64URL:)))
    }

    struct PRF: Equatable {
        /// Only a registration reports this.
        var enabled: Bool?
        var first: Data?
        var second: Data?
    }

    static func registration(id: Data, clientData: Data, attestation: Data, attachment: String, prf: PRF?) throws -> String {
        try credential(id: id, attachment: attachment, prf: prf, response: [
            "clientDataJSON": base64URL(clientData), "attestationObject": base64URL(attestation), "transports": ["internal", "hybrid"],
        ])
    }

    static func assertion(id: Data, clientData: Data, authenticatorData: Data, signature: Data, user: Data?, attachment: String, prf: PRF?) throws -> String {
        var response = ["clientDataJSON": base64URL(clientData), "authenticatorData": base64URL(authenticatorData), "signature": base64URL(signature)]
        if let user, !user.isEmpty { response["userHandle"] = base64URL(user) }
        return try credential(id: id, attachment: attachment, prf: prf, response: response)
    }

    /// True when the passkey came from another phone, through the system's code to scan.
    static func isFromAnotherDevice(_ credential: String) -> Bool {
        (try? JSONSerialization.jsonObject(with: Data(credential.utf8)) as? [String: Any])?["authenticatorAttachment"] as? String == "cross-platform"
    }

    private static func credential(id: Data, attachment: String, prf: PRF?, response: [String: Any]) throws -> String {
        var extensions: [String: Any] = [:]
        if let prf {
            var output: [String: Any] = [:]
            if let enabled = prf.enabled { output["enabled"] = enabled }
            if let first = prf.first {
                var results = ["first": base64URL(first)]
                if let second = prf.second { results["second"] = base64URL(second) }
                output["results"] = results
            }
            extensions["prf"] = output
        }
        let object: [String: Any] = [
            "id": base64URL(id), "rawId": base64URL(id), "type": "public-key", "authenticatorAttachment": attachment,
            "response": response, "clientExtensionResults": extensions,
        ]
        return String(decoding: try JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes]), as: UTF8.self)
    }

    static func base64URL(_ data: Data) -> String {
        data.base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }

    static func data(base64URL text: String) -> Data? {
        var text = text.replacingOccurrences(of: "-", with: "+").replacingOccurrences(of: "_", with: "/").replacingOccurrences(of: "=", with: "")
        text += String(repeating: "=", count: (4 - text.count % 4) % 4)
        return Data(base64Encoded: text)
    }
}
