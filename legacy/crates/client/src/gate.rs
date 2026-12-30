//! What may leave the phone for the private AI. See docs/chat.md.
//!
//! `Gate::pass` is the only way out: every record that a lookup returns, every record behind an earlier
//! answer, and the records for `ask` and `visit_summary` go through it. It says no unless it has a reason
//! to say yes: any collection but `General` needs the user's approval of that exact version.
use crate::{Client, chat::ApprovalItem, db, records::{collect_text, fold}, types::*};
use anamnesis_ai::chat::{Found, Lookup, Outcome, RecordRef, Standing};
use anamnesis_core::model::*;
use rusqlite::Connection;
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

const PAGE: usize = 20;
/// What the user is asked to look through at once. The rest is not shared.
pub(crate) const MAX_ITEMS: usize = 100;

type Entry = (Record, Standing);

/// The records as they are now.
pub(crate) struct Book {
    /// Facts, both sides of conflicts, and proposals for records that are not facts yet.
    entries: Vec<Entry>,
    by_id: HashMap<Id, Vec<usize>>,
    /// Everything outside the general collection, also what is not in `entries`, such as errors.
    closed: HashSet<Id>,
}
impl Book {
    pub fn load(db: &Connection) -> Result<Self> {
        let mut entries: Vec<Entry> = Vec::new();
        let mine = "branch = 1 AND json IS NOT NULL ORDER BY version DESC, n DESC";
        let mut conflicts: BTreeMap<Id, Record> = BTreeMap::new();
        for row in db::versions(db, mine, [])? {
            if let Some(r) = row.data {
                conflicts.entry(row.record).or_insert(r);
            }
        }
        let waiting = db::pending(db)?.into_iter().filter(|c| c.fact.is_none()).filter_map(|c| c.pending);
        for r in db::facts(db, None)?.into_iter().chain(waiting) {
            let standing = if conflicts.contains_key(&r.envelope.id) { Standing::InConflict } else { Standing::Current };
            entries.push((r, standing));
        }
        entries.extend(conflicts.into_values().map(|r| (r, Standing::InConflict)));
        entries.retain(|(r, _)| r.envelope.state != RecordState::Rejected);
        let mut by_id: HashMap<Id, Vec<usize>> = HashMap::new();
        for (i, (r, _)) in entries.iter().enumerate() {
            by_id.entry(r.envelope.id.clone()).or_default().push(i);
        }
        let mut q = db.prepare_cached("SELECT DISTINCT record FROM versions WHERE collection <> 'general'")?;
        let mut closed: HashSet<Id> = q.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        closed.extend(entries.iter().filter(|(r, _)| r.envelope.collection != Collection::General).map(|(r, _)| r.envelope.id.clone()));
        Ok(Self { entries, by_id, closed })
    }
    fn of(&self, id: &str) -> impl Iterator<Item = &Entry> {
        self.by_id.get(id).into_iter().flatten().map(|i| &self.entries[*i])
    }
    /// For the approval screen and for matching. Empty when it has no name of its own.
    fn title(&self, r: &Record) -> String {
        let of = |id: &str| self.of(id).next().map(|(r, _)| own_title(r)).unwrap_or_default();
        match &r.body {
            Body::Regimen { value } => of(&value.course),
            Body::Intake { value } => of(&value.product),
            Body::SymptomEntry { value } => of(&value.symptom),
            Body::Appointment { value } => value.provider.as_deref().map(of).unwrap_or_default(),
            Body::Visit { value } => value.provider.as_deref().map(of).unwrap_or_default(),
            _ => own_title(r),
        }
    }
    fn item(&self, r: &Record, standing: Standing) -> ApprovalItem {
        ApprovalItem {
            record: r.envelope.id.clone(),
            version_id: r.envelope.version_id.clone(),
            title: self.title(r),
            kind: r.body.kind(),
            date: span(&r.body).map(|s| s.0),
            earlier: standing == Standing::Earlier,
        }
    }
}

/// A set of approvals: version id to record id.
pub(crate) type Allowed = HashMap<Id, Id>;

