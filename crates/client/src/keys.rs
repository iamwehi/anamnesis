//! Which keys this principal holds, and how new ones are made and sealed for others.
use crate::{ClientError, Result, db};
use anamnesis_crypto::{ACCOUNT_PRINCIPAL, AccountKey, CollectionKey, PrincipalSecret};
use anamnesis_protocol::{Access, B64, Grant, Manifest, PrincipalCert, PrincipalKind, WrappedKey};
use hkdf::Hkdf;
use rusqlite::Connection;
use sha2::Sha256;
use std::collections::{BTreeMap, HashMap};
use zeroize::Zeroizing;

pub const COLLECTIONS: [&str; 3] = ["general", "sensitive", "wearable_raw"];

/// This device or agent, once it belongs to an account.
#[derive(Clone)]
pub struct Me {
    pub account: String,
    pub principal: String,
    pub kind: PrincipalKind,
    /// Pinned when the account was made, unlocked or joined.
    pub account_sign_public: String,
    pub secret: PrincipalSecret,
    /// Devices only.
    pub account_key: Option<AccountKey>,
    /// False until the user has compared the account's fingerprint with the approving device.
    pub confirmed: bool,
}
impl Me {
    pub fn is_agent(&self) -> bool {
        self.kind == PrincipalKind::Agent
    }
    pub fn device_key(&self) -> Result<&AccountKey> {
        self.account_key.as_ref().ok_or_else(|| ClientError::NotAllowed("only a device can do this".into()))
    }
}

pub fn derive(secret: &AccountKey, purpose: &str) -> Result<Zeroizing<[u8; 32]>> {
    let mut out = Zeroizing::new([0; 32]);
    let bytes = Zeroizing::new(secret.to_bytes());
    Hkdf::<Sha256>::new(None, &*bytes)
        .expand(format!("anamnesis/client/v1/{purpose}").as_bytes(), &mut *out)
        .map_err(|_| ClientError::Other("a key could not be derived".into()))?;
    Ok(out)
}

pub fn purpose(collection: &str, version: u32) -> String {
    format!("collection:{collection}:{version}")
}
fn parse_purpose(purpose: &str) -> Option<(&str, u32)> {
    let (name, version) = purpose.strip_prefix("collection:")?.split_once(':')?;
    Some((name, version.parse().ok()?))
}

