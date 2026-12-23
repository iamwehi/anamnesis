//! Moving to a new account, for a user who lost the recovery words. The old account is only read.
//!
//! The new account lives in the other of this device's two places (see `Client::open_place`) until the
//! copy is complete and was checked. Copied versions wait in its ordinary upload queue, so a move that
//! was interrupted goes on where it stopped.
use crate::{Client, client::*, db, files::sha256, types::*};
use anamnesis_core::model::{Body, FileRef, Record};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{HashMap, HashSet},
    sync::{Arc, atomic::Ordering::SeqCst},
    time::Duration,
};

/// The old account may change while it is copied. After so many rounds something else is wrong.
const ROUNDS: usize = 10;
const CHUNK: usize = 200;
/// Versions that are copied. What this device refused is not: other devices would then trust it.
const COPIED: &str = "branch IN (0, 1) AND problem IS NULL AND json IS NOT NULL";

struct File {
    file: FileRef,
    record: String,
    collection: String,
    title: String,
    from_agent: bool,
}
enum Step {
    Nothing,
    Words(String),
    Copying,
}

impl Client {
    /// The client of the other place.
    fn other(&self) -> Result<Arc<Client>> {
        let mut next = lock(&self.next);
        if let Some(next) = &*next {
            return Ok(next.clone());
        }
        let config = Config { data_dir: self.base.clone(), server_url: self.server_url(), name: Some(self.own_name()?) };
        let client = Client::open_place(config, self.secure.clone(), !self.second)?;
        *next = Some(client.clone());
        Ok(client)
    }
    fn erase_other(&self) -> Result<()> {
        if let Some(other) = lock(&self.next).take() {
            other.erase_here()?;
        }
        Self::erase_place(&self.base, &*self.secure, !self.second)
    }
    fn step(&self) -> Result<Step> {
        if self.with_db(|db| db::meta(db, "move"))?.is_none() {
            return Ok(Step::Nothing);
        }
        let next = self.other()?;
        if next.member().is_none() {
            return Ok(Step::Nothing);
        }
        if next.with_db(|db| Ok(db::meta(db, "copying")?.is_some() || db::meta(db, "old_account")?.is_some()))? {
            return Ok(Step::Copying);
        }
        // Neither: the app was killed before the words were kept. Nobody has seen them, so that account is of no use.
        let words = next.secret("words")?;
        Ok(words.and_then(|w| String::from_utf8(w.to_vec()).ok()).map_or(Step::Nothing, Step::Words))
    }

    pub async fn begin_move(&self) -> Result<PasskeyRequest> {
        self.me()?.device_key()?;
        let _one = self.moving.lock().await;
        if self.phase() != Phase::Open {
            return Err(ClientError::NotAllowed("this needs an account that is open to this device".into()));
        }
        if self.has_old_account() {
            return Err(ClientError::NotAllowed("first delete or forget the old account of the last move".into()));
        }
        if !matches!(self.step()?, Step::Nothing) {
            return Err(ClientError::NotAllowed("a move was already started; continue or abandon it".into()));
        }
        self.erase_other()?;
        self.with_db(|db| db::set_meta(db, "move", Some("1")))?;
        self.other()?.begin_sign_up().await
    }
    pub async fn finish_move_sign_up(&self, ceremony: &str, credential_json: &str) -> Result<NewAccount> {
        self.me()?.device_key()?;
        let _one = self.moving.lock().await;
        if self.with_db(|db| db::meta(db, "move"))?.is_none() {
            return Err(no_move());
        }
        let next = self.other()?;
        let account = next.finish_sign_up(ceremony, credential_json).await?;
        next.set_secret("words", account.recovery_words.as_bytes())?;
        Ok(account)
    }
    pub fn pending_move(&self) -> Result<Option<PendingMove>> {
        if self.member().is_none() {
            return Ok(None);
        }
        Ok(match self.step()? {
            Step::Nothing => None,
            Step::Words(words) => Some(PendingMove { new_words: Some(words) }),
            Step::Copying => Some(PendingMove { new_words: None }),
        })
    }
    /// Closes the new account and deletes what was copied. The old one was never changed.
    pub async fn abandon_move(&self) -> Result<()> {
        self.me()?.device_key()?;
        let _one = self.moving.lock().await;
        if self.with_db(|db| db::meta(db, "move"))?.is_none() {
            return Ok(());
        }
        let next = self.other()?;
        if next.member().is_some() {
            match next.delete_account().await {
                Err(_) if next.phase() == Phase::AccessEnded => {}
                r => _ = r?,
            }
        }
        drop(next);
        self.erase_other()?;
        self.with_db(|db| db::set_meta(db, "move", None))
    }

