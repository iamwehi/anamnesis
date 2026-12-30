//! Talking to the server of section 8: signed requests, typed answers, HTTP, and the stream of hints.
//! It carries ciphertext and public entries only. What the answers mean, and whether to believe them, is up to `core`.
mod api;
mod http;
mod stream;

pub use api::{Api, Page, Stamp, Timer, VaultHead, pairing, passkeys, refusal};
pub use http::{Http, check_url, signature_headers};
pub use stream::{Hint, Stream};

use hl_crypto::{Hash, sign::SignPk};

/// The five headers of section 8.2.
#[derive(Clone, Copy)]
pub struct Signature {
    pub account: Hash,
    pub key: SignPk,
    pub time: u64,
    pub nonce: [u8; 16],
    pub signature: [u8; 64],
}
#[derive(Clone)]
pub struct Request {
    pub method: &'static str,
    /// Path and query, exactly as signed.
    pub path: String,
    pub signature: Option<Signature>,
    pub body: Vec<u8>,
}
#[derive(Clone)]
pub struct Response {
    pub status: u16,
    pub body: Vec<u8>,
}

/// Carries one request. `Offline` means that no answer came: the server may still have received the request.
pub trait Transport: Send + Sync {
    fn send(&self, request: &Request) -> Result<Response>;
}

/// Messages never hold a body, a key or an ID.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the server cannot be reached")]
    Offline,
    /// The server said no: the status and its fixed word.
    #[error("the server refused the request ({code})")]
    Refused { status: u16, code: String },
    #[error("the server sent an answer that makes no sense")]
    Malformed,
    #[error("{0}")]
    Address(&'static str),
    #[error("the system gave no random numbers")]
    Random,
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl Error {
    /// Someone else was faster, or our copy is not the newest: look again and repeat.
    pub fn is_conflict(&self) -> bool {
        matches!(self, Self::Refused { status: 409, .. })
    }
    pub fn code(&self) -> &str {
        match self {
            Self::Refused { code, .. } => code,
            _ => "",
        }
    }
}
impl From<hl_schema::Error> for Error {
    fn from(_: hl_schema::Error) -> Self {
        Self::Malformed
    }
}
impl From<hl_crypto::Error> for Error {
    fn from(_: hl_crypto::Error) -> Self {
        Self::Malformed
    }
}
