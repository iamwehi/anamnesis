//! Sync. The server is not trusted: every page is checked before any of it is stored.
use crate::{Client, account::Fresh, client::*, db, http::{Payload, Route}, keys::*, types::*};
use anamnesis_core::model::{AuthorKind, Record, RecordState};
use anamnesis_crypto as crypto;
use anamnesis_protocol::{AccountState, B64, LogEntry, LogItem, Manifest, PrincipalCert, PrincipalKind, PullResponse, KeyCopies, PurgedVersion, PushOutcome, PushRequest, PushResponse, SealedVersion, SignedCert, SignedManifest, SignedRevocation, Tombstone};
use reqwest::Method;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::{cell::Cell, collections::HashSet};

const PAGE: &str = "500";
const FILES: &str = "1000";
const MAX_PUSH: usize = 100;
const MAX_PUSH_BYTES: usize = 4 << 20;

/// Our own words for why the server refused an upload. Its text is never repeated.
fn refusal(reason: &str) -> &'static str {
    match reason {
        "wrong_collection" => "the record is in another collection there",
        "deleted" => "the record was deleted",
        "too_large" => "it is too large",
        "storage_full" => "the account's storage is full",
        "not_granted" => "this collection was not granted",
        _ => "no known reason",
    }
}

/// What is encrypted: the record, and what its author had seen of the account and the log.
#[derive(Serialize, Deserialize)]
struct Plain<R> {
    seen_epoch: u64,
    seen_manifest: B64,
    seen_seq: u64,
    seen_hash: B64,
    /// `db::IMPORTED` or `db::WITHDRAWN`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    made: Option<String>,
    record: R,
}

/// The server no longer shows what it, or the account, showed before. Trying again does not help.
pub(crate) const LOG_CHANGED: [&str; 5] = [
    "the server changed its log",
    "the server lost records that it had before",
    "the log is not the one that the account signed",
    "the log is older than the account's signed state",
    "the account state does not follow the last one seen",
];
pub(crate) fn tampered(m: &str) -> ClientError {
    ClientError::Integrity(m.into())
}

/// Checks that an account state is complete and signed: the certs and revocations are exactly the
/// ones that its manifest lists. `known` is the last manifest accepted.
pub(crate) fn verify_state(state: &AccountState, account: &str, sign_public: &str, known: Option<&SignedManifest>) -> Result<Manifest> {
    if state.account != account || state.account_sign_public != sign_public {
        return Err(tampered("the server sent another account"));
    }
    let manifest = match known {
        Some(known) => crypto::verify_next_manifest(sign_public, known, &state.manifest),
        None => crypto::verify_signed_manifest(sign_public, &state.manifest),
    }
    .map_err(|e| {
        tampered(match e {
            crypto::CryptoError::History => "the account state does not follow the last one seen",
            _ => "the account state is not signed by the account",
        })
    })?;
    let complete = manifest.account == account
        && crypto::cert_hashes(&state.certs) == manifest.certs
        && state.certs.len() == manifest.certs.len()
        && crypto::revocation_hashes(&state.revocations) == manifest.revocations
        && state.revocations.len() == manifest.revocations.len();
    if !complete {
        return Err(tampered("the list of devices and agents is not the signed one"));
    }
    let mut principals = HashSet::new();
    for c in &state.certs {
        let cert = crypto::verify_cert(sign_public, c).map_err(|_| tampered("a certificate is not signed by the account"))?;
        if cert.account != account || cert.principal == crypto::ACCOUNT_PRINCIPAL || !principals.insert(cert.principal) {
            return Err(tampered("a certificate does not fit the account"));
        }
    }
    for r in &state.revocations {
        let r = crypto::verify_revocation(sign_public, r).map_err(|_| tampered("a revocation is not signed by the account"))?;
        if r.account != account || !principals.contains(&r.principal) {
            return Err(tampered("a revocation does not fit the account"));
        }
    }
    Ok(manifest)
}
/// Verifies and stores an account state. Returns the keys it leaves this principal with.
pub(crate) fn absorb_state(tx: &Transaction, me: &Me, state: &AccountState) -> Result<(Manifest, Keyring)> {
    let known = known_manifest(tx)?;
    let manifest = verify_state(state, &me.account, &me.account_sign_public, known.as_ref())?;
    // A cert cannot change: the signed lists only grow, and each principal is in them once.
    for c in &state.certs {
        let cert = crypto::verify_cert(&me.account_sign_public, c).map_err(|_| tampered("a certificate is not signed by the account"))?;
        tx.execute("INSERT OR IGNORE INTO certs (principal, cert) VALUES (?1, ?2)", params![cert.principal, c.cert])?;
    }
    for r in &state.revocations {
        let r = crypto::verify_revocation(&me.account_sign_public, r).map_err(|_| tampered("a revocation is not signed by the account"))?;
        tx.execute("INSERT OR IGNORE INTO revocations (principal, log_seq, log_hash) VALUES (?1, ?2, ?3)", params![r.principal, r.log_seq, r.log_hash])?;
    }
    for w in state.wrapped_keys.iter().filter(|w| w.principal == me.principal) {
        let opened = Keyring::open(&me.account, &me.account_sign_public, &me.secret, std::iter::once(w));
        if !opened.is_empty() {
            tx.execute("INSERT INTO wraps (purpose, sealed) SELECT ?1, ?2 WHERE NOT EXISTS (SELECT 1 FROM wraps WHERE purpose = ?1)", [&w.purpose, &w.sealed])?;
        }
    }
    let cert = db::cert(tx, &me.principal)?.ok_or_else(|| tampered("this device or agent is not in the account"))?;
    let ring = Keyring::load(tx, me)?;
    ring.check(&manifest, |c| db::may_read(&cert, c))?;
    if let Some(key) = &me.account_key {
        let copies = Keyring::open_account_copies(key, &me.account, &state.wrapped_keys, &manifest);
        let bad = copies.missing(&manifest).len();
        db::set_meta(tx, "bad_copies", (bad > 0).then(|| bad.to_string()).as_deref())?;
    }

    let hash = crypto::manifest_hash(&state.manifest);
    let mut epochs = vec![(manifest.epoch, &hash)];
    if let Some(previous) = &manifest.previous {
        epochs.push((manifest.epoch - 1, previous));
    }
    for (epoch, hash) in epochs {
        tx.execute("INSERT OR IGNORE INTO manifests (epoch, hash) VALUES (?1, ?2)", params![epoch, hash])?;
    }
    let text = serde_json::to_string(&state.manifest).map_err(|_| ClientError::Other("the account state cannot be stored".into()))?;
    db::set_meta(tx, "manifest", Some(&text))?;
    Ok((manifest, ring))
}
pub(crate) fn known_manifest(db: &Connection) -> Result<Option<SignedManifest>> {
    db::meta(db, "manifest")?.map(|m| serde_json::from_str(&m).map_err(|_| ClientError::Storage("the account state cannot be read".into()))).transpose()
}
fn manifest_at(db: &Connection, epoch: u64) -> Result<Option<String>> {
    let Ok(epoch) = i64::try_from(epoch) else { return Ok(None) };
    Ok(db.query_row("SELECT hash FROM manifests WHERE epoch = ?1", [epoch], |r| r.get(0)).optional()?)
}
fn epoch(db: &Connection) -> Result<u64> {
    Ok(db.query_row("SELECT coalesce(max(epoch), 0) FROM manifests", [], |r| r.get(0))?)
}

