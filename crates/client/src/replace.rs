//! Signing out everywhere else: a new account key and new collection keys, and nothing lost on the way.
use crate::{
    Client,
    account::{Fresh, Opened, generation, new_cert, principals, wrap_account_key},
    client::*,
    db,
    keys::*,
    sync::{author_of, says_the_same, known_manifest, tampered, verify_state},
    types::*,
};
use anamnesis_core::model::{Collection, Id, Record, RecordState};
use anamnesis_crypto::{self as crypto, AccountKey, CollectionKey, PrincipalSecret};
use anamnesis_protocol::{AccountState, LogEntry, LogItem, Manifest, PrincipalCert, PrincipalKind, PullResponse, Revocation, SealedVersion, SignOutOthers, SignedCert};
use reqwest::Method;
use rusqlite::{Connection, params};
use serde::{Deserialize, de::IgnoredAny};
use std::collections::{BTreeMap, HashMap, HashSet};

const TRIES: usize = 5;
const PAGE: &str = "500";
const HOLD: &str = "/account/hold";
const LOOK: &str = "some records could never be read again; look at the list first";

/// The old state, checked.
struct Old {
    opened: Opened,
    state: AccountState,
    manifest: Manifest,
    certs: Vec<PrincipalCert>,
    revocations: BTreeMap<String, Revocation>,
    /// The keys that this phone found.
    good: Keyring,
    /// The server went back to an older state. Its log may be another one than this phone saw.
    differs: bool,
}
/// What the log says. Reading goes on where it stopped, also after a lost connection.
#[derive(Default, Clone)]
pub(crate) struct Log {
    /// Up to here it is this phone's own log, which it has checked before.
    base: u64,
    /// After `base`.
    hashes: Vec<String>,
    /// Hash at `base`.
    start: String,
    /// With the last position of each.
    authors: HashMap<String, u64>,
    /// The last position at which this phone had checked the same entry before. Only after the server had changed its log.
    shared: u64,
    unreadable: BTreeMap<String, UnreadableRecord>,
    /// Records of which at least one version can be read.
    readable: HashSet<String>,
    /// Files and the documents that name them.
    files: HashMap<String, String>,
}
/// A log for the next step, also in a later passkey session. It fits the same account key and the same view of the server.
/// With another collection key more of it could be read, and with an earlier end of someone's access less of it would count.
pub(crate) struct Held {
    sign_public: String,
    differs: bool,
    missing: Vec<(String, u32)>,
    revocations: BTreeMap<String, Revocation>,
    log: Log,
}
impl Log {
    fn end(&self) -> (u64, &str) {
        (self.base + self.hashes.len() as u64, self.hashes.last().unwrap_or(&self.start))
    }
    fn lost(&mut self, record: &str, collection: Collection, at: Option<i64>, versions: u32) {
        let new = UnreadableRecord { record: record.into(), collection, at: None, versions: 0 };
        let found = self.unreadable.entry(record.into()).or_insert(new);
        found.versions += versions;
        found.at = found.at.max(at);
    }
    /// A version that counts, and what `open` made of it.
    fn version(&mut self, sealed: &SealedVersion, agent: bool, at: Option<i64>, plain: Option<Vec<u8>>) {
        #[derive(Deserialize)]
        struct Plain {
            record: Record,
        }
        let Some(plain) = plain.map(zeroize::Zeroizing::new) else {
            if let Some(collection) = db::collection(&sealed.collection) {
                self.lost(&sealed.record, collection, at, 1);
            }
            return;
        };
        self.readable.insert(sealed.record.clone());
        if let Ok(Plain { record }) = serde_json::from_slice(&plain) {
            self.files.extend(db::files_named(record, agent).map(|(id, _)| (id, sealed.record.clone())));
        }
    }
}

