//! After a theft: replacing the account key, moving to it, and looking at what the thief did.
//! See `docs/round-3.md`. Everything but the final result happens with the session of the old recovery key.
use crate::{
    Client,
    account::{new_cert, recovery_cert, recovery_from, self_wrap, wrap_account_key, wrong_words},
    client::*,
    db,
    http::*,
    keys::*,
    records::same_content,
    sync::{absorb_state, known_manifest, recovery_pin, tampered, verify_state},
    types::*,
};
use anamnesis_core::model::{AuthorKind, Record, RecordState};
use anamnesis_crypto::{self as crypto, AccountKey, CollectionKey, PrincipalSecret};
use anamnesis_protocol::{AccountState, KeyReplacement, LogItem, Manifest, PrincipalCert, PrincipalKind, PullResponse, Revocation, Session, SignedCert};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use reqwest::Method;
use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::{BTreeMap, HashSet};
use zeroize::{Zeroize, Zeroizing};

const TRIES: usize = 5;
const PAGE: &str = "500";

/// Kept in the secure store from the freeze until the end, so that nothing is lost when the app is killed.
#[derive(Serialize, Deserialize)]
struct Pending {
    /// The old recovery key.
    old: String,
    new_words: String,
    /// Set before the request is sent. The request itself is in the database.
    made: Option<Made>,
}
/// The new keys, which exist nowhere else.
#[derive(Serialize, Deserialize)]
struct Made {
    principal: String,
    secret: String,
    account_key: String,
}
enum Login {
    Old(Session),
    /// The replacement was carried out, although this device was told otherwise or lost its keys.
    New(Session, PrincipalSecret),
}
impl Drop for Pending {
    fn drop(&mut self) {
        self.old.zeroize();
        self.new_words.zeroize();
    }
}
impl Drop for Made {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.account_key.zeroize();
    }
}

fn text(bytes: &[u8]) -> String {
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}
fn bytes<const N: usize>(text: &str) -> Result<Zeroizing<[u8; N]>> {
    let raw = BASE64_URL_SAFE_NO_PAD.decode(text).map(Zeroizing::new).ok();
    raw.and_then(|r| r.as_slice().try_into().ok()).map(Zeroizing::new).ok_or_else(|| ClientError::Storage("the unfinished key replacement cannot be read".into()))
}
fn failed(_: crypto::CryptoError) -> ClientError {
    ClientError::Integrity("a new key could not be made".into())
}

/// The old state, checked, and what the log says about it.
struct Old {
    state: AccountState,
    manifest: Manifest,
    certs: Vec<PrincipalCert>,
    revocations: BTreeMap<String, Revocation>,
    head: (u64, String),
    authors: HashSet<String>,
    ring: Keyring,
}

impl Client {
    fn load_replacement(&self) -> Result<Option<(Pending, Option<KeyReplacement>)>> {
        let Some(stored) = self.secret("replace")? else { return Ok(None) };
        let mut pending: Pending = serde_json::from_slice(&stored).map_err(|_| ClientError::Storage("the unfinished key replacement cannot be read".into()))?;
        if let Some(made) = &pending.made {
            if self.member().is_some_and(|me| me.principal == made.principal) {
                // It was done, and only this was left.
                self.remove_secret("replace")?;
                return Ok(None);
            }
            let request = self.with_db(|db| db::meta(db, "replacement"))?.and_then(|r| serde_json::from_str(&r).ok());
            if request.is_some() {
                return Ok(Some((pending, request)));
            }
            // Killed before the request was stored, so it was never sent.
            pending.made = None;
        }
        Ok(Some((pending, None)))
    }
    fn save_replacement(&self, pending: &Pending) -> Result<()> {
        let json = Zeroizing::new(serde_json::to_vec(pending).map_err(|_| ClientError::Other("the new keys cannot be stored".into()))?);
        self.set_secret("replace", &json)
    }
    /// The server certainly did not do it. Its keys are dropped, the new words stay.
    fn drop_request(&self, pending: &mut Pending) -> Result<()> {
        self.with_db(|db| db::set_meta(db, "replacement", None))?;
        pending.made = None;
        self.save_replacement(pending)
    }
    /// Who loses access when the request is carried out.
    fn losing(&self) -> Result<Reconnect> {
        Ok(self.with_db(|db| db::meta(db, "losing"))?.and_then(|l| serde_json::from_str(&l).ok()).unwrap_or_default())
    }
    async fn with_token<T: DeserializeOwned>(&self, session: &Session, method: Method, route: &'static str, query: &[(&str, &str)]) -> Result<T> {
        self.api()?.json(Call { token: Some(&session.token), query, ..Call::new(method, route) }, None::<&()>).await
    }
    async fn freeze(&self, session: &Session) -> Result<()> {
        self.api()?.bytes(Call { token: Some(&session.token), ..Call::new(Method::POST, "/account/freeze") }, Payload::None).await?;
        self.set_phase(Phase::Frozen)
    }