    pub fn has_old_account(&self) -> bool {
        self.member().is_some() && self.with_db(|db| db::meta(db, "old_account")).is_ok_and(|m| m.is_some())
    }
    /// Closes the old account. Returns when the server erases it.
    pub async fn delete_old_account(&self) -> Result<i64> {
        self.me()?.device_key()?;
        let _one = self.moving.lock().await;
        if !self.has_old_account() {
            return Err(ClientError::NotFound);
        }
        let old = self.other()?;
        // Without a member it was erased here already, which happens only after it was closed.
        let date = if old.member().is_some() { old.delete_account().await? } else { now() };
        drop(old);
        self.forget_old_account()?;
        Ok(date)
    }
    pub fn forget_old_account(&self) -> Result<()> {
        self.me()?.device_key()?;
        if !self.has_old_account() {
            return Ok(());
        }
        self.erase_other()?;
        self.with_db(|db| db::set_meta(db, "old_account", None))
    }

    /// Copies everything, checks it, and makes the new account the one in use. Returns its client.
    pub async fn run_move(&self, progress: impl Fn(MoveProgress) + Send + Sync) -> Result<(Arc<Client>, MoveResult)> {
        let me = self.me()?;
        me.device_key()?;
        let _one = self.moving.lock().await;
        if self.moved.load(SeqCst) || matches!(self.step()?, Step::Nothing) {
            return Err(no_move());
        }
        let next = self.other()?;
        next.with_db(|db| db::set_meta(db, "copying", Some("1")))?;
        next.remove_secret("words")?;

        let mut unreadable = HashSet::new();
        for _ in 0..ROUNDS {
            self.sync().await?;
            let files = self.with_db(|db| all_files(db))?;
            let show = |next: &Client| {
                if let Ok(at) = next.with_db_quietly(|db| count(db, files.len(), unreadable.len())) {
                    progress(at);
                }
            };
            self.copy_deletions(&next).await?;
            // The versions first, only into the database here: so the total is known from the start.
            self.copy_versions(&next)?;
            show(&next);
            let there: HashSet<String> = next.with_db(|db| ids(db, "SELECT id FROM blobs"))?;
            let mut lost = Vec::new();
            for f in files.iter().filter(|f| !there.contains(&f.file.blob_id) && !unreadable.contains(&f.file.blob_id)) {
                match self.file_content(&me, f).await {
                    Ok(data) => next.with_db(|db| {
                        let sql = "INSERT OR IGNORE INTO blobs (id, record, collection, todo, data) VALUES (?1, ?2, ?3, 1, ?4)";
                        Ok(db.execute(sql, params![f.file.blob_id, f.record, f.collection, data])?)
                    })?,
                    // It cannot be read in the old account either.
                    Err(ClientError::Integrity(_) | ClientError::NotFound) => {
                        lost.push(f.file.blob_id.clone());
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                show(&next);
            }
            {
                let work = next.sync();
                tokio::pin!(work);
                loop {
                    tokio::select! {
                        r = &mut work => {
                            r?;
                            break;
                        }
                        () = tokio::time::sleep(Duration::from_millis(500)) => show(&next),
                    };
                }
            }
            let waiting: bool = next.with_db(|db| {
                let sql = "SELECT EXISTS (SELECT 1 FROM versions WHERE seq IS NULL AND branch = 0) OR EXISTS (SELECT 1 FROM blobs WHERE todo <> 0)";
                Ok(db.query_row(sql, [], |r| r.get(0))?)
            })?;
            if waiting {
                let why = next.sync_status().problem.unwrap_or_else(|| "the server did not take everything".into());
                return Err(ClientError::NotAllowed(format!("the copy is not complete: {why}")));
            }
            next.check_files(&files, || show(&next)).await?;
            unreadable.extend(lost);
            progress(next.with_db_quietly(|db| count(db, files.len(), unreadable.len()))?);

            let result = self.result(&files, &unreadable)?;
            if self.switch(&next, &result.reconnect)? {
                *lock(&self.next) = None;
                return Ok((next, result));
            }
        }
        Err(ClientError::Other("the copy does not match the old account. Try again, or abandon the move".into()))
    }

    async fn file_content(&self, me: &crate::keys::Me, f: &File) -> Result<Vec<u8>> {
        let sql = "SELECT data FROM blobs WHERE id = ?1 AND data IS NOT NULL";
        let here: Option<Vec<u8>> = self.with_db(|db| Ok(db.query_row(sql, [&f.file.blob_id], |r| r.get(0)).optional()?))?;
        match here.filter(|data| sha256(data) == f.file.sha256) {
            Some(data) => Ok(data),
            None => self.download(me, &f.collection, &f.file).await,
        }
    }
    /// What was deleted for good in the old account since it was copied.
    async fn copy_deletions(&self, next: &Client) -> Result<()> {
        let kept: HashSet<String> = self.with_db(|db| ids(db, "SELECT DISTINCT record FROM versions"))?;
        let copied: HashSet<String> = next.with_db(|db| ids(db, "SELECT DISTINCT record FROM versions WHERE copied"))?;
        for record in copied.difference(&kept) {
            let sent: i64 = next.with_db(|db| Ok(db.query_row("SELECT count(*) FROM versions WHERE record = ?1 AND copied AND seq IS NOT NULL", [record], |r| r.get(0))?))?;
            next.delete_forever(record).await?;
            next.with_db(|db| {
                let before = db::meta_i64(db, "copies_deleted")?.unwrap_or(0);
                db::set_meta(db, "copies_deleted", Some(&(before + sent).to_string()))
            })?;
        }
        Ok(())
    }
    /// Puts what is new in the old account into the upload queue of the new one, in the order in which it
    /// was written, because a record may refer to earlier ones.
    fn copy_versions(&self, next: &Client) -> Result<()> {
        let me = next.me()?;
        let there: HashSet<String> = next.with_db(|db| ids(db, "SELECT version_id FROM versions"))?;
        let all: Vec<String> = self.with_db(|db| list(db, &format!("SELECT version_id FROM versions WHERE {COPIED} ORDER BY n")))?;
        let new: Vec<String> = all.into_iter().filter(|v| !there.contains(v)).collect();
        for chunk in new.chunks(CHUNK) {
            let rows = self.with_db(|db| {
                let mut q = db.prepare_cached("SELECT branch, against, json FROM versions WHERE version_id = ?1")?;
                chunk.iter().map(|v| Ok(q.query_row([v], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?)))?)).collect::<Result<Vec<_>>>()
            })?;
            next.transact(|tx| {
                for (branch, against, json) in rows {
                    let mut record = parse(&json)?;
                    let e = &mut record.envelope;
                    e.recorded_by.clone_from(&me.principal);
                    if branch == 0 {
                        // Refused versions are left out, so the numbers may differ.
                        let sql = "SELECT version_id, version FROM versions WHERE record = ?1 AND branch = 0 ORDER BY version DESC LIMIT 1";
                        let last: Option<(String, u32)> = tx.query_row(sql, [&e.id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
                        e.version = last.as_ref().map_or(1, |l| l.1 + 1);
                        e.previous = last.map(|l| l.0);
                    }
                    let e = &record.envelope;
                    db::insert_version(
                        tx,
                        &db::NewVersion {
                            version_id: &e.version_id,
                            record: &e.id,
                            version: e.version,
                            collection: &db::word(e.collection),
                            author: &me.principal,
                            agent: false,
                            seq: None,
                            problem: None,
                            sealed: None,
                            data: Some(&record),
                        },
                    )?;
                    tx.execute("UPDATE versions SET copied = 1, branch = ?2, against = ?3 WHERE version_id = ?1", params![e.version_id, branch, against])?;
                    db::refresh_record(tx, &e.id)?;
                }
                Ok(())
            })?;
        }
        // Conflicts that the user has settled meanwhile.
        let open: HashSet<String> = self.with_db(|db| ids(db, "SELECT version_id FROM versions WHERE branch = 1"))?;
        next.transact(|tx| {
            for v in ids(tx, "SELECT version_id FROM versions WHERE branch = 1 AND copied")?.difference(&open) {
                tx.execute("UPDATE versions SET branch = 2 WHERE version_id = ?1", [v])?;
            }
            Ok(())
        })
    }
    /// Downloads every copied file once more: it is the last chance before the old account is deleted.
    async fn check_files(&self, files: &[File], show: impl Fn()) -> Result<()> {
        let me = self.me()?;
        let unchecked = self.with_db(|db| ids(db, "SELECT id FROM blobs WHERE NOT checked"))?;
        for f in files.iter().filter(|f| unchecked.contains(&f.file.blob_id)) {
            self.download(&me, &f.collection, &f.file).await?;
            self.with_db_quietly(|db| Ok(db.execute("UPDATE blobs SET checked = 1 WHERE id = ?1", [&f.file.blob_id])?))?;
            show();
        }
        Ok(())
    }
    fn result(&self, files: &[File], unreadable: &HashSet<String>) -> Result<MoveResult> {
        let mut reconnect = Reconnect::default();
        for p in self.principals()?.into_iter().filter(|p| !p.ended && !p.is_this_device) {
            if p.is_agent { reconnect.agents.push(p) } else { reconnect.devices.push(p) }
        }
        let mut missing_files: Vec<String> = files.iter().filter(|f| unreadable.contains(&f.file.blob_id)).map(|f| f.title.clone()).collect();
        missing_files.dedup();
        Ok(MoveResult { reconnect, missing_files })
    }
    /// Compares the two and switches, with nothing written in between. False: the old one has changed.
    fn switch(&self, next: &Client, reconnect: &Reconnect) -> Result<bool> {
        let reconnect = serde_json::to_string(reconnect).map_err(|_| ClientError::Other("the list cannot be stored".into()))?;
        self.with_db(|old| {
            let same = next.with_db(|new| {
                let odd = "SELECT EXISTS (SELECT 1 FROM versions WHERE branch = 0 AND (problem IS NOT NULL OR seq IS NULL))";
                if new.query_row(odd, [], |r| r.get::<_, bool>(0))? || contents(old)? != contents(new)? {
                    return Ok(false);
                }
                let tx = new.transaction()?;
                db::set_meta(&tx, "reconnect", Some(&reconnect))?;
                db::set_meta(&tx, "old_account", Some("1"))?;
                db::set_meta(&tx, "copying", None)?;
                tx.commit()?;
                Ok(true)
            })?;
            if same {
                use_place(&self.base, next.second)?;
                self.moved.store(true, SeqCst);
            }
            Ok(same)
        })
    }
}

fn no_move() -> ClientError {
    ClientError::NotAllowed("no move was started".into())
}
fn parse(json: &str) -> Result<Record> {
    serde_json::from_str(json).map_err(|_| ClientError::Storage("a stored record cannot be read".into()))
}
fn list(db: &Connection, sql: &str) -> Result<Vec<String>> {
    let mut q = db.prepare(sql)?;
    Ok(q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
}
fn ids(db: &Connection, sql: &str) -> Result<HashSet<String>> {
    Ok(list(db, sql)?.into_iter().collect())
}
/// Every file that a copied version names, once.
fn all_files(db: &Connection) -> Result<Vec<File>> {
    let sql = format!("SELECT agent, json FROM versions WHERE {COPIED} AND record IN (SELECT id FROM records WHERE kind = 'document') ORDER BY n");
    let mut q = db.prepare(&sql)?;
    let rows = q.query_map([], |r| Ok((r.get::<_, bool>(0)?, r.get::<_, String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out: Vec<File> = Vec::new();
    for (from_agent, json) in rows {
        let record = parse(&json)?;
        let collection = db::word(record.envelope.collection);
        let Body::Document { value } = record.body else { continue };
        for file in value.files {
            let new = File { file, record: record.envelope.id.clone(), collection: collection.clone(), title: value.title.clone().unwrap_or_else(|| "Unnamed document".into()), from_agent };
            match out.iter_mut().find(|f| f.file.blob_id == new.file.blob_id) {
                // A file belongs to the user's document, not to an agent's that names it too.
                Some(f) if f.from_agent && !from_agent => *f = new,
                Some(_) => {}
                None => out.push(new),
            }
        }
    }
    Ok(out)
}
/// Each file counts three times: loaded, uploaded, checked.
fn count(db: &Connection, files: usize, unreadable: usize) -> Result<MoveProgress> {
    let sql = "SELECT (SELECT count(*) FROM versions WHERE copied AND branch = 0), (SELECT count(*) FROM versions WHERE copied AND branch = 0 AND seq IS NOT NULL),
               (SELECT count(*) + coalesce(sum(todo = 0), 0) + coalesce(sum(checked), 0) FROM blobs WHERE todo < 2)";
    let (versions, sent, blobs): (u32, u32, u32) = db.query_row(sql, [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    let total = versions.saturating_add(u32::try_from(files.saturating_sub(unreadable) * 3).unwrap_or(u32::MAX));
    Ok(MoveProgress { done: sent.saturating_add(blobs).min(total), total })
}
/// What must be the same in both accounts, by record and in order: everything except who wrote it, and the
/// numbers of the versions.
fn contents(db: &Connection) -> Result<HashMap<String, Vec<(i64, String)>>> {
    let mut q = db.prepare(&format!("SELECT record, branch, json FROM versions WHERE {COPIED} ORDER BY record, branch, version, n"))?;
    let mut rows = q.query([])?;
    let mut out: HashMap<String, Vec<(i64, String)>> = HashMap::new();
    while let Some(row) = rows.next()? {
        let mut record = parse(&row.get::<_, String>(2)?)?;
        let e = &mut record.envelope;
        e.recorded_by.clear();
        e.version = 0;
        e.previous = None;
        out.entry(row.get(0)?).or_default().push((row.get(1)?, sha256(db::to_json(&record)?.as_bytes())));
    }
    Ok(out)
}
