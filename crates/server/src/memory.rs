//! Storage in memory, for the simulator and for tests.
use crate::storage::*;
use hl_crypto::{Hash, admin::SignedAdmin, entry::Entry, sha256, sign::SignPk};
use hl_schema::Id;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::Arc,
};
use tokio::sync::{Mutex, OwnedMutexGuard};

#[derive(Clone, Default)]
struct Account {
    log: Vec<SignedAdmin>,
    deleted: bool,
}
#[derive(Clone, Default)]
struct Vault {
    cursor: u64,
    log: Vec<SignedAdmin>,
    members: BTreeMap<Hash, MemberRow>,
    entries: BTreeMap<(Id, u64), (u64, Entry)>,
    order: BTreeMap<u64, (Id, u64)>,
    blobs: BTreeMap<Id, BlobRow>,
    log_bytes: BTreeMap<Id, u64>,
}
/// Every table is shared until it is changed, so that a transaction copies only what it touches.
#[derive(Clone, Default)]
struct Data {
    accounts: BTreeMap<Hash, Arc<Account>>,
    vaults: BTreeMap<Id, Arc<Vault>>,
    push: BTreeMap<(Hash, SignPk), PushRow>,
    timers: BTreeMap<(Id, SignPk), TimerRow>,
    pairings: BTreeMap<Id, PairingRow>,
    passkeys: BTreeMap<Vec<u8>, PasskeyRow>,
    usage: BTreeMap<(Hash, String), u64>,
    deleted: BTreeSet<Hash>,
    nonces: BTreeMap<(SignPk, [u8; 16]), u64>,
}

#[derive(Clone, Default)]
pub struct Memory(Arc<Mutex<Data>>);

impl Memory {
    /// The same content a second time, for a simulated server that shows an old state or two histories.
    pub async fn copy(&self) -> Self {
        Self(Arc::new(Mutex::new(self.0.lock().await.clone())))
    }
}

impl Storage for Memory {
    type Tx = MemoryTx;
    async fn begin(&self) -> Result<MemoryTx> {
        let shared = self.0.clone().lock_owned().await;
        Ok(MemoryTx { data: shared.clone(), shared })
    }
    async fn begin_read(&self) -> Result<MemoryTx> {
        self.begin().await
    }
}

/// Holds the lock on everything: one transaction at a time.
pub struct MemoryTx {
    data: Data,
    shared: OwnedMutexGuard<Data>,
}

impl MemoryTx {
    fn vault(&mut self, id: &Id) -> Option<&mut Vault> {
        self.data.vaults.get_mut(id).map(Arc::make_mut)
    }
}

impl Tx for MemoryTx {
    async fn commit(mut self) -> Result<()> {
        *self.shared = std::mem::take(&mut self.data);
        Ok(())
    }
    async fn rollback(self) {}

    async fn account_log(&mut self, id: &Hash, from: u64) -> Result<Option<Vec<SignedAdmin>>> {
        Ok(self.data.accounts.get(id).map(|a| a.log.iter().skip(from as usize).cloned().collect()))
    }
    async fn account_page(&mut self, id: &Hash, from: u64, bytes: u64) -> Result<Option<Vec<SignedAdmin>>> {
        Ok(self.data.accounts.get(id).map(|a| page(&a.log, from, bytes)))
    }
    async fn is_deleted(&mut self, id: &Hash) -> Result<bool> {
        Ok(self.data.accounts.get(id).is_some_and(|a| a.deleted))
    }
    async fn lock_account(&mut self, _: &Hash) -> Result<()> {
        Ok(())
    }
    async fn create_account(&mut self, id: &Hash) -> Result<()> {
        self.data.accounts.insert(*id, Arc::default());
        Ok(())
    }
    async fn append_account(&mut self, id: &Hash, _: u64, entry: &SignedAdmin) -> Result<()> {
        if let Some(a) = self.data.accounts.get_mut(id) {
            Arc::make_mut(a).log.push(entry.clone());
        }
        Ok(())
    }
    async fn delete_account(&mut self, id: &Hash) -> Result<()> {
        if let Some(a) = self.data.accounts.get_mut(id) {
            Arc::make_mut(a).deleted = true;
        }
        self.data.deleted.insert(sha256(id));
        self.data.push.retain(|_, p| p.account != *id);
        self.data.passkeys.retain(|_, p| p.account != *id);
        self.data.usage.retain(|(a, _), _| a != id);
        Ok(())
    }
    async fn purge_accounts(&mut self) -> Result<()> {
        let vaults = &self.data.vaults;
        self.data.accounts.retain(|id, a| !a.deleted || vaults.values().any(|v| v.members.contains_key(id)));
        Ok(())
    }