pub(crate) struct Gate<'a> {
    book: &'a Book,
    allowed: &'a Allowed,
    known: HashSet<&'a str>,
}
impl<'a> Gate<'a> {
    pub fn new(book: &'a Book, allowed: &'a Allowed) -> Self {
        Self { book, allowed, known: allowed.values().map(String::as_str).collect() }
    }
    fn is_open(&self, r: &Record) -> bool {
        let e = &r.envelope;
        (e.collection == Collection::General && !self.book.closed.contains(&e.id)) || self.allowed.get(&e.version_id) == Some(&e.id)
    }
    /// Whether the AI may learn that this record exists.
    pub fn may_know(&self, id: &str) -> bool {
        self.book.by_id.contains_key(id) && (!self.book.closed.contains(id) || self.known.contains(id))
    }
    /// Closed records that this one is about, such as the symptom of an entry. Without them it is not
    /// harmless: an entry with a hidden symptom shows that there is one.
    fn closed_subjects<'r>(&'r self, r: &'r Record) -> impl Iterator<Item = &'r str> {
        subjects(&r.body).into_iter().filter(|id| self.book.closed.contains(*id) && !self.may_know(id))
    }
    /// The record as it may be sent, without a trace of links to what may not be known, and the ids of the
    /// other links. None: it may not be sent.
    pub fn pass(&self, r: &Record) -> Option<(Record, Vec<Id>)> {
        if r.envelope.state == RecordState::Rejected || !self.is_open(r) || self.closed_subjects(r).next().is_some() {
            return None;
        }
        strip(r, &|id| self.may_know(id))
    }
    fn pass_ref(&self, db: &Connection, seen: &RecordRef) -> Result<bool> {
        let row = db::version_by_id(db, &seen.version_id)?.filter(|row| row.record == seen.record && row.problem.is_none());
        Ok(row.and_then(|row| row.data).is_some_and(|r| self.pass(&r).is_some()))
    }
    pub fn all_pass(&self, db: &Connection, seen: &[RecordRef]) -> Result<bool> {
        for s in seen {
            if !self.pass_ref(db, s)? {
                return Ok(false);
            }
        }
        Ok(true)
    }
}

/// What the user has decided for the message that is being answered.
#[derive(Default)]
pub(crate) struct Decisions {
    pub allowed: Allowed,
    pub refused: HashSet<Id>,
    /// After "Don't share": nothing more is asked for this message.
    pub refuse_all: bool,
    /// What lookups have run into since the last question.
    pub asked: Vec<ApprovalItem>,
}

