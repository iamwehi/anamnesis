//! The SQLCipher database: schema, rows and the materialised current state of each record.
use crate::{ClientError, Result, http::is_id};
use anamnesis_core::{
    model::*,
    rules::{self, RecordView},
};
use anamnesis_protocol::{Access, PrincipalCert, PrincipalKind, SealedVersion};
use rusqlite::{Connection, OptionalExtension, Row, params};
use std::{cell::RefCell, path::Path};
use zeroize::Zeroizing;

impl From<rusqlite::Error> for ClientError {
    fn from(e: rusqlite::Error) -> Self {
        // SQLite messages name tables and columns, never values.
        ClientError::Storage(match e {
            rusqlite::Error::SqliteFailure(code, _) => code.to_string(),
            rusqlite::Error::QueryReturnedNoRows => "a row is missing".into(),
            _ => "unexpected data".into(),
        })
    }
}

const SCHEMA: &str = "
CREATE TABLE meta (k TEXT PRIMARY KEY, v TEXT NOT NULL) WITHOUT ROWID;
CREATE TABLE certs (principal TEXT PRIMARY KEY, cert TEXT NOT NULL) WITHOUT ROWID;
-- Nothing a principal wrote after `log_seq` counts.
CREATE TABLE revocations (principal TEXT PRIMARY KEY, log_seq INTEGER NOT NULL, log_hash TEXT NOT NULL) WITHOUT ROWID;
-- Keys sealed to this principal. Never overwritten, so a replayed key cannot replace a good one.
CREATE TABLE wraps (purpose TEXT NOT NULL, sealed TEXT NOT NULL, PRIMARY KEY (purpose, sealed));
CREATE TABLE versions (
  n INTEGER PRIMARY KEY AUTOINCREMENT,
  version_id TEXT NOT NULL UNIQUE,
  record TEXT NOT NULL,
  version INTEGER NOT NULL,
  collection TEXT NOT NULL,
  author TEXT NOT NULL,
  agent INTEGER NOT NULL,
  -- NULL until the version was seen in the verified server log: such rows are the upload queue.
  seq INTEGER,
  -- 0: main history. 1: refused by the server, waiting for the user. 2: settled.
  branch INTEGER NOT NULL DEFAULT 0,
  -- Version that won against this branch; groups the rows of one conflict.
  against TEXT,
  -- 'rule' and 'key' are checked again after each sync; 'trust' is definite.
  problem_kind TEXT,
  problem TEXT,
  -- 1 once an upload was tried: the server may have it.
  sent INTEGER NOT NULL DEFAULT 0,
  -- What the server said when it refused an upload.
  refused TEXT,
  -- What arrived, for versions that cannot be read yet.
  sealed TEXT,
  json TEXT
);
CREATE INDEX versions_record ON versions (record, branch, version);
CREATE INDEX versions_queue ON versions (n) WHERE seq IS NULL AND branch = 0;
CREATE INDEX versions_branch ON versions (record) WHERE branch = 1;
CREATE INDEX versions_problem ON versions (n) WHERE problem IS NOT NULL;
CREATE TABLE records (
  id TEXT PRIMARY KEY, collection TEXT NOT NULL, kind TEXT NOT NULL,
  fact TEXT, pending TEXT, pending_n INTEGER
);
CREATE INDEX records_kind ON records (kind);
-- Hash of every log position seen, to check the heads that others signed.
CREATE TABLE chain (seq INTEGER PRIMARY KEY, hash TEXT NOT NULL);
-- Hash of every account state seen.
CREATE TABLE manifests (epoch INTEGER PRIMARY KEY, hash TEXT NOT NULL);
CREATE TABLE tombstones (record TEXT PRIMARY KEY, collection TEXT NOT NULL) WITHOUT ROWID;
-- Purged by the server; each needs a signed tombstone.
CREATE TABLE purged (record TEXT NOT NULL, collection TEXT NOT NULL, PRIMARY KEY (record, collection)) WITHOUT ROWID;
CREATE TABLE blobs (
  id TEXT PRIMARY KEY, record TEXT NOT NULL, collection TEXT NOT NULL,
  -- 0: uploaded. 1: to upload. 2: to delete on the server.
  todo INTEGER NOT NULL, data BLOB
);
PRAGMA user_version = 1;
";
const STEP_2: &str = "
-- When the server says it arrived.
ALTER TABLE versions ADD COLUMN uploaded_at INTEGER;
ALTER TABLE tombstones ADD COLUMN author TEXT;
ALTER TABLE tombstones ADD COLUMN uploaded_at INTEGER;
-- Copied from another account of the user.
ALTER TABLE versions ADD COLUMN copied INTEGER NOT NULL DEFAULT 0;
-- After such a copy: downloaded again and compared.
ALTER TABLE blobs ADD COLUMN checked INTEGER NOT NULL DEFAULT 0;
CREATE INDEX versions_author ON versions (author);
-- Versions that were not sent when this device became another principal. Written again after the next pull.
CREATE TABLE carried (
  n INTEGER PRIMARY KEY AUTOINCREMENT, record TEXT NOT NULL, version_id TEXT NOT NULL,
  branch INTEGER NOT NULL, previous TEXT, json TEXT NOT NULL
);
PRAGMA user_version = 2;
";

