use super::*;
use crate::storage::PairingRow;

const LIFETIME: u64 = 5 * 60;

/// Section 9.3. The random pairing ID is the only thing that gives access, and it works for five minutes.
impl<S: Storage> Server<S> {
    pub(super) async fn start_pairing(&self, tx: &mut S::Tx, r: &Request) -> Result<Response> {
        self.anonymous(r)?;
        let body = cbor::decode(&r.body)?;
        let id: Id = body.need("id")?.as_fixed()?;
        let kem_pk = body.need("kem_pk")?.as_blob()?.to_vec();
        if kem_pk.len() != 1216 {
            return Err(Failure::bad("kem_pk"));
        }
        let now = self.now();
        tx.delete_old_pairings(now).await?;
        if !tx.add_pairing(&id, &PairingRow { kem_pk, reply: None, expires: now + LIFETIME }).await? {
            return Err(Failure::conflict("exists"));
        }
        Ok(Response::ok())
    }

    async fn find_pairing(&self, tx: &mut S::Tx, id: &Id) -> Result<PairingRow> {
        tx.pairing(id).await?.filter(|p| p.expires > self.now()).ok_or(Failure::not_found())
    }

    /// Both devices ask here: the old one for the key, the new one until there is a reply. The new device may lose
    /// the answer and ask again, so the reply stays until the pairing expires. It is of no use without the secret.
    pub(super) async fn pairing(&self, tx: &mut S::Tx, r: &Request, id: Id) -> Result<Response> {
        // A new device asks every second or two.
        if r.signature.is_none() {
            self.anonymous_poll(r)?;
        } else {
            self.who(tx, r).await?;
        }
        let p = self.find_pairing(tx, &id).await?;
        Ok(Response::cbor(&cbor::map([
            ("kem_pk", cbor::bytes(p.kem_pk)),
            ("reply", p.reply.map_or(Value::Null, cbor::bytes)),
        ])))
    }

    pub(super) async fn reply_pairing(&self, tx: &mut S::Tx, r: &Request, id: Id) -> Result<Response> {
        let body = cbor::decode(&r.body)?;
        let reply = body.need("reply")?.as_blob()?;
        if reply.is_empty() || reply.len() > 1024 {
            return Err(Failure::bad("reply"));
        }
        match self.find_pairing(tx, &id).await?.reply {
            None => tx.set_pairing_reply(&id, reply).await?,
            Some(old) if old == reply => {}
            Some(_) => return Err(Failure::conflict("used")),
        }
        Ok(Response::ok())
    }
}