pub(crate) fn look_up(db: &Connection, decisions: &mut Decisions, lookup: &Lookup) -> Result<Outcome> {
    let book = Book::load(db)?;
    let mut history = Vec::new();
    let (mut hits, words, page): (Vec<&Entry>, Vec<String>, u32) = match lookup {
        Lookup::Search { text, kinds, from, to, page } => {
            let fits = |r: &Record| {
                let kind = r.body.kind();
                // Raw wearable data only when it is asked for by name: the summaries say the same without a question.
                let kind_fits = if r.envelope.collection == Collection::WearableRaw { kinds.contains(&kind) } else { kinds.is_empty() || kinds.contains(&kind) };
                kind_fits && in_time(r, from.as_deref(), to.as_deref())
            };
            (book.entries.iter().filter(|(r, _)| fits(r)).collect(), words(text.as_deref().unwrap_or_default()), *page)
        }
        Lookup::Measurements { kind, from, to, page } => {
            let asked = words(kind);
            let measured = |raw: bool| {
                book.entries.iter().filter(move |(r, _)| (r.envelope.collection == Collection::WearableRaw) == raw).filter(|(r, _)| {
                    measures(&r.body).is_some_and(|name| holds(&fold(&name), &asked)) && in_time(r, from.as_deref(), to.as_deref())
                })
            };
            let mut hits: Vec<_> = measured(false).collect();
            if hits.is_empty() {
                hits = measured(true).collect();
            }
            (hits, vec![], *page)
        }
        Lookup::Read { record } => {
            let mut hits: Vec<_> = book.of(record).collect();
            if hits.is_empty() {
                // Marked as an error since the AI heard of it.
                let newest = db::main_line(db, record)?.into_iter().rev().find(|v| v.problem.is_none()).and_then(|v| v.data);
                history.extend(newest.map(|r| (r, Standing::Current)));
                hits = history.iter().collect();
            }
            (hits, vec![], 1)
        }
        Lookup::Document { record } => (book.of(record).filter(|(r, _)| r.body.kind() == RecordKind::Document).collect(), vec![], 1),
        Lookup::History { record } => {
            let now: Vec<&Entry> = book.of(record).collect();
            let main = db::main_line(db, record)?.into_iter().rev().filter(|v| v.problem.is_none()).filter_map(|v| v.data);
            history = main
                .map(|r| {
                    let standing = now.iter().find(|(n, _)| n.envelope.version_id == r.envelope.version_id).map_or(Standing::Earlier, |(_, s)| *s);
                    (r, standing)
                })
                .collect();
            history.extend(now.iter().filter(|(n, _)| !history.iter().any(|(r, _)| r.envelope.version_id == n.envelope.version_id)).map(|e| (*e).clone()).collect::<Vec<_>>());
            history.retain(|(r, _)| r.envelope.state != RecordState::Rejected);
            (history.iter().collect(), vec![], 1)
        }
    };
    if !matches!(lookup, Lookup::History { .. }) {
        hits.sort_by_cached_key(|(r, _)| std::cmp::Reverse((when(r), r.envelope.recorded_at)));
    }

    let gate = Gate::new(&book, &decisions.allowed);
    let (mut open, mut asked, mut withheld) = (Vec::new(), Vec::new(), false);
    for &(r, standing) in &hits {
        let (seen, hidden) = haystacks(&book, &gate, r);
        let visible = holds(&seen, &words);
        if !visible && !holds(&hidden, &words) {
            continue;
        }
        // The versions to ask about before this one can be sent.
        let mut missing: Vec<ApprovalItem> = Vec::new();
        let mut never = false;
        if !gate.is_open(r) {
            missing.push(book.item(r, *standing));
        }
        let mut ask_for = |id: &str| {
            let before = missing.len();
            missing.extend(book.of(id).filter(|(r, _)| !gate.is_open(r)).map(|(r, s)| book.item(r, *s)));
            never |= missing.len() == before;
        };
        gate.closed_subjects(r).for_each(&mut ask_for);
        if !visible {
            // It matches only through the name of a record that the AI may not know. Finding it would give that away.
            let named = |id: &str| book.of(id).any(|(r, _)| fold(&own_title(r)).split_whitespace().any(|name| words.iter().any(|w| name.contains(w.as_str()))));
            let hidden = |id: &str| !gate.may_know(id) || book.of(id).any(|(r, _)| !gate.is_open(r));
            links(r).iter().filter(|id| hidden(id) && named(id)).for_each(|id| ask_for(id));
            if missing.is_empty() && !never {
                continue;
            }
        }
        if missing.is_empty() && !never {
            open.extend(gate.pass(r).map(|(record, links)| Found { record, standing: *standing, links }));
        } else if never || decisions.refuse_all || missing.iter().any(|m| decisions.refused.contains(&m.version_id)) {
            withheld = true;
        } else {
            asked.extend(missing);
        }
    }
    let mut wait = false;
    for item in asked {
        if decisions.asked.iter().any(|a| a.version_id == item.version_id) {
            wait = true;
        } else if decisions.asked.len() < MAX_ITEMS {
            decisions.asked.push(item);
            wait = true;
        } else {
            decisions.refused.insert(item.version_id);
            withheld = true;
        }
    }
    if wait {
        return Ok(Outcome::NeedsApproval);
    }
    // Counted after the gate, so that neither the page nor `more` says that something is missing.
    let size = if matches!(lookup, Lookup::History { .. }) { usize::MAX } else { PAGE };
    let from = (page.max(1) as usize - 1).saturating_mul(size);
    let more = open.len() > from.saturating_add(size);
    Ok(Outcome::Found { records: open.into_iter().skip(from).take(size).collect(), more, withheld })
}