    /// Freezes the account for everyone, and returns new recovery words. Works on a device in the account
    /// and on a fresh one.
    pub async fn begin_key_replacement(&self, old_words: &str) -> Result<String> {
        self.own_name()?;
        if self.member().is_some_and(|me| me.is_agent()) {
            return Err(ClientError::NotAllowed("only a device can do this".into()));
        }
        let old = recovery_from(old_words)?;
        let _one = self.online.lock().await;
        let key = text(&*Zeroizing::new(old.to_bytes()));
        let started = self.load_replacement()?;
        if started.as_ref().is_some_and(|(_, request)| request.is_some()) {
            return Err(ClientError::NotAllowed("a key replacement was already sent; finish it first".into()));
        }
        let session = self.recovery_login(&old).await?;
        // The server's address must outlive the app, also on a fresh device.
        self.with_db(|_| Ok(()))?;
        // The same new words as before: the user may have written them down.
        let pending = match started {
            Some((pending, _)) if pending.old == key => pending,
            _ => Pending { old: key, new_words: crypto::new_recovery_key().0.to_string(), made: None },
        };
        self.save_replacement(&pending)?;
        if self.phase() == Phase::AccessEnded {
            self.with_db(|db| db::set_meta(db, "ended", Some("1")))?;
        }
        self.freeze(&session).await?;
        Ok(pending.new_words.clone())
    }
    pub fn pending_key_replacement(&self) -> Result<Option<PendingReplacement>> {
        Ok(self.load_replacement()?.map(|(pending, request)| PendingReplacement { new_words: pending.new_words.clone(), sent: request.is_some() }))
    }
    /// Lifts the freeze and forgets the new words.
    pub async fn cancel_key_replacement(&self) -> Result<()> {
        let _one = self.online.lock().await;
        let Some((pending, request)) = self.load_replacement()? else { return Ok(()) };
        if request.is_some() {
            return Err(ClientError::NotAllowed("the new keys were already sent; finish the replacement".into()));
        }
        let Login::Old(session) = self.either_login(&pending).await? else {
            return Err(ClientError::NotAllowed("the keys were already replaced; finish the replacement".into()));
        };
        self.api()?.bytes(Call { token: Some(&session.token), ..Call::new(Method::DELETE, "/account/freeze") }, Payload::None).await?;
        self.remove_secret("replace")?;
        self.set_phase(Phase::Open)
    }
    /// Fails for good when another device replaced the keys first.
    async fn either_login(&self, pending: &Pending) -> Result<Login> {
        let old = PrincipalSecret::from_bytes(*bytes(&pending.old)?);
        match self.recovery_login(&old).await {
            Err(e) if e.to_string() == wrong_words().to_string() => {
                // Nobody else has the new words. If they work, the server did carry out our request.
                let new = recovery_from(&pending.new_words)?;
                match self.recovery_login(&new).await {
                    Ok(session) => return Ok(Login::New(session, new)),
                    Err(e) if e.to_string() == wrong_words().to_string() => {}
                    Err(e) => return Err(e),
                }
                self.remove_secret("replace")?;
                self.with_db(|db| db::set_meta(db, "replacement", None))?;
                self.set_phase(Phase::AccessEnded)?;
                Err(ClientError::NotAllowed("another device already replaced the keys. The new words shown here are void: destroy them, and scan this device again".into()))
            }
            r => r.map(Login::Old),
        }
    }
    /// Joins the replaced account with the new recovery words, for when the new device's keys are lost.
    async fn enter_with_new_words(&self, session: &Session, recovery: &PrincipalSecret) -> Result<Reconnect> {
        let reconnect = self.losing()?;
        let state: AccountState = self.with_token(session, Method::GET, "/account", &[]).await?;
        let id = recovery_id(&recovery.sign_public());
        let sealed = state.wrapped_keys.iter().find(|w| w.principal == id && w.purpose == "account").ok_or_else(wrong_words)?;
        let key = AccountKey::from_bytes(recovery.self_unwrap_key(&session.account, sealed).map_err(|_| wrong_words())?);
        self.enrol(session, key, state, Some(recovery_pin(&recovery_cert(&session.account, recovery)))).await?;
        let list = to_text(&reconnect)?;
        self.with_db(|db| db::set_meta(db, "reconnect", Some(&list)))?;
        self.remove_secret("replace")?;
        Ok(reconnect)
    }

