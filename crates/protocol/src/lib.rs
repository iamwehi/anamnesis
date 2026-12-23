//! JSON wire types. Binary values are base64url without padding (`B64`). See docs/contracts.md for routes.
use serde::{Deserialize, Serialize};
pub type Id = String;
pub type B64 = String;
macro_rules! wire { ($($(#[$m:meta])* $n:ident { $($(#[$fm:meta])* $f:ident : $t:ty),* $(,)? })*) => {$(
    $(#[$m])* #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] pub struct $n { $($(#[$fm])* pub $f: $t),* }
)*}}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrincipalKind { Device, Agent, Recovery }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access { Read, ReadAndPropose, Full }
/// Frozen: by the recovery key, until it lifts the freeze or replaces the keys. Closing: deleted, but not erased yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountPhase { Active, Frozen, Closing }
wire! {
    Grant { collection: String, access: Access }
    /// Signed by the account signing key, so the server cannot invent a device or widen a grant.
    PrincipalCert { account: Id, principal: Id, kind: PrincipalKind, name: String, sign_public: B64, kem_public: B64, grants: Vec<Grant>, issued_at: i64, expires_at: Option<i64> }
    /// `cert` is the exact signed JSON text.
    SignedCert { cert: String, signature: B64 }
    /// Versions by this principal after `log_seq` are refused.
    Revocation { account: Id, principal: Id, revoked_at: i64, log_seq: u64, log_hash: B64 }
    SignedRevocation { revocation: String, signature: B64 }
    /// The current account state, signed by the account signing key. `epoch` starts at 1 and goes up by one with every
    /// account update. Hashes are base64url SHA-256 of the exact `cert` or `revocation` text,
    /// sorted by their base64url text, without duplicates.
    Manifest {
        account: Id, epoch: u64, certs: Vec<B64>, revocations: Vec<B64>,
        /// Key ids (`CollectionKey::key_id`) of each collection, oldest first: position 0 is key version 1, the last is current.
        /// Only ever appended to.
        keys: std::collections::BTreeMap<String, Vec<B64>>,
        /// SHA-256 of the previous epoch's exact manifest text. None only for epoch 1.
        previous: Option<B64>,
        /// Log head known to the signer: a floor, not the latest. Sequence 0 has the all-zero hash.
        log_seq: u64, log_hash: B64, issued_at: i64,
    }
    /// `manifest` is the exact signed JSON text.
    SignedManifest { manifest: String, signature: B64 }
    /// A key sealed (HPKE) to one principal. `purpose` is "account" or "collection:<name>:<key_version>".
    WrappedKey { principal: Id, purpose: String, sealed: B64 }
    /// Account key encrypted under a passkey PRF output.
    PrfWrap { credential_id: B64, sealed: B64 }

    /// One encrypted record version. `signature` covers `signing_bytes()` in the crypto crate.
    SealedVersion { account: Id, collection: String, record: Id, version: u32, version_id: Id, previous: Option<Id>, key_version: u32, author: Id, ciphertext: B64, signature: B64 }
    /// What is left of a `SealedVersion` after its record was permanently deleted: everything but the ciphertext, so
    /// the author's signature and the log digest can still be checked. `ciphertext_sha256` is over the raw bytes.
    PurgedVersion { account: Id, collection: String, record: Id, version: u32, version_id: Id, previous: Option<Id>, key_version: u32, author: Id, ciphertext_sha256: B64, signature: B64 }
    /// hash = SHA-256(previous hash || SHA-256(signing bytes || signature)); the first previous hash is 32 zero bytes.
    LogEntry { seq: u64, hash: B64, uploaded_at: i64, #[serde(flatten)] item: LogItem }
    PushRequest { versions: Vec<SealedVersion> }
    PushResult { version_id: Id, outcome: PushOutcome }
    PushResponse { results: Vec<PushResult> }
    PullResponse { entries: Vec<LogEntry>, has_more: bool }
    /// Device-signed permanent deletion.
    Tombstone { account: Id, collection: String, record: Id, author: Id, signature: B64 }

    Challenge { challenge_id: Id, challenge: B64 }
    KeyLogin { challenge_id: Id, principal: Id, signature: B64 }
    Session { token: String, account: Id, principal: Option<Id>, expires_at: i64 }
    PasskeyStart { ceremony: Id, options: serde_json::Value }
    PasskeyFinish { ceremony: Id, credential: serde_json::Value }
    /// Sent once, right after the passkey is registered.
    AccountSetup { account_sign_public: B64, certs: Vec<SignedCert>, wrapped_keys: Vec<WrappedKey>, prf_wraps: Vec<PrfWrap>, manifest: SignedManifest }
    AccountState { account: Id, account_sign_public: B64, certs: Vec<SignedCert>, revocations: Vec<SignedRevocation>, wrapped_keys: Vec<WrappedKey>, prf_wraps: Vec<PrfWrap>, manifest: SignedManifest }
    /// Add or revoke principals and rotate keys, atomically.
    AccountUpdate { certs: Vec<SignedCert>, revocations: Vec<SignedRevocation>, wrapped_keys: Vec<WrappedKey>, prf_wraps: Vec<PrfWrap>, manifest: SignedManifest }

    /// A new account key and recovery key, for a frozen account. See docs/round-3.md. All but `authorization` is signed
    /// by the new account key.
    KeyReplacement {
        account_sign_public: B64, certs: Vec<SignedCert>, revocations: Vec<SignedRevocation>, wrapped_keys: Vec<WrappedKey>, manifest: SignedManifest,
        /// By the old recovery key: `PrincipalSecret::sign_key_replacement`.
        authorization: B64,
    }
    /// `erase_at` is set only while closing.
    AccountStatus { state: AccountPhase, erase_at: Option<i64> }
    /// The error body with code `account_closing`: an `ApiError` with the date.
    ClosingError { code: String, message: String, erase_at: i64 }
    /// `PasskeyFinish` for `/passkey/register/finish` and `/passkey/add/finish`. Without a name the server numbers them.
    NewPasskey { ceremony: Id, credential: serde_json::Value, name: Option<String> }
    /// `id` is the credential id, as in `PrfWrap`. `last_used_at` is None before the first sign-in.
    PasskeyInfo { id: B64, name: String, created_at: i64, last_used_at: Option<i64> }

    PairingRequest { code_prefix: String, kind: PrincipalKind, name: String, sign_public: B64, kem_public: B64 }
    PairingCreated { pairing: Id, poll_secret: String, expires_at: i64 }
    PairingApproval { account_sign_public: B64, cert: SignedCert, wrapped_keys: Vec<WrappedKey>, manifest: SignedManifest }
    ApiError { code: String, message: String }
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum LogItem {
    Version { sealed: SealedVersion },
    Deleted { tombstone: Tombstone },
    /// A version whose ciphertext was permanently deleted. Counts only with a valid tombstone for the same record.
    Purged { purged: PurgedVersion },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PushOutcome { Accepted { seq: u64 }, Duplicate { seq: u64 }, Conflict { current: Id }, Refused { reason: String } }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum PairingStatus { Waiting, Approved { approval: PairingApproval }, Declined, Expired }
