use crate::{
    Item,
    causal::{Graph, Node},
};
use hl_schema::{Event, Id, Map, Mode, Read, Value, id_hex, json, type_def, validate_data};
use serde::Serialize;
use serde_json::{Value as Json, json};
use std::collections::{BTreeMap, BTreeSet};

/// Everything that can be computed from the valid events of one person. Never stored.
pub struct State {
    pub(crate) graph: Graph,
    /// Per node: the data that counts now. More than one version is an open conflict.
    versions: Vec<Vec<Map>>,
    retracted: BTreeSet<usize>,
    /// Entries that a resolution did not keep.
    aside: BTreeSet<usize>,
    /// Corrections, retractions and resolutions by the event they point to.
    about: BTreeMap<usize, Vec<usize>>,
    pub(crate) conflicts: Vec<Conflict>,
}

/// Several versions stand next to each other until a person decides.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Conflict {
    /// `correction`, `regimen`, `slot`, `appointment` or `details`.
    pub about: &'static str,
    /// The entry, or the slot, that has several versions.
    pub subject: String,
    /// Entries to choose from with `resolve`.
    pub events: Vec<String>,
}

/// An event as it counts now.
#[derive(Clone, PartialEq, Serialize)]
pub struct Record {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub at: Json,
    pub recorded: String,
    pub author: String,
    pub source: String,
    pub collection: String,
    pub data: Json,
    pub corrected: bool,
    pub retracted: bool,
    /// A resolution kept other entries instead, so this one does not count.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub set_aside: bool,
    /// All versions while corrections contradict each other; then `data` is only the first of them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<Json>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
}

/// Exactly three states. There is no way to get an empty list.
#[derive(Clone, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Allergies {
    Active { allergies: Vec<Record> },
    NoneKnown { event: Box<Record> },
    NotRecorded,
}

impl Allergies {
    pub fn headline(&self) -> &'static str {
        match self {
            Self::Active { .. } => "Allergies",
            Self::NoneKnown { .. } => "No known allergies",
            Self::NotRecorded => "Not recorded",
        }
    }
}

/// One line of the personal details. Several values: written at the same time by different people.
#[derive(Clone, PartialEq, Serialize)]
pub struct Detail {
    pub field: String,
    pub values: Vec<Json>,
}

impl State {
    pub fn new(items: &[Item]) -> Self {
        let mut graph = Graph::new(items);
        let n = graph.nodes.len();
        let mut about: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut retracted = BTreeSet::new();
        let mut corrections: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        for i in 0..n {
            let e = &graph.nodes[i].event;
            let target = e.data.get("target").and_then(|t| t.as_fixed::<16>().ok()).and_then(|t| graph.by_id.get(&t));
            match (e.kind.as_str(), target) {
                ("EventRetracted", Some(t)) => {
                    retracted.insert(*t);
                    about.entry(*t).or_default().push(i);
                }
                ("EventCorrected", Some(t)) => {
                    about.entry(*t).or_default().push(i);
                    if corrected_data(e, &graph.nodes[*t].event).is_some() {
                        corrections.entry(*t).or_default().push(i);
                    }
                }
                ("ConflictResolved", _) => {
                    let list = e.data.get("conflict").and_then(Value::as_array).into_iter().flatten();
                    for t in list.filter_map(|v| graph.by_id.get(&v.as_fixed::<16>().ok()?)) {
                        about.entry(*t).or_default().push(i);
                    }
                }
                _ => {}
            }
        }
        let mut conflicts = Vec::new();
        let mut versions: Vec<Vec<Map>> = graph.nodes.iter().map(|n| vec![n.event.data.clone()]).collect();
        for (target, list) in corrections {
            let chosen = graph.standing(&list, "");
            if chosen.len() > 1 && !retracted.contains(&target) {
                conflicts.push(conflict(&graph, "correction", id_hex(&graph.nodes[target].event.id), &chosen));
            }
            if !chosen.is_empty() {
                let original = &graph.nodes[target].event;
                versions[target] =
                    chosen.iter().filter_map(|c| corrected_data(&graph.nodes[*c].event, original)).collect();
            }
        }
        for i in &retracted {
            graph.topics.insert(*i, topics(&graph.nodes[*i].event.kind, &versions[*i]));
        }
        let mut state = Self { graph, versions, retracted, aside: BTreeSet::new(), about, conflicts };
        state.aside = state.find_aside();
        state.find_regimen_conflicts();
        state.find_slot_conflicts();
        state.find_other_conflicts();
        state.conflicts.sort();
        state
    }

