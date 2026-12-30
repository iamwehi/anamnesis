//! The server of section 8. It stores ciphertext, checks chains, signatures and membership, and holds no key.
//!
//! `Server::handle` is the whole API, without a network: the HTTP adapter and the simulator both call it.
pub mod ai;
mod api;
mod auth;
mod cache;
pub mod http;
pub mod memory;
mod passkeys;
pub mod postgres;
pub mod push;
pub mod storage;

pub use passkeys::RelyingParty;

use bytes::Bytes;
use hl_crypto::{Hash, sign::SignPk};
use hl_schema::{Id, Value, cbor};
use object_store::ObjectStore;
use std::{net::IpAddr, sync::Arc};
use storage::Storage;
use tokio::sync::broadcast;

pub const MAX_VAULTS: usize = 20;
pub const MAX_DEVICES: usize = 20;
pub const MAX_MEMBERS: usize = 10;
/// Invitations that wait. They cost the invited nothing, but someone could send any number.
pub const MAX_INVITATIONS: usize = 100;
/// Of one member in one vault, also closed ones. Every entry names all logs with something in them and must fit into 8
/// KiB, so nobody may use up the room of the others. For an owner only the limit of all together counts.
pub const MAX_LOGS: usize = 40;
/// Of all together. An owner can still add one, to remove whoever made the others.
pub const MAX_ALL_LOGS: usize = 200;
/// One entry of an account log, and all of them.
pub const MAX_ACCOUNT_ENTRY: usize = 64 << 10;
pub const MAX_ACCOUNT_BYTES: u64 = 8 << 20;
/// One entry of a vault log. Only a new app may need more: it gets the keys of every epoch.
pub const MAX_VAULT_ENTRY: usize = 256 << 10;
/// Of a vault log, by one member. Everyone else has to load and check all of it. An owner can write more, because they
/// have to change the key when someone leaves.
pub const MAX_WRITTEN: u64 = 4 << 20;
pub const MAX_WRITTEN_BY_OWNER: u64 = 64 << 20;
/// Entries of an account or vault log in one answer end with the one that reaches this size. Then the client asks again.
pub const LOG_PAGE: u64 = 4 << 20;
pub const MAX_ACCOUNT_LOG: u64 = 10_000;
pub const MAX_BLOB_BYTES: u64 = 5_000_000_000;
/// All entries of one record together, and those of one member or app that is not an owner. Otherwise one of them could
/// use up the room of the others.
pub const MAX_RECORD_BYTES: u64 = 1 << 30;
pub const MAX_MEMBER_BYTES: u64 = 100 << 20;
pub const PAGE: u64 = 500;
pub const BATCH: usize = 100;
/// A 25 MB file after padding and encryption.
pub const MAX_BLOB: usize = 27 << 20;
/// 100 of the largest entries.
pub const MAX_BODY: usize = 2 << 20;

pub struct Config {
    /// Unix seconds. The simulator passes its own clock.
    pub clock: Box<dyn Fn() -> u64 + Send + Sync>,
    pub requests_per_minute: u32,
    /// For requests without an account: creating one, signing in, pairing.
    pub anonymous_per_minute: u32,
    /// See `MAX_RECORD_BYTES` and `MAX_MEMBER_BYTES`. Tests use less.
    pub record_bytes: u64,
    pub member_bytes: u64,
    pub relying_party: RelyingParty,
    /// `None`: this server has no AI service.
    pub ai: Option<ai::Settings>,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            clock: Box::new(|| jiff::Timestamp::now().as_second().try_into().unwrap_or(0)),
            requests_per_minute: 120,
            anonymous_per_minute: 30,
            record_bytes: MAX_RECORD_BYTES,
            member_bytes: MAX_MEMBER_BYTES,
            relying_party: RelyingParty::localhost(),
            ai: None,
        }
    }
}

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
    pub method: String,
    /// Path and query, exactly as sent.
    pub path: String,
    pub signature: Option<Signature>,
    pub body: Bytes,
    /// Used in memory for the rate limit only.
    pub ip: Option<IpAddr>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Cbor,
    Json,
    Bytes,
}
#[derive(Clone)]
pub struct Response {
    pub status: u16,
    pub kind: Kind,
    pub body: Bytes,
}
impl Response {
    pub(crate) fn cbor(value: &Value) -> Self {
        Self { status: 200, kind: Kind::Cbor, body: cbor::encode(value).into() }
    }
    pub(crate) fn ok() -> Self {
        Self::cbor(&cbor::map::<&str>([]))
    }
}