impl Client {
    /// What nobody can read after `sign_out_everywhere_else`, which refuses until the user has seen it. Usually
    /// empty. `versions` is 0 when only a file is lost. From now on no other device can change anything, so the list
    /// stays true. Needs a fresh passkey.
    pub async fn check_sign_out_everywhere_else(&self) -> Result<Vec<UnreadableRecord>> {
        let fresh = self.holding()?;
        let _one = self.online.lock().await;
        let (_, _, _, list) = self.look(&fresh).await?;
        let text = to_text(&list)?;
        self.with_db(|db| db::set_meta(db, "unreadable_seen", Some(&text)))?;
        Ok(list)
    }
    /// Ends the access of every other device, agent and passkey, also when this device is not in the account yet.
    /// Needs a fresh passkey. After `Offline` it can be called again. It may have happened, and then the next sign-in
    /// finds the new keys, so nothing has to be remembered here.
    pub async fn sign_out_everywhere_else(&self) -> Result<()> {
        let fresh = self.holding()?;
        {
            let _one = self.online.lock().await;
            let done = self.replace_keys(&fresh).await;
            // The user looks at the list, or tries again.
            let goes_on = match &done {
                Err(ClientError::NotAllowed(m)) => m == LOOK,
                Err(ClientError::Offline | ClientError::PasskeyNeeded) => true,
                _ => false,
            };
            if done.is_err() && !goes_on {
                let _ = self.cancel_sign_out_everywhere_else().await;
            }
            done?;
        }
        self.changed();
        // The rest can wait: it is an ordinary sync.
        let _ = self.sync().await;
        Ok(())
    }
    /// Lets the other devices write again, when the user goes back after `check_sign_out_everywhere_else`. Without
    /// it, that happens by itself after 5 minutes.
    pub async fn cancel_sign_out_everywhere_else(&self) -> Result<()> {
        // Without a passkey session there is no hold either.
        let Ok(fresh) = self.holding() else { return Ok(()) };
        match self.protected::<IgnoredAny>(&fresh, Method::DELETE, HOLD, None::<&()>).await {
            Ok(_) | Err(ClientError::PasskeyNeeded) => Ok(()),
            Err(e) => Err(e),
        }
    }
    /// Records of which this device cannot read a single version, although it has every key of the account.
    pub fn unreadable_records(&self) -> Result<Vec<UnreadableRecord>> {
        self.reader(|db| {
            let mut q = db.prepare_cached(
                "SELECT record, collection, max(uploaded_at), count(*) FROM versions v WHERE branch = 0 AND problem_kind IN ('junk', 'key')
                   AND NOT EXISTS (SELECT 1 FROM versions o WHERE o.record = v.record AND o.json IS NOT NULL) GROUP BY record ORDER BY record",
            )?;
            let rows = q.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows.into_iter().filter_map(|(record, collection, at, versions)| Some(UnreadableRecord { record, collection: db::collection(&collection)?, at, versions })).collect())
        })
    }

    async fn replace_keys(&self, fresh: &Fresh) -> Result<()> {
        for _ in 0..TRIES {
            let (old, log, files, list) = self.look(fresh).await?;
            if !list.is_empty() && self.with_db(|db| db::meta(db, "unreadable_seen"))? != Some(to_text(&list)?) {
                return Err(ClientError::NotAllowed(LOOK.into()));
            }
            let generation = old.opened.generation.max(self.with_db(|db| generation(db))?) + 1;
            let ends = self.with_db(|db| ends(db, &old, &log))?;
            let (me, request) = build(fresh, old, &log, &ends, files, generation)?;
            let mut sent = self.protected::<AccountState>(fresh, Method::POST, "/account/sign-out-others", Some(&request)).await;
            if matches!(sent, Err(ClientError::Offline)) {
                // It may have been done although no answer came.
                let state: AccountState = self.protected(fresh, Method::GET, "/account", None::<&()>).await?;
                if state.account_sign_public != me.account_sign_public {
                    continue;
                }
                sent = Ok(state);
            }
            let state = match sent {
                // Another passkey had the hold in between.
                Err(ClientError::Conflict) => continue,
                r => r?,
            };
            *lock(&self.held) = None;
            // Nothing here changes unless the server shows a state with this new device, signed by the new key.
            return self.join(me, &state, generation, true);
        }
        Err(ClientError::Offline)
    }

    /// Takes the hold, and then reads everything that the change depends on. Returns the old state, the log, the files
    /// that stay, and what will be lost.
    async fn look(&self, fresh: &Fresh) -> Result<(Old, Log, Vec<Id>, Vec<UnreadableRecord>)> {
        self.protected::<IgnoredAny>(fresh, Method::POST, HOLD, None::<&()>).await?;
        let old = self.read_old(fresh).await?;
        let (sign_public, missing) = (old.opened.key.sign_public(), old.good.missing(&old.manifest));
        let fits = |h: &Held| {
            let counted = |(id, end): (&String, &Revocation)| h.revocations.contains_key(id) || h.log.authors.get(id).is_none_or(|last| *last <= end.log_seq);
            h.sign_public == sign_public && h.differs == old.differs && h.missing.iter().all(|m| missing.contains(m)) && old.revocations.iter().all(counted)
        };
        let mut log = match lock(&self.held).take().filter(fits) {
            Some(held) => held.log,
            None => self.with_db(|db| start_log(db, &old))?,
        };
        let read = self.read_log(fresh, &old, &mut log).await;
        if matches!(read, Ok(()) | Err(ClientError::Offline | ClientError::PasskeyNeeded)) {
            // What the server changed is read anew.
            *lock(&self.held) = Some(Held { sign_public, differs: old.differs, missing, revocations: old.revocations.clone(), log: log.clone() });
        }
        read?;
        let (files, list) = self.sort_files(fresh, &old, &log).await?;
        Ok((old, log, files, list))
    }
    async fn read_old(&self, fresh: &Fresh) -> Result<Old> {
        let state: AccountState = self.protected(fresh, Method::GET, "/account", None::<&()>).await?;
        let opened = self.open_key(fresh, &state)?;
        let differs = self.member().is_some() && (self.phase() == Phase::LogChanged || self.is_older(&opened)?);
        let sign_public = opened.key.sign_public();
        // A device that knows this key also knows what came before.
        let known = match self.member() {
            Some(me) if me.account_sign_public == sign_public && !differs => self.with_db(|db| known_manifest(db))?,
            _ => None,
        };
        let manifest = verify_state(&state, &fresh.session.account, &sign_public, known.as_ref())?;
        let (certs, revocations) = principals(&state, &sign_public)?;
        let good = self.good_keys(&opened.key, &state, &manifest);
        Ok(Old { opened, state, manifest, certs, revocations, good, differs })
    }
    /// Reads the rest of the log. Checks its chain and its signatures, not what it says.
    async fn read_log(&self, fresh: &Fresh, old: &Old, log: &mut Log) -> Result<()> {
        let by_id: HashMap<&str, &PrincipalCert> = old.certs.iter().map(|c| (c.principal.as_str(), c)).collect();
        loop {
            let (seq, hash) = log.end();
            // The last known entry once more: a server that rolled back cannot show it.
            let page: PullResponse = self.protected_get(fresh, Method::GET, "/versions", &[("after", &seq.saturating_sub(1).to_string()), ("limit", PAGE)], None::<&()>).await?;
            let mut entries = page.entries.into_iter();
            if seq > 0 {
                let first = entries.next().ok_or_else(|| tampered("the server lost records that it had before"))?;
                if first.seq != seq || first.hash != hash {
                    return Err(tampered("the server changed its log"));
                }
            }
            let before = seq;
            for entry in entries {
                self.read_entry(old, &by_id, log, &entry)?;
            }
            if !page.has_more {
                break;
            }
            if log.end().0 == before {
                return Err(tampered("the server's log does not end"));
            }
        }
        let (at, signed) = (old.manifest.log_seq, &old.manifest.log_hash);
        let found = if at <= log.base { self.with_db(|db| db::chain_at(db, at))? } else { usize::try_from(at - log.base - 1).ok().and_then(|n| log.hashes.get(n).cloned()) };
        match found {
            None => Err(tampered("the log is older than the account's signed state")),
            Some(hash) if hash != *signed => Err(tampered("the log is not the one that the account signed")),
            Some(_) => Ok(()),
        }
    }
    fn read_entry(&self, old: &Old, by_id: &HashMap<&str, &PrincipalCert>, log: &mut Log, entry: &LogEntry) -> Result<()> {
        let (seq, hash) = log.end();
        let malformed = |_| tampered("a log entry is malformed");
        let digest = crypto::item_digest(&entry.item).map_err(malformed)?;
        let expected = crypto::chain_hash((seq > 0).then_some(hash), &digest).map_err(malformed)?;
        if entry.seq != seq + 1 || entry.hash != expected {
            return Err(tampered("the log's hash chain is broken"));
        }
        let author = author_of(&entry.item);
        let cert = *by_id.get(author).ok_or_else(|| tampered("something was written by an unknown device or agent"))?;
        let (key, account) = (cert.sign_public.as_str(), &old.manifest.account);
        let signed = match &entry.item {
            LogItem::Version { sealed } => crypto::verify_version(sealed, key).is_ok() && sealed.account == *account,
            LogItem::Purged { purged } => crypto::verify_purged(purged, key).is_ok() && purged.account == *account,
            LogItem::Deleted { tombstone } => crypto::verify_tombstone(tombstone, key).is_ok() && tombstone.account == *account,
        };
        if !signed {
            return Err(tampered("a log entry has a bad signature"));
        }
        // Also what comes after the shared position: the user can keep it afterwards.
        let counts = old.revocations.get(author).is_none_or(|r| entry.seq <= r.log_seq);
        match &entry.item {
            // What never counted is no loss.
            LogItem::Version { sealed } if counts && db::may_write(cert, &sealed.collection) => {
                let opened = old.good.get(&sealed.collection, sealed.key_version).and_then(|k| crypto::open_version(sealed, k, key).ok());
                if opened.is_some() || !self.has_read(&sealed.version_id)? {
                    log.version(sealed, cert.kind == PrincipalKind::Agent, Some(entry.uploaded_at), opened);
                }
            }
            LogItem::Deleted { tombstone } if counts && cert.kind == PrincipalKind::Device => {
                log.unreadable.remove(&tombstone.record);
            }
            _ => {}
        }
        if old.differs && self.with_db(|db| db::chain_at(db, entry.seq))?.as_ref() == Some(&entry.hash) {
            log.shared = entry.seq;
        }
        log.authors.insert(author.into(), entry.seq);
        log.hashes.push(entry.hash.clone());
        Ok(())
    }
    fn has_read(&self, version_id: &str) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM versions WHERE version_id = ?1 AND json IS NOT NULL UNION ALL SELECT 1 FROM carried WHERE version_id = ?1)";
        self.with_db(|db| Ok(db.query_row(sql, [version_id], |r| r.get(0))?))
    }
    /// The files that stay: those that a record names, and those of records that nobody can read, which the user can
    /// delete afterwards. The server keeps all others for a while. Not those under a lost key: a phone that has one
    /// uploads it again when it finds it missing.
    async fn sort_files(&self, fresh: &Fresh, old: &Old, log: &Log) -> Result<(Vec<Id>, Vec<UnreadableRecord>)> {
        let mut files = log.files.clone();
        let (here, older) = self.with_db(|db| Ok((local_files(db, &mut files)?, db::older_files(db)?)))?;
        let mut lost = Log { unreadable: log.unreadable.clone(), ..Default::default() };
        let mut stay = Vec::new();
        for route in ["/blobs", "/blobs/deleted"] {
            for blob in self.list_files(Some(fresh), route).await? {
                if route == "/blobs/deleted" && older.contains_key(&blob.id) {
                    // The user deleted it, or has no use for it.
                    continue;
                }
                match files.get(&blob.id) {
                    Some(_) if old.good.get(&blob.collection, blob.key_version).is_some() => stay.push(blob.id),
                    Some(document) => {
                        if let Some(collection) = db::collection(&blob.collection).filter(|_| !here.contains(&blob.id)) {
                            lost.lost(document, collection, None, 0);
                        }
                    }
                    None => {
                        if blob.record.is_some_and(|r| log.unreadable.contains_key(&r) && !log.readable.contains(&r)) {
                            stay.push(blob.id);
                        }
                    }
                }
            }
        }
        Ok((stay, lost.unreadable.into_values().collect()))
    }

    // ---- what an old principal left ----

    /// Compares what this device could read when it became another principal with what has arrived, and writes
    /// again what is missing. Called after a pull, so the current versions are known.
    pub(crate) fn bring_over(&self, me: &Me) -> Result<()> {
        self.transact(|tx| {
            // Most of it is there, as it was.
            tx.execute("DELETE FROM carried WHERE EXISTS (SELECT 1 FROM versions v WHERE v.version_id = carried.version_id AND v.problem IS NULL AND v.json = carried.json)", [])?;
            let mut q = tx.prepare("SELECT DISTINCT record FROM carried ORDER BY n")?;
            let records = q.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            for record in records {
                bring_record(tx, me, &record)?;
            }
            tx.execute("DELETE FROM carried", [])?;
            Ok(())
        })
    }
}