/// The account state after a change.
pub(crate) struct NextState<'a> {
    pub current: &'a SignedManifest,
    pub manifest: &'a Manifest,
    pub certs: Vec<SignedCert>,
    pub revocations: Vec<SignedRevocation>,
    pub ring: &'a Keyring,
    pub head: (u64, String),
}
impl NextState<'_> {
    pub fn sign(&self, key: &crypto::AccountKey) -> SignedManifest {
        key.sign_manifest_v1(&Manifest {
            account: self.manifest.account.clone(),
            epoch: self.manifest.epoch + 1,
            certs: crypto::cert_hashes(&self.certs),
            revocations: crypto::revocation_hashes(&self.revocations),
            keys: self.ring.ids(),
            previous: Some(crypto::manifest_hash(self.current)),
            log_seq: self.head.0,
            log_hash: self.head.1.clone(),
            issued_at: now(),
        })
    }
}

/// How the client judges one version.
struct Judged {
    data: Option<Record>,
    made: Option<String>,
    problem: Option<(&'static str, String)>,
    /// A later account state may settle the problem, so the sealed version is kept to look again.
    later: bool,
}
impl Judged {
    fn refuse(kind: &'static str, why: &str) -> Self {
        Self { data: None, made: None, problem: Some((kind, why.into())), later: false }
    }
    fn refuse_for_now(kind: &'static str, why: &str) -> Self {
        Self { later: true, ..Self::refuse(kind, why) }
    }
}

/// A file as the server lists it.
#[derive(Deserialize)]
pub(crate) struct StoredBlob {
    pub id: String,
    pub collection: String,
    /// What its uploader said. A thief can say anything, but only about files of their own.
    pub record: Option<String>,
    pub size: u64,
    pub key_version: u32,
}
#[derive(Deserialize)]
struct BlobPage {
    blobs: Vec<StoredBlob>,
    has_more: bool,
}

/// Some entries, inside one transaction. Any error drops all of them.
struct Page<'a> {
    tx: &'a Transaction<'a>,
    me: &'a Me,
    ring: &'a Keyring,
    /// The account was reloaded for this page, so what is still missing is really missing.
    reloaded: bool,
    /// Set when reloading the account may help.
    reload: &'a Cell<bool>,
}
impl Page<'_> {
    fn missing(&self, m: &str) -> ClientError {
        self.reload.set(true);
        tampered(m)
    }
    fn author(&self, id: &str) -> Result<PrincipalCert> {
        db::cert(self.tx, id)?.ok_or_else(|| self.missing("something was written by an unknown device or agent"))
    }
    /// Whether this author still had access at `seq`.
    fn had_access(&self, author: &PrincipalCert, seq: u64) -> Result<bool> {
        Ok(db::revoked_after(self.tx, &author.principal)?.is_none_or(|last| seq <= last))
    }

    fn take(&self, entry: &LogEntry) -> Result<()> {
        let (seq, hash) = db::head(self.tx)?;
        if entry.seq <= seq {
            return if db::chain_at(self.tx, entry.seq)?.as_ref() == Some(&entry.hash) { Ok(()) } else { Err(tampered("the server changed its log")) };
        }
        if !self.me.is_agent() {
            let digest = crypto::item_digest(&entry.item).map_err(|_| tampered("a log entry is malformed"))?;
            let expected = crypto::chain_hash((seq > 0).then_some(hash.as_str()), &digest).map_err(|_| tampered("a log entry is malformed"))?;
            if entry.seq != seq + 1 || entry.hash != expected {
                return Err(tampered("the log's hash chain is broken"));
            }
        }
        match &entry.item {
            LogItem::Version { sealed } => self.version(entry, sealed)?,
            LogItem::Purged { purged } => self.purged(entry, purged)?,
            LogItem::Deleted { tombstone } => self.deleted(entry, tombstone)?,
        }
        self.tx.execute("INSERT OR IGNORE INTO authors (principal) VALUES (?1)", [author_of(&entry.item)])?;
        self.tx.execute("INSERT INTO chain (seq, hash) VALUES (?1, ?2)", params![entry.seq, entry.hash])?;
        Ok(())
    }

    fn version(&self, entry: &LogEntry, sealed: &SealedVersion) -> Result<()> {
        if sealed.account != self.me.account {
            return Err(tampered("a record version is from another account"));
        }
        let author = self.author(&sealed.author)?;
        crypto::verify_version(sealed, &author.sign_public).map_err(|_| tampered("a record version has a bad signature"))?;
        let deleted: Option<String> = self.tx.query_row("SELECT collection FROM tombstones WHERE record = ?1", [&sealed.record], |r| r.get(0)).optional()?;
        if deleted.is_some() {
            return Err(tampered("a deleted record came back"));
        }
        let line = db::main_line(self.tx, &sealed.record)?;
        let (stored, queued): (Vec<_>, Vec<_>) = line.into_iter().partition(|r| r.seq.is_some());
        let last = stored.last();
        let follows = sealed.previous.as_deref() == last.map(|l| l.version_id.as_str())
            && sealed.version == last.map_or(1, |l| l.version + 1)
            && last.is_none_or(|l| l.collection == sealed.collection);
        if !follows {
            return Err(tampered("a record's history does not fit together"));
        }
        let own = db::version_by_id(self.tx, &sealed.version_id)?;
        if own.is_none() && !queued.is_empty() {
            // Written here at the same time as this one. Kept until the user picks (rule 4), and out of the way of
            // the rules: after a restore two phones may both write a record anew.
            self.tx.execute(
                "UPDATE versions SET branch = 1, against = ?2 WHERE record = ?1 AND branch = 0 AND seq IS NULL",
                params![sealed.record, sealed.version_id],
            )?;
            db::refresh_record(self.tx, &sealed.record)?;
        }
        let judged = self.judge(sealed, &author, &stored, entry.seq, Some(entry.uploaded_at))?;

        if let Some(mine) = own {
            // Our own upload came back. Its content must be what this device wrote.
            if mine.seq.is_some() || sealed.author != self.me.principal || mine.data.is_none() || mine.data != judged.data {
                return Err(tampered("a version this device wrote came back changed"));
            }
            self.tx.execute("UPDATE versions SET seq = ?2, refused = NULL WHERE n = ?1", params![mine.n, entry.seq])?;
            return Ok(());
        }
        if let Some(mine) = queued.last() {
            // Nothing to pick when both say the same.
            let same = match (&mine.data, &judged.data) {
                (Some(a), Some(b)) if judged.problem.is_none() => says_the_same(a, b),
                _ => false,
            };
            if same {
                self.tx.execute("UPDATE versions SET branch = 2 WHERE against = ?1 AND branch = 1", [&sealed.version_id])?;
            }
        }
        if judged.problem.as_ref().is_some_and(|p| p.0 == "seen") {
            // Outlives the record, which that device could delete.
            db::set_meta(self.tx, &format!("{SUSPECT}{}", sealed.author), Some(""))?;
        }
        db::insert_version(
            self.tx,
            &db::NewVersion {
                version_id: &sealed.version_id,
                record: &sealed.record,
                version: sealed.version,
                collection: &sealed.collection,
                author: &sealed.author,
                agent: author.kind == PrincipalKind::Agent,
                seq: i64::try_from(entry.seq).ok(),
                problem: judged.problem,
                sealed: judged.later.then_some(sealed),
                data: judged.data.as_ref(),
                uploaded_at: Some(entry.uploaded_at),
            },
        )?;
        db::set_made(self.tx, &sealed.version_id, judged.made.as_deref())?;
        db::refresh_record(self.tx, &sealed.record)
    }

    /// `earlier` is the history before this version. An error means tampering; a problem means that
    /// the version is kept and not trusted.
    fn judge(&self, sealed: &SealedVersion, author: &PrincipalCert, earlier: &[db::VersionRow], seq: u64, uploaded_at: Option<i64>) -> Result<Judged> {
        if !db::may_write(author, &sealed.collection) {
            return Ok(Judged::refuse("trust", "its author may not write in this collection"));
        }
        if !self.had_access(author, seq)? {
            const WHY: &str = "written after its author's access was revoked, or the revocation was dated too early";
            // Only on a server that was restored from a backup. It may be a phone of the user that knew nothing of it, so
            // the user can look at it (`late_entries`).
            let judged = self.content(sealed, author, earlier, seq, true)?;
            return Ok(match judged.problem.as_ref().map(|p| p.0) {
                None => Judged { problem: Some(("cut", WHY.into())), ..judged },
                Some("junk" | "key") => Judged::refuse("junk", WHY),
                Some(_) => Judged::refuse("trust", WHY),
            });
        }
        if let (Some(at), Some(end)) = (uploaded_at, author.expires_at)
            && at > end
        {
            return Ok(Judged::refuse("trust", "written after its author's access ended"));
        }
        self.content(sealed, author, earlier, seq, false)
    }
    fn content(&self, sealed: &SealedVersion, author: &PrincipalCert, earlier: &[db::VersionRow], seq: u64, late: bool) -> Result<Judged> {
        let Some(key) = self.ring.get(&sealed.collection, sealed.key_version) else {
            // The signed list of keys was checked: one between others that is not here is lost for good.
            if self.ring.latest(&sealed.collection).is_some_and(|(newest, _)| sealed.key_version < newest) {
                return Ok(Judged::refuse("junk", "it cannot be decrypted"));
            }
            // A newer key means a newer account state.
            return if self.reloaded { Ok(Judged::refuse_for_now("key", "its encryption key has not arrived")) } else { Err(self.missing("an encryption key is missing")) };
        };
        let Ok(plain) = crypto::open_version(sealed, key, &author.sign_public) else {
            return Ok(Judged::refuse("junk", "it cannot be decrypted"));
        };
        let plain = zeroize::Zeroizing::new(plain);
        let Ok(plain) = serde_json::from_slice::<Plain<Record>>(&plain) else {
            return Ok(Judged::refuse("trust", "its content cannot be read"));
        };
        let from_agent = author.kind == PrincipalKind::Agent;
        if !from_agent && let Some(refused) = self.check_seen(&plain, seq)? {
            return Ok(refused);
        }
        let made = plain.made.filter(|_| !from_agent);
        let mut record = plain.record;
        let e = &record.envelope;
        let header_fits = e.id == sealed.record
            && db::word(e.collection) == sealed.collection
            && e.version == sealed.version
            && e.previous == sealed.previous
            && e.version_id == sealed.version_id
            && e.recorded_by == sealed.author;
        if !header_fits {
            return Ok(Judged::refuse("trust", "its content does not match its signed header"));
        }
        if from_agent {
            // Whatever an agent claims, it only proposes.
            record.envelope.state = RecordState::Proposed;
        }
        let kind = if from_agent { AuthorKind::Agent } else { AuthorKind::Device };
        // An agent sees only part of the records, so a reference may look broken to it. The devices judge.
        let broken = if self.me.is_agent() { None } else { db::check_stored(self.tx, &record, db::base_for(earlier, &record, kind).as_ref(), kind, late)? };
        Ok(Judged { problem: broken.map(|v| ("rule", crate::records::describe(&v))), data: Some(record), made, later: false })
    }

    /// Another device's view of the log and the account must be the one the server shows us. If not,
    /// either of the two lies, and nothing here tells which. The version is refused and the user is
    /// told. It is no error: one stolen device could then stop every other one, for good.
    fn check_seen(&self, plain: &Plain<Record>, seq: u64) -> Result<Option<Judged>> {
        // Compared first: a number that is not in the log may also be too large for the database.
        let fits = plain.seen_seq < seq
            // An agent sees only part of the log.
            && db::chain_at(self.tx, plain.seen_seq)?.map_or(self.me.is_agent(), |hash| hash == plain.seen_hash);
        if !fits {
            return Ok(Some(Judged::refuse("seen", "its author claims to have seen a different log")));
        }
        if plain.seen_epoch > epoch(self.tx)? {
            let why = "its author claims to have seen a newer account state";
            return if self.reloaded { Ok(Some(Judged::refuse_for_now("seen", why))) } else { Err(self.missing(why)) };
        }
        if manifest_at(self.tx, plain.seen_epoch)?.is_some_and(|hash| hash != plain.seen_manifest) {
            return Ok(Some(Judged::refuse("seen", "its author claims to have seen a different account state")));
        }
        Ok(None)
    }

    /// Counts only with a tombstone, which comes later in the log.
    fn purged(&self, entry: &LogEntry, p: &PurgedVersion) -> Result<()> {
        let author = self.author(&p.author)?;
        if p.account != self.me.account || crypto::verify_purged(p, &author.sign_public).is_err() {
            return Err(tampered("a deleted version has a bad signature"));
        }
        if !self.had_access(&author, entry.seq)? {
            // It never counted, so nothing has to explain it. Whoever wrote it still has it.
            self.tx.execute("DELETE FROM carried WHERE version_id = ?1 AND NOT own", [&p.version_id])?;
            return Ok(());
        }
        self.tx.execute("INSERT OR IGNORE INTO purged (record, collection) VALUES (?1, ?2)", [&p.record, &p.collection])?;
        Ok(())
    }

    fn deleted(&self, entry: &LogEntry, t: &Tombstone) -> Result<()> {
        let author = self.author(&t.author)?;
        if t.account != self.me.account || author.kind != PrincipalKind::Device || crypto::verify_tombstone(t, &author.sign_public).is_err() {
            return Err(tampered("a deletion was not signed by a device"));
        }
        if !self.had_access(&author, entry.seq)? {
            // Does not count, but the server has erased the content. What is readable here is written again: with that
            // revocation the server let go of the ID, too.
            self.tx.execute(
                "INSERT INTO carried (record, version_id, branch, previous, json, made, own)
                 SELECT record, version_id, branch, json ->> '$.envelope.previous', json, made, 1 FROM versions
                 WHERE record = ?1 AND problem IS NULL AND branch IN (0, 1) AND json IS NOT NULL
                   AND version_id NOT IN (SELECT version_id FROM carried) ORDER BY n",
                [&t.record],
            )?;
            self.tx.execute("INSERT OR IGNORE INTO erased (record) SELECT DISTINCT record FROM purged WHERE record = ?1", [&t.record])?;
            for sql in ["DELETE FROM versions WHERE record = ?1", "DELETE FROM purged WHERE record = ?1", "DELETE FROM records WHERE id = ?1"] {
                self.tx.execute(sql, [&t.record])?;
            }
            // This phone had obeyed it.
            self.tx.execute("DELETE FROM deleted_before WHERE record = ?1 AND author = ?2", [&t.record, &t.author])?;
            return Ok(());
        }
        if db::main_line(self.tx, &t.record)?.first().is_some_and(|r| r.collection != t.collection) {
            return Err(tampered("a deletion names the wrong collection"));
        }
        db::purge(self.tx, &t.record, &t.collection, &t.author, t.author == self.me.principal)
    }
}