    /// Makes the new keys, sends them and moves this device to them. After any error, call it again.
    pub async fn finish_key_replacement(&self) -> Result<Reconnect> {
        let reconnect = {
            let _one = self.online.lock().await;
            self.replace_keys().await?
        };
        self.changed();
        // The rest can wait: it is an ordinary sync.
        let _ = self.sync().await;
        Ok(reconnect)
    }
    async fn replace_keys(&self) -> Result<Reconnect> {
        for _ in 0..TRIES {
            let (mut pending, request) = self.load_replacement()?.ok_or_else(|| ClientError::NotAllowed("no key replacement was started".into()))?;
            if let (Some(made), Some(request)) = (&pending.made, &request) {
                // It may have been carried out although no answer came.
                let secret = PrincipalSecret::from_bytes(*bytes(&made.secret)?);
                match self.key_login(&made.principal, &secret).await.map_err(ClientError::from) {
                    Ok(session) => return self.adopt_replacement(&session, &pending, made, request).await,
                    Err(ClientError::SignedOut) => {}
                    Err(e) => return Err(e),
                }
            }
            let session = match self.either_login(&pending).await? {
                Login::Old(session) => session,
                Login::New(session, recovery) => return self.enter_with_new_words(&session, &recovery).await,
            };
            let request = match request {
                Some(request) => request,
                None => {
                    self.freeze(&session).await?;
                    let (made, reconnect, request) = self.build_replacement(&session, &pending).await?;
                    // The keys first: a request without them would be the end of the account.
                    pending.made = Some(made);
                    self.save_replacement(&pending)?;
                    // Not in the secure store, where values must be short.
                    let list = to_text(&reconnect)?;
                    self.with_db(|db| db::set_meta(db, "losing", Some(&list)))?;
                    let json = serde_json::to_string(&request).map_err(|_| ClientError::Other("the request cannot be stored".into()))?;
                    self.with_db(|db| db::set_meta(db, "replacement", Some(&json)))?;
                    request
                }
            };
            let body = serde_json::to_value(&request).map_err(|_| ClientError::Other("the request cannot be encoded".into()))?;
            let call = Call { token: Some(&session.token), ..Call::new(Method::POST, "/account/replace-key") };
            match self.api()?.bytes(call, Payload::Json(&body)).await {
                // Unknown, or done: the next round finds out.
                Ok(_) | Err(ClientError::Offline | ClientError::SignedOut) => {}
                // The account has changed since it was read. All of it is made anew, except the words.
                Err(ClientError::Conflict) => self.drop_request(&mut pending)?,
                // A definite refusal. Back to the new words, so that the user can also cancel.
                Err(e @ ClientError::NotAllowed(_)) => {
                    self.drop_request(&mut pending)?;
                    return Err(e);
                }
                // Anything else says nothing about whether it was done.
                Err(e) => return Err(e),
            }
        }
        Err(ClientError::Offline)
    }

