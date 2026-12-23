import AnamnesisCore
import AuthenticationServices
import CryptoKit
import Foundation

@MainActor public protocol PasskeyPerforming: Sendable {
    /// Both take the options JSON from the core and return the credential JSON it expects back.
    func register(optionsJSON: String) async throws -> String
    func signIn(optionsJSON: String) async throws -> String
}

/// The system passkey sheet, with the PRF extension the core uses to open the account.
@MainActor public final class SystemPasskeys: PasskeyPerforming {
    private var running: Ceremony?

    public init() {}

    public func register(optionsJSON: String) async throws -> String {
        let options = try WebAuthn.options(optionsJSON)
        guard let user = options.userID, let name = options.userName else { throw WebAuthn.Failure.unreadableOptions }
        let request = ASAuthorizationPlatformPublicKeyCredentialProvider(relyingPartyIdentifier: options.relyingParty)
            .createCredentialRegistrationRequest(challenge: options.challenge, name: name, userID: user)
        request.excludedCredentials = options.credentials.map(ASAuthorizationPlatformPublicKeyCredentialDescriptor.init(credentialID:))
        if let level = options.userVerification { request.userVerificationPreference = .init(rawValue: level) }
        if let kind = options.attestation { request.attestationPreference = .init(rawValue: kind) }
        if let first = options.prfFirst {
            request.prf = .inputValues(.saltInput1(first, saltInput2: options.prfSecond))
        }
        guard let result = try await perform(request) as? ASAuthorizationPlatformPublicKeyCredentialRegistration,
              let attestation = result.rawAttestationObject else { throw WebAuthn.Failure.unreadableOptions }
        return try WebAuthn.registration(
            id: result.credentialID, clientData: result.rawClientDataJSON, attestation: attestation, attachment: Self.name(result.attachment),
            prf: result.prf.map { WebAuthn.PRF(enabled: $0.isSupported, first: $0.first.map(Self.bytes), second: $0.second.map(Self.bytes)) })
    }

    public func signIn(optionsJSON: String) async throws -> String {
        let options = try WebAuthn.options(optionsJSON)
        let request = ASAuthorizationPlatformPublicKeyCredentialProvider(relyingPartyIdentifier: options.relyingParty)
            .createCredentialAssertionRequest(challenge: options.challenge)
        request.allowedCredentials = options.credentials.map(ASAuthorizationPlatformPublicKeyCredentialDescriptor.init(credentialID:))
        if let level = options.userVerification { request.userVerificationPreference = .init(rawValue: level) }
        if let first = options.prfFirst {
            request.prf = .inputValues(.saltInput1(first, saltInput2: options.prfSecond))
        }
        guard let result = try await perform(request) as? ASAuthorizationPlatformPublicKeyCredentialAssertion else { throw WebAuthn.Failure.unreadableOptions }
        return try WebAuthn.assertion(
            id: result.credentialID, clientData: result.rawClientDataJSON, authenticatorData: result.rawAuthenticatorData, signature: result.signature,
            user: result.userID, attachment: Self.name(result.attachment),
            prf: result.prf.map { WebAuthn.PRF(enabled: nil, first: Self.bytes($0.first), second: $0.second.map(Self.bytes)) })
    }

    private static func bytes(_ key: SymmetricKey) -> Data { key.withUnsafeBytes { Data($0) } }
    private static func name(_ attachment: ASAuthorizationPublicKeyCredentialAttachment) -> String {
        attachment == .crossPlatform ? "cross-platform" : "platform"
    }

    private func perform(_ request: ASAuthorizationRequest) async throws -> any ASAuthorizationCredential {
        guard running == nil else { throw CancellationError() }
        let ceremony = Ceremony()
        running = ceremony
        defer { running = nil }
        do {
            return try await ceremony.run(request)
        } catch let error as ASAuthorizationError {
            switch error.code {
            case .canceled: throw CancellationError()
            case .matchedExcludedCredential:
                throw Problem(title: String(localized: "You already have a passkey"), message: String(localized: "Your phone or password manager already keeps a passkey for this account. Sign in with it, or choose another place for a new one."))
            default:
                throw Problem(title: String(localized: "The passkey did not work"), message: String(localized: "Check that this server is set up for the app and that a screen lock is turned on, then try again."))
            }
        }
    }

    private final class Ceremony: NSObject, ASAuthorizationControllerDelegate, ASAuthorizationControllerPresentationContextProviding {
        private var continuation: CheckedContinuation<any ASAuthorizationCredential, any Error>?
        private var controller: ASAuthorizationController?

        func run(_ request: ASAuthorizationRequest) async throws -> any ASAuthorizationCredential {
            try await withCheckedThrowingContinuation { continuation in
                self.continuation = continuation
                let controller = ASAuthorizationController(authorizationRequests: [request])
                controller.delegate = self
                controller.presentationContextProvider = self
                self.controller = controller
                controller.performRequests()
            }
        }

        func presentationAnchor(for controller: ASAuthorizationController) -> ASPresentationAnchor { Platform.keyWindow }

        func authorizationController(controller: ASAuthorizationController, didCompleteWithAuthorization authorization: ASAuthorization) {
            continuation?.resume(returning: authorization.credential)
            continuation = nil
        }

        func authorizationController(controller: ASAuthorizationController, didCompleteWithError error: any Error) {
            continuation?.resume(throwing: error)
            continuation = nil
        }
    }
}