/// The log position in the newest account state. Agents do not see the whole log, so they have none.
fn signed_head(db: &Connection, me: &Me) -> Result<Option<(u64, String)>> {
    let Some(m) = known_manifest(db)?.filter(|_| !me.is_agent()) else { return Ok(None) };
    let m = crypto::verify_signed_manifest(&me.account_sign_public, &m).map_err(|_| tampered("the account state is not signed by the account"))?;
    Ok(Some((m.log_seq, m.log_hash)))
}
pub(crate) fn says_the_same(a: &Record, b: &Record) -> bool {
    let (x, y) = (&a.envelope, &b.envelope);
    a.body == b.body && x.state == y.state && x.source == y.source && x.documents == y.documents && x.note == y.note
}
pub(crate) fn author_of(item: &LogItem) -> &str {
    match item {
        LogItem::Version { sealed } => &sealed.author,
        LogItem::Purged { purged } => &purged.author,
        LogItem::Deleted { tombstone } => &tombstone.author,
    }
}
/// Whether some deleted versions have no tombstone yet. Such entries are not stored: the server could
/// leave it at that.
fn unexplained(entries: &[LogEntry]) -> bool {
    let mut open: HashSet<(&str, &str)> = HashSet::new();
    for e in entries {
        match &e.item {
            LogItem::Purged { purged } => _ = open.insert((&purged.record, &purged.collection)),
            LogItem::Deleted { tombstone } => _ = open.remove(&(tombstone.record.as_str(), tombstone.collection.as_str())),
            LogItem::Version { .. } => {}
        }
    }
    !open.is_empty()
}
/// Checks the log against what the account key signed. `end`: nothing more follows.
fn finish(db: &Connection, me: &Me, end: bool) -> Result<()> {
    // `pull` reads on until each has a tombstone, so what is left now has none that counts.
    let purged: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM purged)", [], |r| r.get(0))?;
    if purged {
        return Err(tampered("the server removed records that no device deleted"));
    }
    if me.is_agent() {
        return Ok(());
    }
    let mut signed: Vec<(u64, String)> = signed_head(db, me)?.into_iter().collect();
    let mut q = db.prepare_cached("SELECT log_seq, log_hash FROM revocations")?;
    signed.extend(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?);
    for (seq, hash) in signed {
        match db::chain_at(db, seq)? {
            Some(here) if here != hash => return Err(tampered("the log is not the one that the account signed")),
            None if end => return Err(tampered("the log is older than the account's signed state")),
            _ => {}
        }
    }
    Ok(())
}