    fn find_aside(&self) -> BTreeSet<usize> {
        let mut groups: Vec<(String, Vec<usize>)> = self.logged_slots().into_iter().collect();
        groups.extend(self.all("RegimenStarted").into_iter().map(|r| (self.topic(r), self.changes_of(r))));
        let appointments = self.all("AppointmentPlanned").into_iter();
        groups.extend(appointments.map(|a| (self.topic(a), self.pointing("AppointmentMoved", "appointment", a))));
        let mut out = BTreeSet::new();
        for (topic, g) in groups {
            let counts = self.graph.settle(&g, &topic).counts;
            out.extend(g.into_iter().filter(|e| !counts.contains(e)));
        }
        out
    }
    pub(crate) fn is_aside(&self, i: usize) -> bool {
        self.aside.contains(&i)
    }

    // ---- Access used by all views

    pub(crate) fn node(&self, i: usize) -> &Node {
        &self.graph.nodes[i]
    }
    /// The data that counts. During a conflict this is the first version; callers also check [`Self::is_split`].
    pub(crate) fn data(&self, i: usize) -> &Map {
        &self.versions[i][0]
    }
    pub(crate) fn versions(&self, i: usize) -> &[Map] {
        &self.versions[i]
    }
    pub(crate) fn is_split(&self, i: usize) -> bool {
        self.versions[i].len() > 1
    }
    /// Events of a type that were not retracted, in display order.
    pub(crate) fn all(&self, kind: &str) -> Vec<usize> {
        let mut out: Vec<usize> = (0..self.graph.nodes.len())
            .filter(|i| self.node(*i).event.kind == kind && !self.retracted.contains(i))
            .collect();
        out.sort_by_key(|i| self.node(*i).display_key());
        out
    }
    /// Events of a type whose `field` names `target`, in any of their versions.
    pub(crate) fn pointing(&self, kind: &str, field: &str, target: usize) -> Vec<usize> {
        let id = self.node(target).event.id;
        let names = |m: &Map| m.get(field).and_then(|v| v.as_fixed::<16>().ok()) == Some(id);
        self.all(kind).into_iter().filter(|i| self.versions(*i).iter().any(names)).collect()
    }
    /// Whether some entry ended another one. While corrections contradict each other about which one it is, none ended.
    fn is_ended(&self, target: usize, closed_by: &str, field: &str) -> bool {
        let id = self.node(target).event.id;
        let names = |m: &Map| m.get(field).and_then(|v| v.as_fixed::<16>().ok()) == Some(id);
        self.all(closed_by).into_iter().any(|i| self.versions(i).iter().all(names))
    }
    /// What the changes of a plan or appointment are about.
    pub(crate) fn topic(&self, of: usize) -> String {
        id_hex(&self.node(of).event.id)
    }
    pub(crate) fn index(&self, id: &Id) -> Option<usize> {
        self.graph.by_id.get(id).or_else(|| self.graph.by_id.get(self.graph.names.get(id)?)).copied()
    }
    pub(crate) fn conflict(&self, about: &'static str, subject: String, events: &[usize]) -> Conflict {
        conflict(&self.graph, about, subject, events)
    }

    fn record_of(&self, i: usize) -> Record {
        let node = self.node(i);
        let e = &node.event;
        Record {
            id: id_hex(&e.id),
            kind: e.kind.clone(),
            at: json::to_json(&e.at.to_value()),
            recorded: e.recorded.clone(),
            author: hex::encode(e.author),
            source: e.source.clone(),
            collection: node.collection.clone(),
            data: json::map_to_json(self.data(i)),
            corrected: self.is_split(i) || self.data(i) != &e.data,
            retracted: self.retracted.contains(&i),
            set_aside: self.aside.contains(&i),
            versions: if self.is_split(i) { self.versions(i).iter().map(json::map_to_json).collect() } else { vec![] },
            refs: e.refs.iter().flatten().map(id_hex).collect(),
        }
    }
    fn records(&self, list: impl IntoIterator<Item = usize>) -> Vec<Record> {
        list.into_iter().map(|i| self.record_of(i)).collect()
    }

    // ---- What clients ask

