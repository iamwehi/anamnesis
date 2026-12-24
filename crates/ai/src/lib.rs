//! Tinfoil features: scan, ask, visit summary. See README.md and docs/contracts.md.
use anamnesis_core::model::{Body, FuzzyDate, Id, LocalDate, Record};
use std::sync::Arc;

pub mod config;
mod answer;
mod backing;
pub mod chat;
mod dates;
mod extract;
mod layer;
pub mod model;
mod retrieve;
mod scan;
mod statement;
mod summary;
mod text;
mod transport;
mod whose;
#[cfg(test)]
mod tests;
pub use model::Model;

#[derive(Debug, Clone, thiserror::Error)]
#[non_exhaustive]
pub enum AiError {
    /// Our server could not be reached.
    #[error("offline")]
    Offline,
    /// Our server refused the session token.
    #[error("sign in again")]
    SignedOut,
    /// Our server or the enclave refused the request: quota, rate limit, not allowed.
    #[error("not allowed: {0}")]
    Refused(String),
    /// The enclave could not be verified. Nothing was sent, and there is no fallback.
    #[error("the private AI service could not be verified: {0}")]
    Attestation(String),
    /// The answer was cut short or damaged, so it was thrown away.
    #[error("the answer arrived incomplete; try again")]
    Incomplete,
    /// The files or the question cannot be used as given.
    #[error("{0}")]
    BadInput(String),
    /// The model or the service failed.
    #[error("the private AI service failed: {0}")]
    Service(String),
    /// A chat was stopped with `Cancel`.
    #[error("stopped")]
    Stopped,
    /// The app could not look something up in the records. Nothing more was sent.
    #[error("your records could not be read")]
    Records,
    /// Something that a chat had read may no longer be sent. Ask again from the start.
    #[error("your records changed; ask again")]
    Changed,
}
pub type Result<T, E = AiError> = std::result::Result<T, E>;

/// Where and how to reach Tinfoil through our server.
#[derive(Clone)]
pub struct RelayConfig {
    /// Our server's address, such as `https://api.example.org`, without `/v1`.
    pub server_url: String,
    /// Session token of a device.
    pub bearer_token: String,
    /// Random secret kept with the account, so prompt caches are never shared between accounts.
    /// Make 32 random bytes once per account, or derive them from an account key.
    pub cache_secret: [u8; 32],
}

/// A file to scan: a PDF or an image.
#[derive(Clone)]
pub struct InputFile {
    pub name: String,
    pub media_type: String,
    pub data: Vec<u8>,
}

/// One record found in the document, for the user to confirm.
#[derive(Debug, Clone, PartialEq)]
pub struct DraftRecord {
    /// An ID field may hold "@0", "@1"... for an earlier entry in `ScanResult::drafts`, as in `AppCore::create_all`.
    pub body: Body,
    /// What the user should check, in plain words. Goes in `Envelope::note`.
    pub note: Option<String>,
}

/// What the document says about itself. Fills a `Document` record.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DocumentInfo {
    /// "prescription", "lab_report", "discharge_letter", "letter", "imaging_report", "vaccination", "insurance" or "other".
    pub kind: String,
    pub title: Option<String>,
    pub issued_at: Option<FuzzyDate>,
    pub language: Option<String>,
    pub pages: Option<u32>,
    /// The full extracted text. Goes in `Document::text`.
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ScanResult {
    pub document: DocumentInfo,
    pub drafts: Vec<DraftRecord>,
    /// Things that were there but could not be read or checked, in plain words.
    pub unreadable: Vec<String>,
}

/// An answer with its evidence. Same shape as the FFI `Answer`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Answer {
    pub text: String,
    /// Records it relies on; every id was in the supplied records.
    pub cites: Vec<Id>,
    /// False when relevant records did not fit, or part of the answer failed its check and was removed.
    pub complete: bool,
    /// False when the records do not answer the question; `text` then says so.
    pub supported: bool,
}

/// Cheap to clone. Keep one per session: connecting verifies the enclave.
#[derive(Clone)]
pub struct Ai {
    model: Arc<dyn Model>,
}

impl Ai {
    /// Verifies the enclave through our server's relays. Sends nothing if that fails.
    pub async fn connect(config: RelayConfig) -> Result<Self> {
        Ok(Self { model: Arc::new(transport::TinfoilModel(transport::Enclave::connect(config).await?)) })
    }
    /// For tests: any model.
    pub fn with_model(model: Arc<dyn Model>) -> Self {
        Self { model }
    }
    /// Read documents into draft records. The caller saves them as proposed, source `ai_scan`.
    /// All files are pages or parts of one document.
    pub async fn scan(&self, files: &[InputFile]) -> Result<ScanResult> {
        scan::scan(&*self.model, files).await
    }
    /// Pass every record the user allowed (current facts). Selection happens here, on the device.
    pub async fn ask(&self, question: &str, records: &[Record], today: &LocalDate) -> Result<Answer> {
        answer::ask(&*self.model, question, records, today).await
    }
    /// One message of a chat. Sends nothing yet: call `run` on the result.
    pub fn chat(&self, message: &str, past: &[chat::PastMessage], today: &LocalDate) -> Result<chat::ChatTurn> {
        chat::ChatTurn::new(self.model.clone(), message, past, today)
    }
    /// `appointment` is the id of an `Appointment` in `records`, if there is one.
    pub async fn visit_summary(&self, appointment: Option<&str>, records: &[Record], today: &LocalDate) -> Result<Answer> {
        summary::visit_summary(&*self.model, appointment, records, today).await
    }
}
