//! Daily values from the phone's health store (Health Connect, Apple Health). See docs/health-connect.md.
//!
//! One device imports at a time: the one that wrote the newest version of a health store's stream.
use crate::{Client, client::*, db, keys::Me, records::same_content, types::*};
use anamnesis_core::{model::*, rules};
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use std::collections::{HashMap, HashSet};

/// LOINC "Body weight".
const WEIGHT: &str = "29463-7";
/// Nights are counted from 18:00 to 18:00, so that midnight does not cut them.
const SLEEP_ENDS: &str = "18:00";
/// Set once this device has imported, so that the others need not look for doubles.
const HAS_IMPORTED: &str = "has_imported";

impl ImportMetric {
    fn name(self) -> &'static str {
        match self {
            Self::Steps => "steps",
            Self::Sleep => "sleep",
            Self::RestingHeartRate => "resting_heart_rate",
            Self::Weight => "weight",
        }
    }
}
impl ImportedValue {
    pub fn metric(&self) -> ImportMetric {
        match self {
            Self::Steps { .. } => ImportMetric::Steps,
            Self::Sleep { .. } => ImportMetric::Sleep,
            Self::RestingHeartRate { .. } => ImportMetric::RestingHeartRate,
            Self::Weight { .. } => ImportMetric::Weight,
        }
    }
}

/// Metric and local day.
type Key = (String, LocalDate);
/// What a first version is about. It stays the key when the user later changes the record.
fn key_of(r: &Record) -> Option<Key> {
    match &r.body {
        Body::DailySummary { value } => Some((value.metric.clone(), value.day.clone())),
        Body::Measurement { value } if r.envelope.source.kind == SourceKind::Device && value.kind.codes.iter().any(|c| c.system == "loinc" && c.code == WEIGHT) => {
            Some((ImportMetric::Weight.name().into(), value.happened_at.start.as_deref()?.get(..10)?.into()))
        }
        _ => None,
    }
}

struct Stored {
    record: Id,
    author: Id,
    agent: bool,
    trusted: bool,
}
/// Every record that is or was a day of a metric, also those marked as errors.
fn stored_days(db: &Connection) -> Result<HashMap<Key, Vec<Stored>>> {
    let mut out: HashMap<Key, Vec<Stored>> = HashMap::new();
    let first = "version = 1 AND branch = 0 AND (problem_kind IS NULL OR problem_kind = 'rule') AND json ->> '$.body.type' IN ('daily_summary', 'measurement') ORDER BY n";
    for row in db::versions(db, first, [])? {
        let Some(r) = row.data else { continue };
        if let Some(key) = key_of(&r) {
            out.entry(key).or_default().push(Stored { record: row.record, author: r.envelope.recorded_by, agent: row.agent, trusted: row.problem.is_none() });
        }
    }
    Ok(out)
}
/// Called before every trace of a record goes.
pub(crate) fn remember_deleted(db: &Connection, record: &str) -> Result<()> {
    let first = db::versions(db, "record = ?1 AND version = 1 AND branch = 0 AND NOT agent", [record])?.pop();
    if let Some(key) = first.and_then(|r| r.data).as_ref().and_then(key_of) {
        // It had taken the place of another one, and it goes. The user did not say that the day should.
        for other in stored_days(db)?.remove(&key).unwrap_or_default().iter().filter(|s| s.record != record) {
            if withdrawn(db, &other.record)?.is_some() {
                return Ok(());
            }
        }
        let (metric, day) = key;
        db.execute("INSERT OR IGNORE INTO import_skips (metric, day) VALUES (?1, ?2)", params![metric, day])?;
    }
    Ok(())
}

