use crate::rights;
use hl_account::{LogInfo, LogOwner, Rights, Vault, build::Epochs};
use hl_crypto::{
    Hash, Secret,
    entry::{Entry, Header, header_hash, open_body},
    keys,
};
use hl_schema::{COLLECTIONS, Clock, Event, Id, type_def};
use std::collections::BTreeMap;

/// Collection keys by key ID.
#[derive(Clone, Default)]
pub struct KeyRing {
    /// Of the vault. The ring may hold only older keys.
    epoch: u32,
    keys: BTreeMap<Hash, (u32, String, Secret)>,
}

impl KeyRing {
    /// Everything a member can read.
    pub fn of_member(vault: &Id, vault_keys: &Epochs) -> Self {
        let mut ring = Self { epoch: vault_keys.epoch(), ..Self::default() };
        for (epoch, key) in vault_keys.iter() {
            for c in COLLECTIONS {
                ring.insert(epoch, c, keys::collection_key(key, vault, c, epoch));
            }
        }
        ring
    }
    /// What an app was given.
    pub fn of_app(vault: &Vault, keys: Vec<(u32, String, Secret)>) -> Self {
        let mut ring = Self::default();
        keys.into_iter().for_each(|(epoch, collection, key)| ring.insert(epoch, &collection, key));
        // Without a key of this epoch it writes nothing, rather than with an old one.
        ring.epoch = vault.epoch;
        ring
    }
    pub fn insert(&mut self, epoch: u32, collection: &str, key: Secret) {
        self.epoch = self.epoch.max(epoch);
        self.keys.insert(keys::key_id(&key), (epoch, collection.to_owned(), key));
    }
    /// The key to write with. Never an older one: someone who left may have it.
    pub fn current(&self, collection: &str) -> Option<&Secret> {
        self.keys.values().find(|(e, c, _)| *e == self.epoch && c == collection).map(|(_, _, k)| k)
    }
    /// Whether there is any key to write with.
    pub fn has_current(&self) -> bool {
        self.keys.values().any(|(e, ..)| *e == self.epoch)
    }
    pub fn key(&self, key_id: &Hash) -> Option<&Secret> {
        self.keys.get(key_id).map(|(_, _, k)| k)
    }
    pub fn collection_of(&self, key_id: &Hash) -> Option<&str> {
        self.keys.get(key_id).map(|(_, c, _)| c.as_str())
    }
    /// Whether an entry was sealed with a key of the current epoch.
    pub fn is_current(&self, key_id: &Hash) -> bool {
        self.keys.get(key_id).is_some_and(|(e, ..)| *e == self.epoch)
    }
}

/// An event that counts, with where it stands.
#[derive(Clone)]
pub struct Item {
    pub log: Id,
    pub seq: u64,
    pub collection: String,
    pub owner: LogOwner,
    pub rights: Rights,
    pub event: Event,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NoticeKind {
    /// Encrypted with a key this device does not have. Not damage.
    NoKey,
    /// The body was deleted; the header still proves the chain.
    Deleted,
    /// A valid entry that its author had no right to add.
    Ignored(&'static str),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub log: Id,
    pub seq: u64,
    pub kind: NoticeKind,
}

/// The log counts up to this entry and no further.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Damage {
    pub seq: u64,
    pub why: &'static str,
}

#[derive(Clone, Default)]
pub struct VaultRead {
    pub items: Vec<Item>,
    pub notices: Vec<Notice>,
    pub damaged: BTreeMap<Id, Damage>,
    /// Highest `seq` processed in each log, and the hash of that header.
    pub heads: BTreeMap<Id, (u64, Hash)>,
    pub clock: Clock,
}

impl VaultRead {
    pub fn is_damaged(&self) -> bool {
        !self.damaged.is_empty()
    }
    /// `seen` for the next event written here.
    pub fn seen(&self) -> BTreeMap<Id, u64> {
        self.heads.iter().map(|(log, (seq, _))| (*log, *seq)).collect()
    }
}

/// Checks and opens all entries of a vault. `entries` holds each log's entries in the order they are stored.
pub fn read_vault(vault: &Vault, ring: &KeyRing, entries: &BTreeMap<Id, Vec<Entry>>) -> VaultRead {
    let mut out = VaultRead::default();
    for (log, list) in entries {
        let Some(info) = vault.logs.get(log) else {
            out.damaged.insert(*log, Damage { seq: 0, why: "the vault does not know this log" });
            continue;
        };
        let mut next = (0u64, [0u8; 32]);
        for entry in list {
            match read_entry(vault, info, ring, *log, next, entry, &mut out) {
                Ok(()) => {
                    let hash = header_hash(&entry.header);
                    out.heads.insert(*log, (next.0, hash));
                    next = (next.0 + 1, hash);
                }
                Err(why) => {
                    out.damaged.insert(*log, Damage { seq: next.0, why });
                    break;
                }
            }
        }
    }
    rights::apply(&mut out);
    out
}

/// The checks of section 4.5, in their order. An error is damage.
fn read_entry(
    vault: &Vault,
    info: &LogInfo,
    ring: &KeyRing,
    log: Id,
    (seq, prev): (u64, Hash),
    entry: &Entry,
    out: &mut VaultRead,
) -> Result<(), &'static str> {
    let header = Header::decode(&entry.header).map_err(|_| "the header is not readable")?;
    if (header.log, header.seq, header.prev) != (log, seq, prev) {
        return Err("an entry is missing, repeated or moved");
    }
    entry.verify_signature(&info.sign_pk).map_err(|_| "the signature is not valid")?;
    let mut notice = |kind| out.notices.push(Notice { log, seq, kind });
    if !info.accepts(seq) {
        notice(NoticeKind::Ignored("written after its author's access ended or changed"));
        return Ok(());
    }
    entry.verify_body(&header).map_err(|_| "the content was changed")?;
    let Some(body) = &entry.body else {
        notice(NoticeKind::Deleted);
        return Ok(());
    };
    let Some((_, collection, key)) = ring.keys.get(&header.key_id) else {
        notice(NoticeKind::NoKey);
        return Ok(());
    };
    let plain = open_body(&header, body, key).map_err(|_| "the content cannot be decrypted")?;
    let plain = Zeroing(plain);
    let event = Event::decode(&plain.0).map_err(|_| "the content is not a valid event")?;
    if event.person != vault.id {
        return Err("the entry belongs to another person");
    }
    // Corrections and the like follow their target, which may be missing here; `rights` looks at them.
    if type_def(&event.kind).and_then(|t| t.collection).is_some_and(|c| c != collection) {
        return Err("the entry is in the wrong collection");
    }
    out.clock = out.clock.max(event.clock);
    out.items.push(Item {
        log,
        seq,
        collection: collection.clone(),
        owner: info.owner,
        rights: info.rights.clone(),
        event,
    });
    Ok(())
}

/// Overwrites the decrypted bytes when done.
struct Zeroing(Vec<u8>);
impl Drop for Zeroing {
    fn drop(&mut self) {
        self.0.iter_mut().for_each(|b| *b = std::hint::black_box(0));
    }
}