pub fn open(path: &Path, key: &[u8; 32]) -> Result<Connection> {
    let db = Connection::open(path)?;
    let mut pragma = Zeroizing::new(String::with_capacity(96));
    pragma.push_str("PRAGMA key = \"x'");
    for b in key {
        for nibble in [b >> 4, b & 15] {
            pragma.push(char::from(b"0123456789abcdef"[usize::from(nibble)]));
        }
    }
    pragma.push_str("'\";");
    db.execute_batch(&pragma)?;
    db.busy_timeout(std::time::Duration::from_secs(10))?;
    // Fails here when the key is wrong.
    let version: i64 = db
        .query_row("PRAGMA user_version", [], |r| r.get(0))
        .map_err(|e| match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::NotADatabase) => ClientError::Unreadable("its key does not fit".into()),
            _ => e.into(),
        })?;
    db.execute_batch("PRAGMA journal_mode = WAL; PRAGMA synchronous = FULL; PRAGMA secure_delete = ON; PRAGMA temp_store = MEMORY;")?;
    match version {
        0 => db.execute_batch(&format!("BEGIN IMMEDIATE; {SCHEMA} {STEP_2} COMMIT;"))?,
        1 => db.execute_batch(&format!("BEGIN IMMEDIATE; {STEP_2} COMMIT;"))?,
        2 => {}
        _ => return Err(ClientError::Storage("it was made by a newer version of the app".into())),
    }
    Ok(db)
}

pub fn meta(db: &Connection, k: &str) -> Result<Option<String>> {
    Ok(db.query_row("SELECT v FROM meta WHERE k = ?1", [k], |r| r.get(0)).optional()?)
}
pub fn meta_i64(db: &Connection, k: &str) -> Result<Option<i64>> {
    Ok(meta(db, k)?.and_then(|v| v.parse().ok()))
}
pub fn set_meta(db: &Connection, k: &str, v: Option<&str>) -> Result<()> {
    match v {
        Some(v) => db.execute("INSERT INTO meta (k, v) VALUES (?1, ?2) ON CONFLICT (k) DO UPDATE SET v = ?2 WHERE v <> ?2", [k, v])?,
        None => db.execute("DELETE FROM meta WHERE k = ?1", [k])?,
    };
    Ok(())
}

pub fn word<T: serde::Serialize>(v: T) -> String {
    match serde_json::to_value(v) {
        Ok(serde_json::Value::String(s)) => s,
        _ => String::new(),
    }
}
pub fn collection(name: &str) -> Option<Collection> {
    serde_json::from_value(name.into()).ok()
}
pub fn to_json(r: &Record) -> Result<String> {
    serde_json::to_string(r).map_err(|_| ClientError::Other("the record cannot be stored".into()))
}
fn from_json(s: &str) -> Result<Record> {
    serde_json::from_str(s).map_err(|_| ClientError::Storage("a stored record cannot be read".into()))
}