/// Collection keys by name and version.
#[derive(Default, Clone)]
pub struct Keyring(HashMap<String, BTreeMap<u32, CollectionKey>>);
impl Keyring {
    pub fn fresh() -> Self {
        let mut ring = Self::default();
        for c in COLLECTIONS {
            ring.add(c, 1, CollectionKey::generate());
        }
        ring
    }
    pub fn add(&mut self, collection: &str, version: u32, key: CollectionKey) {
        self.0.entry(collection.into()).or_default().entry(version).or_insert(key);
    }
    pub fn get(&self, collection: &str, version: u32) -> Option<&CollectionKey> {
        self.0.get(collection)?.get(&version)
    }
    pub fn latest(&self, collection: &str) -> Option<(u32, &CollectionKey)> {
        self.0.get(collection)?.last_key_value().map(|(v, k)| (*v, k))
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    /// Newest first.
    pub fn all(&self, collection: &str) -> impl Iterator<Item = &CollectionKey> {
        self.0.get(collection).into_iter().flat_map(|m| m.values().rev())
    }
    fn each(&self) -> impl Iterator<Item = (&str, u32, &CollectionKey)> {
        self.0.iter().flat_map(|(c, m)| m.iter().map(move |(v, k)| (c.as_str(), *v, k)))
    }
    /// Every key that `cert` may hold, sealed to it and signed by the account key.
    pub fn wrap_for(&self, account_key: &AccountKey, cert: &PrincipalCert) -> Result<Vec<WrappedKey>> {
        self.each()
            .filter(|(c, ..)| db::may_read(cert, c))
            .map(|(c, v, key)| wrap(account_key, cert, &purpose(c, v), &Zeroizing::new(key.to_bytes())))
            .collect()
    }
    /// Every key, under the account key itself, for a phone that signs in later.
    pub fn account_copies(&self, account_key: &AccountKey, account: &str) -> Result<Vec<WrappedKey>> {
        let copy = |(c, v, key): (&str, u32, &CollectionKey)| account_key.wrap_collection_key(account, &purpose(c, v), &Zeroizing::new(key.to_bytes()));
        self.each().map(copy).collect::<Result<_, _>>().map_err(|_| ClientError::Integrity("a key cannot be sealed".into()))
    }
    /// Only the keys that the manifest names. There can be several copies of one: whoever holds the account key can
    /// add a false one, but not take a good one away.
    pub fn open_account_copies(account_key: &AccountKey, account: &str, wraps: &[WrappedKey], manifest: &Manifest) -> Self {
        let mut ring = Self::default();
        for w in wraps.iter().filter(|w| w.principal == ACCOUNT_PRINCIPAL) {
            if let Some((collection, version)) = parse_purpose(&w.purpose)
                && let Ok(key) = account_key.unwrap_collection_key(account, w)
                && let key = CollectionKey::from_bytes(key)
                && manifest.keys.get(collection).and_then(|ids| ids.get((version as usize).checked_sub(1)?)) == Some(&Some(key.key_id()))
            {
                ring.add(collection, version, key);
            }
        }
        ring
    }
    /// Opens the keys sealed to one principal. Those without the account's signature are left out.
    pub fn open<'a>(account: &str, account_sign_public: &str, secret: &PrincipalSecret, wraps: impl Iterator<Item = &'a WrappedKey>) -> Self {
        let mut ring = Self::default();
        for w in wraps {
            if let Some((collection, version)) = parse_purpose(&w.purpose)
                && let Ok(key) = secret.unwrap_signed_key(account, account_sign_public, w)
            {
                ring.add(collection, version, CollectionKey::from_bytes(key));
            }
        }
        ring
    }
    pub fn load(db: &Connection, me: &Me) -> Result<Self> {
        let mut q = db.prepare_cached("SELECT purpose, sealed FROM wraps")?;
        let wraps = q
            .query_map([], |r| Ok(WrappedKey { principal: me.principal.clone(), purpose: r.get(0)?, sealed: r.get(1)? }))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Self::open(&me.account, &me.account_sign_public, &me.secret, wraps.iter()))
    }
    /// For a manifest: the ids of all versions, oldest first. None for a version that is not in here, which is lost.
    pub fn ids(&self) -> BTreeMap<String, Vec<Option<B64>>> {
        let ids = |m: &BTreeMap<u32, CollectionKey>| (1..=m.last_key_value().map_or(0, |(v, _)| *v)).map(|v| m.get(&v).map(CollectionKey::key_id)).collect();
        self.0.iter().map(|(c, m)| (c.clone(), ids(m))).collect()
    }
    /// The keys of the manifest that are not in here, without the lost ones.
    pub fn missing(&self, manifest: &Manifest) -> Vec<(String, u32)> {
        let all = manifest.keys.iter().flat_map(|(c, ids)| (1..).zip(ids).map(move |(v, id)| (c, v, id)));
        all.filter(|(c, v, id)| id.is_some() && self.get(c, *v).is_none()).map(|(c, v, _)| (c.clone(), v)).collect()
    }
    /// The signed manifest names every key. The server must not swap one or hold one back.
    pub fn check(&self, manifest: &Manifest, may_read: impl Fn(&str) -> bool) -> Result<()> {
        for (collection, ids) in manifest.keys.iter().filter(|(c, _)| may_read(c)) {
            for (version, id) in (1..).zip(ids).filter_map(|(v, id)| Some((v, id.as_ref()?))) {
                match self.get(collection, version) {
                    None => return Err(ClientError::Integrity("an encryption key was held back".into())),
                    Some(key) if key.key_id() != *id => return Err(ClientError::Integrity("an encryption key was replaced".into())),
                    Some(_) => {}
                }
            }
        }
        let listed = |c: &str, v: u32| manifest.keys.get(c).is_some_and(|ids| (1..=ids.len()).contains(&(v as usize)));
        if self.each().any(|(c, v, _)| !listed(c, v)) {
            return Err(ClientError::Integrity("an encryption key is not in the account's signed list".into()));
        }
        Ok(())
    }
}

pub fn wrap(account_key: &AccountKey, cert: &PrincipalCert, purpose: &str, key: &[u8; 32]) -> Result<WrappedKey> {
    account_key.wrap_key(&cert.account, &cert.principal, &cert.kem_public, purpose, key).map_err(|_| ClientError::Integrity("a key cannot be sealed".into()))
}

pub fn full_grants() -> Vec<Grant> {
    COLLECTIONS.iter().map(|c| Grant { collection: (*c).into(), access: Access::Full }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A thief can add copies, and the server can send the ones of another time.
    #[test]
    fn only_the_listed_keys_count_wherever_they_are() {
        let account_key = AccountKey::generate();
        let copies = |ring: &Keyring| ring.account_copies(&account_key, "account").unwrap();
        let (good, junk, mut later) = (Keyring::fresh(), Keyring::fresh(), Keyring::default());
        later.add("general", 2, CollectionKey::generate());
        let manifest = Manifest { account: "account".into(), epoch: 1, certs: vec![], revocations: vec![], keys: good.ids(), previous: None, log_seq: 0, log_hash: String::new(), issued_at: 0 };
        for wraps in [[copies(&junk), copies(&good), copies(&later)].concat(), [copies(&good), copies(&junk)].concat()] {
            let found = Keyring::open_account_copies(&account_key, "account", &wraps, &manifest);
            assert_eq!((found.ids(), found.missing(&manifest)), (good.ids(), vec![]));
        }
        assert_eq!(Keyring::open_account_copies(&account_key, "account", &copies(&junk), &manifest).missing(&manifest).len(), 3);
    }
}
