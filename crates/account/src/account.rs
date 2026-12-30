use crate::{CHAIN, Error, Head, Result, SEALED, continues, ensure, epoch, kem_pk as read_kem_pk, sized};
use hl_crypto::{Hash, admin::SignedAdmin, hash::account_id, sign::SignPk};
use hl_schema::{Read, Value, cbor};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlockerKind {
    Device,
    Passkey,
    Recovery,
}

impl UnlockerKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Passkey => "passkey",
            Self::Recovery => "recovery",
        }
    }
    fn parse(s: &str) -> Result<Self> {
        Ok(match s {
            "device" => Self::Device,
            "passkey" => Self::Passkey,
            "recovery" => Self::Recovery,
            _ => return Err(Error::NewerVersion),
        })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Unlocker {
    pub kind: UnlockerKind,
    /// Readable by the server: `device-1`, never a name the user chose.
    pub label: String,
    pub kem_pk: Vec<u8>,
    pub sign_pk: SignPk,
    pub sealed_account_key: Vec<u8>,
    pub credential_id: Option<Vec<u8>>,
}

impl Unlocker {
    pub fn to_value(&self) -> Value {
        let mut fields = vec![
            ("kind", cbor::text(self.kind.as_str())),
            ("label", cbor::text(&self.label)),
            ("kem_pk", cbor::bytes(&self.kem_pk)),
            ("sign_pk", cbor::bytes(self.sign_pk)),
            ("sealed_account_key", cbor::bytes(&self.sealed_account_key)),
        ];
        fields.extend(self.credential_id.as_ref().map(|c| ("credential_id", cbor::bytes(c))));
        cbor::map(fields)
    }
    fn from_value(v: &Value) -> Result<Self> {
        let label = v.need("label")?.as_str()?.to_owned();
        ensure(!label.is_empty() && label.len() <= 40, "invalid label")?;
        let credential_id = v.get("credential_id").map(|c| c.as_blob().map(<[u8]>::to_vec)).transpose()?;
        ensure(credential_id.as_ref().is_none_or(|c| c.len() <= 1023), "invalid credential ID")?;
        Ok(Self {
            kind: UnlockerKind::parse(v.need("kind")?.as_str()?)?,
            label,
            kem_pk: read_kem_pk(v.need("kem_pk")?)?,
            sign_pk: v.need("sign_pk")?.as_fixed()?,
            sealed_account_key: sized(v.need("sealed_account_key")?, SEALED)?,
            credential_id,
        })
    }
}

/// When a signing key belonged to the account. Vault entries of the past are checked against this.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct KeyLife {
    pub kind: UnlockerKind,
    /// The epoch that began when the key was removed.
    pub removed_in: Option<u32>,
}

/// An account log, replayed and checked.
#[derive(Clone, PartialEq, Eq)]
pub struct Account {
    pub id: Hash,
    pub epoch: u32,
    pub unlockers: Vec<Unlocker>,
    /// KEM public key of each epoch, from epoch 1.
    pub kem_pks: Vec<Vec<u8>>,
    /// Each epoch's previous account key, encrypted under the new one; from epoch 2.
    pub chains: Vec<Vec<u8>>,
    pub keys: BTreeMap<SignPk, KeyLife>,
    pub head: Head,
    /// Length of all entries.
    pub bytes: u64,
}

impl Account {
    pub fn replay(log: &[SignedAdmin]) -> Result<Self> {
        let (first, rest) = log.split_first().ok_or(Error::Refused("the account log is empty"))?;
        let mut account = Self::genesis(first)?;
        rest.iter().try_for_each(|e| account.apply(e))?;
        Ok(account)
    }

    fn genesis(signed: &SignedAdmin) -> Result<Self> {
        let entry = signed.open()?;
        continues(None, &entry)?;
        ensure(entry.operation == "genesis", "the log does not begin with its first entry")?;
        let p = &entry.payload;
        ensure(epoch(p.need("epoch")?)? == 1, "an account begins with epoch 1")?;
        let unlockers = p.need("unlockers")?.as_list()?.iter().map(Unlocker::from_value).collect::<Result<Vec<_>>>()?;
        ensure(unlockers.first().is_some_and(|u| u.sign_pk == signed.signer), "not signed by the first unlocker")?;
        let keys: BTreeMap<_, _> =
            unlockers.iter().map(|u| (u.sign_pk, KeyLife { kind: u.kind, removed_in: None })).collect();
        ensure(keys.len() == unlockers.len(), "the same key twice")?;
        Ok(Self {
            id: account_id(&signed.entry),
            epoch: 1,
            unlockers,
            kem_pks: vec![read_kem_pk(p.need("kem_pk")?)?],
            chains: vec![],
            keys,
            head: Head { seq: 0, hash: signed.hash() },
            bytes: signed.entry.len() as u64,
        })
    }

