use crate::{
    Core, Error, Result,
    model::{Model, Person, log_meta},
    reminders::note_logged,
};
use hl_account::{Rights, build};
use hl_crypto::entry::{self, Position, header_hash};
use hl_log::{Item, Record, may_write};
use hl_schema::{
    Event, Id, Map, Moment, Read, Value, cbor, id_hex, is_meta, json, new_id, parse_id, references, time, type_def,
};
use hl_store::{StoredEntry, Tx};
use serde_json::Value as Json;

/// An entry may have to be written again, under a new key and with more places that were seen. Then it must still fit.
const LONGEST: usize = 8191 - 512;

/// An entry somebody wants to add.
#[derive(Clone)]
pub struct Draft {
    pub kind: String,
    pub data: Map,
    /// When it happened; now if missing.
    pub at: Option<Moment>,
    pub source: &'static str,
    pub refs: Vec<Id>,
}

impl Draft {
    pub fn new(kind: &str, data: Map, source: &'static str) -> Self {
        Self { kind: kind.into(), data, at: None, source, refs: vec![] }
    }
    /// From JSON. IDs are hex and numbers are text.
    pub fn from_json(kind: &str, data: &Json, source: &'static str) -> Result<Self> {
        let def = type_def(kind).ok_or_else(|| Error::usage(format!("there is no type {kind}")))?;
        Ok(Self::new(def.name, json::data_from_json(def, data, None)?, source))
    }
    pub fn at(mut self, at: Option<Moment>) -> Self {
        self.at = at;
        self
    }
    pub fn refs(mut self, refs: impl IntoIterator<Item = Id>) -> Self {
        self.refs.extend(refs);
        self
    }
}

impl Core {
    /// Checks the entry, encrypts it and stores it. It counts as saved when this returns.
    pub fn add(&mut self, person: &Id, draft: Draft) -> Result<Record> {
        Ok(self.add_all(person, vec![draft])?.remove(0))
    }

    /// Whether [`Core::add`] would accept this now. Nothing is stored.
    pub fn check(&mut self, person: &Id, draft: Draft) -> Result<()> {
        let (event, collection) = self.m.checked(person, draft)?;
        let p = self.m.person(person)?;
        // Without a server, the first entry makes the place to write.
        match p.my_log(&self.m.device).is_none() && p.has_access() && self.m.server.is_none() {
            true => Ok(()),
            false => self.m.log_for(person, &event, &collection).map(drop),
        }
    }

    /// All or none of them. A later draft can refer to an earlier one only by ID, so use [`Core::add`] for chains.
    pub fn add_all(&mut self, person: &Id, drafts: Vec<Draft>) -> Result<Vec<Record>> {
        self.add_if(person, drafts, |_| Ok(()))
    }

    /// `check` sees the state right before the write, with nothing that could come in between.
    pub(crate) fn add_if(
        &mut self,
        person: &Id,
        drafts: Vec<Draft>,
        check: impl FnOnce(&Person) -> Result<()>,
    ) -> Result<Vec<Record>> {
        self.add_with(person, drafts, check, |_| Ok(()))
    }
    /// `more` is stored together with the entries, or not at all.
    pub(crate) fn add_with(
        &mut self,
        person: &Id,
        drafts: Vec<Draft>,
        check: impl FnOnce(&Person) -> Result<()>,
        more: impl FnOnce(&Tx) -> Result<()>,
    ) -> Result<Vec<Record>> {
        if drafts.is_empty() {
            return Err(Error::usage("there is nothing to add"));
        }
        let m = &mut self.m;
        let done = self.db.write(|tx| {
            m.reload_if_changed(tx)?;
            check(m.person(person)?)?;
            more(tx)?;
            drafts.into_iter().map(|d| m.append(tx, person, d)).collect::<Result<Vec<_>>>()
        });
        if done.is_err() {
            // Memory may already hold entries that the transaction took back.
            self.db.read(|tx| m.reload(tx))?;
        }
        let state = &m.person(person)?.state;
        done?.iter().map(|id| state.record(id).ok_or_else(|| Error::NotFound(id_hex(id)))).collect()
    }