    pub fn event(&self, id: &Id) -> Option<&Event> {
        self.index(id).map(|i| &self.node(i).event)
    }
    pub fn record(&self, id: &Id) -> Option<Record> {
        self.index(id).map(|i| self.record_of(i))
    }
    pub fn is_retracted(&self, id: &Id) -> bool {
        self.index(id).is_some_and(|i| self.retracted.contains(&i))
    }
    /// The same for the entry at a place.
    pub fn is_retracted_at(&self, log: &Id, seq: u64) -> bool {
        self.retracted.iter().any(|i| self.node(*i).places.contains(&(*log, seq)))
    }
    pub fn places(&self, id: &Id) -> Vec<(Id, u64)> {
        self.index(id).map(|i| self.node(i).places.clone()).unwrap_or_default()
    }
    /// What a correction, retraction or resolution calls this entry. While others have the same ID, that is a name for
    /// its place: the ID could mean another one of them later, when the content of this one is gone.
    pub fn name_of(&self, id: &Id) -> Id {
        self.graph.names.iter().find(|(_, now)| *now == id).map_or(*id, |(name, _)| *name)
    }
    pub fn collection(&self, id: &Id) -> Option<&str> {
        self.index(id).map(|i| self.node(i).collection.as_str())
    }
    pub fn ids(&self) -> impl Iterator<Item = &Id> {
        self.graph.by_id.keys()
    }
    /// Current data of an event, for a form that corrects it.
    pub fn current_data(&self, id: &Id) -> Option<&Map> {
        self.index(id).map(|i| self.data(i))
    }
    /// All events of a type that count.
    pub fn list(&self, kind: &str) -> Vec<Record> {
        self.records(self.all(kind))
    }
    /// Everything that counts, except corrections and the like, oldest first.
    pub fn timeline(&self) -> Vec<Record> {
        let mut out: Vec<usize> = (0..self.graph.nodes.len())
            .filter(|i| !self.retracted.contains(i) && !hl_schema::is_meta(&self.node(*i).event.kind))
            .collect();
        out.sort_by_key(|i| self.node(*i).display_key());
        self.records(out)
    }
    /// The event as first written, then everything that changed it.
    pub fn history(&self, id: &Id) -> Vec<Record> {
        let Some(i) = self.index(id) else { return vec![] };
        let about = |i: &usize| self.about.get(i).cloned().unwrap_or_default();
        let direct = about(&i);
        // Also who decided between two corrections.
        let mut list: Vec<usize> = direct.iter().flat_map(about).chain(direct.iter().copied()).collect();
        list.sort_unstable();
        list.dedup();
        list.sort_by_key(|i| self.node(*i).display_key());
        list.insert(0, i);
        let as_written = |i: usize| Record {
            data: json::map_to_json(&self.node(i).event.data),
            versions: vec![],
            ..self.record_of(i)
        };
        list.into_iter().map(as_written).collect()
    }
    pub fn conflicts(&self) -> &[Conflict] {
        &self.conflicts
    }
    pub fn conflict_about(&self, subject: &str) -> Option<&Conflict> {
        self.conflicts.iter().find(|c| c.subject == subject)
    }
    /// Whether the author of one event had seen the other.
    pub fn knew(&self, later: &Id, earlier: &Id) -> bool {
        self.index(later).zip(self.index(earlier)).is_some_and(|(l, e)| self.graph.knows(l, e))
    }
    /// Entries that carry the ID of another event.
    pub fn reused_ids(&self) -> &[(Id, u64)] {
        &self.graph.reused
    }

    pub fn allergies(&self) -> Allergies {
        let recorded = self.all("AllergyRecorded");
        let active: Vec<usize> =
            recorded.iter().copied().filter(|a| !self.is_ended(*a, "AllergyEnded", "allergy")).collect();
        if !active.is_empty() {
            return Allergies::Active { allergies: self.records(active) };
        }
        let none = self.all("NoKnownAllergies").into_iter().rev();
        let valid = none.into_iter().find(|n| recorded.iter().all(|a| self.graph.before(*a, *n)));
        match valid {
            Some(n) => Allergies::NoneKnown { event: Box::new(self.record_of(n)) },
            None => Allergies::NotRecorded,
        }
    }

    fn still_open(&self, kind: &str, closed_by: &str, field: &str) -> Vec<Record> {
        self.records(self.all(kind).into_iter().filter(|i| !self.is_ended(*i, closed_by, field)))
    }
    pub fn active_diagnoses(&self) -> Vec<Record> {
        self.still_open("DiagnosisRecorded", "DiagnosisClosed", "diagnosis")
    }
    pub fn implants(&self) -> Vec<Record> {
        self.still_open("ImplantRecorded", "ImplantRemoved", "implant")
    }
    pub fn open_symptoms(&self) -> Vec<Record> {
        self.still_open("SymptomObserved", "SymptomResolved", "symptom")
    }
    pub fn open_recommendations(&self) -> Vec<Record> {
        self.still_open("RecommendationRecorded", "RecommendationClosed", "recommendation")
    }