    /// Checks one more entry and applies it. On an error nothing changes.
    pub fn apply(&mut self, signed: &SignedAdmin) -> Result<()> {
        let entry = signed.open()?;
        continues(Some(self.head), &entry)?;
        ensure(self.unlocker(&signed.signer).is_some(), "not signed by a current device, passkey or recovery file")?;
        let p = &entry.payload;
        match entry.operation.as_str() {
            "add_unlocker" => {
                ensure(epoch(p.need("epoch")?)? == self.epoch, "sealed for another epoch")?;
                let u = Unlocker::from_value(p.need("unlocker")?)?;
                // Also refuses a key that was removed: it may be in the wrong hands.
                ensure(!self.keys.contains_key(&u.sign_pk), "this key was already used")?;
                self.keys.insert(u.sign_pk, KeyLife { kind: u.kind, removed_in: None });
                self.unlockers.push(u);
            }
            "rotate" => self.rotate(&signed.signer, p)?,
            "genesis" => return Err(Error::Refused("a second first entry")),
            _ => return Err(Error::NewerVersion),
        }
        self.head = Head { seq: entry.seq, hash: signed.hash() };
        self.bytes += signed.entry.len() as u64;
        Ok(())
    }

    fn rotate(&mut self, signer: &SignPk, p: &Value) -> Result<()> {
        let new_epoch = epoch(p.need("epoch")?)?;
        ensure(self.epoch.checked_add(1) == Some(new_epoch), "the epoch does not follow the last one")?;
        let kem_pk = read_kem_pk(p.need("kem_pk")?)?;
        ensure(!self.kem_pks.contains(&kem_pk), "a new epoch needs a new key")?;
        let chain = sized(p.need("chain")?, CHAIN)?;
        let remove: BTreeSet<SignPk> =
            p.need("remove")?.as_list()?.iter().map(Read::as_fixed).collect::<Result<_, _>>()?;
        ensure(remove.iter().all(|k| self.unlocker(k).is_some()), "removes a key the account does not have")?;
        ensure(!remove.contains(signer), "a removed key cannot sign its own removal")?;
        let mut sealed = BTreeMap::new();
        for s in p.need("sealed")?.as_list()? {
            let key: SignPk = s.need("sign_pk")?.as_fixed()?;
            ensure(sealed.insert(key, sized(s.need("sealed_account_key")?, SEALED)?).is_none(), "sealed twice")?;
        }
        let mut unlockers: Vec<_> = self.unlockers.iter().filter(|u| !remove.contains(&u.sign_pk)).cloned().collect();
        ensure(sealed.len() == unlockers.len(), "the key must be sealed to every remaining unlocker and no other")?;
        for u in &mut unlockers {
            u.sealed_account_key = sealed
                .remove(&u.sign_pk)
                .ok_or(Error::Refused("the key must be sealed to every remaining unlocker and no other"))?;
        }
        for k in &remove {
            if let Some(life) = self.keys.get_mut(k) {
                life.removed_in = Some(new_epoch);
            }
        }
        self.unlockers = unlockers;
        self.epoch = new_epoch;
        self.kem_pks.push(kem_pk);
        self.chains.push(chain);
        Ok(())
    }

    pub fn unlocker(&self, key: &SignPk) -> Option<&Unlocker> {
        self.unlockers.iter().find(|u| u.sign_pk == *key)
    }
    pub fn kem_pk(&self) -> &[u8] {
        self.kem_pks.last().map_or(&[], Vec::as_slice)
    }
    /// The account epoch a KEM key belongs to.
    pub fn epoch_of(&self, kem_pk: &[u8]) -> Option<u32> {
        self.kem_pks.iter().position(|k| k == kem_pk).map(|i| i as u32 + 1)
    }
    /// Whether this device key still belonged to the account in that epoch.
    pub fn is_device_in(&self, key: &SignPk, epoch: u32) -> bool {
        self.keys
            .get(key)
            .is_some_and(|l| l.kind == UnlockerKind::Device && l.removed_in.is_none_or(|removed| removed > epoch))
    }
    /// The next free label of a kind: `device-2` after `device-1`. Labels of removed unlockers are not reused.
    pub fn next_label(&self, kind: UnlockerKind) -> String {
        let used = self.keys.values().filter(|l| l.kind == kind).count();
        format!("{}-{}", kind.as_str(), used + 1)
    }
}