pub struct VersionRow {
    pub n: i64,
    pub version_id: String,
    pub record: String,
    pub version: u32,
    pub agent: bool,
    pub copied: bool,
    pub seq: Option<i64>,
    pub against: Option<String>,
    pub problem: Option<String>,
    pub problem_kind: Option<String>,
    pub collection: String,
    pub sealed: Option<SealedVersion>,
    pub data: Option<Record>,
}
const COLUMNS: &str = "n, version_id, record, version, agent, seq, against, problem, sealed, json, problem_kind, collection, copied";
fn version_row(r: &Row) -> rusqlite::Result<(VersionRow, Option<String>, Option<String>)> {
    let row = VersionRow {
        n: r.get(0)?,
        version_id: r.get(1)?,
        record: r.get(2)?,
        version: r.get(3)?,
        agent: r.get(4)?,
        seq: r.get(5)?,
        against: r.get(6)?,
        problem: r.get(7)?,
        problem_kind: r.get(10)?,
        collection: r.get(11)?,
        copied: r.get(12)?,
        sealed: None,
        data: None,
    };
    Ok((row, r.get(8)?, r.get(9)?))
}
pub fn versions(db: &Connection, filter: &str, args: impl rusqlite::Params) -> Result<Vec<VersionRow>> {
    let mut q = db.prepare_cached(&format!("SELECT {COLUMNS} FROM versions WHERE {filter}"))?;
    let rows = q.query_map(args, version_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter()
        .map(|(mut row, sealed, json)| {
            row.sealed = sealed
                .map(|s| serde_json::from_str(&s))
                .transpose()
                .map_err(|_| ClientError::Storage("a stored version cannot be read".into()))?;
            row.data = json.as_deref().map(from_json).transpose()?;
            Ok(row)
        })
        .collect()
}
/// The main history of a record, oldest first, with untrusted versions.
pub fn main_line(db: &Connection, record: &str) -> Result<Vec<VersionRow>> {
    versions(db, "record = ?1 AND branch = 0 ORDER BY version", [record])
}
pub fn version_by_id(db: &Connection, version_id: &str) -> Result<Option<VersionRow>> {
    Ok(versions(db, "version_id = ?1", [version_id])?.pop())
}

/// What a new version of this record builds on: the last trusted content, at the position of the
/// newest version. The two differ when the newest version was refused by the clients (security rule 13).
pub fn base(line: &[VersionRow]) -> Option<Record> {
    let head = line.last()?;
    let mut base = line.iter().rev().filter(|r| r.problem.is_none()).find_map(|r| r.data.clone())?;
    base.envelope.version = head.version;
    base.envelope.version_id = head.version_id.clone();
    Some(base)
}

pub struct NewVersion<'a> {
    pub version_id: &'a str,
    pub record: &'a str,
    pub version: u32,
    pub collection: &'a str,
    pub author: &'a str,
    pub agent: bool,
    pub seq: Option<i64>,
    pub problem: Option<(&'a str, String)>,
    pub sealed: Option<&'a SealedVersion>,
    pub data: Option<&'a Record>,
}
pub fn insert_version(db: &Connection, v: &NewVersion) -> Result<()> {
    let sealed = v.sealed.map(serde_json::to_string).transpose().map_err(|_| ClientError::Other("the version cannot be stored".into()))?;
    db.execute(
        "INSERT INTO versions (version_id, record, version, collection, author, agent, seq, problem_kind, problem, sealed, json)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            v.version_id,
            v.record,
            v.version,
            v.collection,
            v.author,
            v.agent,
            v.seq,
            v.problem.as_ref().map(|p| p.0),
            v.problem.as_ref().map(|p| &p.1),
            sealed,
            v.data.map(to_json).transpose()?
        ],
    )?;
    Ok(())
}

/// Works out the fact and the waiting proposal again after a change to `versions`.
pub fn refresh_record(db: &Connection, record: &str) -> Result<()> {
    let rows = main_line(db, record)?;
    let trusted: Vec<(i64, (Record, AuthorKind))> = rows
        .into_iter()
        .filter(|r| r.problem.is_none())
        .filter_map(|r| Some((r.n, (r.data?, if r.agent { AuthorKind::Agent } else { AuthorKind::Device }))))
        .collect();
    let Some((n, _)) = trusted.last() else {
        db.execute("DELETE FROM records WHERE id = ?1", [record])?;
        return Ok(());
    };
    let n = *n;
    let list: Vec<_> = trusted.into_iter().map(|t| t.1).collect();
    let (fact, pending) = (rules::fact(&list), rules::pending(&list));
    let newest = &list[list.len() - 1].0;
    db.execute(
        "INSERT OR REPLACE INTO records (id, collection, kind, fact, pending, pending_n) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            record,
            word(newest.envelope.collection),
            word(newest.body.kind()),
            fact.map(to_json).transpose()?,
            pending.map(to_json).transpose()?,
            pending.map(|_| n)
        ],
    )?;
    Ok(())
}