/// Why a request failed: a status, a fixed word, and facts the client needs to continue.
#[derive(Debug)]
pub struct Failure {
    pub status: u16,
    pub code: &'static str,
    pub detail: Vec<(&'static str, Value)>,
}
impl Failure {
    pub(crate) fn new(status: u16, code: &'static str) -> Self {
        Self { status, code, detail: vec![] }
    }
    pub(crate) fn bad(code: &'static str) -> Self {
        Self::new(400, code)
    }
    pub(crate) fn not_found() -> Self {
        Self::new(404, "not_found")
    }
    pub(crate) fn conflict(code: &'static str) -> Self {
        Self::new(409, code)
    }
    pub(crate) fn with(mut self, name: &'static str, value: Value) -> Self {
        self.detail.push((name, value));
        self
    }
    /// A problem of ours. `why` must not hold data of a user.
    pub(crate) fn storage(why: impl std::fmt::Display) -> Self {
        tracing::error!(%why, "storage");
        Self::new(500, "server_error")
    }
    fn response(self) -> Response {
        let mut fields = vec![("error", cbor::text(self.code))];
        fields.extend(self.detail);
        Response { status: self.status, ..Response::cbor(&cbor::map(fields)) }
    }
}
impl From<hl_schema::Error> for Failure {
    fn from(_: hl_schema::Error) -> Self {
        Self::bad("malformed")
    }
}
impl From<hl_crypto::Error> for Failure {
    fn from(_: hl_crypto::Error) -> Self {
        Self::bad("invalid")
    }
}
impl From<hl_account::Error> for Failure {
    fn from(e: hl_account::Error) -> Self {
        match e {
            hl_account::Error::Refused(_) => Self::new(403, "refused"),
            hl_account::Error::NewerVersion => Self::bad("newer_version"),
            _ => Self::bad("invalid"),
        }
    }
}

/// "Vault V has cursor N", for the devices of these accounts.
#[derive(Clone)]
pub struct Hint {
    pub vault: Id,
    pub cursor: u64,
    pub accounts: Arc<[Hash]>,
}

pub struct Server<S> {
    pub(crate) storage: S,
    pub(crate) config: Config,
    pub(crate) ai: Option<ai::Ai>,
    pub(crate) blobs: Arc<dyn ObjectStore>,
    pub(crate) push: Arc<dyn push::Sink>,
    pub(crate) cache: cache::Cache,
    pub(crate) guard: auth::Guard,
    pub(crate) hints: broadcast::Sender<Hint>,
    pub(crate) webauthn: Option<webauthn_rs::Webauthn>,
    pub(crate) ceremonies: passkeys::Ceremonies,
}

impl<S: Storage> Server<S> {
    /// For tests.
    pub fn storage(&self) -> &S {
        &self.storage
    }
    pub fn new(storage: S, blobs: Arc<dyn ObjectStore>, push: Arc<dyn push::Sink>, config: Config) -> Self {
        let guard = auth::Guard::new((config.clock)());
        let hints = broadcast::channel(1024).0;
        let webauthn = config.relying_party.webauthn();
        if webauthn.is_none() {
            tracing::error!("the passkey domain or its origins are not valid; passkeys are off");
        }
        let ai = config.ai.clone().and_then(ai::Ai::new);
        let (cache, ceremonies) = Default::default();
        Self { storage, config, ai, blobs, push, cache, guard, hints, webauthn, ceremonies }
    }

    pub(crate) fn now(&self) -> u64 {
        (self.config.clock)()
    }

    /// Runs the regular work: due timers and old pairings.
    pub async fn tick(&self) {
        if let Err(e) = self.fire_timers().await {
            tracing::error!(code = e.code, "timers");
        }
    }

    pub async fn handle(&self, request: Request) -> Response {
        let result = self.route(&request).await;
        self.after(&request, result).await.unwrap_or_else(Failure::response)
    }
    /// What every request leaves behind, whatever became of it.
    pub(crate) async fn after<T>(&self, request: &Request, result: storage::Result<T>) -> storage::Result<T> {
        if result.as_ref().is_err_and(|f| f.status == 401 && f.code != "clock") {
            self.note_refused(request);
        }
        self.store_nonces().await.and(result)
    }
}
