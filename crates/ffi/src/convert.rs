//! Between the client's types and the ones the apps see.
use crate::*;
use anamnesis_ai::AiError;
use anamnesis_ai::chat::Progress;
use client::chat::{ApprovalItem as ClientApprovalItem, ChatError, ChatInfo as ClientChatInfo, ChatMessage as ClientChatMessage};
use client::{ImportSource as ClientImportSource, ImportedDay as ClientImportedDay};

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
            ClientError::PasskeyNeeded => Self::PasskeyNeeded,
            ClientError::PasskeyUnsuitable => Self::PasskeyUnsuitable,
            ClientError::OthersMustSignOut(message) => Self::OthersMustSignOut { message },
            ClientError::ServerRestored => Self::ServerRestored,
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
            AiError::Changed => Self::Conflict,
            AiError::Records => Self::StorageUnavailable { message: e.to_string() },
            AiError::Service(_) => Self::Other { message: "the private AI service failed; try again later".into() },
            e => Self::Other { message: e.to_string() },
        }
    }
}

/// Field by field, so that a new field cannot be forgotten. After `;`: a list of other types.
macro_rules! convert { ($($from:path => $to:ident { $($f:ident),* $(; $list:ident)? })*) => {$(
    impl From<$from> for $to { fn from(v: $from) -> Self { let $from { $($f,)* $($list)? } = v; Self { $($f: $f.into(),)* $($list: $list.into_iter().map(Into::into).collect())? } } }
)*}}
convert! {
    client::PasskeyRequest => PasskeyRequest { ceremony, options_json }
    client::Importer => Importer { id, is_this_device }
    client::Agent => Agent { id, name, issued_at, expires_at, ended; grants }
    client::RecordConflict => RecordConflict { record, mine, theirs }
    client::PairingPreview => PairingPreview { pairing, name, code }
    client::SyncStatus => SyncStatus { last_synced, waiting, conflicts, problem }
    ClientChatInfo => ChatInfo { id, name, created_at, used_at }
    ClientChatMessage => ChatMessage { id, from_user, text, cites, complete, withheld, used_sensitive, at }
    ClientApprovalItem => ApprovalItem { record, version_id, title, kind, date, earlier }
    client::ImportOutcome => ImportOutcome { added, changed, unchanged, kept }
    ImportSource => ClientImportSource { metric, source }
    ImportedDay => ClientImportedDay { day, time_zone, source, value }
    client::LateEntry => LateEntry { entry, current, agent_name, at }
    client::OlderFiles => OlderFiles { document, title, files, bytes }
    client::UnreadableRecord => UnreadableRecord { record, collection, at, versions }
    client::Problem => RecordProblem { record, version_id, message }
    client::Proposal => Proposal { proposed, current, agent_name }
}
impl From<AgentGrant> for client::AgentGrant {
    fn from(g: AgentGrant) -> Self {
        Self { collection: g.collection, can_propose: g.can_propose }
    }
}
impl From<client::PasskeyStep> for PasskeyStep {
    fn from(s: client::PasskeyStep) -> Self {
        match s {
            client::PasskeyStep::Done => Self::Done,
            client::PasskeyStep::Confirm(request) => Self::Confirm { request: request.into() },
        }
    }
}
impl From<client::AgentGrant> for AgentGrant {
    fn from(g: client::AgentGrant) -> Self {
        Self { collection: g.collection, can_propose: g.can_propose }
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
impl From<ImportMetric> for client::ImportMetric {
    fn from(m: ImportMetric) -> Self {
        match m {
            ImportMetric::Steps => Self::Steps,
            ImportMetric::Sleep => Self::Sleep,
            ImportMetric::RestingHeartRate => Self::RestingHeartRate,
            ImportMetric::Weight => Self::Weight,
        }
    }
}
impl From<ImportedValue> for client::ImportedValue {
    fn from(v: ImportedValue) -> Self {
        match v {
            ImportedValue::Steps { total } => Self::Steps { total },
            ImportedValue::Sleep { minutes } => Self::Sleep { minutes },
            ImportedValue::RestingHeartRate { average, minimum, maximum } => Self::RestingHeartRate { average, minimum, maximum },
            ImportedValue::Weight { kilograms, time } => Self::Weight { kilograms, time },
        }
    }
}
impl From<ChatError> for AppError {
    fn from(e: ChatError) -> Self {
        match e {
            ChatError::Client(e) => e.into(),
            ChatError::Ai(e) => e.into(),
        }
    }
}
impl From<ApprovalScope> for client::chat::ApprovalScope {
    fn from(s: ApprovalScope) -> Self {
        match s {
            ApprovalScope::ThisAnswer => Self::ThisAnswer,
            ApprovalScope::ThisChat => Self::ThisChat,
        }
    }
}
impl From<client::chat::ApprovalRequest> for ApprovalRequest {
    fn from(r: client::chat::ApprovalRequest) -> Self {
        Self { id: r.id, items: r.items.into_iter().map(Into::into).collect() }
    }
}
impl From<client::chat::ChatTurn> for ChatTurn {
    fn from(t: client::chat::ChatTurn) -> Self {
        match t {
            client::chat::ChatTurn::Answer(m) => Self::Answer { message: m.into() },
            client::chat::ChatTurn::NeedsApproval(r) => Self::NeedsApproval { request: r.into() },
            client::chat::ChatTurn::Stopped => Self::Stopped,
        }
    }
}
impl From<Progress> for ChatProgress {
    fn from(p: Progress) -> Self {
        match p {
            Progress::Thinking => Self::Thinking,
            Progress::Searching { kinds } => Self::Searching { kinds },
            Progress::ReadingRecord => Self::ReadingRecord,
            Progress::ReadingHistory => Self::ReadingHistory,
            Progress::ReadingDocument => Self::ReadingDocument,
            Progress::ReadingMeasurements => Self::ReadingMeasurements,
            Progress::CheckingAnswer => Self::CheckingAnswer,
        }
    }
}
