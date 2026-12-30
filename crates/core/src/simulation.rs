//! What the simulator asks to check its claims. No client needs this.
use crate::{
    Core, Result,
    model::Person,
    sync::{held_back, open_entry, waiting},
};
use hl_account::{Account, LogOwner, build};
use hl_crypto::{Hash, entry::Header, keys, sign::SignPk};
use hl_log::KeyRing;
use hl_schema::{COLLECTIONS, Id, id_hex};
use hl_store::Backup;
use std::collections::{BTreeMap, BTreeSet};

impl Core {
    pub fn device_key(&self) -> SignPk {
        self.m.device.sign.public()
    }

    /// Entries of this device that wait to be sent, or until its role allows them.
    pub fn waiting(&mut self, person: &Id) -> Result<BTreeSet<String>> {
        let Core { db, m } = self;
        db.read(|tx| {
            let p = m.person(person)?;
            let opened = waiting(tx, person)?.into_iter().filter_map(|e| open_entry(p, &e));
            Ok(opened.map(|(_, event)| id_hex(&event.id)).collect())
        })
    }

    /// Entries that this device keeps until its role allows them.
    pub fn held_back(&mut self, person: &Id) -> Result<BTreeSet<Id>> {
        let Core { db, m } = self;
        db.read(|tx| {
            let p = m.person(person)?;
            let kept = held_back(tx, person)?;
            Ok(kept.iter().filter_map(|e| open_entry(p, e)).map(|(_, event)| event.id).collect())
        })
    }

    /// Devices that this one knows to be shut out of a record: their account or their owner removed them, and the
    /// key was changed or this device has to change it before it sends anything.
    pub fn shut_out(&mut self, person: &Id) -> Result<BTreeSet<SignPk>> {
        let Core { db, m } = self;
        db.read(|tx| {
            let p: &Person = m.person(person)?;
            let mut out = BTreeSet::new();
            let mut inside = BTreeSet::new();
            let writers = p.vault.logs.values().filter_map(|l| match l.owner {
                LogOwner::Account(a) => Some(a),
                LogOwner::App(_) => None,
            });
            for a in writers.collect::<BTreeSet<Hash>>() {
                let member = p.vault.member(&a);
                let log = tx.account_log(&a)?;
                for n in 1..=log.len() {
                    let then = Account::replay(&log[..n])?;
                    let now = m.accounts.get(&a);
                    for u in &then.unlockers {
                        let still = now.is_some_and(|n| n.unlocker(&u.sign_pk).is_some());
                        let changed = match member {
                            // `then` is the last state that lists the device, or an earlier one.
                            Some(m2) => !still && (a == m.me || Some(m2.account_epoch) == now.map(|n| n.epoch)),
                            None => !p.vault.needs_rotation,
                        };
                        if changed {
                            out.insert(u.sign_pk)
                        } else {
                            inside.insert(u.sign_pk)
                        };
                    }
                }
            }
            Ok(&out - &inside)
        })
    }

    /// Whether an app was disconnected from this record at some time.
    pub fn app_ended_before(&self, person: &Id, app: &Hash) -> Result<bool> {
        let mut logs = self.m.person(person)?.vault.logs.values();
        Ok(logs.any(|l| l.owner == LogOwner::App(*app) && l.closed.is_some()))
    }
    /// For an app: whether it got the keys of its collections for every epoch.
    pub fn app_has_every_key(&self, person: &Id) -> Result<bool> {
        let vault = &self.m.person(person)?.vault;
        let Some(app) = vault.app(&self.m.me) else { return Ok(false) };
        Ok(app.keys.len() == app.collections().len() * vault.epoch as usize)
    }

    /// The last entry of the vault log that this device knows.
    pub fn vault_seq(&self, person: &Id) -> Result<u64> {
        Ok(self.m.person(person)?.vault.head().seq)
    }

