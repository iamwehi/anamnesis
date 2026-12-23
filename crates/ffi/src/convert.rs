//! Between the client's types and the ones the apps see.
use crate::*;
use anamnesis_ai::AiError;

pub struct Store(pub Arc<dyn SecureStore>);
impl client::SecureStore for Store {
    fn get(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        self.0.get(name.into()).map_err(|e| e.to_string())
    }
    fn set(&self, name: &str, value: &[u8]) -> Result<(), String> {
        self.0.set(name.into(), value.into()).map_err(|e| e.to_string())
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        self.0.remove(name.into()).map_err(|e| e.to_string())
    }
}

impl From<ClientError> for AppError {
    fn from(e: ClientError) -> Self {
        match e {
            ClientError::Offline => Self::Offline,
            ClientError::SignedOut => Self::SignedOut,
            ClientError::NotAllowed(message) => Self::Refused { message },
            ClientError::Rules(violations) => Self::Rules { violations },
            ClientError::Conflict => Self::Conflict,
            ClientError::Storage(_) => Self::StorageUnavailable { message: e.to_string() },
            ClientError::Unreadable(_) => Self::LocalDataLost { message: e.to_string() },
            e => Self::Other { message: e.to_string() },
        }
    }
}
impl From<AiError> for AppError {
    fn from(e: AiError) -> Self {
        match e {
            AiError::Offline => Self::Offline,
            AiError::SignedOut => Self::SignedOut,
            AiError::Refused(message) => Self::Refused { message },
            // The details can hold text from the server, which is not trusted.
            AiError::Attestation(_) => Self::Attestation { message: "its identity could not be confirmed, so nothing was sent".into() },
            AiError::Service(_) => Self::Other { message: "the private AI service failed; try again later".into() },
            e => Self::Other { message: e.to_string() },
        }
    }
}

/// Field by field, so that a new field cannot be forgotten.
macro_rules! convert { ($($from:path => $to:ident { $($f:ident),* })*) => {$(
    impl From<$from> for $to { fn from(v: $from) -> Self { let $from { $($f),* } = v; Self { $($f: $f.into()),* } } }
)*}}
convert! {
    client::PasskeyRequest => PasskeyRequest { ceremony, options_json }
    client::NewAccount => NewAccount { recovery_words, fingerprint }
    client::RecordConflict => RecordConflict { record, mine, theirs }
    client::PairingPreview => PairingPreview { pairing, is_agent, name, code }
    client::AgentGrant => AgentGrant { collection, can_propose }
    client::SyncStatus => SyncStatus { last_synced, waiting, conflicts, problem }
    client::PendingReplacement => PendingReplacement { new_words, sent }
    client::PendingMove => PendingMove { new_words }
    client::MoveResult => MoveResult { reconnect, missing_files }
    client::ReviewItem => ReviewItem { record, at, change }
    client::Problem => RecordProblem { record, version_id, message }
    client::Proposal => Proposal { proposed, current, author_name, author_is_agent }
}
impl From<client::Reconnect> for Reconnect {
    fn from(r: client::Reconnect) -> Self {
        let all = |list: Vec<client::PrincipalInfo>| list.into_iter().map(Into::into).collect();
        Self { devices: all(r.devices), agents: all(r.agents) }
    }
}
impl From<client::ReviewChange> for ReviewChange {
    fn from(c: client::ReviewChange) -> Self {
        match c {
            client::ReviewChange::Wrote { version, before, current } => Self::Wrote { version, before, current },
            client::ReviewChange::Deleted => Self::Deleted,
        }
    }
}
impl From<AgentGrant> for client::AgentGrant {
    fn from(g: AgentGrant) -> Self {
        Self { collection: g.collection, can_propose: g.can_propose }
    }
}
impl From<client::PasskeyInfo> for PasskeyInfo {
    fn from(p: client::PasskeyInfo) -> Self {
        Self { id: p.id, name: p.name, created_at: p.created_at, last_used_at: p.last_used_at, unlocks: p.unlocks }
    }
}
impl From<client::PrincipalInfo> for Principal {
    fn from(p: client::PrincipalInfo) -> Self {
        Self {
            id: p.id,
            name: p.name,
            is_agent: p.is_agent,
            is_this_device: p.is_this_device,
            grants: p.grants.into_iter().map(Into::into).collect(),
            issued_at: p.issued_at,
            expires_at: p.expires_at,
            ended: p.ended,
        }
    }
}
impl From<Reviewed> for client::Reviewed {
    fn from(r: Reviewed) -> Self {
        Self { id: r.id, version_id: r.version_id, edited: r.edited }
    }
}
impl From<Draft> for client::Draft {
    fn from(d: Draft) -> Self {
        Self { collection: d.collection, source: d.source, documents: d.documents, note: d.note, body: d.body }
    }
}
impl From<ScanFile> for client::FileData {
    fn from(f: ScanFile) -> Self {
        Self { name: f.name, media_type: f.media_type, data: f.data }
    }
}
impl From<anamnesis_ai::Answer> for Answer {
    fn from(a: anamnesis_ai::Answer) -> Self {
        Self { text: a.text, cites: a.cites, complete: a.complete, supported: a.supported }
    }
}
pub fn scan_draft(found: anamnesis_ai::ScanResult, collection: Collection) -> client::ScanDraft {
    let d = found.document;
    let details = Document {
        kind: d.kind,
        title: d.title,
        issued_at: d.issued_at,
        issuer: None,
        language: d.language,
        files: vec![],
        pages: d.pages,
        expires_at: None,
        text: Some(d.text).filter(|t| !t.is_empty()),
    };
    client::ScanDraft { collection, details, records: found.drafts.into_iter().map(|d| (d.body, d.note)).collect() }
}