    async fn was_deleted(&mut self, id: &[u8]) -> Result<bool> {
        Ok(self.data.deleted.contains(&sha256(id)))
    }

    async fn add_nonce(&mut self, key: &SignPk, nonce: &[u8; 16], until: u64) -> Result<()> {
        self.data.nonces.insert((*key, *nonce), until);
        Ok(())
    }
    async fn has_nonce(&mut self, key: &SignPk, nonce: &[u8; 16]) -> Result<bool> {
        Ok(self.data.nonces.contains_key(&(*key, *nonce)))
    }
    async fn delete_old_nonces(&mut self, now: u64) -> Result<()> {
        self.data.nonces.retain(|_, until| *until >= now);
        Ok(())
    }

    async fn vaults_of(&mut self, id: &Hash) -> Result<Vec<(Id, bool)>> {
        let mine =
            |(v, vault): (&Id, &Arc<Vault>)| vault.members.get(id).filter(|m| m.current).map(|m| (*v, m.accepted));
        Ok(self.data.vaults.iter().filter_map(mine).collect())
    }
    async fn app_key(&mut self, id: &Hash) -> Result<Option<SignPk>> {
        let mut rows = self.data.vaults.values().filter_map(|v| v.members.get(id));
        Ok(rows.find(|m| m.app_key.is_some()).and_then(|m| m.app_key))
    }
    async fn members(&mut self, vault: &Id) -> Result<Vec<MemberRow>> {
        Ok(self.data.vaults.get(vault).map(|v| v.members.values().cloned().collect()).unwrap_or_default())
    }
    async fn create_vault(&mut self, id: &Id) -> Result<()> {
        self.data.vaults.insert(*id, Arc::default());
        Ok(())
    }
    async fn vault_cursor(&mut self, id: &Id, _: bool) -> Result<Option<u64>> {
        Ok(self.data.vaults.get(id).map(|v| v.cursor))
    }
    async fn set_vault_cursor(&mut self, id: &Id, cursor: u64) -> Result<()> {
        if let Some(v) = self.vault(id) {
            v.cursor = cursor;
        }
        Ok(())
    }
    async fn vault_log(&mut self, id: &Id, from: u64) -> Result<Vec<SignedAdmin>> {
        Ok(self.data.vaults.get(id).map(|v| v.log.iter().skip(from as usize).cloned().collect()).unwrap_or_default())
    }
    async fn vault_page(&mut self, id: &Id, from: u64, bytes: u64) -> Result<Vec<SignedAdmin>> {
        Ok(self.data.vaults.get(id).map(|v| page(&v.log, from, bytes)).unwrap_or_default())
    }
    async fn append_vault(&mut self, id: &Id, _: u64, entry: &SignedAdmin) -> Result<()> {
        if let Some(v) = self.vault(id) {
            v.log.push(entry.clone());
        }
        Ok(())
    }
    async fn set_members(&mut self, vault: &Id, rows: &[MemberRow]) -> Result<()> {
        if let Some(v) = self.vault(vault) {
            v.members.values_mut().for_each(|m| m.current = false);
            v.members.extend(rows.iter().map(|r| (r.id, r.clone())));
        }
        Ok(())
    }
    async fn delete_vault(&mut self, id: &Id) -> Result<()> {
        self.data.vaults.remove(id);
        self.data.deleted.insert(sha256(id));
        self.data.timers.retain(|_, t| t.vault != *id);
        Ok(())
    }

