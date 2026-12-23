//! Sync. The server is not trusted: every page is checked before any of it is stored.
use crate::{Client, client::*, db, http::{Payload, Route}, keys::*, types::*};
use anamnesis_core::model::{AuthorKind, Record, RecordState};
use anamnesis_crypto as crypto;
use anamnesis_protocol::{AccountState, B64, LogEntry, LogItem, Manifest, PrincipalCert, PrincipalKind, PullResponse, PurgedVersion, PushOutcome, PushRequest, PushResponse, SealedVersion, SignedCert, SignedManifest, SignedRevocation, Tombstone};
use reqwest::Method;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::{Deserialize, Serialize};
use std::{cell::Cell, collections::HashSet};

const PAGE: &str = "500";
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
    /// Only on versions copied from another account of the user: how many there will be in all, so that
    /// nobody takes half of a copy for the whole.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copy_total: Option<u32>,
    record: R,
}

/// The server no longer shows what it, or the account, showed before. Trying again does not help.
const LOG_CHANGED: [&str; 5] = [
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
/// ones that its manifest lists. `known` is the last manifest accepted. `recovery` is the recovery key
/// seen before, and is filled in the first time: it never changes, because whoever steals the account
/// key could otherwise lock the user out.
pub(crate) fn verify_state(state: &AccountState, account: &str, sign_public: &str, known: Option<&SignedManifest>, recovery: &mut Option<String>) -> Result<Manifest> {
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
    let mut spares = Vec::new();
    for c in &state.certs {
        let cert = crypto::verify_cert(sign_public, c).map_err(|_| tampered("a certificate is not signed by the account"))?;
        if cert.kind == PrincipalKind::Recovery {
            spares.push((cert.principal.clone(), recovery_pin(&cert)));
        }
        if cert.account != account || cert.principal == crypto::ACCOUNT_PRINCIPAL || !principals.insert(cert.principal) {
            return Err(tampered("a certificate does not fit the account"));
        }
    }
    for r in &state.revocations {
        let r = crypto::verify_revocation(sign_public, r).map_err(|_| tampered("a revocation is not signed by the account"))?;
        if r.account != account || !principals.contains(&r.principal) {
            return Err(tampered("a revocation does not fit the account"));
        }
        spares.retain(|(principal, _)| *principal != r.principal);
    }
    let [(_, spare)] = spares.as_slice() else {
        return Err(tampered("the account does not have exactly one recovery key"));
    };
    if recovery.get_or_insert_with(|| spare.clone()) != spare {
        return Err(tampered("the recovery key was replaced"));
    }
    Ok(manifest)
}
/// What a device remembers of the recovery key.
pub(crate) fn recovery_pin(cert: &PrincipalCert) -> String {
    format!("{} {} {}", cert.principal, cert.sign_public, cert.kem_public)
}

/// Verifies and stores an account state. Returns the keys it leaves this principal with.
pub(crate) fn absorb_state(tx: &Transaction, me: &Me, state: &AccountState) -> Result<(Manifest, Keyring)> {
    let known = known_manifest(tx)?;
    let mut recovery = db::meta(tx, "recovery")?;
    let manifest = verify_state(state, &me.account, &me.account_sign_public, known.as_ref(), &mut recovery)?;
    db::set_meta(tx, "recovery", recovery.as_deref())?;
    for c in &state.certs {
        let cert = crypto::verify_cert(&me.account_sign_public, c).map_err(|_| tampered("a certificate is not signed by the account"))?;
        tx.execute("INSERT OR IGNORE INTO certs (principal, cert) VALUES (?1, ?2)", params![cert.principal, c.cert])?;
        if db::cert(tx, &cert.principal)?.as_ref() != Some(&cert) {
            return Err(tampered("a certificate has changed"));
        }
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

    let hash = crypto::manifest_hash(&state.manifest);
    let mut epochs = vec![(manifest.epoch, &hash)];
    if let Some(previous) = &manifest.previous {
        epochs.push((manifest.epoch - 1, previous));
    }
    for (epoch, hash) in epochs {
        tx.execute("INSERT OR IGNORE INTO manifests (epoch, hash) VALUES (?1, ?2)", params![epoch, hash])?;
        if manifest_at(tx, epoch)?.as_ref() != Some(hash) {
            return Err(tampered("two different account states have the same number"));
        }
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
    problem: Option<(&'static str, String)>,
    /// A later account state may settle the problem, so the sealed version is kept to look again.
    later: bool,
}
impl Judged {
    fn refuse(kind: &'static str, why: &str) -> Self {
        Self { data: None, problem: Some((kind, why.into())), later: false }
    }
    fn refuse_for_now(kind: &'static str, why: &str) -> Self {
        Self { later: true, ..Self::refuse(kind, why) }
    }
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
    /// The `copy_total` of the version judged last.
    copied: Cell<Option<u32>>,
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
            LogItem::Purged { purged } => self.purged(purged)?,
            LogItem::Deleted { tombstone } => self.deleted(entry, tombstone)?,
        }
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
        let judged = self.judge(sealed, &author, &stored, entry.seq, Some(entry.uploaded_at))?;
        note_copy(self.tx, self.copied.take())?;

        if let Some(mine) = db::version_by_id(self.tx, &sealed.version_id)? {
            // Our own upload came back. Its content must be what this device wrote.
            if mine.seq.is_some() || sealed.author != self.me.principal || mine.data.is_none() || mine.data != judged.data {
                return Err(tampered("a version this device wrote came back changed"));
            }
            self.tx.execute("UPDATE versions SET seq = ?2, uploaded_at = ?3, refused = NULL WHERE n = ?1", params![mine.n, entry.seq, entry.uploaded_at])?;
            return Ok(());
        }
        if let Some(mine) = queued.last() {
            // Written here at the same time as this one. Kept until the user picks (rule 4), unless
            // both say the same.
            let same = match (&mine.data, &judged.data) {
                (Some(a), Some(b)) if judged.problem.is_none() => {
                    let (x, y) = (&a.envelope, &b.envelope);
                    a.body == b.body && x.state == y.state && x.source == y.source && x.documents == y.documents && x.note == y.note
                }
                _ => false,
            };
            self.tx.execute(
                "UPDATE versions SET branch = ?2, against = ?3 WHERE record = ?1 AND branch = 0 AND seq IS NULL",
                params![sealed.record, if same { 2 } else { 1 }, sealed.version_id],
            )?;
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
            },
        )?;
        self.tx.execute("UPDATE versions SET uploaded_at = ?2 WHERE version_id = ?1", params![sealed.version_id, entry.uploaded_at])?;
        db::refresh_record(self.tx, &sealed.record)
    }

    /// `earlier` is the history before this version. An error means tampering; a problem means that
    /// the version is kept and not trusted.
    fn judge(&self, sealed: &SealedVersion, author: &PrincipalCert, earlier: &[db::VersionRow], seq: u64, uploaded_at: Option<i64>) -> Result<Judged> {
        if !self.had_access(author, seq)? {
            return Ok(Judged::refuse("trust", "written after its author's access was revoked, or the revocation was dated too early"));
        }
        if !db::may_write(author, &sealed.collection) {
            return Ok(Judged::refuse("trust", "its author may not write in this collection"));
        }
        if let (Some(at), Some(end)) = (uploaded_at, author.expires_at)
            && at > end
        {
            return Ok(Judged::refuse("trust", "written after its author's access ended"));
        }
        let Some(key) = self.ring.get(&sealed.collection, sealed.key_version) else {
            // A newer key means a newer account state.
            return if self.reloaded { Ok(Judged::refuse_for_now("key", "its encryption key has not arrived")) } else { Err(self.missing("an encryption key is missing")) };
        };
        let Ok(plain) = crypto::open_version(sealed, key, &author.sign_public) else {
            return Ok(Judged::refuse("trust", "it cannot be decrypted"));
        };
        let plain = zeroize::Zeroizing::new(plain);
        let Ok(plain) = serde_json::from_slice::<Plain<Record>>(&plain) else {
            return Ok(Judged::refuse("trust", "its content cannot be read"));
        };
        let from_agent = author.kind == PrincipalKind::Agent;
        let copied = plain.copy_total.filter(|_| !from_agent);
        self.copied.set(copied);
        if !from_agent && let Some(refused) = self.check_seen(&plain, seq)? {
            return Ok(refused);
        }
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
        let broken = if self.me.is_agent() { None } else { db::check_stored(self.tx, &record, db::base(earlier).as_ref(), kind, copied.is_some())? };
        Ok(Judged { problem: broken.map(|v| ("rule", crate::records::describe(&v))), data: Some(record), later: false })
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
    fn purged(&self, p: &PurgedVersion) -> Result<()> {
        let author = self.author(&p.author)?;
        if p.account != self.me.account || crypto::verify_purged(p, &author.sign_public).is_err() {
            return Err(tampered("a deleted version has a bad signature"));
        }
        self.tx.execute("INSERT OR IGNORE INTO purged (record, collection) VALUES (?1, ?2)", [&p.record, &p.collection])?;
        // It may have been a copied one.
        add_copies(self.tx, 1)
    }

    fn deleted(&self, entry: &LogEntry, t: &Tombstone) -> Result<()> {
        let author = self.author(&t.author)?;
        if t.account != self.me.account || author.kind != PrincipalKind::Device || crypto::verify_tombstone(t, &author.sign_public).is_err() {
            return Err(tampered("a deletion was not signed by a device"));
        }
        if !self.had_access(&author, entry.seq)? {
            // Does not count. If the server deleted anything for it, `finish` reports that.
            return Ok(());
        }
        if db::main_line(self.tx, &t.record)?.first().is_some_and(|r| r.collection != t.collection) {
            return Err(tampered("a deletion names the wrong collection"));
        }
        db::purge(self.tx, &t.record, &t.collection, false)?;
        db::set_deleted_by(self.tx, &t.record, &t.author, entry.uploaded_at)
    }
}

/// The log position in the newest account state. Agents do not see the whole log, so they have none.
fn signed_head(db: &Connection, me: &Me) -> Result<Option<(u64, String)>> {
    let Some(m) = known_manifest(db)?.filter(|_| !me.is_agent()) else { return Ok(None) };
    let m = crypto::verify_signed_manifest(&me.account_sign_public, &m).map_err(|_| tampered("the account state is not signed by the account"))?;
    Ok(Some((m.log_seq, m.log_hash)))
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
    // Before it joined again, this device saw this.
    if let Some((seq, hash)) = db::meta(db, "seen")?.as_deref().and_then(|s| s.split_once(' ')) {
        match db::chain_at(db, seq.parse().unwrap_or(u64::MAX))? {
            Some(here) if here == hash => db::set_meta(db, "seen", None)?,
            Some(_) => return Err(tampered("the server changed its log")),
            None if end => return Err(tampered("the server lost records that it had before")),
            None => {}
        }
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

fn add_copies(db: &Connection, more: i64) -> Result<()> {
    let seen = db::meta_i64(db, "copy_seen")?.unwrap_or(0) + more;
    db::set_meta(db, "copy_seen", Some(&seen.to_string()))
}
fn note_copy(db: &Connection, total: Option<u32>) -> Result<()> {
    let Some(total) = total else { return Ok(()) };
    db::set_meta(db, "copy_total", Some(&total.to_string()))?;
    add_copies(db, 1)
}
/// A warning while the account is still being filled from another one.
fn half_copied(db: &Connection) -> Result<Option<String>> {
    let seen = db::meta_i64(db, "copy_seen")?.unwrap_or(0);
    let total = db::meta_i64(db, "copy_total")?.unwrap_or(0);
    // The device that copies knows, and shows its progress.
    let missing = seen < total && db::meta(db, "copying")?.is_none();
    Ok(missing.then(|| format!("this account is not complete: {seen} of {total} record versions were copied from the old account. Continue the move on the device where it was started, and keep the old account")))
}

/// Followed by the ID of a device whose claims did not fit.
const SUSPECT: &str = "suspect:";
/// The claim turned out to be true, or to be false after all.
fn settle_suspects(tx: &Transaction, sealed: Option<&SealedVersion>, kind: Option<&str>) -> Result<()> {
    let Some(author) = sealed.map(|s| &s.author) else { return Ok(()) };
    let suspect = kind == Some("seen") || tx.query_row("SELECT EXISTS (SELECT 1 FROM versions WHERE author = ?1 AND problem_kind = 'seen')", [author], |r| r.get(0))?;
    db::set_meta(tx, &format!("{SUSPECT}{author}"), suspect.then_some(""))
}
/// A warning about the devices whose claims did not fit, until they are removed.
fn suspects(db: &Connection, me: &Me) -> Result<Option<String>> {
    let mut names = Vec::new();
    for c in db::certs(db)? {
        if db::meta(db, &format!("{SUSPECT}{}", c.principal))?.is_some() && db::revoked_after(db, &c.principal)?.is_none() {
            names.push(format!("“{}”", crate::client::shown_name(&c.name)));
        }
    }
    if names.is_empty() {
        return Ok(None);
    }
    // An agent could take a device's name for an instruction.
    let who = if me.is_agent() { "a device".into() } else { names.join(", ") };
    Ok(Some(format!("records from {who} do not fit what this device was shown, and were refused: either that device or the server is not honest. If it was lost or stolen, remove it")))
}

/// Looks again at versions whose problem may have gone: a key or a related record has arrived.
fn recheck(tx: &Transaction, me: &Me, ring: &Keyring) -> Result<()> {
    let reload = Cell::new(false);
    let page = Page { tx, me, ring, reloaded: true, reload: &reload, copied: Cell::new(None) };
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
                    let broken = db::check_stored(tx, &data, db::base(&earlier).as_ref(), kind, false)?;
                    Judged { problem: broken.map(|v| ("rule", crate::records::describe(&v))), data: Some(data), later: false }
                }
                (None, None) => continue,
            };
            let copied = page.copied.take();
            let kind = judged.problem.as_ref().map(|p| p.0);
            if kind == row.problem_kind.as_deref() {
                continue;
            }
            settled = true;
            if row.problem_kind.as_deref() == Some("key") {
                // Read for the first time.
                note_copy(tx, copied)?;
            }
            tx.execute(
                "UPDATE versions SET problem_kind = ?2, problem = ?3, json = ?4, sealed = CASE WHEN ?5 THEN sealed END WHERE n = ?1",
                params![row.n, kind, judged.problem.as_ref().map(|p| &p.1), judged.data.as_ref().map(db::to_json).transpose()?, judged.later],
            )?;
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
            let suspects = match self.member() {
                Some(me) => suspects(db, &me)?,
                None => None,
            };
            let backdated = count(db, &format!("SELECT count(*) FROM ({})", db::BACKDATED))?;
            let untrusted = untrusted + backdated;
            Ok(SyncStatus {
                last_synced: db::meta_i64(db, "last_synced")?,
                waiting: count(db, "SELECT (SELECT count(*) FROM versions WHERE seq IS NULL AND branch = 0) + (SELECT count(*) FROM blobs WHERE todo <> 0)")?,
                conflicts: count(db, "SELECT count(*) FROM (SELECT DISTINCT record, against FROM versions WHERE branch = 1)")?,
                problem: db::meta(db, "problem")?.or(half_copied(db)?).or(suspects).or_else(|| (untrusted > 0).then(|| format!("{untrusted} record version(s) need attention"))),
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
            self.bring_over(me).await?;
            self.end_expired(me).await?;
            problem = self.push_blobs(me).await?;
            let again = self.push_versions(me).await?;
            // An upload leaves the queue only when it shows up in the verified log.
            self.pull(me).await?;
            if !again {
                break;
            }
        }
        Ok(problem)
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
        let state: AccountState = self.authed(Method::GET, "/account", &[], None::<&()>).await?;
        let manifest = self.absorb(me, &state)?;
        Ok((state, manifest))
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
                let work = Page { tx, me, ring: &ring, reloaded, reload: &reload, copied: Cell::new(None) };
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
        self.transact(|tx| recheck(tx, me, &ring))
    }

    /// True when another round may get more through.
    async fn push_versions(&self, me: &Me) -> Result<bool> {
        let mut last = 0;
        let mut again = false;
        let mut stopped: HashSet<String> = HashSet::new();
        loop {
            let ring = read(&self.ring);
            let batch = self.transact(|tx| {
                let mut out = Vec::new();
                let mut bytes = 0;
                let (seen_seq, seen_hash) = db::head(tx)?;
                let seen_epoch = epoch(tx)?;
                let seen_manifest = manifest_at(tx, seen_epoch)?.unwrap_or_default();
                // With those that were copied and deleted again.
                let copies: i64 = tx.query_row("SELECT count(*) FROM versions WHERE copied AND branch = 0", [], |r| r.get(0))?;
                let copies = u32::try_from(copies + db::meta_i64(tx, "copies_deleted")?.unwrap_or(0)).ok();
                for row in db::versions(tx, "seq IS NULL AND branch = 0 AND n > ?1 ORDER BY n LIMIT ?2", params![last, MAX_PUSH as i64])? {
                    if bytes > MAX_PUSH_BYTES {
                        break;
                    }
                    last = row.n;
                    let Some(record) = row.data.filter(|_| !stopped.contains(&row.record)) else { continue };
                    let plain = Plain { seen_epoch, seen_manifest: seen_manifest.clone(), seen_seq, seen_hash: seen_hash.clone(), copy_total: copies.filter(|_| row.copied), record: &record };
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
                return Ok(again);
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
        }
    }

    /// Returns a message when a file could not be stored for a reason that is not the network.
    async fn push_blobs(&self, me: &Me) -> Result<Option<String>> {
        let mut problem = None;
        let waiting: Vec<(String, String, i64)> = self.with_db(|db| {
            let mut q = db.prepare_cached("SELECT id, collection, todo FROM blobs WHERE todo <> 0 ORDER BY rowid")?;
            Ok(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?)
        })?;
        for (id, collection, todo) in waiting {
            let route = Route::id("/blobs/", &id, "");
            let query = [("collection", collection.as_str())];
            let done = if todo == 2 {
                self.authed_bytes(Method::DELETE, route, &query, Payload::None).await.map(|_| ())
            } else {
                self.upload_blob(me, &id, route, &query).await
            };
            match done {
                Ok(()) | Err(ClientError::NotFound) if todo == 2 => {
                    self.with_db(|db| Ok(db.execute("DELETE FROM blobs WHERE id = ?1 AND todo = 2", [&id])?))?;
                }
                Ok(()) => {
                    self.with_db(|db| Ok(db.execute("UPDATE blobs SET todo = 0 WHERE id = ?1 AND todo = 1", [&id])?))?;
                }
                Err(e @ (ClientError::Offline | ClientError::SignedOut)) => return Err(e),
                Err(e) => problem = Some(format!("a file could not be uploaded: {e}")),
            }
        }
        Ok(problem)
    }
    async fn upload_blob(&self, me: &Me, id: &str, route: Route<'_>, query: &[(&str, &str)]) -> Result<()> {
        let data: Option<Vec<u8>> = self.with_db(|db| Ok(db.query_row("SELECT data FROM blobs WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten()))?;
        let Some(data) = data.map(zeroize::Zeroizing::new) else { return Ok(()) };
        let ring = read(&self.ring);
        let (_, key) = ring.latest(query[0].1).ok_or_else(|| ClientError::NotAllowed("no key for this collection".into()))?;
        let sealed = crypto::seal_blob(&me.account, id, key, &data).map_err(|_| ClientError::Other("it cannot be sealed".into()))?;
        match self.authed_bytes(Method::PUT, route, query, Payload::Bytes(&sealed)).await {
            // An earlier upload got through and its answer was lost. Its bytes differ, its content may not.
            Err(ClientError::Conflict) => {
                let there = self.authed_bytes(Method::GET, route, query, Payload::None).await?;
                let same = ring.all(query[0].1).any(|k| crypto::open_blob(&me.account, id, k, &there).is_ok_and(|d| d == *data));
                if same { Ok(()) } else { Err(tampered("another file is stored under its name")) }
            }
            r => r.map(|_| ()),
        }
    }
}