    /// Replaces the whole data of an entry.
    pub fn correct(
        &mut self,
        person: &Id,
        target: &Id,
        data: &Json,
        reason: Option<&str>,
        source: &'static str,
    ) -> Result<Record> {
        let state = &self.m.person(person)?.state;
        let event = state.event(target).ok_or_else(|| Error::NotFound(id_hex(target)))?;
        let def = type_def(&event.kind).filter(|d| !is_meta(d.name));
        let def = def.ok_or(Error::Refused("this entry cannot be corrected"))?;
        let new = json::data_from_json(def, data, state.current_data(target))?;
        hl_schema::validate_data(def, &new, hl_schema::Mode::Write)?;
        let target = &state.name_of(target);
        let mut fields = Map::from([("target".into(), cbor::bytes(target)), ("data".into(), cbor::map(new))]);
        fields.extend(reason.map(|r| ("reason".into(), cbor::text(r))));
        self.add(person, Draft::new("EventCorrected", fields, source))
    }

    pub fn retract(&mut self, person: &Id, target: &Id, reason: Option<&str>, source: &'static str) -> Result<Record> {
        let p = self.m.person(person)?;
        let id = id_hex(target);
        if p.state.regimens().iter().any(|r| r.medicine.as_ref() == Some(&id)) {
            return Err(Error::usage("a plan uses this medicine; retract the plan first, or correct the medicine"));
        }
        let places = places_of(p, target);
        let target = &p.state.name_of(target);
        let mut fields = Map::from([("target".into(), cbor::bytes(target)), ("places".into(), places)]);
        fields.extend(reason.map(|r| ("reason".into(), cbor::text(r))));
        self.add(person, Draft::new("EventRetracted", fields, source))
    }

    /// `conflict` are entries of one open conflict, or of a slot that was logged twice.
    pub fn resolve(
        &mut self,
        person: &Id,
        conflict: &[Id],
        keep: &[Id],
        reason: Option<&str>,
        source: &'static str,
    ) -> Result<Record> {
        let state = self.state(person)?;
        let names: Vec<String> = conflict.iter().map(id_hex).collect();
        let slot_of = |id: &Id| state.current_data(id)?.get("slot")?.as_text().map(str::to_owned);
        let twice = conflict.first().and_then(slot_of).map(|s| state.slot_entries(&s)).unwrap_or_default();
        let twice: Vec<String> = twice.into_iter().map(|e| e.id).collect();
        let groups = state.conflicts().iter().map(|c| &c.events).chain([&twice]);
        if conflict.len() < 2 || !groups.into_iter().any(|g| names.iter().all(|n| g.contains(n))) {
            return Err(Error::usage("these entries do not contradict each other; see `hl conflicts`"));
        }
        if keep.iter().any(|k| !conflict.contains(k)) {
            return Err(Error::usage("only entries of the conflict can be kept"));
        }
        let ids = |list: &[Id]| cbor::array(list.iter().map(|id| cbor::bytes(state.name_of(id))));
        let mut fields = Map::from([("conflict".into(), ids(conflict)), ("keep".into(), ids(keep))]);
        fields.extend(reason.map(|r| ("reason".into(), cbor::text(r))));
        self.add(person, Draft::new("ConflictResolved", fields, source))
    }

    /// Finds an entry of a person by a prefix of its ID, at least 6 characters long.
    pub fn find(&self, person: &Id, prefix: &str) -> Result<Id> {
        let prefix = prefix.to_ascii_lowercase();
        if let Some(id) = parse_id(&prefix) {
            return self.m.person(person)?.state.event(&id).map(|e| e.id).ok_or(Error::NotFound(prefix));
        }
        if prefix.len() < 6 || !prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::usage("an ID needs at least 6 characters from 0-9 and a-f"));
        }
        let mut found = self.m.person(person)?.state.ids().filter(|id| id_hex(id).starts_with(&prefix));
        match (found.next(), found.next()) {
            (Some(id), None) => Ok(*id),
            (None, _) => Err(Error::NotFound(prefix)),
            _ => Err(Error::Ambiguous(prefix)),
        }
    }
}

