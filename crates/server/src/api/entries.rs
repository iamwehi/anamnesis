use super::*;
use crate::{BATCH, PAGE};
use hl_crypto::entry::{Entry, Header, header_hash};
use std::collections::HashMap;

impl<S: Storage> Server<S> {
    pub(super) async fn entries(&self, tx: &mut S::Tx, who: &Who, id: Id, after: u64) -> Result<Response> {
        let (vault, _) = self.vault_for(tx, who, &id).await?;
        // Read first: entries that arrive in between then have a higher cursor than the one reported.
        let cursor = tx.vault_cursor(&id, false).await?.ok_or(Failure::not_found())?;
        let list = tx.entries(&id, after, PAGE).await?;
        let more = list.len() as u64 == PAGE;
        Ok(Response::cbor(&cbor::map([
            ("cursor", cbor::uint(cursor)),
            ("seq", cbor::uint(vault.head().seq)),
            ("more", Value::Bool(more)),
            ("entries", cbor::array(list.iter().map(|(c, e)| cbor::array([cbor::uint(*c), e.to_value()])))),
        ])))
    }

    /// `{seq, entries}`. `seq` is the last vault entry the client knows. A client that does not know the newest one
    /// may still be using a key that a removed member has, so its entries are refused until it has caught up.
    pub(super) async fn add_entries(
        &self,
        tx: &mut S::Tx,
        after: &mut After,
        who: &Who,
        r: &Request,
        id: Id,
    ) -> Result<Response> {
        let body = cbor::decode(&r.body)?;
        let sent = body.need("entries")?.as_list()?;
        if sent.is_empty() || sent.len() > BATCH {
            return Err(Failure::bad("batch_size"));
        }
        let mut cursor = tx.vault_cursor(&id, true).await?.ok_or(Failure::not_found())?;
        let (vault, _) = self.vault_for(tx, who, &id).await?;
        let head = vault.head().seq;
        if body.need("seq")?.as_u64()? != head {
            return Err(Failure::conflict("log_moved").with("seq", cbor::uint(head + 1)));
        }
        let before = cursor;
        let mut ends: HashMap<Id, (u64, Hash)> = HashMap::new();
        for value in sent {
            let entry = Entry::from_value(value)?;
            let h = Header::decode(&entry.header)?;
            let log = vault.logs.get(&h.log).ok_or(Failure::new(403, "no_such_log"))?;
            if log.owner != who.owner() {
                return Err(Failure::new(403, "not_your_log"));
            }
            entry.verify_signature(&log.sign_pk)?;
            entry.verify_body(&h)?;
            if let Some(stored) = tx.entry(&id, &h.log, h.seq).await? {
                if stored.header == entry.header {
                    continue;
                }
                return Err(Failure::conflict("entry_differs").with("log", cbor::bytes(h.log)));
            }
            if entry.body.is_none() {
                return Err(Failure::bad("no_body"));
            }
            if !log.accepts(h.seq) {
                return Err(Failure::conflict("log_closed").with("log", cbor::bytes(h.log)));
            }
            let (next, prev) = match ends.get(&h.log) {
                Some(end) => *end,
                None => match tx.last_entry(&id, &h.log).await? {
                    Some((seq, last)) => (seq + 1, header_hash(&last.header)),
                    None => (0, [0; 32]),
                },
            };
            if (h.seq, h.prev) != (next, prev) {
                let failure = Failure::conflict("does_not_continue");
                return Err(failure.with("log", cbor::bytes(h.log)).with("next", cbor::uint(next)));
            }
            cursor += 1;
            tx.add_entry(&id, &h.log, h.seq, cursor, &entry).await?;
            ends.insert(h.log, (h.seq + 1, header_hash(&entry.header)));
        }
        if cursor != before {
            tx.set_vault_cursor(&id, cursor).await?;
            self.hint(tx, after, id, cursor).await?;
        }
        Ok(Response::cbor(&cbor::map([("cursor", cbor::uint(cursor))])))
    }

    pub(super) async fn delete_body(
        &self,
        tx: &mut S::Tx,
        after: &mut After,
        who: &Who,
        id: Id,
        log: Id,
        seq: u64,
    ) -> Result<Response> {
        let cursor = tx.vault_cursor(&id, true).await?.ok_or(Failure::not_found())?;
        let (vault, role) = self.vault_for(tx, who, &id).await?;
        let author = vault.logs.get(&log).ok_or(Failure::not_found())?.owner == who.owner();
        if !author && !matches!(role, Some(Role::Owner | Role::Editor)) {
            return Err(Failure::new(403, "not_your_entry"));
        }
        if tx.entry(&id, &log, seq).await?.ok_or(Failure::not_found())?.body.is_some() {
            tx.delete_body(&id, &log, seq, cursor + 1).await?;
            tx.set_vault_cursor(&id, cursor + 1).await?;
            self.hint(tx, after, id, cursor + 1).await?;
        }
        Ok(Response::ok())
    }
}
