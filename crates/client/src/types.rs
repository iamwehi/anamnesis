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
    /// Needs a passkey sign-in within the last 5 minutes. Ask for it, and do the same again.
    #[error("confirm with your passkey")]
    PasskeyNeeded,
    /// It gives no PRF output, so it cannot protect the records. Nothing was made or added.
    #[error("this passkey cannot protect the records; use another one")]
    PasskeyUnsuitable,
    /// The passkey counts, but this device can only get in by `sign_out_everywhere_else`.
    #[error("this phone can only be used after signing out everywhere else: {0}")]
    OthersMustSignOut(String),
    /// The server is older than the last "Sign out everywhere else", as after a restored backup. The sign-in counts, but
    /// only for `sign_out_everywhere_else`, which the user must choose.
    #[error("the server went back to a time before the last sign-out everywhere else")]
    ServerRestored,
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
    /// For agents: shown to the user when it asks to connect. `None` reuses the stored one.
    pub name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    NoAccount,
    /// Approved, but unusable until the user confirms that the account's six words match.
    Unconfirmed,
    Ready,
}

/// A record with something that no key opens, neither one from the server nor one on this device. After
/// signing out everywhere else nobody can ever read it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UnreadableRecord {
    pub record: Id,
    pub collection: Collection,
    /// When the newest of these versions arrived, by the server's word.
    pub at: Option<Timestamp>,
    pub versions: u32,
}
/// What the server last said about the account. It is only the server's word, so nothing local is ever
/// erased for it: the records stay readable in all of these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    #[default]
    Open,
    /// Another device signed out everywhere else, the user ended the access of this agent, or the account is gone.
    AccessEnded,
    Closing { erase_at: Timestamp },
    /// The server no longer shows the log that this device saw before. Nothing new is accepted. The way
    /// out is to sign in again, which keeps the changes that were not sent.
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImportMetric {
    Steps,
    Sleep,
    RestingHeartRate,
    Weight,
}
/// Where one metric comes from. `source` is the app the user chose, or the health store itself when it
/// has already merged its apps.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportSource {
    pub metric: ImportMetric,
    pub source: String,
}
/// One finished day of one metric, from the phone's health store. A day without data is left out.
#[derive(Debug, Clone, PartialEq)]
pub struct ImportedDay {
    /// For sleep, the day on which it ends at 18:00.
    pub day: LocalDate,
    /// IANA name.
    pub time_zone: String,
    pub source: String,
    pub value: ImportedValue,
}
#[derive(Debug, Clone, PartialEq)]
pub enum ImportedValue {
    Steps { total: Decimal },
    Sleep { minutes: Decimal },
    /// Beats per minute.
    RestingHeartRate { average: Decimal, minimum: Decimal, maximum: Decimal },
    /// The first reading of the day. `time` is local, "HH:MM".
    Weight { kilograms: Decimal, time: String },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ImportOutcome {
    pub added: u32,
    pub changed: u32,
    /// Already stored with the same values.
    pub unchanged: u32,
    /// Left alone: the user edited it, removed it or accepted a correction, or it came from another source.
    pub kept: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Proposal {
    pub proposed: Record,
    pub current: Option<Record>,
    /// None when it came from a device of the user, such as a scan.
    pub agent_name: Option<String>,
}

/// Written after its author's access had ended, which only a server that was restored from a backup accepts. It may be the
/// user's other phone, which knew nothing of it, or a thief. It never counts by itself.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct LateEntry {
    pub entry: Record,
    pub current: Option<Record>,
    /// None when a phone wrote it.
    pub agent_name: Option<String>,
    /// By the server's word.
    pub at: Option<Timestamp>,
}
/// Files on the server that only older or refused versions of a document name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OlderFiles {
    pub document: Id,
    pub title: Option<String>,
    pub files: u32,
    pub bytes: u64,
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
pub struct Agent {
    pub id: Id,
    pub name: String,
    pub grants: Vec<AgentGrant>,
    pub issued_at: Timestamp,
    pub expires_at: Option<Timestamp>,
    /// Its access was ended, or ran out.
    pub ended: bool,
}
/// The device that imports from a health store.
#[derive(Debug, Clone, PartialEq)]
pub struct Importer {
    pub id: Id,
    pub is_this_device: bool,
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
    /// This agent, or this device, which has no name.
    pub me: Option<Agent>,
    pub sync: SyncStatus,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PairingPreview {
    pub pairing: Id,
    pub name: String,
    pub code: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PasskeyRequest {
    pub ceremony: String,
    pub options_json: String,
}
#[derive(Debug, Clone, PartialEq)]
pub enum PasskeyStep {
    Done,
    /// Some passkeys show only at a sign-in whether they can protect the records. Show the platform's sign-in
    /// sheet with these options at once, and call the same function again with the answer.
    Confirm(PasskeyRequest),
}
pub struct FileData {
    pub name: String,
    pub media_type: String,
    pub data: Vec<u8>,
}