impl Model {
    /// Adds one entry to this device's log. Returns the event ID.
    pub fn append(&mut self, tx: &Tx, person: &Id, draft: Draft) -> Result<Id> {
        self.ensure_log(tx, person)?;
        let (event, collection) = self.checked(person, draft)?;
        let (log, rights) = self.log_for(person, &event, &collection)?;
        let id = event.id;
        self.append_event(tx, person, (log, rights), collection, event)?;
        Ok(id)
    }

    /// The event a draft becomes, if everything about it is right.
    fn checked(&mut self, person: &Id, draft: Draft) -> Result<(Event, String)> {
        let now = self.env.now();
        let random = self.env.bytes()?;
        let with_server = self.server.is_some();
        let p = self.vaults.get(person).ok_or_else(|| Error::NotFound("this person".into()))?;
        let head = p.vault.head();
        let event = Event {
            id: new_id(self.env.now_ms(), random),
            schema: 1,
            person: *person,
            at: match draft.at {
                Some(at) => at,
                None => Moment::new(now, &self.env.zone)?,
            },
            recorded: time::utc_text(now),
            author: self.me,
            source: draft.source.into(),
            clock: p.read.clock.next(self.env.now_ms()),
            seen: p.read.seen(),
            refs: (!draft.refs.is_empty()).then_some(draft.refs),
            vault_head: with_server.then_some((head.seq, head.hash)),
            kind: draft.kind,
            data: draft.data,
            extra: Map::new(),
        };
        event.validate_for_writing()?;
        let refs = event.refs.clone().unwrap_or_default();
        check_references(p, &event.kind, &event.data, &refs)?;
        check_meaning(p, &event.kind, &event.data)?;
        if event.kind == "EventCorrected" {
            check_correction(p, &event.data)?;
        }
        let collection = collection_for(p, &event)?;
        let bytes = zeroize::Zeroizing::new(event.encode());
        if bytes.len() > LONGEST {
            return Err(Error::usage("this is too long for one entry; write it in two parts"));
        }
        // Nobody could read the log past an entry that does not open, not even this device.
        Event::decode(&bytes)?;
        Ok((event, collection))
    }

    /// Where this device writes, if its role allows this event.
    fn log_for(&self, person: &Id, event: &Event, collection: &str) -> Result<(Id, Rights)> {
        let p = self.person(person)?;
        let (log, rights) = p.my_log(&self.device).ok_or(Error::Refused("this device has no place to write here"))?;
        let own = targets(event).iter().all(|t| p.state.event(t).is_some_and(|e| e.author == self.me));
        if !may_write(rights, &event.kind, collection, own) {
            return Err(Error::Refused("your role in this record does not allow it"));
        }
        Ok((log, rights.clone()))
    }

    /// The last step: everything was checked.
    pub fn append_event(
        &mut self,
        tx: &Tx,
        person: &Id,
        (log, rights): (Id, Rights),
        collection: String,
        event: Event,
    ) -> Result<()> {
        let entry = self.seal(person, log, &collection, &event)?;
        let seq = self.person(person)?.entries.get(&log).map_or(0, Vec::len) as u64;
        tx.add_entry(person, &StoredEntry { log, seq, entry: entry.clone(), sent: false })?;
        let logs_dose = |kind: &str| matches!(kind, "DoseTaken" | "DoseSkipped");
        if logs_dose(&event.kind) {
            note_logged(self, tx, person, event.data.get("slot").and_then(Value::as_text))?;
        } else if event.kind == "EventCorrected" {
            let target = event.data.get("target").and_then(|t| t.as_fixed().ok());
            let target = target.and_then(|t| self.person(person).ok()?.state.event(&t));
            if target.is_some_and(|t| logs_dose(&t.kind)) {
                let slot = event.data.get("data").and_then(|d| d.get("slot")).and_then(Value::as_text);
                note_logged(self, tx, person, slot)?;
            }
        }
        let (hash, owner) = (header_hash(&entry.header), self.owner());
        self.person_mut(person)?.append(entry, Item { log, seq, collection, owner, rights, event }, hash);
        Ok(())
    }