impl Client {
    /// Facts for `ask` and `visit_summary`. Never raw wearable data (rule 17). Links to anything that is not
    /// shared are gone, and so is what is about such a record.
    pub fn records_for_ai(&self, include_sensitive: bool) -> Result<Vec<Record>> {
        self.me()?.device_key()?;
        self.reader(|db| {
            let book = Book::load(db)?;
            let facts = db::facts(db, None)?;
            let shared = facts.iter().filter(|r| include_sensitive && r.envelope.collection == Collection::Sensitive);
            let allowed: Allowed = shared.map(|r| (r.envelope.version_id.clone(), r.envelope.id.clone())).collect();
            let gate = Gate::new(&book, &allowed);
            Ok(facts.iter().filter_map(|r| gate.pass(r)).map(|(r, _)| r).collect())
        })
    }
}

// ---- links ----

fn is_uuid(s: &str) -> bool {
    s.len() == 36 && uuid::Uuid::try_parse(s).is_ok()
}
fn subjects(body: &Body) -> Vec<&str> {
    match body {
        Body::Regimen { value } => vec![&value.course],
        Body::Intake { value } => std::iter::once(value.product.as_str()).chain(value.course.as_deref()).collect(),
        Body::SymptomEntry { value } => vec![&value.symptom],
        _ => vec![],
    }
}
/// Every other record that this one names.
fn links(r: &Record) -> Vec<Id> {
    strip(r, &|_| true).map(|(_, links)| links).unwrap_or_default()
}
/// Takes out every id that is not to be known, with the whole field where the rest of it would still tell
/// that there was one. None if that fails.
fn strip(r: &Record, keep: &dyn Fn(&str) -> bool) -> Option<(Record, Vec<Id>)> {
    fn walk(v: &mut Value, keep: &dyn Fn(&str) -> bool, links: &mut Vec<Id>) {
        match v {
            Value::String(s) if is_uuid(s) => {
                if !keep(s) {
                    // Not null: some of these fields are required.
                    s.clear();
                } else if !links.contains(s) {
                    links.push(s.clone());
                }
            }
            Value::Array(a) => {
                a.retain(|v| v.as_str().is_none_or(|s| !is_uuid(s) || keep(s)));
                a.iter_mut().for_each(|v| walk(v, keep, links));
            }
            Value::Object(o) => {
                // `IntakeReason` and `Decider`.
                if let (Some(kind), Some(id)) = (o.get("kind").and_then(Value::as_str), o.get("id").and_then(Value::as_str))
                    && !keep(id)
                {
                    *v = if kind == "provider" { json!({ "kind": "unknown" }) } else { Value::Null };
                    return;
                }
                // These ids name stored files, and are never sent.
                o.iter_mut().filter(|(k, _)| *k != "files").for_each(|(_, v)| walk(v, keep, links));
            }
            _ => {}
        }
    }
    let mut links = Vec::new();
    let mut body = serde_json::to_value(&r.body).ok()?;
    walk(&mut body, keep, &mut links);
    let mut envelope = r.envelope.clone();
    envelope.documents.retain(|d| keep(d));
    envelope.source.person = envelope.source.person.filter(|p| keep(p));
    links.extend(envelope.documents.iter().cloned());
    links.retain(|id| *id != r.envelope.id);
    Some((Record { envelope, body: serde_json::from_value(body).ok()? }, links))
}

// ---- matching, on the phone only ----

fn words(text: &str) -> Vec<String> {
    fold(text).split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}