/// Who imports: the author of the newest stream version, while it still has access.
fn importer(db: &Connection) -> Result<Option<Id>> {
    let sql = "SELECT author FROM versions WHERE record IN (SELECT id FROM records WHERE kind = 'stream')
               AND branch = 0 AND problem IS NULL AND NOT agent AND json ->> '$.envelope.state' = 'confirmed'
               AND json ->> '$.body.data.value.via' IN ('health_connect', 'healthkit')
               ORDER BY seq IS NULL DESC, seq DESC, n DESC LIMIT 1";
    let author: Option<Id> = db.query_row(sql, [], |r| r.get(0)).optional()?;
    let Some(author) = author else { return Ok(None) };
    Ok(db::active(db, now())?.into_iter().any(|c| c.principal == author).then_some(author))
}

/// The newest trusted version of a day, if its own device took it back and nobody has decided about it.
fn withdrawn(db: &Connection, record: &str) -> Result<Option<Record>> {
    Ok(db::newest(db, record)?.filter(|r| r.made.as_deref() == Some(db::WITHDRAWN)).and_then(|r| r.data))
}

fn draft(kind: SourceKind, body: Body) -> Draft {
    Draft { collection: Collection::General, source: Source { kind, person: None, confidence: None }, documents: vec![], note: None, body }
}
fn device(source: &str) -> DeviceInfo {
    DeviceInfo { maker: source.into(), model: String::new(), body_position: None }
}
/// The oldest stream of this metric and source.
fn find_stream(db: &Connection, via: StreamVia, metric: ImportMetric, source: &str) -> Result<Option<Record>> {
    let fits = |r: &Record| matches!(&r.body, Body::Stream { value } if value.via == via && value.metric == metric.name() && value.device == device(source));
    let found = db::facts(db, Some(RecordKind::Stream))?.into_iter().filter(fits);
    Ok(found.min_by(|a, b| (a.envelope.first_recorded_at, &a.envelope.id).cmp(&(b.envelope.first_recorded_at, &b.envelope.id))))
}
fn new_stream(via: StreamVia, metric: ImportMetric, source: &str) -> Draft {
    // No raw readings are stored.
    let value = Stream { metric: metric.name().into(), device: device(source), via, priority: 0, keep_raw_for_days: Some(0) };
    draft(SourceKind::Device, Body::Stream { value })
}

fn day_body(via: StreamVia, day: &ImportedDay, stream: Id) -> Body {
    let amount = |value: &Decimal, unit: &str| Some(Quantity { value: value.clone(), unit: unit.into(), comparator: None });
    let metric = day.value.metric().name();
    let mut summary = DailySummary {
        metric: metric.into(),
        day: day.day.clone(),
        time_zone: day.time_zone.clone(),
        minimum: None,
        maximum: None,
        average: None,
        total: None,
        // Neither health store says how long a device was worn.
        coverage: None,
        streams: vec![stream],
        method: format!("{}_{metric} v1", db::word(via)),
    };
    match &day.value {
        ImportedValue::Steps { total } => summary.total = amount(total, "steps"),
        ImportedValue::Sleep { minutes } => summary.total = amount(minutes, "min"),
        ImportedValue::RestingHeartRate { average, minimum, maximum } => {
            (summary.average, summary.minimum, summary.maximum) = (amount(average, "/min"), amount(minimum, "/min"), amount(maximum, "/min"));
        }
        ImportedValue::Weight { kilograms, time } => {
            let code = Code { system: "loinc".into(), code: WEIGHT.into(), label: "Body weight".into() };
            let value = Measurement {
                kind: Term { text: "Weight".into(), language: Some("en".into()), codes: vec![code] },
                value: Quantity { value: kilograms.clone(), unit: "kg".into(), comparator: None },
                happened_at: FuzzyDate { start: Some(format!("{}T{time}", day.day)), end: None, precision: Precision::Minute, time_zone: Some(day.time_zone.clone()) },
                device: Some(device(&day.source)),
                context: None,
            };
            return Body::Measurement { value };
        }
    }
    Body::DailySummary { value: summary }
}
/// What to write over `old`, if anything. None: another source, so it stays.
fn changed(old: &Body, mut new: Body) -> Option<Option<Body>> {
    if let (Body::DailySummary { value: old }, Body::DailySummary { value: new }) = (old, &mut new) {
        if old.streams != new.streams {
            return None;
        }
        // The day was counted there, wherever the phone is now.
        new.time_zone.clone_from(&old.time_zone);
    }
    if let (Body::Measurement { value: old }, Body::Measurement { value: new }) = (old, &mut new)
        && old.happened_at.start == new.happened_at.start
    {
        // The same reading, seen from another time zone.
        new.happened_at.clone_from(&old.happened_at);
    }
    Some((*old != new).then_some(new))
}

