use super::*;
use crate::{
    LOG_PAGE, MAX_ALL_LOGS, MAX_INVITATIONS, MAX_LOGS, MAX_MEMBERS, MAX_VAULT_ENTRY, MAX_VAULTS, MAX_WRITTEN,
    MAX_WRITTEN_BY_OWNER, cache, storage::MemberRow,
};
use hl_account::LogOwner;
use std::collections::{BTreeMap, BTreeSet};

/// Everyone that the given states name. An account that was added and removed at once must be known, too: without its
/// log nobody could check the vault again.
#[derive(Default)]
struct Named(BTreeMap<Hash, MemberRow>);
impl Named {
    fn add(&mut self, vault: &Vault) {
        let member = |id, app_key| MemberRow { id, app_key, current: false, accepted: false };
        self.0.extend(vault.members.iter().map(|m| (m.account, member(m.account, None))));
        self.0.extend(vault.apps.iter().map(|a| (a.app_id, member(a.app_id, Some(a.sign_pk)))));
    }
    fn rows(mut self, now: &Vault) -> Vec<MemberRow> {
        self.add(now);
        for m in &now.members {
            if let Some(row) = self.0.get_mut(&m.account) {
                (row.current, row.accepted) = (true, has_log(now, &m.account));
            }
        }
        for a in &now.apps {
            if let Some(row) = self.0.get_mut(&a.app_id) {
                (row.current, row.accepted) = (true, true);
            }
        }
        self.0.into_values().collect()
    }
}
fn check_size(entries: &[SignedAdmin]) -> Result<()> {
    for e in entries.iter().filter(|e| e.entry.len() > MAX_VAULT_ENTRY) {
        if e.open()?.operation != "grant_app" {
            return Err(Failure::new(413, "too_large"));
        }
    }
    Ok(())
}
fn has_log(vault: &Vault, account: &Hash) -> bool {
    vault.logs.values().any(|l| l.owner == LogOwner::Account(*account))
}

impl<S: Storage> Server<S> {
    pub(super) async fn vaults(&self, tx: &mut S::Tx, who: &Who) -> Result<Response> {
        let mut out = Vec::new();
        for (id, _) in tx.vaults_of(&who.id()).await? {
            let cursor = tx.vault_cursor(&id, false).await?.unwrap_or(0);
            // One vault that cannot be read must not keep the others from syncing.
            let seq = match self.vault(tx, &id).await {
                Ok(v) => v.head().seq,
                Err(_) => (tx.vault_log(&id, 0).await?.len() as u64).saturating_sub(1),
            };
            out.push(cbor::map([("vault", cbor::bytes(id)), ("seq", cbor::uint(seq)), ("cursor", cbor::uint(cursor))]));
        }
        Ok(Response::cbor(&cbor::array(out)))
    }

    pub(super) async fn create_vault(
        &self,
        tx: &mut S::Tx,
        after: &mut After,
        account: &Account,
        r: &Request,
    ) -> Result<Response> {
        let (seq, entries) = admin_entries(&r.body)?;
        let (0, Some(first)) = (seq, entries.first()) else { return Err(Failure::bad("not_a_first_entry")) };
        let id: Id = first.open()?.payload.need("vault")?.as_fixed()?;
        check_size(&entries)?;
        if tx.vault_cursor(&id, true).await?.is_some() {
            // Sent again, perhaps with more entries. Someone else's vault looks like any taken ID.
            let stored = tx.vault_log(&id, 0).await?;
            if stored.first() != Some(first) {
                return Err(Failure::conflict("exists"));
            }
            let who = Who::Account(self.fresh(tx, account).await?);
            return self.extend_vault(tx, after, &who, r, id, 0, entries).await;
        }
        if tx.was_deleted(&id).await? {
            return Err(Failure::conflict("deleted"));
        }
        let mut accounts = cache::Accounts::default();
        let mut vault = None;
        let mut named = Named::default();
        tx.create_vault(&id).await?;
        for (seq, entry) in entries.iter().enumerate() {
            let next = self.apply(tx, vault, &mut accounts, entry).await?;
            tx.append_vault(&id, seq as u64, entry).await?;
            named.add(&next);
            vault = Some(next);
        }
        let vault = vault.ok_or(Failure::bad("batch_size"))?;
        if vault.member(&account.id).is_none() {
            return Err(Failure::new(403, "not_a_member"));
        }
        if !has_log(&vault, &account.id) {
            return Err(Failure::bad("no_log"));
        }
        self.check_closed(tx, &id, None, &vault).await?;
        self.check_vault(tx, None, &vault).await?;
        tx.set_members(&id, &named.rows(&vault)).await?;
        self.hint(tx, after, id, 0).await?;
        Ok(Response::ok())
    }