pub struct Current {
    pub fact: Option<Record>,
    pub pending: Option<Record>,
}
fn current_row(r: &Row) -> rusqlite::Result<(Option<String>, Option<String>)> {
    Ok((r.get(0)?, r.get(1)?))
}
fn parse_current((fact, pending): (Option<String>, Option<String>)) -> Result<Current> {
    Ok(Current { fact: fact.as_deref().map(from_json).transpose()?, pending: pending.as_deref().map(from_json).transpose()? })
}
pub fn current(db: &Connection, record: &str) -> Result<Option<Current>> {
    db.query_row("SELECT fact, pending FROM records WHERE id = ?1", [record], current_row).optional()?.map(parse_current).transpose()
}
pub fn facts(db: &Connection, kind: Option<RecordKind>) -> Result<Vec<Record>> {
    let mut q = db.prepare_cached("SELECT fact FROM records WHERE fact IS NOT NULL AND (?1 IS NULL OR kind = ?1) ORDER BY rowid")?;
    let rows = q.query_map([kind.map(word)], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    rows.iter().map(|s| from_json(s)).collect()
}
/// In the order they were made, so a proposal comes after the ones it refers to.
pub fn pending(db: &Connection) -> Result<Vec<Current>> {
    let mut q = db.prepare_cached("SELECT fact, pending FROM records WHERE pending IS NOT NULL ORDER BY pending_n")?;
    let rows = q.query_map([], current_row)?.collect::<rusqlite::Result<Vec<_>>>()?;
    rows.into_iter().map(parse_current).collect()
}

/// Files that a document names in versions that a user stands behind. What only an agent wrote does not
/// count, nor does a rejected copy of it: an agent can write the name of any file it has seen.
fn files_of(rows: Vec<VersionRow>) -> impl Iterator<Item = (String, Collection)> {
    let counts = |r: &VersionRow| r.problem.is_none() && !r.agent;
    rows.into_iter()
        .filter(counts)
        .filter_map(|r| r.data)
        .filter(|r| matches!(r.envelope.state, RecordState::Confirmed | RecordState::Proposed))
        .filter_map(|r| match r.body {
            Body::Document { value } => Some(value.files.into_iter().map(move |f| (f.blob_id, r.envelope.collection))),
            _ => None,
        })
        .flatten()
}
pub fn names_file(db: &Connection, record: &str, blob: &str) -> Result<bool> {
    Ok(files_of(main_line(db, record)?).any(|(id, _)| id == blob))
}
/// Whether the file belongs to a document other than `record`.
fn used_elsewhere(db: &Connection, record: &str, blob: &str) -> Result<bool> {
    let owned: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM blobs WHERE id = ?1 AND record <> ?2)", [blob, record], |r| r.get(0))?;
    // The search in the text only narrows down what is read.
    let rows = versions(db, "record <> ?1 AND branch < 2 AND instr(json, ?2) > 0", [record, blob])?;
    Ok(owned || files_of(rows).any(|(id, _)| id == blob))
}

/// Who deleted a record, for `changes_by`.
pub fn set_deleted_by(db: &Connection, record: &str, author: &str, at: i64) -> Result<()> {
    db.execute("UPDATE tombstones SET author = ?2, uploaded_at = ?3 WHERE record = ?1", params![record, author, at])?;
    Ok(())
}
/// Removes every trace of a record. Blob rows stay only when they must still be deleted on the server.
pub fn purge(db: &Connection, record: &str, collection: &str, delete_blobs_on_server: bool) -> Result<()> {
    if delete_blobs_on_server {
        for (blob, collection) in files_of(versions(db, "record = ?1", [record])?) {
            if !is_id(&blob) || used_elsewhere(db, record, &blob)? {
                continue;
            }
            db.execute(
                "INSERT INTO blobs (id, record, collection, todo) VALUES (?1, ?2, ?3, 2) ON CONFLICT (id) DO UPDATE SET todo = 2, data = NULL WHERE record = ?2",
                params![blob, record, word(collection)],
            )?;
        }
    }
    db.execute("DELETE FROM blobs WHERE record = ?1 AND todo <> 2", [record])?;
    db.execute("DELETE FROM versions WHERE record = ?1", [record])?;
    db.execute("DELETE FROM records WHERE id = ?1", [record])?;
    db.execute("DELETE FROM purged WHERE record = ?1 AND collection = ?2", [record, collection])?;
    db.execute("INSERT OR IGNORE INTO tombstones (record, collection) VALUES (?1, ?2)", [record, collection])?;
    Ok(())
}