/// Where a phone that has checked the log before goes on.
fn start_log(db: &Connection, old: &Old) -> Result<Log> {
    if old.differs {
        return Ok(Log { start: db::EMPTY_LOG.into(), ..Default::default() });
    }
    let (base, start) = db::head(db)?;
    let mut log = Log { base, start, ..Default::default() };
    let all = |sql: &str| Ok::<_, ClientError>(db.prepare(sql)?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<HashSet<String>>>()?);
    log.authors = all("SELECT principal FROM authors")?.into_iter().map(|a| (a, base)).collect();
    log.readable = all("SELECT DISTINCT record FROM versions WHERE json IS NOT NULL")?;
    let mut q = db.prepare(
        "SELECT record, collection, uploaded_at, sealed FROM versions WHERE branch = 0 AND seq IS NOT NULL AND problem_kind IN ('junk', 'key')
           AND version_id NOT IN (SELECT version_id FROM carried)",
    )?;
    let rows = q.query_map([], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<Vec<(String, String, Option<i64>, Option<String>)>>>()?;
    for (record, collection, at, sealed) in rows {
        let sealed: Option<SealedVersion> = sealed.and_then(|s| serde_json::from_str(&s).ok());
        let author = sealed.as_ref().and_then(|s| old.certs.iter().find(|c| c.principal == s.author));
        if let (Some(sealed), Some(author)) = (sealed, author) {
            // Its key had not arrived. Now it may have.
            let opened = old.good.get(&collection, sealed.key_version).and_then(|k| crypto::open_version(&sealed, k, &author.sign_public).ok());
            log.version(&sealed, author.kind == PrincipalKind::Agent, at, opened);
        } else if let Some(collection) = db::collection(&collection) {
            log.lost(&record, collection, at, 1);
        }
    }
    Ok(log)
}
/// Adds the files that the records on this phone name, and returns those that it has itself.
fn local_files(db: &Connection, files: &mut HashMap<String, String>) -> Result<HashSet<String>> {
    let mut q = db.prepare(
        "SELECT record, json, agent FROM versions WHERE json ->> '$.body.type' = 'document'
         UNION ALL SELECT record, json, 0 FROM carried WHERE json ->> '$.body.type' = 'document'",
    )?;
    for row in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get(2)?)))? {
        let (record, json, agent) = row?;
        let document: Record = serde_json::from_str(&json).map_err(|_| ClientError::Storage("a stored record cannot be read".into()))?;
        files.extend(db::files_named(document, agent).map(|(id, _)| (id, record.clone())));
    }
    let mut here = HashSet::new();
    let mut q = db.prepare("SELECT id, record FROM blobs WHERE data IS NOT NULL")?;
    for row in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (id, record) = row?;
        here.insert(id.clone());
        files.entry(id).or_insert(record);
    }
    Ok(here)
}
/// Where the access of each old author ends: at the end of the log. If the server had changed its log, at the last position
/// that this phone had checked before, or where it knows that the access ended: what follows may be a thief's.
fn ends(db: &Connection, old: &Old, log: &Log) -> Result<HashMap<String, (u64, String)>> {
    let (head, hash) = log.end();
    let mut out = HashMap::new();
    for author in log.authors.keys() {
        let end = if old.differs {
            let seq = db::revoked_after(db, author)?.map_or(log.shared, |s| s.min(log.shared));
            (seq, db::chain_at(db, seq)?.ok_or_else(|| ClientError::Storage("the log is incomplete here".into()))?)
        } else {
            (head, hash.into())
        };
        out.insert(author.clone(), end);
    }
    Ok(out)
}
fn build(fresh: &Fresh, old: Old, log: &Log, ends: &HashMap<String, (u64, String)>, files: Vec<Id>, generation: u64) -> Result<(Me, SignOutOthers)> {
    let account = &fresh.session.account;
    let key = AccountKey::generate();
    let secret = PrincipalSecret::generate();
    let device = new_cert(account, new_id(), PrincipalKind::Device, "", &secret);
    let mut ring = old.good;
    // A thief could have signed keys that nobody can open. The new list leaves them out, and what was written under
    // them stays unreadable. Nothing else of the old list is copied.
    for collection in COLLECTIONS {
        let next = old.manifest.keys.get(collection).map_or(0, Vec::len) + 1;
        ring.add(collection, u32::try_from(next).map_err(|_| tampered("the account state is malformed"))?, CollectionKey::generate());
    }

    // Whoever wrote something is still known, and cut off. Nobody else is.
    let (log_seq, log_hash) = log.end();
    let authors: Vec<&PrincipalCert> = old.certs.iter().filter(|c| log.authors.contains_key(&c.principal)).collect();
    let certs: Vec<SignedCert> = authors.iter().copied().chain([&device]).map(|c| key.sign_cert(c)).collect();
    let revocations: Vec<_> = authors
        .iter()
        .map(|c| {
            let now = || {
                let (log_seq, log_hash) = ends.get(&c.principal).cloned().unwrap_or((log_seq, log_hash.into()));
                Revocation { account: account.clone(), principal: c.principal.clone(), revoked_at: now(), log_seq, log_hash }
            };
            key.sign_revocation(&old.revocations.get(&c.principal).cloned().unwrap_or_else(now))
        })
        .collect();
    let mut wrapped_keys = vec![wrap_account_key(&key, &device)?];
    wrapped_keys.extend(ring.wrap_for(&key, &device)?);
    wrapped_keys.extend(ring.account_copies(&key, account)?);
    let manifest = key.sign_manifest_v1(&Manifest {
        account: account.clone(),
        epoch: old.manifest.epoch + 1,
        certs: crypto::cert_hashes(&certs),
        revocations: crypto::revocation_hashes(&revocations),
        keys: ring.ids(),
        previous: Some(crypto::manifest_hash(&old.state.manifest)),
        log_seq,
        log_hash: log_hash.into(),
        issued_at: now(),
    });
    let account_sign_public = key.sign_public();
    let prf_wrap = fresh.passkey.wrap(account, generation, &key)?;
    let me = Me { account: account.clone(), principal: device.principal, kind: PrincipalKind::Device, account_sign_public: account_sign_public.clone(), secret, account_key: Some(key), confirmed: true };
    Ok((me, SignOutOthers { account_sign_public, certs, revocations, wrapped_keys, prf_wrap, manifest, files }))
}
fn to_text(list: &[UnreadableRecord]) -> Result<String> {
    serde_json::to_string(list).map_err(|_| ClientError::Other("the list cannot be stored".into()))
}
fn may_propose(cert: &PrincipalCert, tx: &Connection, id: &str) -> bool {
    let collection = tx.query_row("SELECT json ->> '$.envelope.collection' FROM carried WHERE record = ?1 LIMIT 1", [id], |r| r.get::<_, String>(0));
    collection.is_ok_and(|c| db::may_write(cert, &c))
}
/// A new version of this device, after whatever is there.
fn put_on_top(tx: &Connection, me: &Me, mut record: Record, state: RecordState, made: Option<&str>) -> Result<()> {
    let id = record.envelope.id.clone();
    let line = db::main_line(tx, &id)?;
    let e = &mut record.envelope;
    e.version_id = new_id();
    e.recorded_by.clone_from(&me.principal);
    e.state = state;
    e.previous = line.last().map(|l| l.version_id.clone());
    e.version = line.last().map_or(1, |l| l.version + 1);
    store(tx, me, &record, made)?;
    db::refresh_record(tx, &id)
}
fn store(tx: &Connection, me: &Me, record: &Record, made: Option<&str>) -> Result<()> {
    let e = &record.envelope;
    db::insert_version(
        tx,
        &db::NewVersion {
            version_id: &e.version_id,
            record: &e.id,
            version: e.version,
            collection: &db::word(e.collection),
            author: &me.principal,
            agent: me.is_agent(),
            seq: None,
            problem: None,
            sealed: None,
            data: Some(record),
            uploaded_at: None,
        },
    )?;
    db::set_made(tx, &e.version_id, made)
}
fn bring_record(tx: &Connection, me: &Me, id: &str) -> Result<()> {
    if tx.query_row("SELECT EXISTS (SELECT 1 FROM tombstones WHERE record = ?1)", [id], |r| r.get(0))? {
        return Ok(());
    }
    if me.is_agent() && !db::cert(tx, &me.principal)?.is_some_and(|c| may_propose(&c, tx, id)) {
        // Not granted this time.
        return Ok(());
    }
    type Row = (String, i64, Option<String>, String, Option<String>, bool);
    let mut q = tx.prepare("SELECT version_id, branch, previous, json, made, own FROM carried WHERE record = ?1 ORDER BY branch DESC, n")?;
    let rows = q.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?.collect::<rusqlite::Result<Vec<Row>>>()?;
    let mut absent = Vec::new();
    let mut healed = Vec::new();
    for (version_id, branch, previous, json, made, own) in rows {
        let record: Record = serde_json::from_str(&json).map_err(|_| ClientError::Storage("a stored record cannot be read".into()))?;
        match db::version_by_id(tx, &version_id)? {
            // It did arrive, and at most the answer was lost.
            Some(there) if there.problem.is_none() && there.data.as_ref() == Some(&record) => {}
            Some(_) if me.is_agent() => {}
            // Readable, and listed as a problem.
            Some(there) if there.problem_kind.as_deref() == Some("rule") => {}
            // Written after its author's access had ended. The user finds it among the late entries.
            Some(there) if !own && matches!(there.problem_kind.as_deref(), Some("cut" | "dropped" | "trust")) => {}
            // It arrived, but cannot be read or does not count any more. This device has read and accepted it.
            Some(there) if there.problem.is_some() => {
                tx.execute("UPDATE versions SET json = ?2, problem = NULL, problem_kind = NULL, sealed = NULL WHERE version_id = ?1", params![version_id, json])?;
                db::set_made(tx, &version_id, made.as_deref())?;
                healed.push((there.version, record, made));
            }
            _ => absent.push((version_id, branch, previous, record, made)),
        }
    }

    let line = db::main_line(tx, id)?;
    // What only this device can read is written again for the others, unless something newer has taken its place.
    healed.sort_by_key(|h| h.0);
    let is_healed = |version: u32| healed.iter().any(|h| h.0 == version);
    for (version, record, made) in &healed {
        if !line.iter().any(|r| r.version > *version && r.problem.is_none() && !is_healed(r.version)) {
            put_on_top(tx, me, record.clone(), record.envelope.state, made.as_deref())?;
        }
    }

    let winner = line.iter().rev().find(|r| r.problem.is_none()).map(|r| r.version_id.clone());
    // The old ID of the version before, and whether this row still continues the current history.
    let mut before: Option<String> = None;
    let mut fits = true;
    let mut step = 0;
    // Another phone may have written the same again already, in the same order.
    let mut rest = line.as_slice();
    for (version_id, branch, previous, record, made) in absent {
        let there = |r: &db::VersionRow| branch == 0 && r.problem.is_none() && r.data.as_ref().is_some_and(|d| says_the_same(d, &record));
        if let Some(n) = rest.iter().position(there) {
            rest = &rest[n + 1..];
            (before, fits) = (Some(version_id), rest.is_empty());
            continue;
        }
        if branch == 0 {
            rest = &[];
        }
        if before.is_none() || before != previous {
            fits = previous == line.last().map(|l| l.version_id.clone()) || line.is_empty();
        }
        before = Some(version_id);
        match winner.as_deref().filter(|_| branch == 1 || !fits) {
            None => put_on_top(tx, me, record.clone(), record.envelope.state, made.as_deref())?,
            // Its place in the history is decided when the user picks it.
            Some(winner) => {
                step += 1;
                let (mut record, last) = (record, line.last().map_or(0, |l| l.version));
                let e = &mut record.envelope;
                (e.version_id, e.version) = (new_id(), last + step);
                e.recorded_by.clone_from(&me.principal);
                store(tx, me, &record, made.as_deref())?;
                tx.execute("UPDATE versions SET branch = 1, against = ?2 WHERE version_id = ?1", params![record.envelope.version_id, winner])?;
            }
        }
    }
    db::refresh_record(tx, id)
}