    /// Encrypts an event at the end of a log, as it is in memory.
    pub fn seal(&mut self, person: &Id, log: Id, collection: &str, event: &Event) -> Result<entry::Entry> {
        let p = self.vaults.get(person).ok_or_else(|| Error::NotFound("this person".into()))?;
        let list = p.entries.get(&log);
        let prev = list.and_then(|l| l.last()).map_or([0; 32], |e| header_hash(&e.header));
        let at = Position { log, seq: list.map_or(0, Vec::len) as u64, prev };
        let key = p.ring.current(collection).ok_or(Error::Refused(
            "someone changed the key of this record to one that does not open here; an owner has to sync first",
        ))?;
        Ok(entry::seal(at, key, &self.device.sign, &event.encode(), self.env.random.as_mut())?)
    }

    /// Without a server a device opens its own log. With one, a sync does it.
    fn ensure_log(&mut self, tx: &Tx, person: &Id) -> Result<()> {
        let p = self.person(person)?;
        if p.my_log(&self.device).is_some() {
            return Ok(());
        }
        if !p.has_access() {
            return Err(Error::Refused("this record is no longer shared with you"));
        }
        if self.is_app && p.needs_no_log() {
            return Err(Error::Refused("the user allowed this app to read only"));
        }
        if self.server.is_some() {
            return Err(Error::Refused("this device has to connect to the server once before it can write here"));
        }
        let log = self.env.bytes()?;
        let p = self.person(person)?;
        let entry = build::add_log(&p.vault, log, self.owner(), &self.device.sign);
        tx.set_meta(&log_meta(person), &log)?;
        self.apply_vault_entry(tx, person, &entry)
    }
}

/// Whether they are the same entry at two places. The ID alone says nothing: anybody can copy it. A retraction names
/// other places in each copy.
pub(crate) fn is_same(a: &Event, b: &Event) -> bool {
    let data = |e: &Event| {
        let mut data = e.data.clone();
        data.retain(|name, _| e.kind != "EventRetracted" || name != "places");
        data
    };
    (a.id, &a.kind, a.author, &a.at) == (b.id, &b.kind, b.author, &b.at) && data(a) == data(b)
}

/// Events that a correction, retraction or resolution points to.
pub(crate) fn targets(event: &Event) -> Vec<Id> {
    let mut out: Vec<Id> = Vec::new();
    if is_meta(&event.kind) {
        out.extend(event.data.get("target").and_then(|t| t.as_fixed().ok()));
        let list = event.data.get("conflict").and_then(Value::as_array);
        out.extend(list.into_iter().flatten().filter_map(|t| t.as_fixed::<16>().ok()));
    }
    out
}

/// A retraction also says where its target is stored. If the content is deleted later, a new device cannot know its ID
/// any more, but it can see that this place was retracted.
pub(crate) fn places_of(p: &Person, target: &Id) -> Value {
    let one = |(log, seq): (Id, u64)| cbor::map([("log", cbor::bytes(log)), ("seq", cbor::uint(seq))]);
    cbor::array(p.state.places(target).into_iter().map(one))
}
pub(crate) fn retracted_places(event: &Event) -> Vec<(Id, u64)> {
    let list = event.data.get("places").filter(|_| event.kind == "EventRetracted").and_then(Value::as_array);
    let one = |v: &Value| Some((v.get("log")?.as_fixed().ok()?, v.get("seq")?.as_u64().ok()?));
    list.into_iter().flatten().filter_map(one).collect()
}