pub fn certs(db: &Connection) -> Result<Vec<PrincipalCert>> {
    let mut q = db.prepare_cached("SELECT cert FROM certs")?;
    let rows = q.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    rows.iter().map(|s| serde_json::from_str(s).map_err(|_| ClientError::Storage("a stored certificate cannot be read".into()))).collect()
}
pub fn cert(db: &Connection, principal: &str) -> Result<Option<PrincipalCert>> {
    let text: Option<String> = db.query_row("SELECT cert FROM certs WHERE principal = ?1", [principal], |r| r.get(0)).optional()?;
    text.map(|s| serde_json::from_str(&s).map_err(|_| ClientError::Storage("a stored certificate cannot be read".into()))).transpose()
}
/// The last log position at which this principal's work counts.
pub fn revoked_after(db: &Connection, principal: &str) -> Result<Option<u64>> {
    Ok(db.query_row("SELECT log_seq FROM revocations WHERE principal = ?1", [principal], |r| r.get(0)).optional()?)
}
/// Current versions that were trusted before a revocation of their author arrived that is dated
/// earlier. A device that joins later sees both at once and refuses them.
pub const BACKDATED: &str = "SELECT v.record, v.version_id, 'kept here, but the revocation of its author was dated before it, so devices added later refuse it', v.n
    FROM versions v JOIN revocations r ON r.principal = v.author
    WHERE v.branch = 0 AND v.problem IS NULL AND v.seq > r.log_seq
      AND NOT EXISTS (SELECT 1 FROM versions n WHERE n.record = v.record AND n.branch = 0 AND n.version > v.version AND n.problem IS NULL)";
/// All-zero hash of an empty log.
pub const EMPTY_LOG: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
pub fn chain_at(db: &Connection, seq: u64) -> Result<Option<String>> {
    if seq == 0 {
        return Ok(Some(EMPTY_LOG.into()));
    }
    let Ok(seq) = i64::try_from(seq) else { return Ok(None) };
    Ok(db.query_row("SELECT hash FROM chain WHERE seq = ?1", [seq], |r| r.get(0)).optional()?)
}
/// Last verified log position and its hash.
pub fn head(db: &Connection) -> Result<(u64, String)> {
    let row = db.query_row("SELECT seq, hash FROM chain ORDER BY seq DESC LIMIT 1", [], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
    Ok(row.unwrap_or_else(|| (0, EMPTY_LOG.into())))
}
/// Neither revoked nor expired.
pub fn active(db: &Connection, now: i64) -> Result<Vec<PrincipalCert>> {
    let mut out = Vec::new();
    for c in certs(db)? {
        if revoked_after(db, &c.principal)?.is_none() && c.expires_at.is_none_or(|e| e > now) {
            out.push(c);
        }
    }
    Ok(out)
}
pub fn may_read(c: &PrincipalCert, collection: &str) -> bool {
    c.kind != PrincipalKind::Agent || c.grants.iter().any(|g| g.collection == collection)
}

/// Whether this principal's versions count in the collection.
pub fn may_write(c: &PrincipalCert, collection: &str) -> bool {
    match c.kind {
        PrincipalKind::Device => true,
        PrincipalKind::Agent => c.grants.iter().any(|g| g.collection == collection && g.access != Access::Read),
        PrincipalKind::Recovery => false,
    }
}

/// Rules read the database inside the same transaction, so later drafts see earlier ones.
pub struct TxView<'a> {
    pub db: &'a Connection,
    /// Proposals may refer to records that are only proposed themselves.
    pub with_pending: bool,
    failed: RefCell<Option<ClientError>>,
}
impl<'a> TxView<'a> {
    pub fn new(db: &'a Connection, with_pending: bool) -> Self {
        Self { db, with_pending, failed: RefCell::new(None) }
    }
    fn keep<T: Default>(&self, r: Result<T>) -> T {
        r.unwrap_or_else(|e| {
            self.failed.borrow_mut().get_or_insert(e);
            T::default()
        })
    }
    /// `RecordView` cannot report errors, so check here after using it.
    pub fn finish(self) -> Result<()> {
        self.failed.into_inner().map_or(Ok(()), Err)
    }
}
impl RecordView for TxView<'_> {
    fn get(&self, id: &str) -> Option<Record> {
        let now = self.keep(current(self.db, id))?;
        if self.with_pending { now.fact.or(now.pending) } else { now.fact }
    }
    fn list(&self, kind: RecordKind) -> Vec<Record> {
        let mut out = self.keep(facts(self.db, Some(kind)));
        if self.with_pending {
            out.extend(self.keep(pending(self.db)).into_iter().filter(|c| c.fact.is_none()).filter_map(|c| c.pending).filter(|r| r.body.kind() == kind));
        }
        out
    }
}