    fn may_rejoin_new_keys(&self, typed: &Option<String>) -> Result<bool> {
        // Not with the words that belong to the keys this device knows: those cannot lead to other keys.
        let known = self.with_db(|db| db::meta(db, "recovery"))?;
        Ok(self.with_db(|db| db::meta(db, "ended"))?.is_some() && known != *typed)
    }
    async fn read_old(&self, session: &Session, old: &PrincipalSecret) -> Result<Old> {
        let state: AccountState = self.with_token(session, Method::GET, "/account", &[]).await?;
        let id = recovery_id(&old.sign_public());
        let sealed = state.wrapped_keys.iter().find(|w| w.principal == id && w.purpose == "account").ok_or_else(wrong_words)?;
        let key = AccountKey::from_bytes(old.self_unwrap_key(&session.account, sealed).map_err(|_| wrong_words())?);
        let sign_public = key.sign_public();
        let mut pin = Some(recovery_pin(&recovery_cert(&session.account, old)));
        let me = self.member();
        // A device in the account also knows what came before.
        let known = match &me {
            // The keys were replaced elsewhere, and the user has the words that belong to the new ones.
            Some(me) if me.account_sign_public != sign_public && self.may_rejoin_new_keys(&pin)? => None,
            Some(me) if me.account_sign_public != sign_public => return Err(tampered("the server sent another account")),
            Some(_) => self.with_db(|db| known_manifest(db))?,
            None => None,
        };
        let manifest = verify_state(&state, &session.account, &sign_public, known.as_ref(), &mut pin)?;
        let read = |_| tampered("the account state is malformed");
        let certs = state.certs.iter().map(|c| crypto::verify_cert(&sign_public, c)).collect::<std::result::Result<Vec<_>, _>>().map_err(read)?;
        let mut revocations = BTreeMap::new();
        for r in &state.revocations {
            let r = crypto::verify_revocation(&sign_public, r).map_err(read)?;
            revocations.insert(r.principal.clone(), r);
        }
        let (head, authors) = self.read_log(session, &manifest, &certs, me.is_some()).await?;

        let opened = Keyring::open_account_copies(&key, &session.account, &state.wrapped_keys);
        let mut ring = Keyring::default();
        for collection in COLLECTIONS {
            for (version, id) in (1..).zip(manifest.keys.get(collection).into_iter().flatten()) {
                // A thief could have signed a key that nobody can open. It must not stop the replacement:
                // a new key takes its place, and what was written under the lost one stays unreadable.
                let good = opened.get(collection, version).filter(|k| k.key_id() == *id).cloned();
                ring.add(collection, version, good.unwrap_or_else(CollectionKey::generate));
            }
        }
        Ok(Old { state, manifest, certs, revocations, head, authors, ring })
    }
    /// Reads the whole log. Checks its chain and its signatures, not what it says.
    async fn read_log(&self, session: &Session, manifest: &Manifest, certs: &[PrincipalCert], member: bool) -> Result<((u64, String), HashSet<String>)> {
        let keys: BTreeMap<&str, &str> = certs.iter().map(|c| (c.principal.as_str(), c.sign_public.as_str())).collect();
        let (mut seq, mut hash) = (0, db::EMPTY_LOG.to_owned());
        let mut authors = HashSet::new();
        let mut anchored = manifest.log_seq == 0;
        loop {
            let page: PullResponse = self.with_token(session, Method::GET, "/versions", &[("after", &seq.to_string()), ("limit", PAGE)]).await?;
            if page.has_more && page.entries.is_empty() {
                return Err(tampered("the server's log does not end"));
            }
            for entry in page.entries {
                let malformed = |_| tampered("a log entry is malformed");
                let digest = crypto::item_digest(&entry.item).map_err(malformed)?;
                let expected = crypto::chain_hash((seq > 0).then_some(hash.as_str()), &digest).map_err(malformed)?;
                if entry.seq != seq + 1 || entry.hash != expected {
                    return Err(tampered("the log's hash chain is broken"));
                }
                (seq, hash) = (entry.seq, entry.hash);
                let author = match &entry.item {
                    LogItem::Version { sealed } => &sealed.author,
                    LogItem::Purged { purged } => &purged.author,
                    LogItem::Deleted { tombstone } => &tombstone.author,
                };
                let key = *keys.get(author.as_str()).ok_or_else(|| tampered("something was written by an unknown device or agent"))?;
                let signed = match &entry.item {
                    LogItem::Version { sealed } => crypto::verify_version(sealed, key).is_ok() && sealed.account == manifest.account,
                    LogItem::Purged { purged } => crypto::verify_purged(purged, key).is_ok() && purged.account == manifest.account,
                    LogItem::Deleted { tombstone } => crypto::verify_tombstone(tombstone, key).is_ok() && tombstone.account == manifest.account,
                };
                if !signed {
                    return Err(tampered("a log entry has a bad signature"));
                }
                authors.insert(author.clone());
                if seq == manifest.log_seq {
                    if hash != manifest.log_hash {
                        return Err(tampered("the log is not the one that the account signed"));
                    }
                    anchored = true;
                }
                if member && self.with_db(|db| db::chain_at(db, seq))?.is_some_and(|known| known != hash) {
                    return Err(tampered("the server changed its log"));
                }
            }
            if !page.has_more {
                break;
            }
        }
        if !anchored {
            return Err(tampered("the log is older than the account's signed state"));
        }
        if member && self.with_db(|db| db::head(db))?.0 > seq {
            return Err(tampered("the server lost records that it had before"));
        }
        Ok(((seq, hash), authors))
    }