/// After it became another principal, until the log was read again.
fn carried(db: &Connection) -> Result<Option<String>> {
    let any: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM carried)", [], |r| r.get(0))?;
    Ok(any.then(|| "the records of this device are kept, and come back when the next sync has finished".into()))
}
/// Whoever holds the account key can store a false copy of a new key. The devices can still read, but a new
/// one cannot.
fn bad_copies(db: &Connection) -> Result<Option<String>> {
    let bad = db::meta_i64(db, "bad_copies")?.unwrap_or(0);
    Ok((bad > 0).then(|| {
        format!("a new phone could not open {bad} of the account's encryption keys. This one can, but could not repair it yet. Keep this phone. A stolen phone may have caused this: if so, sign out everywhere else on this one")
    }))
}
fn missing_files(db: &Connection) -> Result<Option<String>> {
    let missing = db::meta_i64(db, "files_missing")?.unwrap_or(0);
    Ok((missing > 0).then(|| format!("{missing} document file(s) are missing on the server and on this device. Another of your phones may still have them: open the app there")))
}
/// Followed by the ID of a device whose claims did not fit.
const SUSPECT: &str = "suspect:";
/// The claim turned out to be true, or to be false after all.
fn settle_suspects(tx: &Transaction, sealed: Option<&SealedVersion>, kind: Option<&str>) -> Result<()> {
    let Some(author) = sealed.map(|s| &s.author) else { return Ok(()) };
    let suspect = kind == Some("seen") || tx.query_row("SELECT EXISTS (SELECT 1 FROM versions WHERE author = ?1 AND problem_kind = 'seen')", [author], |r| r.get(0))?;
    db::set_meta(tx, &format!("{SUSPECT}{author}"), suspect.then_some(""))
}
/// A warning about devices whose claims did not fit, until their access ends.
fn suspects(db: &Connection) -> Result<Option<String>> {
    for c in db::certs(db)? {
        if db::meta(db, &format!("{SUSPECT}{}", c.principal))?.is_some() && db::revoked_after(db, &c.principal)?.is_none() {
            return Ok(Some("records from one of the user's phones do not fit what was shown here, and were refused: either that phone or the server is not honest. If a phone was lost or stolen, sign out everywhere else".into()));
        }
    }
    Ok(None)
}