impl Client {
    /// The device that imports from a health store. None when that device has lost its access.
    pub fn importer(&self) -> Result<Option<Importer>> {
        let me = self.me()?;
        Ok(self.reader(importer)?.map(|id| Importer { is_this_device: id == me.principal, id }))
    }

    /// Makes this device the importer, instead of any other: ask the user first when there is one.
    /// Call it again when the user adds a metric or changes a source.
    pub fn begin_import(&self, via: StreamVia, sources: &[ImportSource]) -> Result<()> {
        check_via(via)?;
        self.device_write(|tx, me| {
            let mine = importer(tx)?.is_some_and(|id| id == me.principal);
            for s in sources {
                match find_stream(tx, via, s.metric, &s.source)? {
                    Some(_) if mine => {}
                    // The same content again: the new author is what counts.
                    Some(old) => {
                        self.append(tx, me, &old.envelope.id.clone(), RecordState::Confirmed, same_content(old))?;
                    }
                    None => {
                        self.append(tx, me, &new_id(), RecordState::Confirmed, new_stream(via, s.metric, &s.source))?;
                    }
                }
            }
            Ok(())
        })
    }

    /// Saves finished days, all or none. Safe to repeat: an unchanged day writes nothing. A day that the
    /// user edited or removed is left alone. `NotAllowed` when another device imports.
    pub fn import_days(&self, via: StreamVia, days: &[ImportedDay]) -> Result<ImportOutcome> {
        check_via(via)?;
        let mut seen = HashSet::new();
        for d in days {
            let ends = matches!(d.value, ImportedValue::Sleep { .. }).then_some(SLEEP_ENDS);
            match rules::day_is_over(&d.day, &d.time_zone, ends, now()) {
                Some(true) => {}
                Some(false) => return Err(ClientError::Input("only finished days can be imported".into())),
                None => return Err(ClientError::Input("an imported day needs a real date and time zone".into())),
            }
            if !seen.insert((d.value.metric(), &d.day)) {
                return Err(ClientError::Input("an imported day is given twice".into()));
            }
        }
        self.device_write(|tx, me| {
            if importer(tx)?.is_none_or(|id| id != me.principal) {
                return Err(ClientError::NotAllowed("this device does not import health data".into()));
            }
            db::set_meta(tx, HAS_IMPORTED, Some("1"))?;
            let stored = stored_days(tx)?;
            let mut out = ImportOutcome::default();
            for d in days {
                *self.import_day(tx, me, via, d, &stored, &mut out)? += 1;
            }
            Ok(out)
        })
    }
    /// Returns what to count it as.
    fn import_day<'o>(&self, tx: &Transaction, me: &Me, via: StreamVia, d: &ImportedDay, stored: &HashMap<Key, Vec<Stored>>, out: &'o mut ImportOutcome) -> Result<&'o mut u32> {
        let metric = d.value.metric();
        let key = (metric.name().to_owned(), d.day.clone());
        if tx.query_row("SELECT EXISTS (SELECT 1 FROM import_skips WHERE metric = ?1 AND day = ?2)", [&key.0, &key.1], |r| r.get(0))? {
            return Ok(&mut out.kept);
        }
        let mut removed = false;
        let mut taken_back = None;
        let mut fact = None;
        for s in stored.get(&key).into_iter().flatten().filter(|s| s.trusted) {
            match db::current(tx, &s.record)? {
                Some(now) if now.fact.is_some() => fact = fact.or(Some(now)),
                // What only an agent suggested does not stand in the way.
                _ if s.agent => {}
                _ => match withdrawn(tx, &s.record)? {
                    Some(day) => taken_back = Some(day),
                    None => removed = true,
                },
            }
        }
        if fact.is_none() && removed {
            return Ok(&mut out.kept);
        }
        let stream = match find_stream(tx, via, metric, &d.source)? {
            Some(s) => s.envelope.id,
            None => self.append(tx, me, &new_id(), RecordState::Confirmed, new_stream(via, metric, &d.source))?.envelope.id,
        };
        let body = day_body(via, d, stream);
        let Some(db::Current { fact: Some(old), .. }) = fact else {
            let (id, day) = match taken_back {
                Some(old) => (old.envelope.id.clone(), Draft { body, ..same_content(old) }),
                None => (new_id(), draft(SourceKind::Device, body)),
            };
            self.append_made(tx, me, &id, RecordState::Confirmed, day, db::IMPORTED)?;
            return Ok(&mut out.added);
        };
        // Only over what an import wrote last. The rest is a decision of the user, also when an agent proposed it.
        if !db::version_by_id(tx, &old.envelope.version_id)?.is_some_and(|r| r.made.as_deref() == Some(db::IMPORTED)) {
            return Ok(&mut out.kept);
        }
        match changed(&old.body, body) {
            None => Ok(&mut out.kept),
            Some(None) => Ok(&mut out.unchanged),
            Some(Some(body)) => {
                let id = old.envelope.id.clone();
                // A proposal that waits was about the old value. It stays in the history.
                self.append_made(tx, me, &id, RecordState::Confirmed, Draft { body, ..same_content(old) }, db::IMPORTED)?;
                Ok(&mut out.changed)
            }
        }
    }

    fn append_made(&self, tx: &Transaction, me: &Me, id: &str, state: RecordState, draft: Draft, made: &str) -> Result<()> {
        let record = self.append(tx, me, id, state, draft)?;
        db::set_made(tx, &record.envelope.version_id, Some(made))
    }
    /// Two devices may import the same day before they hear of each other. The one that is no longer the
    /// importer takes its own back, but never what a user has decided about. The mark lets a later import bring it back. True when it did.
    pub(crate) fn withdraw_doubles(&self, tx: &Transaction, me: &Me) -> Result<bool> {
        if me.is_agent() || db::meta(tx, HAS_IMPORTED)?.is_none() || importer(tx)?.is_none_or(|id| id == me.principal) {
            return Ok(false);
        }
        let mut any = false;
        for days in stored_days(tx)?.into_values().filter(|d| d.len() > 1) {
            let mut other = false;
            for s in days.iter().filter(|s| s.author != me.principal && !s.agent) {
                if !s.trusted || db::current(tx, &s.record)?.is_some_and(|c| c.fact.is_some()) {
                    other = true;
                }
            }
            if !other {
                continue;
            }
            for s in days.iter().filter(|s| s.trusted && s.author == me.principal) {
                let Some(fact) = db::current(tx, &s.record)?.and_then(|c| c.fact) else { continue };
                if db::version_by_id(tx, &fact.envelope.version_id)?.is_some_and(|r| r.made.as_deref() == Some(db::IMPORTED)) {
                    self.append_made(tx, me, &s.record, RecordState::EnteredInError, same_content(fact), db::WITHDRAWN)?;
                    any = true;
                }
            }
        }
        Ok(any)
    }
}
fn check_via(via: StreamVia) -> Result<()> {
    match via {
        StreamVia::HealthConnect | StreamVia::Healthkit => Ok(()),
        _ => Err(ClientError::Input("only a health store on this phone can be imported".into())),
    }
}