/// An ID must point to an existing event of the right type.
fn check_references(p: &Person, kind: &str, data: &Map, refs: &[Id]) -> Result<()> {
    let def = type_def(kind).ok_or(hl_schema::Error::UnknownType)?;
    let all = references(def, data).into_iter().chain(refs.iter().map(|r| (*r, &[] as &[&str])));
    for (id, types) in all {
        let target = p.state.event(&id).ok_or_else(|| Error::NotFound(id_hex(&id)))?;
        if !types.is_empty() && !types.contains(&target.kind.as_str()) {
            return Err(Error::usage(format!("{} is not a {}", &id_hex(&id)[..8], types.join(" or "))));
        }
        // A conflict between corrections is decided by listing the corrections.
        let listed = kind == "ConflictResolved" && target.kind == "EventCorrected";
        if is_meta(kind) && is_meta(&target.kind) && !listed {
            return Err(Error::Refused("a correction, retraction or resolution cannot be changed"));
        }
        if !is_meta(kind) && p.state.is_retracted(&id) {
            return Err(Error::usage(format!("{} was retracted", &id_hex(&id)[..8])));
        }
    }
    Ok(())
}

/// The new data of a correction must fit its target. Otherwise it would be saved and never count.
fn check_correction(p: &Person, data: &Map) -> Result<()> {
    let target = data.get("target").and_then(|t| t.as_fixed().ok()).and_then(|t| p.state.event(&t));
    let target = target.ok_or_else(|| Error::NotFound("the entry to correct".into()))?;
    let pairs = data.get("data").and_then(Value::as_map).into_iter().flatten();
    let new: Map = pairs.filter_map(|(k, v)| Some((k.as_text()?.to_owned(), v.clone()))).collect();
    let def = type_def(&target.kind).ok_or(Error::Refused("this entry is from a newer version"))?;
    hl_schema::validate_data(def, &new, hl_schema::Mode::Write)?;
    check_references(p, def.name, &new, &[])?;
    check_meaning(p, def.name, &new)
}

/// What the types cannot say: entries that would be saved and then have no effect, or the wrong one.
fn check_meaning(p: &Person, kind: &str, data: &Map) -> Result<()> {
    let text = |f: &str| data.get(f).and_then(Value::as_text);
    let id = |f: &str| data.get(f).and_then(|v| v.as_fixed::<16>().ok());
    match kind {
        "RegimenStarted" if text("end").is_some_and(|e| Some(e) < text("start")) => {
            Err(Error::usage("the last day is before the first"))
        }
        "RegimenChanged" => {
            let effective = text("effective").unwrap_or_default();
            if text("end").is_some_and(|e| e < effective) {
                return Err(Error::usage("the last day is before the change"));
            }
            let plan = id("regimen").and_then(|r| p.state.regimen(&r)).filter(|r| r.conflict.is_none());
            let before = plan.iter().flat_map(|r| &r.versions).rfind(|v| v.from.as_str() <= effective);
            let ended = before.and_then(|v| v.until.as_deref()).filter(|u| *u < effective);
            match (ended, text("end")) {
                (Some(end), None) => {
                    Err(Error::usage(format!("the plan ends on {end}, before this change; give a new last day too")))
                }
                _ => Ok(()),
            }
        }
        "DoseTaken" => {
            let plan = text("slot").and_then(time::slot).and_then(|(r, _)| p.state.regimen(&r));
            match plan {
                Some(r) if r.medicine != id("medicine").map(|m| id_hex(&m)) => {
                    Err(Error::usage("this slot belongs to another medicine"))
                }
                _ => Ok(()),
            }
        }
        _ => Ok(()),
    }
}

fn collection_for(p: &Person, event: &Event) -> Result<String> {
    if let Some(c) = event.collection() {
        return Ok(c.into());
    }
    let mut found: Vec<&str> = targets(event).iter().filter_map(|t| p.state.collection(t)).collect();
    found.dedup();
    match found[..] {
        [one] => Ok(one.into()),
        _ => Err(Error::usage("the entries of a conflict must be of the same kind")),
    }
}

impl Core {
    /// The shortest beginning of an ID, at least 8 characters, that names only this entry today.
    /// IDs begin with the time, so entries written together share more than 8.
    pub fn short_id(&self, person: &Id, id: &str) -> String {
        let Ok(p) = self.m.person(person) else { return id.into() };
        let shared = |other: String| other.bytes().zip(id.bytes()).take_while(|(a, b)| a == b).count();
        let longest = p.state.ids().map(id_hex).filter(|o| o != id).map(shared).max().unwrap_or(0);
        id.chars().take((longest + 1).max(8)).collect()
    }
}
