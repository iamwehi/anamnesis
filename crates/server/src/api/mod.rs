mod accounts;
mod blobs;
mod entries;
mod pairings;
mod timers;
mod vaults;

use crate::{
    Failure, Hint, Request, Response, Server,
    auth::Who,
    storage::{Result, Storage, Tx},
};
use hl_account::{Account, Role, Vault};
use hl_crypto::{Hash, admin::SignedAdmin};
use hl_schema::{Id, Read, Value, cbor};
use std::sync::Arc;

/// What happens only after the transaction was committed.
#[derive(Default)]
pub(crate) struct After {
    hints: Vec<Hint>,
    /// Names in the object store.
    deleted_blobs: Vec<String>,
    /// Worked, so it does not work again.
    ticket: Option<Vec<u8>>,
}

pub(crate) fn fixed<const N: usize>(text: &str) -> Result<[u8; N]> {
    let mut out = [0; N];
    // Only one spelling, so that a signed path names one thing.
    let lower = !text.bytes().any(|b| b.is_ascii_uppercase());
    hex::decode_to_slice(text, &mut out).ok().filter(|()| lower).ok_or(Failure::bad("id"))?;
    Ok(out)
}
fn number(text: &str) -> Result<u64> {
    text.parse().ok().filter(|n| *n <= i64::MAX as u64).ok_or(Failure::bad("number"))
}
/// A number from the query, such as `?after=12`.
fn query(q: &str, name: &str) -> Result<u64> {
    let mut pairs = q.split('&').filter_map(|p| p.split_once('='));
    pairs.find(|(n, _)| *n == name).map_or(Ok(0), |(_, v)| number(v))
}

impl<S: Storage> Server<S> {
    pub(crate) async fn route(&self, r: &Request) -> Result<Response> {
        let (path, q) = r.path.split_once('?').unwrap_or((&r.path, ""));
        let segments: Vec<&str> = path.strip_prefix("/v1/").ok_or(Failure::not_found())?.split('/').collect();
        let anonymous = matches!(
            (r.method.as_str(), &segments[..]),
            ("POST", ["passkeys", "options"] | ["signin", "options"] | ["signin"] | ["pairings"])
                | ("GET", ["pairings", _])
        );
        // What is not signed properly costs no connection to the database.
        if r.signature.is_some() || !anonymous {
            self.check_signature(r)?;
        }
        // Blobs go to the object store, which must not happen inside a transaction.
        if let ["vaults", vault, "blobs", blob] = segments[..] {
            return self.blob(r, fixed(vault)?, fixed(blob)?).await;
        }
        // An answer must not mix two states. Asking for a pairing locks it.
        let mut tx = match (r.method.as_str(), &segments[..]) {
            ("GET", [first, ..]) if *first != "pairings" => self.storage.begin_read().await?,
            _ => self.storage.begin().await?,
        };
        let mut after = After::default();
        match self.dispatch(&mut tx, &mut after, r, &segments, q).await {
            Ok(response) => {
                tx.commit().await?;
                self.finish(after).await;
                Ok(response)
            }
            Err(e) => {
                tx.rollback().await;
                Err(e)
            }
        }
    }

    pub(crate) async fn finish(&self, after: After) {
        if let Some(ticket) = after.ticket {
            self.ceremonies.spend(self.now(), &ticket);
        }
        for object in after.deleted_blobs {
            self.delete_object(&object).await;
        }
        for hint in after.hints {
            // Fails only if nobody listens.
            let _ = self.hints.send(hint);
        }
    }

