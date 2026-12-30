use super::*;
use crate::{LOG_PAGE, MAX_ACCOUNT_BYTES, MAX_ACCOUNT_ENTRY, MAX_ACCOUNT_LOG, MAX_DEVICES, storage::PushRow};
use hl_account::UnlockerKind;

/// Any account can read the log of any other one, and the server keeps it in memory.
fn check_size(account: &Account, new: &[SignedAdmin]) -> Result<()> {
    if new.iter().any(|e| e.entry.len() > MAX_ACCOUNT_ENTRY) {
        return Err(Failure::new(413, "too_large"));
    }
    if account.bytes > MAX_ACCOUNT_BYTES { Err(Failure::new(403, "log_full")) } else { Ok(()) }
}

impl<S: Storage> Server<S> {
    /// The first entry, or the whole log if there is more. It must include the device that asks: every device was
    /// let in by an earlier one, so a log that continues ours is proof enough. A restored device joins this way.
    pub(super) async fn create_account(&self, tx: &mut S::Tx, r: &Request) -> Result<Response> {
        self.anonymous(r)?;
        let s = r.signature.ok_or(Failure::new(401, "not_signed"))?;
        let (0, entries) = admin_entries(&r.body)? else { return Err(Failure::bad("not_a_first_entry")) };
        let account = Account::replay(&entries)?;
        if account.id != s.account || account.unlocker(&s.key).is_none() {
            return Err(Failure::new(401, "not_a_device"));
        }
        self.check_nonce(tx, &s).await?;
        if tx.was_deleted(&account.id).await? {
            return Err(Failure::conflict("deleted"));
        }
        if let Some(stored) = tx.account_log(&account.id, 0).await? {
            // A passkey is good only right after it was used, and only on the route that checks this.
            let passkey = |k| account.keys.get(k).is_some_and(|l| l.kind == UnlockerKind::Passkey);
            if passkey(&s.key) || entries.iter().skip(stored.len()).any(|e| passkey(&e.signer)) {
                return Err(Failure::new(401, "ticket"));
            }
            self.extend_account(tx, account.id, 0, entries).await?;
            return Ok(Response::ok());
        }
        if devices(&account) > MAX_DEVICES {
            return Err(Failure::new(403, "too_many_devices"));
        }
        check_size(&account, &entries)?;
        tx.create_account(&account.id).await?;
        for (seq, entry) in entries.iter().enumerate() {
            tx.append_account(&account.id, seq as u64, entry).await?;
        }
        Ok(Response::ok())
    }

    /// The credentials that can sign in to this account.
    pub(super) async fn registered_passkeys(&self, tx: &mut S::Tx, who: &Who) -> Result<Response> {
        let list = tx.passkeys_of(&who.id()).await?;
        Ok(Response::cbor(&cbor::array(list.iter().map(|p| cbor::bytes(&p.credential_id)))))
    }

    /// For any signed-in account: an invite begins by reading the log of someone who shares no vault yet.
    /// The ID is a hash of 32 bytes that only its owner gives away, and the log holds public keys and ciphertext.
    pub(super) async fn account_log(&self, tx: &mut S::Tx, id: AccountId, from: u64) -> Result<Response> {
        let log = tx.account_page(&id, from, LOG_PAGE).await?.ok_or(Failure::not_found())?;
        Ok(Response::cbor(&log_value(&log)))
    }

    pub(super) async fn append_account(&self, tx: &mut S::Tx, account: &Account, r: &Request) -> Result<Response> {
        let (seq, entries) = admin_entries(&r.body)?;
        self.extend_account(tx, account.id, seq, entries).await?;
        Ok(Response::ok())
    }

    pub(crate) async fn extend_account(
        &self,
        tx: &mut S::Tx,
        id: AccountId,
        seq: u64,
        entries: Vec<SignedAdmin>,
    ) -> Result<()> {
        tx.lock_account(&id).await?;
        let mut account = (*self.account(tx, &id).await?.ok_or(Failure::not_found())?).clone();
        let stored = tx.account_log(&id, seq).await?.unwrap_or_default();
        if seq + entries.len() as u64 > MAX_ACCOUNT_LOG {
            return Err(Failure::new(403, "log_full"));
        }
        for entry in new_entries(seq, entries, &stored, account.head.seq + 1)? {
            let before = account.clone();
            account.apply(&entry)?;
            if devices(&account) > MAX_DEVICES {
                return Err(Failure::new(403, "too_many_devices"));
            }
            check_size(&account, std::slice::from_ref(&entry))?;
            tx.append_account(&id, account.head.seq, &entry).await?;
            for gone in before.unlockers.iter().filter(|u| account.unlocker(&u.sign_pk).is_none()) {
                tx.delete_push(&id, &gone.sign_pk).await?;
                if let Some(credential) = &gone.credential_id {
                    tx.delete_passkey(&id, credential).await?;
                }
            }
        }
        Ok(())
    }

    pub(super) async fn delete_account(
        &self,
        tx: &mut S::Tx,
        after: &mut After,
        account: &Account,
    ) -> Result<Response> {
        // Only what was accepted: an invitation from a stranger must not keep anyone here.
        let mine = |list: Vec<(Id, bool)>| list.into_iter().filter(|v| v.1).map(|v| v.0).collect::<Vec<_>>();
        let vaults = mine(tx.vaults_of(&account.id).await?);
        // Vaults are locked before accounts, as everywhere.
        for id in &vaults {
            tx.vault_cursor(id, true).await?;
        }
        tx.lock_account(&account.id).await?;
        if mine(tx.vaults_of(&account.id).await?) != vaults {
            return Err(Failure::conflict("busy"));
        }
        for id in vaults {
            if self.vault(tx, &id).await?.members.len() > 1 {
                return Err(Failure::conflict("leave_first").with("vault", cbor::bytes(id)));
            }
            self.remove_vault(tx, after, &id).await?;
        }
        tx.delete_account(&account.id).await?;
        tx.purge_accounts().await?;
        Ok(Response::ok())
    }

    pub(super) async fn set_push(&self, tx: &mut S::Tx, account: &Account, r: &Request) -> Result<Response> {
        // Not while the account is being deleted, or the device removed.
        tx.lock_account(&account.id).await?;
        let key = r.signature.ok_or(Failure::new(401, "not_signed"))?.key;
        let now = self.account(tx, &account.id).await?.filter(|a| a.unlocker(&key).is_some());
        if now.is_none() || tx.is_deleted(&account.id).await? {
            return Err(Failure::new(401, "not_a_device"));
        }
        let body = cbor::decode(&r.body)?;
        let platform = body.need("platform")?.as_str()?;
        if platform == "none" {
            tx.delete_push(&account.id, &key).await?;
            return Ok(Response::ok());
        }
        let token = body.need("token")?.as_str()?;
        let valid = (1..=2048).contains(&token.len()) && token.bytes().all(|b| b.is_ascii_graphic());
        if !["apns", "apns-sandbox", "fcm"].contains(&platform) || !valid {
            return Err(Failure::bad("push_token"));
        }
        tx.set_push(&PushRow { account: account.id, key, platform: platform.into(), token: token.into() }).await?;
        Ok(Response::ok())
    }
}
