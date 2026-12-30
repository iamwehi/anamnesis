use crate::{Error, Request, Response, Result, Signature, Transport};
use hl_crypto::{Hash, admin::SignedAdmin, entry::Entry, request, sign::SignKey};
use hl_schema::{Id, Read, Value, cbor};
use std::sync::atomic::{AtomicI64, Ordering::Relaxed};

/// The time in Unix seconds and 16 random bytes, for one request.
pub type Stamp<'a> = dyn Fn() -> Result<(u64, [u8; 16])> + Sync + 'a;

/// Every call of section 8.3, for one device.
pub struct Api<'a> {
    transport: &'a dyn Transport,
    account: Hash,
    key: SignKey,
    stamp: &'a Stamp<'a>,
    /// What to add to our clock to get the server's. Only for signing requests, never for entries.
    offset: AtomicI64,
}

/// What the server says about a vault without sending it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct VaultHead {
    pub vault: Id,
    pub seq: u64,
    pub cursor: u64,
}
/// An alert for these accounts at a time, unless someone cancels it with the token of this hash.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Timer {
    pub id: Id,
    pub fire: u64,
    pub cancel_hash: Hash,
    pub accounts: Vec<Hash>,
}
pub struct Page {
    /// The newest cursor of the vault.
    pub cursor: u64,
    /// The newest position in the vault log.
    pub seq: u64,
    pub more: bool,
    /// How much of the room for entries is used, in percent. An older server does not say.
    pub used: u64,
    pub entries: Vec<(u64, Entry)>,
}

fn admin_list(v: &Value) -> Result<Vec<SignedAdmin>> {
    v.as_list()?.iter().map(|e| Ok(SignedAdmin::from_value(e)?)).collect()
}
fn admin_body(seq: u64, cursor: Option<u64>, entries: &[SignedAdmin]) -> Vec<u8> {
    let list = cbor::array(entries.iter().map(SignedAdmin::to_value));
    let mut fields = vec![("seq", cbor::uint(seq)), ("entries", list)];
    fields.extend(cursor.map(|c| ("cursor", cbor::uint(c))));
    cbor::encode(&cbor::map(fields))
}

/// Anything but success is an error, with the server's time if it gave one.
fn answer(r: Response) -> Result<Response, (Error, Option<u64>)> {
    if (200..300).contains(&r.status) {
        return Ok(r);
    }
    let v = cbor::decode(&r.body).ok();
    let code = v.as_ref().and_then(|v| v.get("error")).and_then(Value::as_text).unwrap_or("unknown");
    let time = v.as_ref().and_then(|v| v.get("time")).and_then(|t| t.as_u64().ok());
    // A fixed word, not whatever the server wants to show.
    let plain = code.len() <= 40 && code.bytes().all(|b| b.is_ascii_lowercase() || b == b'_');
    let code = if plain { code } else { "unknown" }.to_owned();
    Err((Error::Refused { status: r.status, code }, time))
}

/// What an answer that is not a success says, and the time of the server if it gave one. For requests that another
/// program sends for us.
pub fn refusal(status: u16, body: &[u8]) -> (Error, Option<u64>) {
    answer(Response { status, body: body.to_vec() }).err().unwrap_or((Error::Malformed, None))
}

/// The requests of a device that is not part of an account yet, section 9.3.
pub mod pairing {
    use super::*;

    fn call(t: &dyn Transport, method: &'static str, path: String, body: Vec<u8>) -> Result<Value> {
        let r = t.send(&Request { method, path, signature: None, body })?;
        Ok(cbor::decode(&answer(r).map_err(|(e, _)| e)?.body)?)
    }
    pub fn start(t: &dyn Transport, id: &Id, kem_pk: &[u8]) -> Result<()> {
        let body = cbor::map([("id", cbor::bytes(id)), ("kem_pk", cbor::bytes(kem_pk))]);
        call(t, "POST", "/v1/pairings".into(), cbor::encode(&body)).map(drop)
    }
    /// The key of the new device, and the reply of the old one if there is one.
    pub fn get(t: &dyn Transport, id: &Id) -> Result<(Vec<u8>, Option<Vec<u8>>)> {
        let v = call(t, "GET", format!("/v1/pairings/{}", hex::encode(id)), vec![])?;
        let reply = v.get("reply").filter(|r| !r.is_null()).map(|r| r.as_blob().map(<[u8]>::to_vec)).transpose()?;
        Ok((v.need("kem_pk")?.as_blob()?.to_vec(), reply))
    }
}