    async fn dispatch(
        &self,
        tx: &mut S::Tx,
        after: &mut After,
        r: &Request,
        segments: &[&str],
        q: &str,
    ) -> Result<Response> {
        // Requests without an account come first.
        match (r.method.as_str(), segments) {
            ("POST", ["accounts"]) => return self.create_account(tx, r).await,
            ("POST", ["passkeys", "options"]) => return self.passkey_options(tx, r).await,
            ("POST", ["signin", "options"]) => return self.signin_options(r),
            ("POST", ["signin"]) => return self.signin(tx, r).await,
            ("POST", ["pairings"]) => return self.start_pairing(tx, r).await,
            ("GET", ["pairings", id]) => return self.pairing(tx, r, fixed(id)?).await,
            _ => {}
        }
        let who = self.who(tx, r).await?;
        if let Who::Account(account) = &who {
            after.ticket = self.check_ticket(account, r)?;
        }
        match (r.method.as_str(), segments) {
            ("GET", ["accounts", id, "log"]) => self.account_log(tx, fixed(id)?, query(q, "from")?).await,
            ("GET", ["passkeys"]) => self.registered_passkeys(tx, &who).await,
            ("GET", ["vaults"]) => self.vaults(tx, &who).await,
            ("GET", ["vaults", v, "log"]) => self.vault_log(tx, &who, fixed(v)?, query(q, "from")?).await,
            ("POST", ["vaults", v, "log"]) => self.append_vault(tx, after, &who, r, fixed(v)?).await,
            ("GET", ["vaults", v, "entries"]) => self.entries(tx, &who, fixed(v)?, query(q, "after")?).await,
            ("POST", ["vaults", v, "entries"]) => self.add_entries(tx, after, &who, r, fixed(v)?).await,
            ("DELETE", ["vaults", v, "entries", log, seq, "body"]) => {
                self.delete_body(tx, after, &who, fixed(v)?, fixed(log)?, number(seq)?).await
            }
            (method, segments) => {
                let Who::Account(account) = who else { return Err(Failure::new(403, "not_for_apps")) };
                match (method, segments) {
                    ("DELETE", ["account"]) => self.delete_account(tx, after, &account).await,
                    ("POST", ["account", "log"]) => self.append_account(tx, &account, r).await,
                    ("POST", ["passkeys"]) => self.add_passkey(tx, &account, r).await,
                    ("POST", ["vaults"]) => self.create_vault(tx, after, &account, r).await,
                    ("DELETE", ["vaults", v]) => self.delete_vault(tx, after, &account, fixed(v)?).await,
                    ("PUT", ["devices", "push"]) => self.set_push(tx, &account, r).await,
                    ("PUT", ["pairings", id]) => self.reply_pairing(tx, r, fixed(id)?).await,
                    ("POST", ["timers"]) => self.set_timers(tx, &account, r).await,
                    ("DELETE", ["timers", id]) => self.cancel_timer(tx, &account, r, fixed(id)?).await,
                    _ => Err(Failure::not_found()),
                }
            }
        }
    }

    /// The vault, if the sender has access to it now. Otherwise it looks as if it did not exist.
    pub(crate) async fn vault_for(&self, tx: &mut S::Tx, who: &Who, id: &Id) -> Result<(Arc<Vault>, Option<Role>)> {
        let vault = self.vault(tx, id).await?;
        let role = match who {
            Who::Account(a) => Some(vault.member(&a.id).ok_or(Failure::not_found())?.role),
            Who::App(app) => vault.app(app).map(|_| None).ok_or(Failure::not_found())?,
        };
        Ok((vault, role))
    }

    async fn hint(&self, tx: &mut S::Tx, after: &mut After, vault: Id, cursor: u64) -> Result<()> {
        let accounts = tx.members(&vault).await?.into_iter().filter(|m| m.current).map(|m| m.id).collect();
        after.hints.push(Hint { vault, cursor, accounts });
        Ok(())
    }
}

pub(crate) fn log_value(log: &[SignedAdmin]) -> Value {
    cbor::array(log.iter().map(SignedAdmin::to_value))
}

/// `{seq, entries}`: admin entries and the position that the first one must get.
pub(crate) fn admin_entries(body: &[u8]) -> Result<(u64, Vec<SignedAdmin>)> {
    let body = cbor::decode(body)?;
    let list = body.need("entries")?.as_list()?;
    if list.is_empty() || list.len() > crate::BATCH {
        return Err(Failure::bad("batch_size"));
    }
    Ok((body.need("seq")?.as_u64()?, list.iter().map(SignedAdmin::from_value).collect::<std::result::Result<_, _>>()?))
}

/// Entries that are not stored yet. Sending the same ones again is fine; anything else at a taken place is a conflict.
fn new_entries(seq: u64, sent: Vec<SignedAdmin>, stored: &[SignedAdmin], next: u64) -> Result<Vec<SignedAdmin>> {
    let taken = || Failure::conflict("log_moved").with("seq", cbor::uint(next));
    if seq > next {
        return Err(taken());
    }
    let same = |a: &SignedAdmin, b: &SignedAdmin| a.entry == b.entry && a.signer == b.signer;
    if !stored.iter().zip(&sent).all(|(a, b)| same(a, b)) {
        return Err(taken());
    }
    Ok(sent.into_iter().skip(stored.len()).collect())
}

fn devices(a: &Account) -> usize {
    a.unlockers.len()
}
pub(crate) type AccountId = Hash;