    /// Each appointment with its status and the time that counts. `starts` has several values during a conflict.
    pub fn appointments(&self) -> Vec<Json> {
        let mut out = Vec::new();
        for i in self.all("AppointmentPlanned") {
            let moves = self.pointing("AppointmentMoved", "appointment", i);
            let last = self.graph.standing(&moves, &self.topic(i));
            let sources = if last.is_empty() { vec![i] } else { last };
            let mut starts: Vec<Json> = Vec::new();
            for v in sources.iter().flat_map(|s| self.versions(*s)).filter_map(|m| m.get("starts")) {
                let v = json::to_json(v);
                if !starts.contains(&v) {
                    starts.push(v);
                }
            }
            starts.sort_by_key(|s| s["instant"].as_str().map(str::to_owned));
            let done = self.is_ended(i, "AppointmentCompleted", "appointment");
            let cancelled = self.is_ended(i, "AppointmentCancelled", "appointment");
            let status = match (done, cancelled) {
                (true, true) => "completed_and_cancelled",
                (true, false) => "completed",
                (false, true) => "cancelled",
                (false, false) => "planned",
            };
            out.push(json!({ "appointment": self.record_of(i), "starts": starts, "status": status }));
        }
        out.sort_by_key(|a| a["starts"][0]["instant"].as_str().map(str::to_owned));
        out
    }

    /// Personal details: for each field the last value written.
    pub fn details(&self) -> Vec<Detail> {
        let fields = type_def("PersonDetailsUpdated").map(|t| t.fields).unwrap_or_default();
        let mut out = Vec::new();
        for f in fields {
            let mut values: Vec<Json> = Vec::new();
            for i in self.details_with(f.name) {
                for v in self.versions(i).iter().filter_map(|m| m.get(f.name)).map(json::to_json) {
                    if !values.contains(&v) {
                        values.push(v);
                    }
                }
            }
            if !values.is_empty() {
                out.push(Detail { field: f.name.into(), values });
            }
        }
        out
    }
    fn details_with(&self, field: &str) -> Vec<usize> {
        let list: Vec<usize> =
            self.all("PersonDetailsUpdated").into_iter().filter(|i| self.data(*i).contains_key(field)).collect();
        self.graph.standing(&list, field)
    }
    /// All names while two were given at the same time, so that nobody writes to the wrong person.
    pub fn name(&self) -> Option<String> {
        let details = self.details();
        let names = &details.iter().find(|d| d.field == "display_name")?.values;
        Some(names.iter().filter_map(Json::as_str).collect::<Vec<_>>().join(" / "))
    }

    fn find_other_conflicts(&mut self) {
        let mut found = Vec::new();
        for i in self.all("AppointmentPlanned") {
            let last = self.graph.standing(&self.pointing("AppointmentMoved", "appointment", i), &self.topic(i));
            if last.len() > 1 {
                found.push(self.conflict("appointment", id_hex(&self.node(i).event.id), &last));
            }
        }
        for f in type_def("PersonDetailsUpdated").map(|t| t.fields).unwrap_or_default() {
            let last = self.details_with(f.name);
            let values: Vec<_> = last.iter().map(|i| self.data(*i).get(f.name)).collect();
            if values.windows(2).any(|w| w[0] != w[1]) {
                found.push(self.conflict("details", f.name.into(), &last));
            }
        }
        self.conflicts.extend(found);
    }
}

/// What an entry can contradict others about: a slot, a plan, an appointment or a personal detail.
fn topics(kind: &str, versions: &[Map]) -> BTreeSet<String> {
    let id = |field: &str, m: &Map| Some(id_hex(&m.get(field)?.as_fixed().ok()?));
    let one = |m: &Map| -> Vec<String> {
        let topic = match kind {
            "DoseTaken" | "DoseSkipped" => m.get("slot").and_then(|s| Some(s.as_text()?.to_owned())),
            "RegimenChanged" | "RegimenStopped" => id("regimen", m),
            "AppointmentMoved" => id("appointment", m),
            "PersonDetailsUpdated" => return m.keys().cloned().collect(),
            _ => None,
        };
        topic.into_iter().collect()
    };
    versions.iter().flat_map(one).collect()
}

fn conflict(graph: &Graph, about: &'static str, subject: String, events: &[usize]) -> Conflict {
    let mut events: Vec<String> = events.iter().map(|i| id_hex(&graph.nodes[*i].event.id)).collect();
    events.sort();
    events.dedup();
    Conflict { about, subject, events }
}

/// The new data of a correction, if it fits the type of its target.
fn corrected_data(correction: &Event, target: &Event) -> Option<Map> {
    let pairs = correction.data.get("data")?.as_map()?;
    let data: Map = pairs.iter().map(|(k, v)| Some((k.as_text()?.to_owned(), v.clone()))).collect::<Option<_>>()?;
    match type_def(&target.kind) {
        Some(def) if validate_data(def, &data, Mode::Read).is_err() => None,
        _ => Some(data),
    }
}
