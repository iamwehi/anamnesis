//! Public types of the client.
use anamnesis_core::{model::*, rules::Violation};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub type Result<T, E = ClientError> = std::result::Result<T, E>;

/// Messages never contain record content, keys or tokens.
#[derive(Debug, Clone, thiserror::Error)]
pub enum ClientError {
    #[error("the server cannot be reached")]
    Offline,
    #[error("not connected to an account, or access has ended")]
    SignedOut,
    #[error("not allowed: {0}")]
    NotAllowed(String),
    #[error("breaks a rule")]
    Rules(Vec<Violation>),
    /// The version you started from is no longer the current one.
    #[error("the record has changed since the version you started from")]
    Conflict,
    #[error("no such record")]
    NotFound,
    /// Server data failed a signature, certificate, hash-chain or rollback check. Nothing was accepted.
    #[error("the server's data failed a safety check: {0}")]
    Integrity(String),
    /// The database or the secure store does not work right now. Try again; never offer to erase.
    #[error("the encrypted database cannot be used: {0}")]
    Storage(String),
    /// The local data can never be opened again, because its key is gone or does not fit.
    /// Only now is it right to offer `Client::erase_files`.
    #[error("the local data cannot be opened any more: {0}")]
    Unreadable(String),
    /// The pairing request was declined, or ran out of time.
    #[error("the pairing request {0}")]
    Pairing(String),
    /// Something typed is not well formed; nothing was changed.
    #[error("{0}")]
    Input(String),
    #[error("{0}")]
    Other(String),
}

/// Where the few long-lived secrets live: OS keychain, Android Keystore, or a 0600 file.
/// Values are raw secrets: never log them.
pub trait SecureStore: Send + Sync {
    /// `Ok(None)` only when the value was never set; failures must be `Err`, so data is not orphaned.
    fn get(&self, name: &str) -> std::result::Result<Option<Vec<u8>>, String>;
    fn set(&self, name: &str, value: &[u8]) -> std::result::Result<(), String>;
    fn remove(&self, name: &str) -> std::result::Result<(), String>;
}

/// Keeps secrets in memory only. For tests.
#[derive(Default)]
pub struct MemorySecureStore(std::sync::Mutex<std::collections::HashMap<String, Vec<u8>>>);
impl SecureStore for MemorySecureStore {
    fn get(&self, name: &str) -> std::result::Result<Option<Vec<u8>>, String> {
        Ok(self.0.lock().map_err(|e| e.to_string())?.get(name).cloned())
    }
    fn set(&self, name: &str, value: &[u8]) -> std::result::Result<(), String> {
        self.0.lock().map_err(|e| e.to_string())?.insert(name.into(), value.into());
        Ok(())
    }
    fn remove(&self, name: &str) -> std::result::Result<(), String> {
        self.0.lock().map_err(|e| e.to_string())?.remove(name);
        Ok(())
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    /// Private directory for the encrypted database; created if missing.
    pub data_dir: PathBuf,
    /// Needed the first time. `None` reuses the stored one, also that of a request that still waits for approval.
    pub server_url: Option<String>,
    /// Shown to the user when this device or agent asks to connect. `None` reuses the stored one.
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    NoAccount,
    /// Signed in with a passkey, but the account key is not available yet.
    SignedInLocked,
    /// Approved, but unusable until the user confirms that the account's six words match.
    Unconfirmed,
    Ready,
}

/// Who has to connect again after the keys were replaced or the account was moved.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Reconnect {
    pub devices: Vec<PrincipalInfo>,
    pub agents: Vec<PrincipalInfo>,
}
/// A key replacement that is not finished.
#[derive(Debug, Clone, PartialEq)]
pub struct PendingReplacement {
    /// Show these again: the user may not have written them down.
    pub new_words: String,
    /// The server may have carried it out already, so it can only be finished, not cancelled.
    pub sent: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct PendingMove {
    /// Set until `run_move` starts: show them again, the user may not have written them down.
    pub new_words: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MoveProgress {
    pub done: u32,
    pub total: u32,
}
#[derive(Debug, Clone, PartialEq)]
pub struct MoveResult {
    pub reconnect: Reconnect,
    /// Titles of documents with a file that could not be read in the old account either.
    pub missing_files: Vec<String>,
}
/// Something that one device or agent did.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewItem {
    pub record: Id,
    /// When the server says that it arrived. None when this device stored it before it kept that time.
    pub at: Option<Timestamp>,
    pub change: ReviewChange,
}
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)]
pub enum ReviewChange {
    /// `before` is what `restore_version` can bring back. None for a new record.
    /// `current`: nothing newer was written since.
    Wrote { version: Record, before: Option<Record>, current: bool },
    /// Deleted for good. Nothing can bring it back.
    Deleted,
}

/// What the server last said about the account. It is only the server's word, so nothing local is ever
/// erased for it: the records stay readable in all of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Open,
    /// This device or agent was removed, its keys were replaced, or the account is gone.
    AccessEnded,
    /// By someone with the recovery words, after a theft.
    Frozen,
    Closing { erase_at: Timestamp },
    /// The server no longer shows the log that this device saw before. Nothing new is accepted. The way
    /// out is to join again, which keeps the changes that were not sent.
    LogChanged,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Draft {
    pub collection: Collection,
    pub source: Source,
    #[serde(default)]
    pub documents: Vec<Id>,
    #[serde(default)]
    pub note: Option<String>,
    pub body: Body,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposal {
    pub proposed: Record,
    pub current: Option<Record>,
    pub author_name: String,
    pub author_is_agent: bool,
}

/// What the user looked at when they decided. Another version is never accepted in its place.
#[derive(Debug, Clone, PartialEq)]
pub struct Reviewed {
    pub id: Id,
    pub version_id: Id,
    /// Replaces the proposed body when the user corrected it.
    pub edited: Option<Body>,
}

/// `mine` was written here and refused by the server; `theirs` is current on the server.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct RecordConflict {
    pub record: Id,
    pub mine: Record,
    pub theirs: Record,
}

/// A stored version that is kept but not trusted.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Problem {
    pub record: Id,
    pub version_id: Id,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentGrant {
    pub collection: Collection,
    pub can_propose: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PrincipalInfo {
    pub id: Id,
    pub name: String,
    pub is_agent: bool,
    pub is_this_device: bool,
    pub grants: Vec<AgentGrant>,
    pub issued_at: Timestamp,
    pub expires_at: Option<Timestamp>,
    /// Revoked or expired. Only agents stay listed after that.
    pub ended: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct SyncStatus {
    pub last_synced: Option<Timestamp>,
    /// Versions and files not uploaded yet.
    pub waiting: u32,
    pub conflicts: u32,
    pub problem: Option<String>,
}

/// What `anamnesis status` shows.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Status {
    pub state: State,
    pub server_url: Option<String>,
    pub name: Option<String>,
    /// This device or agent.
    pub me: Option<PrincipalInfo>,
    pub sync: SyncStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PasskeyInfo {
    pub id: Id,
    pub name: String,
    pub created_at: Timestamp,
    /// The last sign-in.
    pub last_used_at: Option<Timestamp>,
    /// Whether it can open the account on a new device, or only sign in.
    pub unlocks: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PairingPreview {
    pub pairing: Id,
    pub is_agent: bool,
    pub name: String,
    pub code: String,
}

pub struct PasskeyRequest {
    pub ceremony: String,
    pub options_json: String,
}
pub struct NewAccount {
    pub recovery_words: String,
    pub fingerprint: String,
}
pub struct FileData {
    pub name: String,
    pub media_type: String,
    pub data: Vec<u8>,
}