    async fn build_replacement(&self, session: &Session, pending: &Pending) -> Result<(Made, Reconnect, KeyReplacement)> {
        let account = &session.account;
        let old_recovery = PrincipalSecret::from_bytes(*bytes(&pending.old)?);
        let old = self.read_old(session, &old_recovery).await?;

        let key = AccountKey::generate();
        let secret = PrincipalSecret::generate();
        let recovery = recovery_from(&pending.new_words)?;
        let device = new_cert(account, new_id(), PrincipalKind::Device, &self.own_name()?, &secret);
        let spare = recovery_cert(account, &recovery);
        let mut ring = old.ring;
        for collection in COLLECTIONS {
            let next = ring.latest(collection).map_or(1, |(version, _)| version + 1);
            ring.add(collection, next, CollectionKey::generate());
        }

        // Whoever wrote something is still known, and cut off. Nobody else is.
        let authors: Vec<&PrincipalCert> = old.certs.iter().filter(|c| old.authors.contains(&c.principal)).collect();
        let certs: Vec<SignedCert> = authors.iter().copied().chain([&device, &spare]).map(|c| key.sign_cert(c)).collect();
        let revocations: Vec<_> = authors
            .iter()
            .map(|c| {
                let now = || Revocation { account: account.clone(), principal: c.principal.clone(), revoked_at: now(), log_seq: old.head.0, log_hash: old.head.1.clone() };
                key.sign_revocation(&old.revocations.get(&c.principal).cloned().unwrap_or_else(now))
            })
            .collect();
        let mut wrapped_keys = vec![wrap_account_key(&key, &device)?, self_wrap(&recovery, &spare, &key)?];
        wrapped_keys.extend(ring.wrap_for(&key, &device)?);
        wrapped_keys.extend(ring.account_copies(&key, account)?);
        let manifest = key.sign_manifest_v1(&Manifest {
            account: account.clone(),
            epoch: old.manifest.epoch + 1,
            certs: crypto::cert_hashes(&certs),
            revocations: crypto::revocation_hashes(&revocations),
            keys: ring.ids(),
            previous: Some(crypto::manifest_hash(&old.state.manifest)),
            log_seq: old.head.0,
            log_hash: old.head.1.clone(),
            issued_at: now(),
        });
        let authorization = old_recovery.sign_key_replacement(account, &old.state.account_sign_public, &key.sign_public(), &manifest).map_err(failed)?;

        // Those who lose access, for the list at the end. This device is not one of them.
        let mine = self.member().map(|me| me.principal);
        let time = now();
        let lost = old.certs.iter().filter(|c| {
            c.kind != PrincipalKind::Recovery && Some(&c.principal) != mine.as_ref() && !old.revocations.contains_key(&c.principal) && c.expires_at.is_none_or(|e| e > time)
        });
        let mut reconnect = Reconnect::default();
        for cert in lost {
            let info = list_info(cert.clone());
            if info.is_agent { reconnect.agents.push(info) } else { reconnect.devices.push(info) }
        }
        let made = Made { principal: device.principal, secret: text(&*Zeroizing::new(secret.to_bytes())), account_key: text(&*Zeroizing::new(key.to_bytes())) };
        Ok((made, reconnect, KeyReplacement { account_sign_public: key.sign_public(), certs, revocations, wrapped_keys, manifest, authorization }))
    }