/// Passkeys, section 9.2. The bodies are JSON, because WebAuthn is.
pub mod passkeys {
    use super::*;
    use serde_json::Value as Json;

    /// What signing in with a passkey brings.
    pub struct SignedIn {
        pub account: Hash,
        pub log: Vec<SignedAdmin>,
        /// The passkey's own signature on the account ID.
        pub proof: [u8; 64],
        /// Good for adding one device.
        pub ticket: [u8; 32],
    }
    pub(super) fn json(r: &Response) -> Result<Json> {
        serde_json::from_slice(&r.body).map_err(|_| Error::Malformed)
    }
    fn call(t: &dyn Transport, path: &str, body: &[u8]) -> Result<Response> {
        let r = t.send(&Request { method: "POST", path: path.into(), signature: None, body: body.to_vec() })?;
        answer(r).map_err(|(e, _)| e)
    }
    /// For an account that does not exist yet.
    pub fn options(t: &dyn Transport) -> Result<Json> {
        json(&call(t, "/v1/passkeys/options", &[])?)
    }
    pub fn sign_in_options(t: &dyn Transport) -> Result<Json> {
        json(&call(t, "/v1/signin/options", &[])?)
    }
    /// `body` must not hold the PRF output.
    pub fn sign_in(t: &dyn Transport, body: &[u8]) -> Result<SignedIn> {
        let v = cbor::decode(&call(t, "/v1/signin", body)?.body)?;
        Ok(SignedIn {
            account: v.need("account")?.as_fixed()?,
            log: admin_list(v.need("log")?)?,
            proof: v.need("proof")?.as_fixed()?,
            ticket: v.need("ticket")?.as_fixed()?,
        })
    }
}

impl<'a> Api<'a> {
    pub fn new(transport: &'a dyn Transport, account: Hash, key: SignKey, stamp: &'a Stamp<'a>) -> Self {
        Self { transport, account, key, stamp, offset: AtomicI64::new(0) }
    }

    /// Also for the WebSocket handshake.
    pub fn sign(&self, method: &'static str, path: String, body: Vec<u8>) -> Result<Request> {
        let (now, nonce) = (self.stamp)()?;
        let time = now.saturating_add_signed(self.offset.load(Relaxed));
        let message = request::Request { method, path: &path, body: &body, time, nonce };
        let signature = message.sign(&self.key);
        let signature = Signature { account: self.account, key: self.key.public(), time, nonce, signature };
        Ok(Request { method, path, signature: Some(signature), body })
    }

    fn raw(&self, method: &'static str, path: &str, body: &[u8]) -> Result<Response> {
        let mut corrected = false;
        loop {
            let r = self.transport.send(&self.sign(method, path.to_owned(), body.to_vec())?)?;
            let (refused, time) = match answer(r) {
                Ok(r) => return Ok(r),
                Err(refused) => refused,
            };
            if let ("clock", Some(theirs), false) = (refused.code(), time, corrected) {
                let now = (self.stamp)()?.0;
                self.offset.store(i64::try_from(theirs).unwrap_or(0).saturating_sub_unsigned(now), Relaxed);
                corrected = true;
                continue;
            }
            return Err(refused);
        }
    }
    fn call(&self, method: &'static str, path: &str, body: &[u8]) -> Result<Value> {
        Ok(cbor::decode(&self.raw(method, path, body)?.body)?)
    }

