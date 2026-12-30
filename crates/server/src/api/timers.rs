use super::*;
use crate::{
    push::{Outcome, Push},
    storage::TimerRow,
};
use hl_crypto::sha256;
use std::collections::BTreeSet;

/// Of one account in one vault, so that nobody can use up the places of the others.
const MAX_TIMERS: u64 = 1000;
const FURTHEST: u64 = 31 * 24 * 3600;
/// Over about four hours.
const MAX_TRIES: u64 = 7;

/// Section 11. The server sees when a timer fires and for whom, never for what.
impl<S: Storage> Server<S> {
    /// `{vault, ? cursor, timers}`: all timers that this device wants in the vault, in place of those it had. So a
    /// request that was lost, and one that was sent twice, do no harm.
    pub(super) async fn set_timers(&self, tx: &mut S::Tx, account: &Arc<Account>, r: &Request) -> Result<Response> {
        let device = r.signature.ok_or(Failure::new(401, "not_signed"))?.key;
        let body = cbor::decode(&r.body)?;
        let id: Id = body.need("vault")?.as_fixed()?;
        let cursor = tx.vault_cursor(&id, true).await?;
        let (vault, _) = self.vault_for(tx, &Who::Account(account.clone()), &id).await?;
        // What was logged in the meantime may need no alert any more.
        if let Some(seen) = body.get("cursor")
            && Some(seen.as_u64()?) != cursor
        {
            return Err(Failure::conflict("entries_moved").with("cursor", cbor::uint(cursor.unwrap_or(0))));
        }
        let now = self.now();
        tx.delete_timers_by(&id, &device, now).await?;
        let list = body.need("timers")?.as_list()?;
        if tx.timer_count(&id, &account.id).await? + list.len() as u64 > MAX_TIMERS {
            return Err(Failure::new(403, "too_many_timers"));
        }
        for t in list {
            let accounts = t.need("accounts")?.as_list()?.iter().map(Read::as_fixed);
            let accounts: BTreeSet<Hash> = accounts.collect::<std::result::Result<_, _>>()?;
            if accounts.is_empty() || accounts.iter().any(|a| vault.member(a).is_none()) {
                return Err(Failure::bad("accounts"));
            }
            let row = TimerRow {
                id: t.need("id")?.as_fixed()?,
                vault: id,
                fire: t.need("fire")?.as_u64()?,
                cancel_hash: t.need("cancel_hash")?.as_fixed()?,
                accounts: accounts.into_iter().collect(),
                creator: account.id,
                device,
                tries: 0,
            };
            if row.fire > now + FURTHEST {
                return Err(Failure::bad("too_far"));
            }
            tx.add_timer(&row).await?;
        }
        Ok(Response::ok())
    }

    /// `{cancel}`. Knowing the token proves access to the vault key, so any member's device can cancel, for all.
    pub(super) async fn cancel_timer(
        &self,
        tx: &mut S::Tx,
        account: &Arc<Account>,
        r: &Request,
        id: Id,
    ) -> Result<Response> {
        let token: [u8; 32] = cbor::decode(&r.body)?.need("cancel")?.as_fixed()?;
        let hash = sha256(&token);
        let timers = tx.timers(&id).await?;
        // It may have fired already.
        let Some(first) = timers.first() else { return Ok(Response::ok()) };
        let Some(timer) = timers.iter().find(|t| t.cancel_hash == hash) else {
            self.vault_for(tx, &Who::Account(account.clone()), &first.vault).await?;
            return Err(Failure::new(403, "wrong_token"));
        };
        self.vault_for(tx, &Who::Account(account.clone()), &timer.vault).await?;
        tx.delete_timer(&id, &hash).await?;
        Ok(Response::ok())
    }

    pub(crate) async fn fire_timers(&self) -> Result<()> {
        loop {
            let mut tx = self.storage.begin().await?;
            tx.delete_old_pairings(self.now()).await?;
            tx.delete_old_nonces(self.now()).await?;
            let due = tx.take_due_timers(self.now(), 100).await?;
            let mut work = Vec::new();
            for t in &due {
                // Only from and to those who are still members, and not from a device that was removed.
                let members = tx.members(&t.vault).await?;
                let still = |a: &Hash| members.iter().any(|m| m.id == *a && m.current);
                let creator = self.account(&mut tx, &t.creator).await?;
                let valid = still(&t.creator) && creator.is_some_and(|c| c.unlocker(&t.device).is_some());
                let accounts: Vec<Hash> = t.accounts.iter().filter(|a| valid && still(a)).copied().collect();
                work.push((t, tx.push_of(&accounts).await?));
            }
            tx.commit().await?;
            let (mut gone, mut sent, mut results) = (Vec::new(), BTreeSet::new(), Vec::new());
            for (t, targets) in work {
                let mut failed = BTreeSet::new();
                for to in targets {
                    // Several devices can ask for the same alert. It is one.
                    if !sent.insert((t.id, to.token.clone())) {
                        continue;
                    }
                    match self.push.send(&to, Push::Timer(t.id)).await {
                        Outcome::Sent => {}
                        Outcome::Gone => gone.push((to.account, to.key)),
                        Outcome::Failed => {
                            tracing::warn!(platform = to.platform, tries = t.tries, "a push failed");
                            failed.insert(to.account);
                        }
                    }
                }
                let failed = if t.tries < MAX_TRIES { failed.into_iter().collect() } else { vec![] };
                results.push((t, failed));
            }
            if due.is_empty() {
                return Ok(());
            }
            let mut tx = self.storage.begin().await?;
            for (t, failed) in results {
                tx.finish_timer(&t.id, &t.device, &failed).await?;
            }
            for (account, key) in gone {
                tx.delete_push(&account, &key).await?;
            }
            tx.commit().await?;
        }
    }
}
