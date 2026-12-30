//! What the server stores. The handlers use only this interface, so the simulator runs the real handlers in memory.
use crate::Failure;
use hl_crypto::{Hash, admin::SignedAdmin, entry::Entry, sign::SignPk};
use hl_schema::Id;
use std::future::Future;

pub type Result<T> = std::result::Result<T, Failure>;

/// A row of `vault_members`. Former members stay, because the vault log can only be checked with their account logs.
#[derive(Clone, PartialEq, Eq)]
pub struct MemberRow {
    pub id: Hash,
    /// Set for an app, which has no account log.
    pub app_key: Option<SignPk>,
    pub current: bool,
    /// Has a log in the vault. An invitation that nobody accepted must not cost the invited anything.
    pub accepted: bool,
}
#[derive(Clone, PartialEq, Eq)]
pub struct BlobRow {
    pub account: Hash,
    pub size: u64,
    pub hash: Hash,
    /// Its name in the object store.
    pub object: String,
}
#[derive(Clone, PartialEq, Eq)]
pub struct PushRow {
    pub account: Hash,
    pub key: SignPk,
    pub platform: String,
    pub token: String,
}
#[derive(Clone, PartialEq, Eq)]
pub struct TimerRow {
    pub id: Id,
    pub vault: Id,
    /// Unix seconds.
    pub fire: u64,
    pub cancel_hash: Hash,
    pub accounts: Vec<Hash>,
    /// Who set it, for the limit.
    pub creator: Hash,
    pub device: SignPk,
    pub tries: u64,
}
#[derive(Clone, PartialEq, Eq)]
pub struct PairingRow {
    pub kem_pk: Vec<u8>,
    pub reply: Option<Vec<u8>>,
    pub expires: u64,
}
#[derive(Clone, PartialEq, Eq)]
pub struct PasskeyRow {
    pub credential_id: Vec<u8>,
    pub account: Hash,
    pub user_id: Vec<u8>,
    /// Public key and counter, as `webauthn-rs` writes them.
    pub data: String,
}

/// Seconds until the next try, after so many.
pub(crate) fn wait_after(tries: u64) -> u64 {
    120 << tries.min(6)
}

pub trait Storage: Send + Sync + 'static {
    type Tx: Tx;
    fn begin(&self) -> impl Future<Output = Result<Self::Tx>> + Send;
    /// Everything read in it is from one moment. It cannot write.
    fn begin_read(&self) -> impl Future<Output = Result<Self::Tx>> + Send;
}