fn holds(text: &str, words: &[String]) -> bool {
    words.iter().all(|w| text.contains(w.as_str()))
}
/// What a search looks through: what the AI may see of it, and the same with the names of all links.
fn haystacks(book: &Book, gate: &Gate, r: &Record) -> (String, String) {
    let mut own = db::word(r.body.kind()).replace('_', " ");
    own.push('\n');
    // The record as it would be sent. What is taken out before must not be found: the hit alone would tell
    // that there is something, such as "symptom" for an intake with a hidden reason.
    if let Some((sent, _)) = strip(r, &|id| gate.may_know(id)) {
        if let Ok(body) = serde_json::to_value(&sent.body) {
            collect_text(&body["data"], &mut own);
        }
        own.push_str(sent.envelope.note.as_deref().unwrap_or_default());
    }
    let mut all = own.clone();
    for id in links(r) {
        for (linked, _) in book.of(&id) {
            let name = own_title(linked);
            if gate.may_know(&id) && gate.is_open(linked) {
                own.push_str(&format!("\n{name}"));
            }
            all.push_str(&format!("\n{name}"));
        }
    }
    (fold(&own), fold(&all))
}
fn own_title(r: &Record) -> String {
    let list = |terms: Vec<&Term>| terms.into_iter().map(|t| t.text.as_str()).collect::<Vec<_>>().join(", ");
    match &r.body {
        Body::Product { value } => value.brand.as_ref().map_or_else(|| list(value.ingredients.iter().map(|i| &i.name).collect()), |b| b.text.clone()),
        Body::Course { value } => list(value.ingredients.iter().collect()),
        Body::Provider { value } => value.name.clone(),
        Body::Recommendation { value } => value.text.text.clone(),
        Body::Allergy { value } => value.substance.text.clone(),
        Body::Condition { value } => value.name.text.clone(),
        Body::Symptom { value } => value.name.text.clone(),
        Body::LabResult { value } => value.test.text.clone(),
        Body::Measurement { value } => value.kind.text.clone(),
        Body::Vaccination { value } => value.vaccine.text.clone(),
        Body::Procedure { value } => value.name.text.clone(),
        Body::Imaging { value } => value.kind.text.clone(),
        Body::Implant { value } => value.name.text.clone(),
        Body::FamilyHistory { value } => value.condition.text.clone(),
        Body::Habit { value } => value.kind.text.clone(),
        Body::Document { value } => value.title.clone().unwrap_or_default(),
        Body::Stream { value } => value.metric.replace('_', " "),
        Body::DailySummary { value } => value.metric.replace('_', " "),
        Body::Session { value } => db::word(value.kind),
        Body::DeviceAlert { value } => value.text.clone(),
        Body::Regimen { .. } | Body::Intake { .. } | Body::SymptomEntry { .. } | Body::Appointment { .. } | Body::Visit { .. } | Body::SectionStatus { .. } => String::new(),
    }
}
fn measures(body: &Body) -> Option<String> {
    match body {
        Body::Measurement { value } => Some(value.kind.codes.iter().fold(value.kind.text.clone(), |all, c| format!("{all} {}", c.label))),
        Body::DailySummary { value } => Some(value.metric.replace('_', " ")),
        Body::Session { value } => Some(db::word(value.kind)),
        _ => None,
    }
}

// ---- time ----