/// Looks again at versions whose problem may have gone: a key or a related record has arrived.
fn recheck(tx: &Transaction, me: &Me, ring: &Keyring) -> Result<()> {
    let reload = Cell::new(false);
    let page = Page { tx, me, ring, reloaded: true, reload: &reload };
    for _ in 0..8 {
        let mut settled = false;
        for row in db::versions(tx, "branch = 0 AND problem_kind IN ('rule', 'key', 'seen') ORDER BY n", [])? {
            let mut earlier = db::main_line(tx, &row.record)?;
            earlier.retain(|r| r.version < row.version);
            let judged = match (&row.sealed, row.data) {
                (Some(sealed), _) => {
                    let author = page.author(&sealed.author)?;
                    page.judge(sealed, &author, &earlier, u64::try_from(row.seq.unwrap_or(0)).unwrap_or(0), None)?
                }
                (None, Some(data)) => {
                    let kind = if row.agent { AuthorKind::Agent } else { AuthorKind::Device };
                    let broken = db::check_stored(tx, &data, db::base_for(&earlier, &data, kind).as_ref(), kind, false)?;
                    Judged { problem: broken.map(|v| ("rule", crate::records::describe(&v))), data: Some(data), made: row.made, later: false }
                }
                (None, None) => continue,
            };
            let kind = judged.problem.as_ref().map(|p| p.0);
            if kind == row.problem_kind.as_deref() {
                continue;
            }
            settled = true;
            tx.execute(
                "UPDATE versions SET problem_kind = ?2, problem = ?3, json = ?4, sealed = CASE WHEN ?5 THEN sealed END WHERE n = ?1",
                params![row.n, kind, judged.problem.as_ref().map(|p| &p.1), judged.data.as_ref().map(db::to_json).transpose()?, judged.later],
            )?;
            db::set_made(tx, &row.version_id, judged.made.as_deref())?;
            settle_suspects(tx, row.sealed.as_ref(), kind)?;
            db::refresh_record(tx, &row.record)?;
        }
        if !settled {
            break;
        }
    }
    Ok(())
}