macro_rules! methods {
    ($($(#[$doc:meta])* fn $name:ident($($arg:ident: $ty:ty),*) -> $out:ty;)*) => {
        $($(#[$doc])* fn $name(&mut self, $($arg: $ty),*) -> impl Future<Output = Result<$out>> + Send;)*
    };
}

/// One transaction. Dropped without `commit`, it leaves nothing behind.
pub trait Tx: Send + 'static {
    fn commit(self) -> impl Future<Output = Result<()>> + Send;
    fn rollback(self) -> impl Future<Output = ()> + Send;
    methods! {
        /// Entries from `from` on. `None` if there is no such account; a deleted one is `Some` only for `account_log`.
        fn account_log(id: &Hash, from: u64) -> Option<Vec<SignedAdmin>>;
        /// The same, up to the entry that reaches this many bytes.
        fn account_page(id: &Hash, from: u64, bytes: u64) -> Option<Vec<SignedAdmin>>;
        fn is_deleted(id: &Hash) -> bool;
        /// Serializes everything that changes this account until the end of the transaction.
        fn lock_account(id: &Hash) -> ();
        fn create_account(id: &Hash) -> ();
        fn append_account(id: &Hash, seq: u64, entry: &SignedAdmin) -> ();
        /// Removes passkeys, push tokens and usage, and marks the account as deleted.
        fn delete_account(id: &Hash) -> ();
        /// Removes the logs of deleted accounts that no vault refers to any more.
        fn purge_accounts() -> ();
        /// Whether an account or a vault with this ID was deleted.
        fn was_deleted(id: &[u8]) -> bool;

        fn add_nonce(key: &SignPk, nonce: &[u8; 16], until: u64) -> ();
        fn has_nonce(key: &SignPk, nonce: &[u8; 16]) -> bool;
        fn delete_old_nonces(now: u64) -> ();

        /// Vaults the account or app has access to now, and whether it accepted.
        fn vaults_of(id: &Hash) -> Vec<(Id, bool)>;
        /// Also of a former app: like a former member, it may still see how its access ended.
        fn app_key(id: &Hash) -> Option<SignPk>;
        fn members(vault: &Id) -> Vec<MemberRow>;
        fn create_vault(id: &Id) -> ();
        /// The newest cursor. With `lock`, serializes everything that changes this vault.
        fn vault_cursor(id: &Id, lock: bool) -> Option<u64>;
        fn set_vault_cursor(id: &Id, cursor: u64) -> ();
        fn vault_log(id: &Id, from: u64) -> Vec<SignedAdmin>;
        fn vault_page(id: &Id, from: u64, bytes: u64) -> Vec<SignedAdmin>;
        fn append_vault(id: &Id, seq: u64, entry: &SignedAdmin) -> ();
        fn set_members(vault: &Id, rows: &[MemberRow]) -> ();
        /// Removes the vault with everything in it.
        fn delete_vault(id: &Id) -> ();

        fn entries(vault: &Id, after: u64, limit: u64) -> Vec<(u64, Entry)>;
        fn entry(vault: &Id, log: &Id, seq: u64) -> Option<Entry>;
        fn last_entry(vault: &Id, log: &Id) -> Option<(u64, Entry)>;
        fn add_entry(vault: &Id, log: &Id, seq: u64, cursor: u64, entry: &Entry) -> ();
        /// Removes the body and gives the entry a new cursor, so that other devices hear of it.
        fn delete_body(vault: &Id, log: &Id, seq: u64, cursor: u64) -> ();
        /// How much the entries of every log take. Whoever adds or deletes something counts it.
        fn log_bytes(vault: &Id) -> Vec<(Id, u64)>;
        fn set_log_bytes(vault: &Id, log: &Id, bytes: u64) -> ();

        fn blob(vault: &Id, id: &Id) -> Option<BlobRow>;
        /// Names in the object store.
        fn blobs(vault: &Id) -> Vec<String>;
        fn blob_bytes(account: &Hash) -> u64;
        fn add_blob(vault: &Id, id: &Id, row: &BlobRow) -> ();
        fn delete_blob(vault: &Id, id: &Id) -> ();

        fn set_push(row: &PushRow) -> ();
        fn push_of(accounts: &[Hash]) -> Vec<PushRow>;
        fn delete_push(account: &Hash, key: &SignPk) -> ();

        /// Nothing happens if this device has set it already.
        fn add_timer(row: &TimerRow) -> ();
        fn timers(id: &Id) -> Vec<TimerRow>;
        fn timer_count(vault: &Id, creator: &Hash) -> u64;
        fn delete_timer(id: &Id, cancel_hash: &Hash) -> ();
        /// Those that are not due yet and were not tried.
        fn delete_timers_by(vault: &Id, device: &SignPk, now: u64) -> ();
        fn delete_timers_of(vault: &Id) -> ();
        /// Returns timers that are due, and puts them off to the next try, so that a crash loses none.
        fn take_due_timers(now: u64, limit: u64) -> Vec<TimerRow>;
        /// Keeps only the accounts for which sending failed; without any, the timer is done.
        fn finish_timer(id: &Id, device: &SignPk, failed: &[Hash]) -> ();

        fn add_pairing(id: &Id, row: &PairingRow) -> bool;
        fn pairing(id: &Id) -> Option<PairingRow>;
        fn set_pairing_reply(id: &Id, reply: &[u8]) -> ();
        fn delete_pairing(id: &Id) -> ();
        fn delete_old_pairings(now: u64) -> ();

        fn add_passkey(row: &PasskeyRow) -> ();
        fn passkey(credential_id: &[u8]) -> Option<PasskeyRow>;
        fn passkeys_of(account: &Hash) -> Vec<PasskeyRow>;
        fn set_passkey_data(credential_id: &[u8], data: &str) -> ();
        fn delete_passkey(account: &Hash, credential_id: &[u8]) -> ();

        /// Adds to what the account used in a month such as `2027-01`, and returns the sum.
        fn add_usage(account: &Hash, month: &str, amount: u64) -> u64;
    }
}