    /// Whether the account of this device was let into a vault again after an entry of its log, with a key that this
    /// device had. A device that its own account removed before that was not let in.
    pub fn let_in_after(&self, all: &Backup, vault: &Id, seq: u64) -> Result<bool> {
        let mine = self.device_key();
        let mut accounts: BTreeMap<Hash, Account> = BTreeMap::new();
        let mut had: BTreeSet<u32> = BTreeSet::new();
        for log in all.other_account_logs.iter().chain([&all.account_log]) {
            let last = Account::replay(log)?;
            for n in 1..=log.len() {
                let then = Account::replay(&log[..n])?;
                if then.id == self.m.me && then.unlocker(&mine).is_some() {
                    had.insert(then.epoch);
                }
            }
            accounts.insert(last.id, last);
        }
        for log in &all.vault_logs {
            let mut inside = true;
            for n in 1..=log.len() {
                let v = hl_account::Vault::replay(&log[..n], &accounts)?;
                if v.id != *vault {
                    break;
                }
                let member = v.member(&self.m.me);
                if !inside && v.head().seq > seq && member.is_some_and(|m| had.contains(&m.account_epoch)) {
                    return Ok(true);
                }
                inside = member.is_some();
            }
        }
        Ok(false)
    }

    /// Places of the entries that this device could open if the server gave it everything that anybody has.
    pub fn could_open(&self, all: &Backup) -> Result<BTreeSet<(Id, u64)>> {
        let mine = self.device_key();
        let logs = || all.other_account_logs.iter().chain([&all.account_log]);
        let mut accounts: BTreeMap<Hash, Account> = BTreeMap::new();
        for log in logs() {
            let a = Account::replay(log)?;
            accounts.insert(a.id, a);
        }
        let mut rings: Vec<KeyRing> = Vec::new();
        let ours = |l: &&Vec<_>| l.get(..1).is_some_and(|f| Account::replay(f).is_ok_and(|a| a.id == self.m.me));
        for log in logs().filter(ours) {
            // The last state of the account in which this device could open it.
            let states = (1..=log.len()).rev().filter_map(|n| Account::replay(&log[..n]).ok());
            let Some(last) = states.into_iter().find(|a| a.unlocker(&mine).is_some()) else { continue };
            let account_keys = build::open_account(&last, &self.m.device)?;
            for log in &all.vault_logs {
                let vault = hl_account::Vault::replay(log, &accounts)?;
                if let Ok(epochs) = build::open_vault(&vault, &self.m.me, &account_keys) {
                    // Every key it has, tried for every epoch: a key that was not really changed must show.
                    let mut ring = KeyRing::default();
                    for (_, key) in epochs.iter() {
                        for (epoch, c) in (1..=vault.epoch).flat_map(|e| COLLECTIONS.map(|c| (e, c))) {
                            ring.insert(epoch, c, keys::collection_key(key, &vault.id, c, epoch));
                        }
                    }
                    rings.push(ring);
                }
            }
        }
        let opens = |h: &Header| rings.iter().any(|r| r.key(&h.key_id).is_some());
        let headers = all.entries.iter().filter_map(|e| Header::decode(&e.header).ok());
        Ok(headers.filter(opens).map(|h| (h.log, h.seq)).collect())
    }

    /// Whether an entry is sealed under the newest key that this device knows.
    pub fn under_newest_key(&self, person: &Id, header: &[u8]) -> Result<bool> {
        Ok(self.m.person(person)?.ring.is_current(&Header::decode(header)?.key_id))
    }

    /// Where each entry of a record is stored, by event ID.
    pub fn places(&self, person: &Id) -> Result<BTreeMap<String, Vec<(Id, u64)>>> {
        let mut out: BTreeMap<String, Vec<(Id, u64)>> = BTreeMap::new();
        for i in &self.m.person(person)?.read.items {
            out.entry(id_hex(&i.event.id)).or_default().push((i.log, i.seq));
        }
        Ok(out)
    }
}
