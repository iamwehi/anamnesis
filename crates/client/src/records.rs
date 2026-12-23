//! Reading and writing records locally. Nothing here needs the network.
use std::sync::atomic::Ordering::SeqCst;
use crate::{Client, client::*, db, keys::Me, types::*};
use anamnesis_core::{
    model::*,
    rules::{self, RecordView},
};
use anamnesis_protocol::PrincipalKind;
use rusqlite::{Connection, Transaction, params};
use std::sync::Arc;

/// The server takes 1 MiB of ciphertext per version. Leaves room for the wrapper around a record.
const MAX_RECORD: usize = (1 << 20) - 1024;

impl Client {
    pub(crate) fn reader<T>(&self, f: impl FnOnce(&Connection) -> Result<T>) -> Result<T> {
        self.me()?;
        self.with_db(|db| f(db))
    }
    /// Facts only.
    pub fn list(&self, kind: RecordKind) -> Result<Vec<Record>> {
        self.reader(|db| db::facts(db, Some(kind)))
    }
    /// The fact, or else a waiting proposal. None after an error was marked.
    pub fn get(&self, id: &str) -> Result<Option<Record>> {
        self.reader(|db| Ok(db::current(db, id)?.and_then(|c| c.fact.or(c.pending))))
    }
    /// Every readable version, oldest first, trusted or not (see `problems`).
    pub fn history(&self, id: &str) -> Result<Vec<Record>> {
        self.reader(|db| Ok(db::main_line(db, id)?.into_iter().filter_map(|r| r.data).collect()))
    }
    /// Facts that contain every word, ignoring case and accents.
    pub fn search(&self, text: &str) -> Result<Vec<Record>> {
        let words: Vec<String> = fold(text).split_whitespace().map(str::to_owned).collect();
        if words.is_empty() {
            return Ok(vec![]);
        }
        let mut found = self.reader(|db| db::facts(db, None))?;
        found.retain(|r| {
            let mut all = String::new();
            if let Ok(body) = serde_json::to_value(&r.body) {
                collect_text(&body["data"], &mut all);
            }
            all.push_str(r.envelope.note.as_deref().unwrap_or_default());
            let all = fold(&all);
            words.iter().all(|w| all.contains(w.as_str()))
        });
        Ok(found)
    }
    /// Waiting for the user, in the order they were made.
    pub fn proposals(&self) -> Result<Vec<Proposal>> {
        self.reader(|db| {
            let mut out = Vec::new();
            for c in db::pending(db)? {
                let Some(proposed) = c.pending else { continue };
                let author = db::cert(db, &proposed.envelope.recorded_by)?;
                out.push(Proposal {
                    author_is_agent: author.as_ref().is_some_and(|a| a.kind == PrincipalKind::Agent),
                    author_name: author.map_or_else(|| "Unknown".into(), |a| shown_name(&a.name)),
                    proposed,
                    current: c.fact,
                });
            }
            Ok(out)
        })
    }
    /// Versions that are kept but not trusted, and uploads that the server refused. They stay listed
    /// after a newer version settles them, because other devices may judge them differently.
    pub fn problems(&self) -> Result<Vec<Problem>> {
        self.reader(|db| {
            let mut q = db.prepare_cached(&format!(
                "SELECT record, version_id, coalesce(problem, 'the server refused it: ' || refused), n FROM versions
                 WHERE branch = 0 AND (problem IS NOT NULL OR (refused IS NOT NULL AND seq IS NULL))
                 UNION ALL {} ORDER BY 4",
                db::BACKDATED
            ))?;
            let rows = q.query_map([], |r| Ok(Problem { record: r.get(0)?, version_id: r.get(1)?, message: r.get(2)? }))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
    }
    pub fn conflicts(&self) -> Result<Vec<RecordConflict>> {
        self.reader(|db| {
            let mut out: Vec<RecordConflict> = Vec::new();
            let newest = "branch = 1 AND version = (SELECT max(b.version) FROM versions b
                          WHERE b.branch = 1 AND b.record = versions.record AND b.against = versions.against) ORDER BY n";
            for row in db::versions(db, newest, [])? {
                let theirs = db::main_line(db, &row.record)?.into_iter().rev().find(|r| r.problem.is_none()).and_then(|r| r.data);
                if let (Some(mine), Some(theirs)) = (row.data, theirs) {
                    out.push(RecordConflict { record: row.record, mine, theirs });
                }
            }
            Ok(out)
        })
    }
    /// All collections this client can read.
    pub fn view(self: &Arc<Self>) -> View {
        self.view_of(&[Collection::General, Collection::Sensitive, Collection::WearableRaw])
    }
    pub fn view_of(self: &Arc<Self>, collections: &[Collection]) -> View {
        View { client: self.clone(), collections: collections.to_vec() }
    }

    // ---- writing ----

    /// Adds a version on top of the current one and puts it in the upload queue.
    pub(crate) fn append(&self, tx: &Connection, me: &Me, id: &str, state: RecordState, draft: Draft) -> Result<Record> {
        let line = db::main_line(tx, id)?;
        let head = line.last();
        // Security rule 13: only a definite failure may be written over, never a missing key.
        if head.is_some_and(|h| h.problem_kind.as_deref() == Some("key")) {
            return Err(ClientError::NotAllowed("a newer version cannot be read yet; sync first".into()));
        }
        let base = db::base(&line);
        if head.is_some() && base.is_none() {
            return Err(ClientError::NotAllowed("no version of this record can be trusted; it can only be deleted".into()));
        }
        if base.as_ref().is_some_and(|r| r.body.kind() != draft.body.kind()) {
            return Err(ClientError::NotAllowed("a record cannot change its type".into()));
        }
        let collection = db::word(draft.collection);
        if head.is_some_and(|h| h.collection != collection) {
            return Err(ClientError::NotAllowed("a record cannot move to another collection; make a new one".into()));
        }
        if me.is_agent() {
            if state != RecordState::Proposed {
                return Err(ClientError::NotAllowed("an agent can only propose".into()));
            }
            if !db::cert(tx, &me.principal)?.is_some_and(|c| db::may_write(&c, &collection)) {
                return Err(ClientError::NotAllowed(format!("this agent may not propose in the {collection} collection")));
            }
        }
        let at = now();
        let record = Record {
            envelope: Envelope {
                id: id.into(),
                collection: draft.collection,
                version: head.map_or(1, |h| h.version + 1),
                previous: head.map(|h| h.version_id.clone()),
                version_id: new_id(),
                recorded_at: at,
                first_recorded_at: base.as_ref().map_or(at, |b| b.envelope.first_recorded_at),
                recorded_by: me.principal.clone(),
                source: draft.source,
                state,
                documents: draft.documents,
                note: draft.note,
            },
            body: draft.body,
        };
        let author = if me.is_agent() { AuthorKind::Agent } else { AuthorKind::Device };
        if let Some(v) = db::check(tx, &record, base.as_ref(), author)? {
            return Err(ClientError::Rules(v));
        }
        if db::to_json(&record)?.len() > MAX_RECORD {
            return Err(ClientError::NotAllowed("the record is too large".into()));
        }
        db::insert_version(
            tx,
            &db::NewVersion {
                version_id: &record.envelope.version_id,
                record: id,
                version: record.envelope.version,
                collection: &collection,
                author: &me.principal,
                agent: me.is_agent(),
                seq: None,
                problem: None,
                sealed: None,
                data: Some(&record),
            },
        )?;
        db::refresh_record(tx, id)?;
        Ok(record)
    }
    pub(crate) fn write<T>(&self, f: impl FnOnce(&Transaction, &Me) -> Result<T>) -> Result<T> {
        let me = self.me()?;
        let out = self.transact(|tx| {
            if self.moved.load(SeqCst) {
                return Err(ClientError::NotAllowed("this account was just moved; open the app again".into()));
            }
            f(tx, &me)
        })?;
        self.changed();
        Ok(out)
    }
    pub(crate) fn device_write<T>(&self, f: impl FnOnce(&Transaction, &Me) -> Result<T>) -> Result<T> {
        self.me()?.device_key()?;
        self.write(f)
    }
    pub(crate) fn append_all(&self, tx: &Connection, me: &Me, drafts: Vec<Draft>, state: impl Fn(&Draft) -> RecordState) -> Result<Vec<Record>> {
        let mut out: Vec<Record> = Vec::with_capacity(drafts.len());
        for draft in drafts {
            let draft = resolve(draft, &out)?;
            let state = state(&draft);
            out.push(self.append(tx, me, &new_id(), state, draft)?);
        }
        Ok(out)
    }
    /// Creates several records at once, or none. "@0", "@1"... in an ID field refers to an earlier
    /// draft. A draft whose source is an AI scan is stored as proposed (rule 10).
    pub fn create_all(&self, drafts: Vec<Draft>) -> Result<Vec<Record>> {
        let state = |d: &Draft| if d.source.kind == SourceKind::AiScan { RecordState::Proposed } else { RecordState::Confirmed };
        self.device_write(|tx, me| self.append_all(tx, me, drafts, state))
    }
    pub fn create(&self, draft: Draft) -> Result<Record> {
        self.create_all(vec![draft])?.pop().ok_or(ClientError::NotFound)
    }
    /// Proposes new records, all or none. "@0", "@1"... in an ID field refers to an earlier draft.
    pub fn propose_all(&self, drafts: Vec<Draft>) -> Result<Vec<Record>> {
        self.write(|tx, me| self.append_all(tx, me, drafts, |_| RecordState::Proposed))
    }
    fn edit(&self, id: &str, base: &str, state: RecordState, draft: Draft) -> Result<Record> {
        self.write(|tx, me| {
            let head = db::main_line(tx, id)?.pop().ok_or(ClientError::NotFound)?;
            let now = db::current(tx, id)?;
            // The user may edit the fact while a proposal waits on top of it: their version then
            // settles it, and the proposal stays in the history.
            let shown = now.is_some_and(|c| [&c.fact, &c.pending].into_iter().flatten().any(|r| r.envelope.version_id == base));
            if head.version_id != base && !shown {
                return Err(ClientError::Conflict);
            }
            self.append(tx, me, id, state, resolve(draft, &[])?)
        })
    }
    /// Refused with `Conflict` when `base_version_id` is no longer what the user would see (rule 3).
    pub fn update(&self, id: &str, base_version_id: &str, draft: Draft) -> Result<Record> {
        self.me()?.device_key()?;
        self.edit(id, base_version_id, RecordState::Confirmed, draft)
    }
    /// Proposes a new version of a record. The current fact stays until the user accepts.
    pub fn propose_edit(&self, id: &str, base_version_id: &str, draft: Draft) -> Result<Record> {
        self.edit(id, base_version_id, RecordState::Proposed, draft)
    }
    /// Rule 2: hides the record from normal views.
    /// `version_id` is what the user saw: the fact, or else the waiting proposal.
    pub fn mark_error(&self, id: &str, version_id: &str) -> Result<()> {
        self.device_write(|tx, me| {
            let now = seen(db::current(tx, id)?.and_then(|c| c.fact.or(c.pending)), version_id)?;
            self.append(tx, me, id, RecordState::EnteredInError, same_content(now))?;
            Ok(())
        })
    }
    /// Turns a waiting proposal into fact. `Conflict` when it is no longer the one that was reviewed.
    pub fn accept(&self, reviewed: Reviewed) -> Result<Record> {
        self.device_write(|tx, me| self.accept_one(tx, me, &reviewed))
    }
    fn accept_one(&self, tx: &Connection, me: &Me, reviewed: &Reviewed) -> Result<Record> {
        let id = reviewed.id.as_str();
        let mut proposed = seen(db::current(tx, id)?.and_then(|c| c.pending), &reviewed.version_id)?;
        if let Some(body) = &reviewed.edited {
            proposed.body = body.clone();
        }
        let first = waiting_references(tx, &proposed)?;
        if !first.is_empty() {
            let names: Vec<String> = first.iter().map(|(id, kind)| format!("{} {id}", kind.replace('_', " "))).collect();
            return Err(ClientError::NotAllowed(format!("accept these first: {}", names.join(", "))));
        }
        self.append(tx, me, id, RecordState::Confirmed, same_content(proposed))
    }
    /// Accepts several proposals, or none. A record is accepted after the ones it refers to.
    pub fn accept_all(&self, reviewed: &[Reviewed]) -> Result<Vec<Record>> {
        self.device_write(|tx, me| {
            let mut left: Vec<&Reviewed> = Vec::new();
            for r in db::pending(tx)?.into_iter().filter_map(|c| c.pending) {
                left.extend(reviewed.iter().find(|x| x.id == r.envelope.id));
            }
            if reviewed.iter().any(|x| !left.iter().any(|l| l.id == x.id)) {
                return Err(ClientError::NotFound);
            }
            let mut done = Vec::with_capacity(left.len());
            while !left.is_empty() {
                let (before, mut why) = (left.len(), ClientError::NotFound);
                let mut waiting = Vec::new();
                for item in left {
                    match self.accept_one(tx, me, item) {
                        Ok(r) => done.push(r),
                        // It may fit once another one is accepted. Nothing was written for it.
                        Err(e @ (ClientError::NotAllowed(_) | ClientError::Rules(_))) => {
                            why = e;
                            waiting.push(item);
                        }
                        Err(e) => return Err(e),
                    }
                }
                if waiting.len() == before {
                    return Err(why);
                }
                left = waiting;
            }
            Ok(done)
        })
    }
    /// Records that this one refers to and that are not facts yet.
    pub fn missing_references(&self, id: &str) -> Result<Vec<Id>> {
        self.reader(|db| {
            let now = db::current(db, id)?.and_then(|c| c.pending.or(c.fact)).ok_or(ClientError::NotFound)?;
            let view = db::TxView::new(db, false);
            let out = rules::missing_references(&now, &view);
            view.finish()?;
            Ok(out)
        })
    }
    pub fn reject(&self, id: &str, version_id: &str) -> Result<()> {
        self.device_write(|tx, me| {
            let proposed = seen(db::current(tx, id)?.and_then(|c| c.pending), version_id)?;
            self.append(tx, me, id, RecordState::Rejected, same_content(proposed))?;
            Ok(())
        })
    }
    /// Both version ids are what the user saw. `Conflict` when either has changed since (review finding 3).
    /// Keeping "mine" writes it again on top of the current version; keeping "theirs" writes nothing.
    /// The other version stays in the local database.
    pub fn resolve_conflict(&self, record: &str, mine: &str, theirs: &str, keep_mine: bool) -> Result<()> {
        self.write(|tx, me| {
            let branches = db::versions(tx, "record = ?1 AND branch = 1 ORDER BY version", [record])?;
            if branches.is_empty() {
                return Err(ClientError::NotFound);
            }
            // The same choice as in `conflicts`: the newest of each side.
            let trusted = db::main_line(tx, record)?.into_iter().rev().find(|r| r.problem.is_none());
            if trusted.is_none_or(|t| t.version_id != theirs) {
                return Err(ClientError::Conflict);
            }
            let row = branches.iter().find(|b| b.version_id == mine).ok_or(ClientError::Conflict)?;
            if branches.iter().any(|b| b.against == row.against && b.version > row.version) {
                return Err(ClientError::Conflict);
            }
            if keep_mine {
                let mine = row.data.clone().ok_or(ClientError::NotFound)?;
                self.append(tx, me, record, mine.envelope.state, same_content(mine))?;
            }
            tx.execute("UPDATE versions SET branch = 2 WHERE record = ?1 AND branch = 1 AND against IS ?2", params![record, row.against])?;
            Ok(())
        })
    }
}

/// Current facts, limited to some collections. Owned and `Send + Sync`; reads are live.
/// `RecordView` cannot report errors: an unreadable database looks empty.
#[derive(Clone)]
pub struct View {
    client: Arc<Client>,
    collections: Vec<Collection>,
}
impl View {
    /// Every fact, in the order the records were made.
    pub fn all(&self) -> Result<Vec<Record>> {
        let mut out = self.client.reader(|db| db::facts(db, None))?;
        out.retain(|r| self.collections.contains(&r.envelope.collection));
        Ok(out)
    }
}
impl RecordView for View {
    fn get(&self, id: &str) -> Option<Record> {
        let now = self.client.reader(|db| db::current(db, id)).ok()??;
        now.fact.filter(|r| self.collections.contains(&r.envelope.collection))
    }
    fn list(&self, kind: RecordKind) -> Vec<Record> {
        let mut out = self.client.list(kind).unwrap_or_default();
        out.retain(|r| self.collections.contains(&r.envelope.collection));
        out
    }
}

/// The user decides about what they saw, never about something that came later.
fn seen(now: Option<Record>, version_id: &str) -> Result<Record> {
    let now = now.ok_or(ClientError::NotFound)?;
    if now.envelope.version_id == version_id { Ok(now) } else { Err(ClientError::Conflict) }
}

/// The references of a proposal that wait for the user themselves, with their kind.
fn waiting_references(db: &Connection, record: &Record) -> Result<Vec<(Id, String)>> {
    let view = db::TxView::new(db, false);
    let missing = rules::missing_references(record, &view);
    view.finish()?;
    let mut out = Vec::new();
    for id in missing {
        if let Some(r) = db::current(db, &id)?.and_then(|c| c.pending) {
            out.push((id, db::word(r.body.kind())));
        }
    }
    Ok(out)
}

pub(crate) fn same_content(r: Record) -> Draft {
    Draft { collection: r.envelope.collection, source: r.envelope.source, documents: r.envelope.documents, note: r.envelope.note, body: r.body }
}

/// Lower case, without accents.
fn fold(text: &str) -> String {
    use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};
    text.nfkd().filter(|c| !is_combining_mark(*c)).flat_map(char::to_lowercase).collect()
}
fn collect_text(v: &serde_json::Value, out: &mut String) {
    use serde_json::Value::*;
    match v {
        String(s) if uuid::Uuid::try_parse(s).is_err() => {
            out.push_str(s);
            out.push('\n');
        }
        Array(a) => a.iter().for_each(|v| collect_text(v, out)),
        Object(o) => o.values().for_each(|v| collect_text(v, out)),
        _ => {}
    }
}