impl Client {
    /// Uploads waiting work and downloads what is new. Safe to call at any time.
    pub async fn sync(&self) -> Result<SyncStatus> {
        let me = self.me()?;
        let _one = self.online.lock().await;
        self.sync_locked(&me).await?;
        Ok(self.sync_status())
    }
    pub fn sync_status(&self) -> SyncStatus {
        let count = |db: &Connection, sql: &str| -> Result<u32> { Ok(db.query_row(sql, [], |r| r.get(0))?) };
        let read = self.reader(|db| {
            let untrusted = count(
                db,
                "SELECT count(*) FROM versions v WHERE branch = 0 AND ((problem IS NOT NULL AND NOT EXISTS (SELECT 1 FROM versions n
                   WHERE n.record = v.record AND n.branch = 0 AND n.version > v.version AND n.problem IS NULL))
                   OR (problem IS NULL AND refused IS NOT NULL AND seq IS NULL))",
            )?;
            let backdated = count(db, &format!("SELECT count(*) FROM ({})", db::BACKDATED))?;
            let untrusted = untrusted + backdated;
            Ok(SyncStatus {
                last_synced: db::meta_i64(db, "last_synced")?,
                waiting: count(db, "SELECT (SELECT count(*) FROM versions WHERE seq IS NULL AND branch = 0) + (SELECT count(*) FROM blobs WHERE todo <> 0) + (SELECT count(*) FROM carried)")?,
                conflicts: count(db, "SELECT count(*) FROM (SELECT DISTINCT record, against FROM versions WHERE branch = 1)")?,
                problem: db::meta(db, "problem")?.or(carried(db)?).or(bad_copies(db)?).or(suspects(db)?).or(missing_files(db)?).or_else(|| (untrusted > 0).then(|| format!("{untrusted} record version(s) need attention"))),
            })
        });
        match read {
            Ok(status) => status,
            Err(ClientError::SignedOut | ClientError::NotAllowed(_)) => SyncStatus::default(),
            Err(e) => SyncStatus { problem: Some(e.to_string()), ..Default::default() },
        }
    }
    /// The caller holds `online`.
    pub(crate) async fn sync_locked(&self, me: &Me) -> Result<()> {
        let result = self.sync_steps(me).await;
        let problem = match &result {
            Ok(problem) => problem.clone(),
            Err(ClientError::Offline) => None,
            Err(e) => Some(e.to_string()),
        };
        // Being offline changes nothing about an earlier warning.
        if !matches!(result, Err(ClientError::Offline)) {
            self.with_db(|db| db::set_meta(db, "problem", problem.as_deref()))?;
        }
        if result.is_ok() {
            self.with_db_quietly(|db| db::set_meta(db, "last_synced", Some(&now().to_string())))?;
        }
        match &result {
            Ok(_) if self.phase() == Phase::LogChanged => self.set_phase(Phase::Open)?,
            Err(ClientError::Integrity(m)) if LOG_CHANGED.contains(&m.as_str()) => self.set_phase(Phase::LogChanged)?,
            _ => {}
        }
        // An app that syncs whenever something changes must not start another round for nothing.
        self.changed_if_stored();
        result.map(|_| ())
    }
    async fn sync_steps(&self, me: &Me) -> Result<Option<String>> {
        let mut problem = None;
        for _ in 0..3 {
            self.refresh_account(me).await?;
            self.pull(me).await?;
            // Before anything is uploaded.
            self.delete_again(me).await?;
            self.bring_over(me)?;
            self.end_expired(me).await?;
            let unchecked = self.look_for_files(me).await?;
            let blobs = self.push_blobs(me).await?;
            let (retry, full) = self.push_versions(me).await?;
            problem = full.or(blobs).or(unchecked);
            // An upload leaves the queue only when it shows up in the verified log.
            self.pull(me).await?;
            if !retry {
                break;
            }
        }
        Ok(problem)
    }

    /// A restored server may show records again that were deleted for good. Then they are deleted there once more.
    async fn delete_again(&self, me: &Me) -> Result<()> {
        if me.is_agent() {
            return Ok(());
        }
        let back = self.transact(|tx| {
            tx.execute("DELETE FROM deleted_before WHERE record IN (SELECT record FROM tombstones)", [])?;
            let mut q = tx.prepare("SELECT DISTINCT record, v.collection FROM deleted_before JOIN versions v USING (record) WHERE v.seq IS NOT NULL")?;
            Ok(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<(String, String)>>>()?)
        })?;
        for (record, collection) in &back {
            let tombstone = crypto::sign_tombstone(&me.account, collection, record, &me.principal, &me.secret);
            self.authed::<serde_json::Value>(Method::POST, "/tombstones", &[], Some(&tombstone)).await?;
        }
        Ok(())
    }

    /// An agent whose time is over still holds the keys. The first device that notices revokes it, which
    /// replaces them, before it uploads anything else.
    async fn end_expired(&self, me: &Me) -> Result<()> {
        let time = now();
        let over = |c: &PrincipalCert| c.kind == PrincipalKind::Agent && c.expires_at.is_some_and(|e| e <= time);
        let found = self.with_db(|db| {
            let mut found = false;
            for c in db::certs(db)?.iter().filter(|c| over(c)) {
                found |= db::revoked_after(db, &c.principal)?.is_none();
            }
            Ok(found)
        })?;
        if me.is_agent() || !found { Ok(()) } else { self.replace(me, over).await }
    }

    /// Loads, verifies and stores the account state.
    pub(crate) async fn refresh_account(&self, me: &Me) -> Result<(AccountState, Manifest)> {
        let mut repaired = false;
        loop {
            let state: AccountState = self.authed(Method::GET, "/account", &[], None::<&()>).await?;
            let manifest = self.absorb(me, &state)?;
            if repaired || !self.repair_copies(me, &state, &manifest).await? {
                return Ok((state, manifest));
            }
            repaired = true;
        }
    }
    /// Adds a good account copy of each key that a new phone could not open. This device has them all, because
    /// `absorb` has just checked that. True when something was added.
    async fn repair_copies(&self, me: &Me, state: &AccountState, manifest: &Manifest) -> Result<bool> {
        let Some(key) = &me.account_key else { return Ok(false) };
        let ring = read(&self.ring);
        let mut lost = Keyring::default();
        for (collection, version) in Keyring::open_account_copies(key, &me.account, &state.wrapped_keys, manifest).missing(manifest) {
            if let Some(key) = ring.get(&collection, version) {
                lost.add(&collection, version, key.clone());
            }
        }
        if lost.is_empty() {
            return Ok(false);
        }
        let copies = KeyCopies { wrapped_keys: lost.account_copies(key, &me.account)? };
        match self.authed::<serde::de::IgnoredAny>(Method::POST, "/account/key-copies", &[], Some(&copies)).await {
            Ok(_) => Ok(true),
            Err(e @ (ClientError::Offline | ClientError::SignedOut)) => Err(e),
            // The warning stays, and this device refuses to sign out.
            Err(_) => Ok(false),
        }
    }
    pub(crate) fn absorb(&self, me: &Me, state: &AccountState) -> Result<Manifest> {
        let (manifest, ring) = self.transact(|tx| absorb_state(tx, me, state))?;
        write(&self.ring, ring);
        Ok(manifest)
    }

    pub(crate) async fn pull(&self, me: &Me) -> Result<()> {
        // Ask for the last known entry again: a server that rolled back cannot show it.
        let (start, _) = self.with_db(|db| db::head(db))?;
        let (mut after, mut overlap) = (start.saturating_sub(1), start > 0);
        let mut reloaded = false;
        loop {
            // Nothing is stored before the log reaches the position that the account key signed.
            // Otherwise a false log would stay here and block the true one.
            let anchor = self.with_db(|db| signed_head(db, me))?.map_or(0, |(seq, _)| seq);
            let mut entries: Vec<LogEntry> = Vec::new();
            let mut last = after;
            let mut more = true;
            // One more page than needed so far; set again while deleted versions wait for their tombstone.
            let mut wait = true;
            while more && wait {
                let page: PullResponse = self.authed(Method::GET, "/versions", &[("after", &last.to_string()), ("limit", PAGE)], None::<&()>).await?;
                let end = page.entries.last().map_or(last, |e| e.seq);
                if page.has_more && end <= last {
                    return Err(tampered("the server's log does not end"));
                }
                last = end;
                more = page.has_more;
                entries.extend(page.entries);
                wait = last < anchor || unexplained(&entries);
            }
            if overlap && entries.first().is_none_or(|e| e.seq != start) {
                return Err(tampered("the server lost records that it had before"));
            }
            let ring = read(&self.ring);
            let reload = Cell::new(false);
            let stored = self.transact(|tx| {
                let work = Page { tx, me, ring: &ring, reloaded, reload: &reload };
                entries.iter().try_for_each(|e| work.take(e))?;
                finish(tx, me, !more)
            });
            match stored {
                Err(_) if reload.get() && !reloaded => {
                    self.refresh_account(me).await?;
                    reloaded = true;
                    continue;
                }
                r => r?,
            }
            if !more {
                break;
            }
            (after, overlap, reloaded) = (last, false, false);
        }
        let ring = read(&self.ring);
        self.transact(|tx| {
            recheck(tx, me, &ring)?;
            // The importer's days were refused here as doubles of ours. Now they fit.
            if self.withdraw_doubles(tx, me)? { recheck(tx, me, &ring) } else { Ok(()) }
        })
    }

    /// True when another round may get more through. Also returns why the rest has to wait.
    async fn push_versions(&self, me: &Me) -> Result<(bool, Option<String>)> {
        let mut last = 0;
        let mut again = false;
        let mut full = false;
        let mut stopped: HashSet<String> = HashSet::new();
        loop {
            let ring = read(&self.ring);
            let batch = self.transact(|tx| {
                let mut out = Vec::new();
                let mut bytes = 0;
                let (seen_seq, seen_hash) = db::head(tx)?;
                let seen_epoch = epoch(tx)?;
                let seen_manifest = manifest_at(tx, seen_epoch)?.unwrap_or_default();
                for row in db::versions(tx, "seq IS NULL AND branch = 0 AND n > ?1 ORDER BY n LIMIT ?2", params![last, MAX_PUSH as i64])? {
                    if bytes > MAX_PUSH_BYTES {
                        break;
                    }
                    last = row.n;
                    let Some(record) = row.data.filter(|_| !stopped.contains(&row.record)) else { continue };
                    let plain = Plain { seen_epoch, seen_manifest: seen_manifest.clone(), seen_seq, seen_hash: seen_hash.clone(), made: row.made, record: &record };
                    let plain = zeroize::Zeroizing::new(serde_json::to_vec(&plain).map_err(|_| ClientError::Other("the record cannot be encoded".into()))?);
                    // Always sealed anew: the key may have changed since the last try.
                    let (key_version, key) = ring.latest(&row.collection).ok_or_else(|| ClientError::NotAllowed("no key for this collection".into()))?;
                    let header = crypto::VersionHeader {
                        account: me.account.clone(),
                        collection: row.collection,
                        record: row.record,
                        version: row.version,
                        version_id: row.version_id,
                        previous: record.envelope.previous.clone(),
                        key_version,
                        author: me.principal.clone(),
                    };
                    let sealed = crypto::seal_version(header, key, &me.secret, &plain).map_err(|_| ClientError::Other("the record cannot be sealed".into()))?;
                    bytes += sealed.ciphertext.len();
                    tx.execute("UPDATE versions SET sent = 1 WHERE n = ?1 AND sent = 0", [row.n])?;
                    out.push(sealed);
                }
                Ok(out)
            })?;
            if batch.is_empty() {
                let more = self.with_db(|db| Ok(db.query_row("SELECT EXISTS (SELECT 1 FROM versions WHERE seq IS NULL AND branch = 0 AND n > ?1)", [last], |r| r.get::<_, bool>(0))?))?;
                if more {
                    continue;
                }
                return Ok((again, None));
            }
            let request = PushRequest { versions: batch };
            let reply: PushResponse = self.authed(Method::POST, "/versions", &[], Some(&request)).await?;
            self.transact(|tx| {
                for result in &reply.results {
                    let Some(sent) = request.versions.iter().find(|v| v.version_id == result.version_id) else { continue };
                    let refused = match &result.outcome {
                        PushOutcome::Accepted { .. } | PushOutcome::Duplicate { .. } => None,
                        // The pull that follows brings the other version and settles it.
                        PushOutcome::Conflict { .. } => {
                            stopped.insert(sent.record.clone());
                            None
                        }
                        // Nothing is wrong with it.
                        PushOutcome::Refused { reason } if reason == "daily_limit" => {
                            full = true;
                            None
                        }
                        PushOutcome::Refused { reason } => {
                            stopped.insert(sent.record.clone());
                            let retry = ["stale_key", "version_id_in_use"].contains(&reason.as_str());
                            again |= retry;
                            (!retry).then(|| refusal(reason))
                        }
                    };
                    tx.execute("UPDATE versions SET refused = ?2 WHERE version_id = ?1 AND seq IS NULL AND refused IS NOT ?2", params![sent.version_id, refused])?;
                }
                Ok(())
            })?;
            if full {
                return Ok((false, Some("much was added today, so the server takes the rest tomorrow. It is safe on this device until then".into())));
            }
        }
    }

    /// Whether the server still has the files that this device has: whoever deletes one there leaves no trace
    /// in the log. What is missing is uploaded again. At once after it signed in again, then daily.
    async fn look_for_files(&self, me: &Me) -> Result<Option<String>> {
        const DAY: i64 = 86_400_000;
        let due = |db: &mut Connection| {
            let last = db::meta_i64(db, "files_checked")?.unwrap_or(0);
            if (last..last.saturating_add(DAY)).contains(&now()) {
                return Ok(None);
            }
            let named = db::files_in_use(db)?;
            let mut q = db.prepare_cached("SELECT id FROM blobs WHERE todo = 0 AND data IS NOT NULL")?;
            let mut here = q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<HashSet<String>>>()?;
            // The user can delete files that only older versions name.
            let older = db::older_files(db)?;
            here.retain(|id| !older.contains_key(id));
            Ok(Some((here, named)))
        };
        let Some((here, named)) = (if me.is_agent() { None } else { self.with_db(due)? }) else { return Ok(None) };
        // Files under a lost key count as missing: whoever has the content uploads it again.
        let ring = read(&self.ring);
        let mut there: HashSet<String> = HashSet::new();
        if !(here.is_empty() && named.is_empty()) {
            let lists = async {
                let live = self.list_files(None, "/blobs").await?;
                there.extend(live.into_iter().filter(|b| ring.get(&b.collection, b.key_version).is_some()).map(|b| b.id));
                if named.is_subset(&there) { Ok(vec![]) } else { self.list_files(None, "/blobs/deleted").await }
            };
            let deleted = match lists.await {
                Ok(deleted) => deleted,
                Err(e @ (ClientError::Offline | ClientError::SignedOut)) => return Err(e),
                Err(e) => return Ok(Some(format!("the server's list of files could not be read: {e}"))),
            };
            // Deleted there, or set aside when this phone was signed out, but kept for a while.
            for blob in deleted.into_iter().filter(|b| named.contains(&b.id) && ring.get(&b.collection, b.key_version).is_some()) {
                if self.restore_blob(&blob.id).await? {
                    there.insert(blob.id);
                }
            }
        }
        self.transact(|tx| {
            for id in here.difference(&there) {
                tx.execute("UPDATE blobs SET todo = 1 WHERE id = ?1 AND todo = 0", [id])?;
            }
            let mut missing = 0;
            for id in named.difference(&there) {
                let has: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM blobs WHERE id = ?1 AND data IS NOT NULL)", [id], |r| r.get(0))?;
                missing += u32::from(!has);
            }
            db::set_meta(tx, "files_missing", (missing > 0).then(|| missing.to_string()).as_deref())?;
            // While one is missing, every sync looks: another phone may bring it.
            db::set_meta(tx, "files_checked", (missing == 0).then(|| now().to_string()).as_deref())
        })?;
        Ok(None)
    }
    /// False: the server does not have it any more.
    async fn restore_blob(&self, id: &str) -> Result<bool> {
        match self.authed_bytes(Method::POST, Route::id("/blobs/", id, "/restore"), &[], Payload::None).await {
            Ok(_) => Ok(true),
            Err(e @ (ClientError::Offline | ClientError::SignedOut)) => Err(e),
            Err(_) => Ok(false),
        }
    }
    /// The files that the server has. With a passkey also those that it keeps for a while after they were deleted.
    pub(crate) async fn list_files(&self, passkey: Option<&Fresh>, route: &'static str) -> Result<Vec<StoredBlob>> {
        let (mut all, mut after): (Vec<StoredBlob>, String) = (Vec::new(), String::new());
        loop {
            let query = [("after", after.as_str()), ("limit", FILES)];
            let page: BlobPage = match passkey {
                Some(fresh) => self.protected_get(fresh, Method::GET, route, &query, None::<&()>).await?,
                None => self.authed(Method::GET, route, &query, None::<&()>).await?,
            };
            let last = page.blobs.last().map(|b| b.id.clone()).unwrap_or_default();
            if page.has_more && last <= after {
                return Err(tampered("the server's list of files does not end"));
            }
            all.extend(page.blobs);
            if !page.has_more {
                return Ok(all);
            }
            after = last;
        }
    }

    /// Returns a message when a file could not be stored for a reason that is not the network.
    async fn push_blobs(&self, me: &Me) -> Result<Option<String>> {
        let mut problem = None;
        let waiting: Vec<(String, String, i64, String)> = self.with_db(|db| {
            let mut q = db.prepare_cached("SELECT id, collection, todo, record FROM blobs WHERE todo <> 0 ORDER BY rowid")?;
            Ok(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?)
        })?;
        for (id, collection, todo, record) in waiting {
            let done = if todo == 2 {
                self.authed_bytes(Method::DELETE, Route::id("/blobs/", &id, ""), &[("collection", collection.as_str())], Payload::None).await.map(|_| ())
            } else {
                self.upload_blob(me, &id, &collection, &record).await
            };
            match done {
                Ok(_) | Err(ClientError::NotFound) if todo == 2 => {
                    self.with_db(|db| Ok(db.execute("DELETE FROM blobs WHERE id = ?1 AND todo = 2", [&id])?))?;
                }
                Ok(()) => {
                    self.with_db(|db| Ok(db.execute("UPDATE blobs SET todo = 0 WHERE id = ?1 AND todo = 1", [&id])?))?;
                }
                Err(e @ (ClientError::Offline | ClientError::SignedOut)) => return Err(e),
                // The server says that the document was deleted for good. It goes from here with the signed
                // deletion, and not before.
                Err(ClientError::NotFound) => {}
                Err(e) if todo == 2 => problem = Some(format!("a file could not be deleted: {e}")),
                Err(e) => problem = Some(format!("a file could not be uploaded: {e}")),
            }
        }
        Ok(problem)
    }
    async fn upload_blob(&self, me: &Me, id: &str, collection: &str, record: &str) -> Result<()> {
        let data: Option<Vec<u8>> = self.with_db(|db| Ok(db.query_row("SELECT data FROM blobs WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten()))?;
        let Some(data) = data.map(zeroize::Zeroizing::new) else { return Ok(()) };
        let ring = read(&self.ring);
        let (version, key) = ring.latest(collection).ok_or_else(|| ClientError::NotAllowed("no key for this collection".into()))?;
        let sealed = crypto::seal_blob(&me.account, id, key, &data).map_err(|_| ClientError::Other("it cannot be sealed".into()))?;
        let route = Route::id("/blobs/", id, "");
        let query = [("collection", collection), ("record", record), ("key_version", &version.to_string())];
        match self.authed_bytes(Method::PUT, route, &query, Payload::Bytes(&sealed)).await {
            Err(ClientError::Conflict) => {}
            r => return r.map(|_| ()),
        }
        // An earlier upload got through and its answer was lost: its bytes differ, its content does not. The server replaces
        // a file only when its key is lost.
        let there = self.authed_bytes(Method::GET, route, &query[..1], Payload::None).await?;
        let same = ring.all(collection).any(|k| crypto::open_blob(&me.account, id, k, &there).is_ok_and(|d| d == *data));
        if same { Ok(()) } else { Err(ClientError::NotAllowed("the server has another file of that name; this one is safe on this device".into())) }
    }
}