    /// An answer that is so large may not be all of it.
    fn log(&self, path: &str, from: u64) -> Result<Vec<SignedAdmin>> {
        let mut out: Vec<SignedAdmin> = Vec::new();
        loop {
            let next = from.saturating_add(out.len() as u64);
            let page = admin_list(&self.call("GET", &format!("{path}?from={next}"), &[])?)?;
            let full = page.iter().map(|e| e.entry.len()).sum::<usize>() >= LOG_PAGE;
            out.extend(page);
            if !full {
                return Ok(out);
            }
            if out.iter().map(|e| e.entry.len()).sum::<usize>() > MAX_LOG {
                return Err(Error::Malformed);
            }
        }
    }

    // ---- Account

    pub fn create_account(&self, log: &[SignedAdmin]) -> Result<()> {
        self.call("POST", "/v1/accounts", &admin_body(0, None, log)).map(drop)
    }
    pub fn delete_account(&self) -> Result<()> {
        self.call("DELETE", "/v1/account", &[]).map(drop)
    }
    pub fn account_log(&self, id: &Hash, from: u64) -> Result<Vec<SignedAdmin>> {
        self.log(&format!("/v1/accounts/{}/log", hex::encode(id)), from)
    }
    pub fn append_account(&self, seq: u64, entries: &[SignedAdmin]) -> Result<()> {
        self.call("POST", "/v1/account/log", &admin_body(seq, None, entries)).map(drop)
    }

    /// Signed by a passkey, which the server accepts together with the ticket from signing in.
    pub fn append_account_with(&self, seq: u64, entry: &SignedAdmin, ticket: &[u8; 32]) -> Result<()> {
        let body = cbor::map([
            ("seq", cbor::uint(seq)),
            ("entries", cbor::array([entry.to_value()])),
            ("ticket", cbor::bytes(ticket)),
        ]);
        self.call("POST", "/v1/account/log", &cbor::encode(&body)).map(drop)
    }
    /// A request for one more passkey.
    pub fn passkey_options(&self) -> Result<serde_json::Value> {
        passkeys::json(&self.raw("POST", "/v1/passkeys/options", &[])?)
    }
    pub fn add_passkey(&self, body: &[u8]) -> Result<()> {
        self.raw("POST", "/v1/passkeys", body).map(drop)
    }

    pub fn reply_pairing(&self, id: &Id, reply: &[u8]) -> Result<()> {
        let body = cbor::encode(&cbor::map([("reply", cbor::bytes(reply))]));
        self.call("PUT", &format!("/v1/pairings/{}", hex::encode(id)), &body).map(drop)
    }

    // ---- Vaults

    pub fn vaults(&self) -> Result<Vec<VaultHead>> {
        let one = |v: &Value| {
            Ok(VaultHead {
                vault: v.need("vault")?.as_fixed()?,
                seq: v.need("seq")?.as_u64()?,
                cursor: v.need("cursor")?.as_u64()?,
            })
        };
        self.call("GET", "/v1/vaults", &[])?.as_list()?.iter().map(one).collect()
    }
    pub fn create_vault(&self, log: &[SignedAdmin]) -> Result<()> {
        self.call("POST", "/v1/vaults", &admin_body(0, None, log)).map(drop)
    }
    pub fn delete_vault(&self, id: &Id) -> Result<()> {
        self.call("DELETE", &format!("/v1/vaults/{}", hex::encode(id)), &[]).map(drop)
    }
    pub fn vault_log(&self, id: &Id, from: u64) -> Result<Vec<SignedAdmin>> {
        self.log(&format!("/v1/vaults/{}/log", hex::encode(id)), from)
    }
    /// `cursor` is the newest one we know. The server refuses if there is more, because the entries may close logs.
    pub fn append_vault(&self, id: &Id, seq: u64, cursor: u64, entries: &[SignedAdmin]) -> Result<()> {
        let path = format!("/v1/vaults/{}/log", hex::encode(id));
        self.call("POST", &path, &admin_body(seq, Some(cursor), entries)).map(drop)
    }

    // ---- Entries

