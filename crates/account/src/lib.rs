//! The account log and the vault log, section 5: who may open, read and change what. No I/O.
mod account;
#[cfg(feature = "keys")]
pub mod build;
mod vault;

pub use account::{Account, KeyLife, Unlocker, UnlockerKind};
pub use vault::{
    AccountSource, App, AppKey, LogInfo, LogOwner, Member, NONE_ACCEPTED, NewLog, Rights, Role, SealedKey, Vault,
};

use hl_crypto::{Hash, admin::AdminEntry};
use hl_schema::Value;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Crypto(#[from] hl_crypto::Error),
    /// An unknown operation may have removed someone's access, so it cannot be skipped.
    #[error("written by a newer version")]
    NewerVersion,
    #[error("not allowed: {0}")]
    Refused(&'static str),
    /// The log of this account is missing or too old to check the entry. Download it and try again.
    #[error("another account's keys are needed first")]
    NeedAccount(Hash),
    /// Download the account logs of all members and try again. If the key is still unknown, the entry is not valid.
    #[error("signed by a key that belongs to no member")]
    UnknownSigner,
    /// The label of an unlocker, or the beginning of an account ID.
    #[error("the public key of {0} is not valid, so nothing can be encrypted for it; remove it first")]
    BadKey(String),
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl From<hl_schema::Error> for Error {
    fn from(_: hl_schema::Error) -> Self {
        Error::Crypto(hl_crypto::Error::Malformed)
    }
}

fn ensure(ok: bool, why: &'static str) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::Refused(why)) }
}

/// Position in an admin log.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Head {
    pub seq: u64,
    pub hash: Hash,
}

fn continues(head: Option<Head>, entry: &AdminEntry) -> Result<()> {
    let (seq, prev) = head.map_or((0, [0; 32]), |h| (h.seq + 1, h.hash));
    ensure(entry.seq == seq && entry.prev == prev, "the entry does not continue the log")
}

fn epoch(value: &Value) -> Result<u32> {
    use hl_schema::Read;
    let n = value.as_u64()?;
    u32::try_from(n).ok().filter(|n| *n > 0).ok_or(Error::Refused("invalid epoch"))
}

/// Lengths of the byte strings in admin entries. They are public, so the server checks them too.
fn sized(value: &Value, len: usize) -> Result<Vec<u8>> {
    use hl_schema::Read;
    let b = value.as_blob()?;
    ensure(b.len() == len, "a key has the wrong length")?;
    Ok(b.to_vec())
}
fn kem_pk(value: &Value) -> Result<Vec<u8>> {
    let key = sized(value, 1216)?;
    ensure(hl_crypto::hash::is_kem_pk(&key), "a public key is not one")?;
    Ok(key)
}
const SEALED: usize = 1120 + 48;
/// Nonce, key and tag.
const CHAIN: usize = 24 + 32 + 16;
