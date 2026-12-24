//! JSON wire types. Binary values are base64url without padding (`B64`). See docs/contracts.md for routes.
use serde::{Deserialize, Serialize};
pub type Id = String;
pub type B64 = String;
macro_rules! wire { ($($(#[$m:meta])* $n:ident { $($(#[$fm:meta])* $f:ident : $t:ty),* $(,)? })*) => {$(
    $(#[$m])* #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)] pub struct $n { $($(#[$fm])* pub $f: $t),* }
)*}}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PrincipalKind { Device, Agent }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Access { Read, ReadAndPropose, Full }
wire! {
    Grant { collection: String, access: Access }
    /// Signed by the account signing key, so the server cannot invent a device or widen a grant.
    /// `name` is for agents; a device's is empty, and its `principal` is a random ID.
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
        /// None: this version is lost. Whoever made it handed out another key than it listed, so nobody could open it when
        /// everyone else was signed out. Nothing is encrypted under it any more. Never the current one.
        /// Under one account key the list is only ever appended to, and never with None.
        keys: std::collections::BTreeMap<String, Vec<Option<B64>>>,
        /// SHA-256 of the previous epoch's exact manifest text. None only for epoch 1.
        previous: Option<B64>,
        /// Log head known to the signer: a floor, not the latest. Sequence 0 has the all-zero hash.
        log_seq: u64, log_hash: B64, issued_at: i64,
    }
    /// `manifest` is the exact signed JSON text.
    SignedManifest { manifest: String, signature: B64 }
    /// A key sealed (HPKE) to one principal. `purpose` is "account" or "collection:<name>:<key_version>".
    WrappedKey { principal: Id, purpose: String, sealed: B64 }
    /// Account key and its generation, encrypted under a passkey PRF output. The only way to the account key without a signed-in device.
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
    /// For `/passkey/add/finish`: a passkey is never stored without its way to the account key.
    AddPasskey { ceremony: Id, credential: serde_json::Value, prf_wrap: PrfWrap }
    /// Sent once, from the session of the new passkey. `certs` is this device's; `prf_wrap` is for that passkey.
    AccountSetup { account_sign_public: B64, certs: Vec<SignedCert>, wrapped_keys: Vec<WrappedKey>, prf_wrap: PrfWrap, manifest: SignedManifest }
    /// `prf_wrap` is that of the passkey that began the session, and None for devices and agents.
    /// `passkeys` is how many there are, and 0 for agents.
    AccountState { account: Id, account_sign_public: B64, certs: Vec<SignedCert>, revocations: Vec<SignedRevocation>, wrapped_keys: Vec<WrappedKey>, prf_wrap: Option<PrfWrap>, passkeys: u32, manifest: SignedManifest }
    /// Add or revoke principals and rotate keys, atomically. A passkey session always adds exactly one device.
    AccountUpdate { certs: Vec<SignedCert>, revocations: Vec<SignedRevocation>, wrapped_keys: Vec<WrappedKey>, manifest: SignedManifest }
    /// Sign out everywhere else: a new account key, wrapped only for the passkey of this session. Everything is signed by
    /// the new key. `certs`: every author in the log, unchanged, and one new device. `revocations`: one for each of those
    /// authors, where it was already cut off, or at the log head. The manifest has one key version
    /// more than before for each of the three collections. `wrapped_keys`: an account copy of every version that is not
    /// lost, and all of these and the account key for the new device.
    /// `files`: those that records name. Exactly these are live afterwards, also if they were deleted. The server keeps
    /// all others for 30 days and ignores IDs that it does not have.
    SignOutOthers { account_sign_public: B64, certs: Vec<SignedCert>, revocations: Vec<SignedRevocation>, wrapped_keys: Vec<WrappedKey>, prf_wrap: PrfWrap, manifest: SignedManifest, files: Vec<Id> }
    /// Account copies of keys that exist already, from a device that found the stored ones to be false. They are kept
    /// beside those: `AccountState` can hold several with one purpose, and the key ID in the manifest tells which is right.
    KeyCopies { wrapped_keys: Vec<WrappedKey> }
    /// The account was deleted and is erased at `erase_at`, unless it is kept.
    AccountClosing { erase_at: i64 }
    /// The error body with code `account_closing`: an `ApiError` with the date.
    ClosingError { code: String, message: String, erase_at: i64 }

    /// Only agents pair. A device signs in with a passkey.
    PairingRequest { code_prefix: String, name: String, sign_public: B64, kem_public: B64 }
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