    pub fn entries(&self, id: &Id, after: u64) -> Result<Page> {
        let v = self.call("GET", &format!("/v1/vaults/{}/entries?after={after}", hex::encode(id)), &[])?;
        let one = |v: &Value| match v.as_list()? {
            [cursor, entry] => Ok((cursor.as_u64()?, Entry::from_value(entry)?)),
            _ => Err(Error::Malformed),
        };
        Ok(Page {
            cursor: v.need("cursor")?.as_u64()?,
            seq: v.need("seq")?.as_u64()?,
            more: v.need("more")?.as_bool().ok_or(Error::Malformed)?,
            used: v.get("used").map_or(Ok(0), Read::as_u64)?,
            entries: v.need("entries")?.as_list()?.iter().map(one).collect::<Result<_>>()?,
        })
    }
    /// `seq` is the newest position in the vault log that we know.
    pub fn add_entries(&self, id: &Id, seq: u64, entries: &[Entry]) -> Result<()> {
        let list = cbor::array(entries.iter().map(Entry::to_value));
        let body = cbor::encode(&cbor::map([("seq", cbor::uint(seq)), ("entries", list)]));
        self.call("POST", &format!("/v1/vaults/{}/entries", hex::encode(id)), &body).map(drop)
    }
    pub fn delete_body(&self, id: &Id, log: &Id, seq: u64) -> Result<()> {
        let path = format!("/v1/vaults/{}/entries/{}/{seq}/body", hex::encode(id), hex::encode(log));
        self.call("DELETE", &path, &[]).map(drop)
    }

    // ---- Alerts

    /// Platform and token, or nothing to end the alerts of this device.
    pub fn set_push(&self, token: Option<(&str, &str)>) -> Result<()> {
        let (platform, token) = token.unwrap_or(("none", ""));
        let body = cbor::map([("platform", cbor::text(platform)), ("token", cbor::text(token))]);
        self.call("PUT", "/v1/devices/push", &cbor::encode(&body)).map(drop)
    }
    /// All timers that this device wants in the vault, in place of those it had. `cursor`: refused if the vault has moved.
    pub fn set_timers(&self, vault: &Id, cursor: Option<u64>, timers: &[Timer]) -> Result<()> {
        let one = |t: &Timer| {
            cbor::map([
                ("id", cbor::bytes(t.id)),
                ("fire", cbor::uint(t.fire)),
                ("cancel_hash", cbor::bytes(t.cancel_hash)),
                ("accounts", cbor::array(t.accounts.iter().map(cbor::bytes))),
            ])
        };
        let mut body = vec![("vault", cbor::bytes(vault)), ("timers", cbor::array(timers.iter().map(one)))];
        body.extend(cursor.map(|c| ("cursor", cbor::uint(c))));
        self.call("POST", "/v1/timers", &cbor::encode(&cbor::map(body))).map(drop)
    }
    /// The passkeys that the server knows.
    pub fn passkeys(&self) -> Result<Vec<Vec<u8>>> {
        let list = self.call("GET", "/v1/passkeys", &[])?;
        list.as_list()?.iter().map(|c| c.as_bytes().cloned().ok_or(Error::Malformed)).collect()
    }
    /// Fine if there is no such timer.
    pub fn cancel_timer(&self, id: &Id, token: &[u8; 32]) -> Result<()> {
        let body = cbor::encode(&cbor::map([("cancel", cbor::bytes(token))]));
        self.call("DELETE", &format!("/v1/timers/{}", hex::encode(id)), &body).map(drop)
    }

    // ---- Attachments

    pub fn put_blob(&self, vault: &Id, id: &Id, data: &[u8]) -> Result<()> {
        self.raw("PUT", &blob_path(vault, id), data).map(drop)
    }
    pub fn blob(&self, vault: &Id, id: &Id) -> Result<Vec<u8>> {
        Ok(self.raw("GET", &blob_path(vault, id), &[])?.body)
    }
    pub fn delete_blob(&self, vault: &Id, id: &Id) -> Result<()> {
        self.raw("DELETE", &blob_path(vault, id), &[]).map(drop)
    }
}

/// The server ends an answer with the entry that reaches this size.
const LOG_PAGE: usize = 4 << 20;
/// More than an honest server lets everyone write together. It must come to an end.
const MAX_LOG: usize = 512 << 20;

fn blob_path(vault: &Id, id: &Id) -> String {
    format!("/v1/vaults/{}/blobs/{}", hex::encode(vault), hex::encode(id))
}