/// UTC day.
fn day_of(at: Timestamp) -> String {
    // Days to a date, after Howard Hinnant's `civil_from_days`.
    let z = at.div_euclid(86_400_000) + 719_468;
    let (era, doe) = (z.div_euclid(146_097), z.rem_euclid(146_097));
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    format!("{:04}-{month:02}-{:02}", yoe + era * 400 + i64::from(month <= 2), doy - (153 * mp + 2) / 5 + 1)
}
/// First and last day, each as exact as it is known. The second is None while it goes on.
fn span(body: &Body) -> Option<(String, Option<String>)> {
    let one = |d: &FuzzyDate| d.start.clone().map(|s| (s.clone(), Some(d.end.clone().unwrap_or(s))));
    let from_to = |a: &Option<FuzzyDate>, b: &Option<FuzzyDate>| {
        let end = b.as_ref().and_then(|d| d.end.clone().or(d.start.clone()));
        a.as_ref().and_then(|d| d.start.clone()).map(|s| (s, end))
    };
    match body {
        Body::Regimen { value } => one(&value.effective_from),
        Body::Intake { value } => one(&value.happened_at),
        Body::Appointment { value } => value.planned_for.as_ref().and_then(one),
        Body::Visit { value } => one(&value.happened_at).map(|(s, e)| (s, value.ended_at.as_ref().and_then(|d| d.start.clone()).or(e))),
        Body::Recommendation { value } => value.due.as_ref().and_then(one),
        Body::Allergy { value } => from_to(&value.first_seen, &None),
        Body::Condition { value } => from_to(&value.began, &value.ended),
        Body::Symptom { value } => from_to(&value.began, &value.ended),
        Body::SymptomEntry { value } => one(&value.happened_at),
        Body::LabResult { value } => value.taken_at.as_ref().or(value.reported_at.as_ref()).and_then(one),
        Body::Measurement { value } => one(&value.happened_at),
        Body::Vaccination { value } => one(&value.given_at),
        Body::Procedure { value } => one(&value.happened_at),
        Body::Imaging { value } => one(&value.happened_at),
        Body::Implant { value } => from_to(&value.placed_at, &value.removed_at),
        Body::Habit { value } => from_to(&value.from, &value.until),
        Body::Document { value } => value.issued_at.as_ref().and_then(one),
        Body::DeviceAlert { value } => one(&value.happened_at),
        Body::DailySummary { value } => Some((value.day.clone(), Some(value.day.clone()))),
        Body::Session { value } => Some((day_of(value.began), Some(day_of(value.ended)))),
        Body::SectionStatus { value } => Some((day_of(value.asked_at), Some(day_of(value.asked_at)))),
        Body::Product { .. } | Body::Course { .. } | Body::Provider { .. } | Body::FamilyHistory { .. } | Body::Stream { .. } => None,
    }
}
fn when(r: &Record) -> String {
    span(&r.body).map_or_else(|| day_of(r.envelope.recorded_at), |s| s.0)
}
/// Whether it touches this time, both ends included. "2026" and "2026-03-05" agree: only what both say is
/// compared. What has no date counts as of the day it was written.
fn in_time(r: &Record, from: Option<&str>, to: Option<&str>) -> bool {
    let not_after = |a: &str, b: &str| {
        let n = a.len().min(b.len());
        a.get(..n) <= b.get(..n)
    };
    let written = day_of(r.envelope.recorded_at);
    let (first, last) = span(&r.body).unwrap_or((written.clone(), Some(written)));
    to.is_none_or(|to| not_after(&first, to)) && from.is_none_or(|from| last.is_none_or(|last| not_after(from, &last)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(state: &str) -> Record {
        let json = r#"{"envelope":{"id":"r","collection":"general","version":1,"previous":null,"version_id":"v","recorded_at":0,"first_recorded_at":0,"recorded_by":"d","source":{"kind":"self","person":null,"confidence":null},"state":"STATE","documents":[],"note":null},
            "body":{"type":"section_status","data":{"value":{"section":"allergy","known":"not_asked","asked_at":0}}}}"#;
        serde_json::from_str(&json.replace("STATE", state)).unwrap()
    }
    /// What the other checks and the rest of the client already keep away.
    #[test]
    fn the_second_line() {
        let dir = tempfile::tempdir().unwrap();
        let db = db::open(&dir.path().join("x.db"), &[1; 32]).unwrap();
        let none = Allowed::new();
        let mut book = Book::load(&db).unwrap();
        assert!(Gate::new(&book, &none).pass(&record("confirmed")).is_some());
        assert!(Gate::new(&book, &none).pass(&record("rejected")).is_none());

        let r = record("confirmed");
        let version = db::NewVersion { version_id: "v", record: "r", version: 1, collection: "general", author: "d", agent: false, seq: Some(1), problem: None, sealed: None, data: Some(&r), uploaded_at: None };
        db::insert_version(&db, &version).unwrap();
        let seen = |record: &str, version_id: &str| [RecordRef { record: record.into(), version_id: version_id.into() }];
        let passes = |seen: &[RecordRef]| Gate::new(&book, &none).all_pass(&db, seen).unwrap();
        assert!(passes(&seen("r", "v")));
        assert!(!passes(&seen("other", "v")) && !passes(&seen("r", "w")));
        // No longer trusted, for example because its author was removed.
        db.execute("UPDATE versions SET problem = 'x'", []).unwrap();
        assert!(!passes(&seen("r", "v")));

        // Another version of it is not general.
        book.closed.insert("r".into());
        assert!(Gate::new(&book, &none).pass(&r).is_none());
    }

    #[test]
    fn days() {
        for (at, day) in [(0, "1970-01-01"), (951_782_400_000, "2000-02-29"), (1_798_761_599_999, "2026-12-31"), (-1, "1969-12-31")] {
            assert_eq!(day_of(at), day);
        }
    }
}