    async fn adopt_replacement(&self, session: &Session, pending: &Pending, made: &Made, request: &KeyReplacement) -> Result<Reconnect> {
        let key = AccountKey::from_bytes(*bytes(&made.account_key)?);
        let state: AccountState = self.with_token(session, Method::GET, "/account", &[]).await?;
        let recovery = recovery_from(&pending.new_words)?;
        let mut pin = Some(recovery_pin(&recovery_cert(&session.account, &recovery)));
        // It may have gone on since, for example with another device of the user.
        verify_state(&state, &session.account, &key.sign_public(), Some(&request.manifest), &mut pin)?;
        let me = Me {
            account: session.account.clone(),
            principal: made.principal.clone(),
            kind: PrincipalKind::Device,
            account_sign_public: key.sign_public(),
            secret: PrincipalSecret::from_bytes(*bytes(&made.secret)?),
            account_key: Some(key),
            confirmed: true,
        };
        let reconnect = self.losing()?;
        let list = to_text(&reconnect)?;
        self.become_member(me.clone(), |tx| {
            db::set_meta(tx, "reconnect", Some(&list))?;
            Ok(absorb_state(tx, &me, &state)?.1)
        })?;
        self.save_session(session)?;
        self.remove_secret("replace")?;
        Ok(reconnect)
    }

    /// Who still has to connect again, until `reconnect_done`.
    pub fn to_reconnect(&self) -> Result<Option<Reconnect>> {
        self.reader(|db| Ok(db::meta(db, "reconnect")?.and_then(|r| serde_json::from_str(&r).ok())))
    }
    pub fn reconnect_done(&self) -> Result<()> {
        self.with_db(|db| db::set_meta(db, "reconnect", None))
    }

    // ---- what an old principal left ----