    async fn fresh(&self, tx: &mut S::Tx, account: &Account) -> Result<Arc<Account>> {
        self.account(tx, &account.id).await?.ok_or(Failure::not_found())
    }

    pub(super) async fn append_vault(
        &self,
        tx: &mut S::Tx,
        after: &mut After,
        who: &Who,
        r: &Request,
        id: Id,
    ) -> Result<Response> {
        let (seq, entries) = admin_entries(&r.body)?;
        self.extend_vault(tx, after, who, r, id, seq, entries).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn extend_vault(
        &self,
        tx: &mut S::Tx,
        after: &mut After,
        who: &Who,
        r: &Request,
        id: Id,
        seq: u64,
        entries: Vec<SignedAdmin>,
    ) -> Result<Response> {
        let cursor = tx.vault_cursor(&id, true).await?.ok_or(Failure::not_found())?;
        check_size(&entries)?;
        let (old, _) = self.vault_for(tx, who, &id).await?;
        let stored = tx.vault_log(&id, seq).await?;
        let new = new_entries(seq, entries, &stored, old.head().seq + 1)?;
        if new.is_empty() {
            return Ok(Response::ok());
        }
        let mut accounts = self.accounts_of(tx, &id).await?;
        let mut vault = (*old).clone();
        let mut named = Named::default();
        for entry in &new {
            vault = self.apply(tx, Some(vault), &mut accounts, entry).await?;
            tx.append_vault(&id, vault.head().seq, entry).await?;
            named.add(&vault);
        }
        // Whoever closes a log decides which of its entries count, so they must know all of them.
        if let Some(seen) = cbor::decode(&r.body)?.get("cursor")
            && seen.as_u64()? != cursor
        {
            return Err(Failure::conflict("entries_moved").with("cursor", cbor::uint(cursor)));
        }
        self.check_closed(tx, &id, Some(&old), &vault).await?;
        self.check_vault(tx, Some(&old), &vault).await?;
        tx.set_members(&id, &named.rows(&vault)).await?;
        // Timers stay, although their IDs come from the old key: only the device that set one can set it again, and
        // until then its alert must not be lost. Members know the old keys and can cancel them.
        self.hint(tx, after, id, cursor).await?;
        Ok(Response::ok())
    }

    /// A log is closed at an entry that is stored. Otherwise every client would think that we hide the rest.
    async fn check_closed(&self, tx: &mut S::Tx, id: &Id, old: Option<&Vault>, new: &Vault) -> Result<()> {
        for (log, info) in &new.logs {
            let before = old.and_then(|o| o.logs.get(log)).and_then(|l| l.closed);
            if let Some(last) = info.closed.filter(|_| info.closed != before) {
                let stored = tx.last_entry(id, log).await?.map_or(-1, |(seq, _)| seq as i64);
                if last > stored {
                    return Err(Failure::conflict("closed_too_late").with("log", cbor::bytes(log)));
                }
            }
        }
        Ok(())
    }

    /// The vault log. Someone who was removed still gets it up to that entry: it proves that we hide nothing.
    pub(super) async fn vault_log(&self, tx: &mut S::Tx, who: &Who, id: Id, from: u64) -> Result<Response> {
        let vault = self.vault(tx, &id).await?;
        let mut log = tx.vault_page(&id, from, LOG_PAGE).await?;
        if let Err(e) = self.vault_for(tx, who, &id).await {
            let last = *vault.former.get(&who.id()).ok_or(e)?;
            log.truncate((last + 1).saturating_sub(from) as usize);
        }
        Ok(Response::cbor(&log_value(&log)))
    }

    /// Limits, and that new members exist. Before the members are stored.
    async fn check_vault(&self, tx: &mut S::Tx, old: Option<&Vault>, new: &Vault) -> Result<()> {
        if new.members.len() > MAX_MEMBERS {
            return Err(Failure::new(403, "too_many_members"));
        }
        let mut logs: BTreeMap<LogOwner, usize> = BTreeMap::new();
        for l in new.logs.values() {
            *logs.entry(l.owner).or_default() += 1;
        }
        let before = |o: &LogOwner| old.map_or(0, |v| v.logs.values().filter(|l| l.owner == *o).count());
        let is_owner = |id: &Hash| new.member(id).is_some_and(|m| m.role == Role::Owner);
        let full = new.logs.len() > MAX_ALL_LOGS;
        let over = |owner: &LogOwner, n: usize| {
            let by_owner = matches!(owner, LogOwner::Account(a) if is_owner(a));
            let limit = if by_owner { MAX_ALL_LOGS } else { MAX_LOGS };
            n > before(owner) && (n > limit || full && !by_owner)
        };
        if logs.iter().any(|(owner, n)| over(owner, *n)) {
            return Err(Failure::new(403, "too_many_logs"));
        }
        for (id, bytes) in &new.written {
            let more = *bytes > old.and_then(|v| v.written.get(id)).copied().unwrap_or(0);
            // Leaving is always possible.
            let limit = if is_owner(id) { MAX_WRITTEN_BY_OWNER } else { MAX_WRITTEN };
            if more && *bytes > limit && !new.former.contains_key(id) {
                return Err(Failure::new(403, "log_full"));
            }
        }
        let is_member = |a: &Hash| old.is_some_and(|o| o.member(a).is_some());
        let accepted = |v: &Vault, a: &Hash| v.member(a).is_some() && has_log(v, a);
        let changed = |a: &Hash| !is_member(a) || accepted(new, a) && !old.is_some_and(|o| accepted(o, a));
        // In one order for everybody. From here on none of them can be deleted, or join elsewhere.
        let changed: BTreeSet<Hash> = new.members.iter().map(|m| m.account).filter(changed).collect();
        for a in &changed {
            tx.lock_account(a).await?;
        }
        for a in &changed {
            if tx.account_log(a, u64::from(u32::MAX)).await?.is_none() || tx.is_deleted(a).await? {
                return Err(Failure::new(404, "no_such_account"));
            }
            let vaults = tx.vaults_of(a).await?;
            let others = |kind| vaults.iter().filter(|(v, accepted)| *v != new.id && *accepted == kind).count();
            if accepted(new, a) && others(true) >= MAX_VAULTS {
                return Err(Failure::new(403, "too_many_vaults"));
            }
            if !accepted(new, a) && others(false) >= MAX_INVITATIONS {
                return Err(Failure::new(403, "too_many_invitations"));
            }
        }
        Ok(())
    }

    pub(super) async fn delete_vault(
        &self,
        tx: &mut S::Tx,
        after: &mut After,
        account: &Account,
        id: Id,
    ) -> Result<Response> {
        tx.vault_cursor(&id, true).await?;
        let vault = self.vault(tx, &id).await?;
        match vault.member(&account.id).map(|m| m.role) {
            Some(Role::Owner) => {}
            Some(_) => return Err(Failure::new(403, "owner_only")),
            None => return Err(Failure::not_found()),
        }
        if vault.owners() > 1 {
            return Err(Failure::conflict("other_owners"));
        }
        self.remove_vault(tx, after, &id).await?;
        tx.purge_accounts().await?;
        Ok(Response::ok())
    }

    pub(super) async fn remove_vault(&self, tx: &mut S::Tx, after: &mut After, id: &Id) -> Result<()> {
        after.deleted_blobs.extend(tx.blobs(id).await?);
        self.hint(tx, after, *id, 0).await?;
        tx.delete_vault(id).await
    }
}