    async fn entries(&mut self, vault: &Id, after: u64, limit: u64) -> Result<Vec<(u64, Entry)>> {
        let Some(v) = self.data.vaults.get(vault) else { return Ok(vec![]) };
        let keys = v.order.range(after.saturating_add(1)..).take(limit as usize);
        Ok(keys.filter_map(|(c, k)| Some((*c, v.entries.get(k)?.1.clone()))).collect())
    }
    async fn entry(&mut self, vault: &Id, log: &Id, seq: u64) -> Result<Option<Entry>> {
        Ok(self.data.vaults.get(vault).and_then(|v| v.entries.get(&(*log, seq))).map(|e| e.1.clone()))
    }
    async fn last_entry(&mut self, vault: &Id, log: &Id) -> Result<Option<(u64, Entry)>> {
        let Some(v) = self.data.vaults.get(vault) else { return Ok(None) };
        Ok(v.entries.range((*log, 0)..=(*log, u64::MAX)).next_back().map(|((_, seq), e)| (*seq, e.1.clone())))
    }
    async fn add_entry(&mut self, vault: &Id, log: &Id, seq: u64, cursor: u64, entry: &Entry) -> Result<()> {
        if let Some(v) = self.vault(vault) {
            v.entries.insert((*log, seq), (cursor, entry.clone()));
            v.order.insert(cursor, (*log, seq));
        }
        Ok(())
    }
    async fn delete_body(&mut self, vault: &Id, log: &Id, seq: u64, cursor: u64) -> Result<()> {
        let Some(v) = self.vault(vault) else { return Ok(()) };
        if let Some((old, e)) = v.entries.get_mut(&(*log, seq)) {
            e.body = None;
            v.order.remove(old);
            v.order.insert(cursor, (*log, seq));
            *old = cursor;
        }
        Ok(())
    }

    async fn log_bytes(&mut self, vault: &Id) -> Result<Vec<(Id, u64)>> {
        let list = |v: &Arc<Vault>| v.log_bytes.iter().map(|(log, n)| (*log, *n)).collect();
        Ok(self.data.vaults.get(vault).map(list).unwrap_or_default())
    }
    async fn set_log_bytes(&mut self, vault: &Id, log: &Id, bytes: u64) -> Result<()> {
        if let Some(v) = self.vault(vault) {
            v.log_bytes.insert(*log, bytes);
        }
        Ok(())
    }

    async fn blob(&mut self, vault: &Id, id: &Id) -> Result<Option<BlobRow>> {
        Ok(self.data.vaults.get(vault).and_then(|v| v.blobs.get(id)).cloned())
    }
    async fn blobs(&mut self, vault: &Id) -> Result<Vec<String>> {
        let names = |v: &Arc<Vault>| v.blobs.values().map(|b| b.object.clone()).collect();
        Ok(self.data.vaults.get(vault).map(names).unwrap_or_default())
    }
    async fn blob_bytes(&mut self, account: &Hash) -> Result<u64> {
        let all = self.data.vaults.values().flat_map(|v| v.blobs.values());
        Ok(all.filter(|b| b.account == *account).map(|b| b.size).sum())
    }
    async fn add_blob(&mut self, vault: &Id, id: &Id, row: &BlobRow) -> Result<()> {
        if let Some(v) = self.vault(vault) {
            v.blobs.insert(*id, row.clone());
        }
        Ok(())
    }
    async fn delete_blob(&mut self, vault: &Id, id: &Id) -> Result<()> {
        if let Some(v) = self.vault(vault) {
            v.blobs.remove(id);
        }
        Ok(())
    }

    async fn set_push(&mut self, row: &PushRow) -> Result<()> {
        self.data.push.retain(|_, p| p.token != row.token);
        self.data.push.insert((row.account, row.key), row.clone());
        Ok(())
    }
    async fn push_of(&mut self, accounts: &[Hash]) -> Result<Vec<PushRow>> {
        Ok(self.data.push.values().filter(|p| accounts.contains(&p.account)).cloned().collect())
    }
    async fn delete_push(&mut self, account: &Hash, key: &SignPk) -> Result<()> {
        self.data.push.remove(&(*account, *key));
        Ok(())
    }