/// Fields that hold record IDs. The unit test below checks the list against the model.
const ID_FIELDS: [&str; 28] = [
    "product", "course", "regimen", "reasons", "started_by", "because_of", "decided_in", "id", "provider", "visit", "replaces", "diagnoses",
    "given_by", "given_in", "acted_on_by", "conflicts_with", "suspected_causes", "symptom", "related", "lab", "panel", "part_of", "issuer",
    "streams", "stream", "diagnosed_in", "documents", "person",
];
/// Replaces "@n" in ID fields with the ID of the nth earlier draft.
fn resolve(draft: Draft, earlier: &[Record]) -> Result<Draft> {
    fn walk(v: &mut serde_json::Value, is_id: bool, earlier: &[Record]) -> Result<()> {
        use serde_json::Value::*;
        match v {
            String(s) if is_id && s.starts_with('@') => {
                let n = s[1..].parse::<usize>().ok().and_then(|n| earlier.get(n));
                *s = n.ok_or_else(|| ClientError::Input("a reference must name an earlier draft, such as @0".into()))?.envelope.id.clone();
            }
            Array(a) => a.iter_mut().try_for_each(|v| walk(v, is_id, earlier))?,
            Object(o) => o.iter_mut().try_for_each(|(k, v)| walk(v, ID_FIELDS.contains(&k.as_str()), earlier))?,
            _ => {}
        }
        Ok(())
    }
    let bad = |_| ClientError::Input("the draft cannot be read".into());
    let mut value = serde_json::to_value(draft).map_err(bad)?;
    walk(&mut value, false, earlier)?;
    serde_json::from_value(value).map_err(bad)
}

/// Text for the user about broken rules.
pub(crate) fn describe(violations: &[rules::Violation]) -> String {
    violations.iter().map(ToString::to_string).collect::<Vec<_>>().join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_fields_match_the_model() {
        // Every field of type Id, Option<Id> or Vec<Id> from `Source` on.
        let model = include_str!("../../core/src/model.rs");
        let bodies = &model[model.find("Source { kind").unwrap()..];
        let mut found: Vec<&str> = Vec::new();
        for part in bodies.split([',', '{', '}']) {
            let Some((name, ty)) = part.rsplit_once(':') else { continue };
            if ["Id", "Option<Id>", "Vec<Id>"].contains(&ty.trim()) {
                found.push(name.split_whitespace().last().unwrap());
            }
        }
        let not_references = ["previous", "version_id", "recorded_by", "blob_id"];
        for name in found.iter().filter(|n| !not_references.contains(n)) {
            assert!(ID_FIELDS.contains(name), "{name} is missing");
        }
        for name in ID_FIELDS {
            assert!(found.contains(&name), "{name} is not in the model");
        }
    }

    #[test]
    fn folding() {
        assert_eq!(fold("Dị Ứng CRÈME"), "di ung creme");
    }
}