const NOT_THERE: &str = "points to a record that does not exist or is not confirmed yet";
/// The same for a version that is already in the log. It may point to a record that was deleted later:
/// then it was fine when it was written. `copied`: that record may have been deleted in the old account.
pub fn check_stored(db: &Connection, new: &Record, replaces: Option<&Record>, author: AuthorKind, copied: bool) -> Result<Option<Vec<rules::Violation>>> {
    let Some(mut found) = check(db, new, replaces, author)? else { return Ok(None) };
    if found.iter().any(|v| v.message == NOT_THERE) {
        let view = TxView::new(db, false);
        let missing = rules::missing_references(new, &view);
        view.finish()?;
        let mut excused = true;
        for id in &missing {
            excused &= copied || db.query_row("SELECT EXISTS (SELECT 1 FROM tombstones WHERE record = ?1)", [id], |r| r.get::<_, bool>(0))?;
        }
        if excused {
            found.retain(|v| v.message != NOT_THERE);
        }
    }
    Ok(Some(found).filter(|f| !f.is_empty()))
}
/// `Ok(None)` when it passes; otherwise what is wrong.
pub fn check(db: &Connection, new: &Record, replaces: Option<&Record>, author: AuthorKind) -> Result<Option<Vec<rules::Violation>>> {
    let view = TxView::new(db, new.envelope.state == RecordState::Proposed);
    let result = rules::validate(new, replaces, author, &view);
    view.finish()?;
    Ok(result.err())
}

#[cfg(test)]
mod tests {
    use super::*;

    const BLOB: &str = "0f8fad5b-d9cb-469f-a165-70867728950e";
    fn database() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let db = open(&dir.path().join("x.db"), &[1; 32]).unwrap();
        (dir, db)
    }
    /// A document that a user stands behind.
    fn add_document(db: &Connection, id: &str, blobs: &[&str]) {
        let files: Vec<_> = blobs.iter().map(|b| serde_json::json!({ "blob_id": b, "sha256": "", "media_type": "", "size": 1 })).collect();
        let json = r#"{"envelope":{"id":"ID","collection":"general","version":1,"previous":null,"version_id":"ID","recorded_at":0,"first_recorded_at":0,"recorded_by":"d","source":{"kind":"self","person":null,"confidence":null},"state":"confirmed","documents":[],"note":null},
            "body":{"type":"document","data":{"value":{"kind":"letter","title":null,"issued_at":null,"issuer":null,"language":null,"pages":null,"expires_at":null,"text":null,"files":FILES}}}}"#;
        let record: Record = serde_json::from_str(&json.replace("ID", id).replace("FILES", &serde_json::to_string(&files).unwrap())).unwrap();
        let version = NewVersion { version_id: id, record: id, version: 1, collection: "general", author: "d", agent: false, seq: Some(1), problem: None, sealed: None, data: Some(&record) };
        insert_version(db, &version).unwrap();
    }
    fn to_delete(db: &Connection) -> Vec<String> {
        let mut q = db.prepare("SELECT id FROM blobs WHERE todo = 2").unwrap();
        q.query_map([], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
    }

    /// The rules refuse such a document already. This is the second line.
    #[test]
    fn purge_takes_only_real_ids() {
        let (_dir, db) = database();
        add_document(&db, "r", &["../account", BLOB]);
        purge(&db, "r", "general", true).unwrap();
        assert_eq!(to_delete(&db), [BLOB]);
    }

    /// Also when this device never held the file, so that no row says whose it is.
    #[test]
    fn purge_leaves_a_file_that_another_document_names() {
        let (_dir, db) = database();
        add_document(&db, "real", &[BLOB]);
        add_document(&db, "copy", &[BLOB]);
        purge(&db, "copy", "general", true).unwrap();
        assert!(to_delete(&db).is_empty());
        purge(&db, "real", "general", true).unwrap();
        assert_eq!(to_delete(&db), [BLOB]);
    }
}