    async fn add_timer(&mut self, row: &TimerRow) -> Result<()> {
        self.data.timers.entry((row.id, row.device)).or_insert_with(|| row.clone());
        Ok(())
    }
    async fn timers(&mut self, id: &Id) -> Result<Vec<TimerRow>> {
        Ok(self.data.timers.values().filter(|t| t.id == *id).cloned().collect())
    }
    async fn timer_count(&mut self, vault: &Id, creator: &Hash) -> Result<u64> {
        Ok(self.data.timers.values().filter(|t| t.vault == *vault && t.creator == *creator).count() as u64)
    }
    async fn delete_timer(&mut self, id: &Id, cancel_hash: &Hash) -> Result<()> {
        self.data.timers.retain(|_, t| t.id != *id || t.cancel_hash != *cancel_hash);
        Ok(())
    }
    async fn delete_timers_by(&mut self, vault: &Id, device: &SignPk, now: u64) -> Result<()> {
        let mine = |t: &TimerRow| t.vault == *vault && t.device == *device && t.fire > now && t.tries == 0;
        self.data.timers.retain(|_, t| !mine(t));
        Ok(())
    }
    async fn delete_timers_of(&mut self, vault: &Id) -> Result<()> {
        self.data.timers.retain(|_, t| t.vault != *vault);
        Ok(())
    }
    async fn take_due_timers(&mut self, now: u64, limit: u64) -> Result<Vec<TimerRow>> {
        let due = self.data.timers.values_mut().filter(|t| t.fire <= now).take(limit as usize);
        let put_off = |t: &mut TimerRow| {
            t.fire = now + wait_after(t.tries);
            t.tries += 1;
            t.clone()
        };
        Ok(due.map(put_off).collect())
    }
    async fn finish_timer(&mut self, id: &Id, device: &SignPk, failed: &[Hash]) -> Result<()> {
        if failed.is_empty() {
            self.data.timers.remove(&(*id, *device));
        } else if let Some(t) = self.data.timers.get_mut(&(*id, *device)) {
            t.accounts = failed.to_vec();
        }
        Ok(())
    }

    async fn add_pairing(&mut self, id: &Id, row: &PairingRow) -> Result<bool> {
        if self.data.pairings.contains_key(id) {
            return Ok(false);
        }
        self.data.pairings.insert(*id, row.clone());
        Ok(true)
    }
    async fn pairing(&mut self, id: &Id) -> Result<Option<PairingRow>> {
        Ok(self.data.pairings.get(id).cloned())
    }
    async fn set_pairing_reply(&mut self, id: &Id, reply: &[u8]) -> Result<()> {
        if let Some(p) = self.data.pairings.get_mut(id) {
            p.reply = Some(reply.to_vec());
        }
        Ok(())
    }
    async fn delete_pairing(&mut self, id: &Id) -> Result<()> {
        self.data.pairings.remove(id);
        Ok(())
    }
    async fn delete_old_pairings(&mut self, now: u64) -> Result<()> {
        self.data.pairings.retain(|_, p| p.expires > now);
        Ok(())
    }

    async fn add_passkey(&mut self, row: &PasskeyRow) -> Result<()> {
        self.data.passkeys.insert(row.credential_id.clone(), row.clone());
        Ok(())
    }
    async fn passkey(&mut self, credential_id: &[u8]) -> Result<Option<PasskeyRow>> {
        Ok(self.data.passkeys.get(credential_id).cloned())
    }
    async fn passkeys_of(&mut self, account: &Hash) -> Result<Vec<PasskeyRow>> {
        Ok(self.data.passkeys.values().filter(|p| p.account == *account).cloned().collect())
    }
    async fn set_passkey_data(&mut self, credential_id: &[u8], data: &str) -> Result<()> {
        if let Some(p) = self.data.passkeys.get_mut(credential_id) {
            p.data = data.into();
        }
        Ok(())
    }
    async fn delete_passkey(&mut self, account: &Hash, credential_id: &[u8]) -> Result<()> {
        self.data.passkeys.retain(|id, p| id != credential_id || p.account != *account);
        Ok(())
    }

    async fn add_usage(&mut self, account: &Hash, month: &str, amount: u64) -> Result<u64> {
        let sum = self.data.usage.entry((*account, month.into())).or_default();
        *sum += amount;
        Ok(*sum)
    }
}

fn page(log: &[SignedAdmin], from: u64, bytes: u64) -> Vec<SignedAdmin> {
    let mut before = 0;
    let fits = |e: &&SignedAdmin| {
        let fits = before < bytes;
        before += e.entry.len() as u64;
        fits
    };
    log.iter().skip(from as usize).take_while(fits).cloned().collect()
}