    /// Writes again what this device had not sent when it became another principal, and ends the access of
    /// the old one. Called after a pull, so the current versions are known.
    pub(crate) async fn bring_over(&self, me: &Me) -> Result<()> {
        self.transact(|tx| {
            let mut q = tx.prepare("SELECT DISTINCT record FROM carried ORDER BY n")?;
            let records = q.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for record in records {
                bring_record(tx, me, &record)?;
            }
            tx.execute("DELETE FROM carried", [])?;
            // Files of what was not written again.
            tx.execute("DELETE FROM blobs WHERE todo = 1 AND NOT EXISTS (SELECT 1 FROM versions v WHERE v.record = blobs.record)", [])?;
            Ok(())
        })?;
        let Some(former) = self.with_db(|db| db::meta(db, "former"))? else { return Ok(()) };
        let active = self.with_db(|db| Ok(db::cert(db, &former)?.is_some() && db::revoked_after(db, &former)?.is_none()))?;
        if active && !me.is_agent() {
            self.replace(me, |c| c.principal == former).await?;
        }
        self.with_db(|db| db::set_meta(db, "former", None))
    }

    // ---- looking back ----

    /// Devices without access that wrote or deleted something.
    pub fn removed_devices(&self) -> Result<Vec<PrincipalInfo>> {
        let me = self.me()?;
        let (certs, active) = self.members()?;
        let mut out = Vec::new();
        for c in certs.into_iter().filter(|c| c.kind == PrincipalKind::Device && !active.contains(&c.principal)) {
            let wrote = "SELECT EXISTS (SELECT 1 FROM versions WHERE author = ?1 UNION ALL SELECT 1 FROM tombstones WHERE author = ?1)";
            if self.with_db(|db| Ok(db.query_row(wrote, [&c.principal], |r| r.get::<_, bool>(0))?))? {
                out.push(info(&me, c, &active));
            }
        }
        Ok(out)
    }
    /// What one device or agent wrote or deleted since then, newest first. What was refused is in `problems`.
    pub fn changes_by(&self, principal: &str, since: i64) -> Result<Vec<ReviewItem>> {
        self.reader(|db| {
            let mut q = db.prepare_cached(
                "SELECT record, uploaded_at, version_id, coalesce(seq, 0) FROM versions
                 WHERE author = ?1 AND branch = 0 AND seq IS NOT NULL AND problem IS NULL AND (uploaded_at IS NULL OR uploaded_at >= ?2)
                 UNION ALL SELECT record, uploaded_at, NULL, 0 FROM tombstones WHERE author = ?1 AND (uploaded_at IS NULL OR uploaded_at >= ?2)
                 ORDER BY 2 DESC, 4 DESC",
            )?;
            type Found = (String, Option<i64>, Option<String>);
            let found = q.query_map(params![principal, since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<Vec<Found>>>()?;
            let mut out = Vec::with_capacity(found.len());
            for (record, at, version_id) in found {
                let change = match version_id {
                    None => ReviewChange::Deleted,
                    Some(version_id) => {
                        let line: Vec<_> = db::main_line(db, &record)?.into_iter().filter(|r| r.problem.is_none()).collect();
                        let Some(i) = line.iter().position(|r| r.version_id == version_id) else { continue };
                        let current = i + 1 == line.len();
                        let mut line = line.into_iter().map(|r| r.data);
                        let before = if i > 0 { line.nth(i - 1).flatten() } else { None };
                        let Some(version) = line.next().flatten() else { continue };
                        ReviewChange::Wrote { version, before, current }
                    }
                };
                out.push(ReviewItem { record, at, change });
            }
            Ok(out)
        })
    }
    /// Writes an earlier version again on top of the newest, which the user has seen.
    pub fn restore_version(&self, record: &str, version_id: &str, base_version_id: &str) -> Result<Record> {
        self.device_write(|tx, me| {
            let line = db::main_line(tx, record)?;
            let trusted = || line.iter().filter(|r| r.problem.is_none());
            if trusted().next_back().is_none_or(|r| r.version_id != base_version_id) {
                return Err(if line.is_empty() { ClientError::NotFound } else { ClientError::Conflict });
            }
            let old = trusted().find(|r| r.version_id == version_id).and_then(|r| r.data.clone()).ok_or(ClientError::NotFound)?;
            self.append(tx, me, record, RecordState::Confirmed, same_content(old))
        })
    }
}

fn to_text(list: &Reconnect) -> Result<String> {
    serde_json::to_string(list).map_err(|_| ClientError::Other("the list cannot be stored".into()))
}
fn list_info(c: PrincipalCert) -> PrincipalInfo {
    let nobody = Me { account: String::new(), principal: String::new(), kind: PrincipalKind::Device, account_sign_public: String::new(), secret: PrincipalSecret::generate(), account_key: None, confirmed: false };
    info(&nobody, c, &HashSet::new())
}

fn may_propose(cert: &PrincipalCert, tx: &Connection, id: &str) -> bool {
    let collection = tx.query_row("SELECT json ->> '$.envelope.collection' FROM carried WHERE record = ?1 LIMIT 1", [id], |r| r.get::<_, String>(0));
    collection.is_ok_and(|c| db::may_write(cert, &c))
}
fn bring_record(tx: &Connection, me: &Me, id: &str) -> Result<()> {
    let deleted: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM tombstones WHERE record = ?1)", [id], |r| r.get(0))?;
    if deleted {
        return Ok(());
    }
    let mut q = tx.prepare("SELECT version_id, branch, previous, json FROM carried WHERE record = ?1 ORDER BY branch DESC, n")?;
    type Row = (String, i64, Option<String>, String);
    if me.is_agent() && !db::cert(tx, &me.principal)?.is_some_and(|c| may_propose(&c, tx, id)) {
        // Not granted this time.
        return Ok(());
    }
    let rows = q.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<Vec<Row>>>()?;
    let line = db::main_line(tx, id)?;
    let known = |v: &str| tx.query_row("SELECT 1 FROM versions WHERE version_id = ?1", [v], |_| Ok(())).optional().map(|r| r.is_some());
    let mut last = line.last().map(|l| (l.version_id.clone(), l.version));
    let winner = line.iter().rev().find(|r| r.problem.is_none()).map(|r| r.version_id.clone());
    // The old ID of the version before, and whether this row still continues the current history.
    let mut before: Option<String> = None;
    let mut fits = true;
    let mut step = 0;
    for (version_id, branch, previous, json) in rows {
        // It did arrive, and only the answer was lost.
        if known(&version_id)? {
            continue;
        }
        let mut record: Record = serde_json::from_str(&json).map_err(|_| ClientError::Storage("a stored record cannot be read".into()))?;
        if before.is_none() || before != previous {
            fits = previous == line.last().map(|l| l.version_id.clone()) || line.is_empty();
        }
        before = Some(version_id);
        let conflict = winner.as_ref().filter(|_| branch == 1 || !fits);
        let e = &mut record.envelope;
        e.version_id = new_id();
        e.recorded_by.clone_from(&me.principal);
        match conflict {
            // Its place in the history is decided when the user picks it.
            Some(_) => {
                step += 1;
                e.version = line.last().map_or(0, |l| l.version) + step;
            }
            None => {
                e.previous = last.as_ref().map(|l| l.0.clone());
                e.version = last.as_ref().map_or(1, |l| l.1 + 1);
                last = Some((e.version_id.clone(), e.version));
            }
        }
        let e = &record.envelope;
        let kind = if me.is_agent() { AuthorKind::Agent } else { AuthorKind::Device };
        db::insert_version(
            tx,
            &db::NewVersion {
                version_id: &e.version_id,
                record: id,
                version: e.version,
                collection: &db::word(e.collection),
                author: &me.principal,
                agent: kind == AuthorKind::Agent,
                seq: None,
                problem: None,
                sealed: None,
                data: Some(&record),
            },
        )?;
        if let Some(winner) = conflict {
            tx.execute("UPDATE versions SET branch = 1, against = ?2 WHERE version_id = ?1", params![e.version_id, winner])?;
        }
    }
    db::refresh_record(tx, id)
}
