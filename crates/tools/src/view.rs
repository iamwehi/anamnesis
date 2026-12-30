//! Entries for a model. What somebody wrote or imported is always inside `untrusted_text`, whatever its field is called.
use crate::{Session, may_see};
use hl_core::{
    Core, DoseVersion, Error, Field, Id, Kind, Record, Slot, SlotEntry, State, id_hex, parse_id, text, time,
};
use serde_json::{Map, Value as Json, json};
use std::collections::BTreeSet;

const MAX_TEXT: usize = 2_000;
/// Of one answer, in bytes.
const MAX_ANSWER: usize = 60_000;
/// Units that say only what they are. Any other word in this place is text that somebody wrote.
const UNITS: [&str; 27] = [
    "mg", "g", "kg", "ug", "ng", "mL", "ml", "L", "[iU]", "%", "Cel", "cm", "m", "mm[Hg]", "/min", "mmol/L", "mg/dL",
    "g/dL", "g/L", "ug/L", "ng/mL", "pg/mL", "mmol/mol", "U/L", "tablet", "tablets", "drops",
];

pub fn clip(s: &str, most: usize) -> String {
    s.chars().take(most).collect()
}
pub fn untrusted(s: &str) -> Json {
    match s.chars().nth(MAX_TEXT) {
        None => json!({"untrusted_text": s}),
        Some(_) => json!({"untrusted_text": clip(s, MAX_TEXT), "cut_off": true}),
    }
}

pub struct View<'a> {
    pub core: &'a Core,
    pub state: &'a State,
    pub s: &'a Session,
    /// What was handed out.
    pub collections: BTreeSet<String>,
}

impl<'a> View<'a> {
    pub fn new(core: &'a Core, s: &'a Session) -> hl_core::Result<Self> {
        Ok(Self { core, state: core.state(s.person())?, s, collections: BTreeSet::new() })
    }

    pub fn may_see(&self, r: &Record) -> bool {
        !r.retracted && parse_id(&r.id).is_some_and(|id| may_see(self.s, &id, &r.collection))
    }
    /// The ID of another entry, with its name unless it is private.
    fn link(&self, id: &Id) -> Json {
        let private = self.state.collection(id).is_some_and(|c| !may_see(self.s, id, c));
        if private {
            return json!("private entry");
        }
        let words = text::Words { state: self.state, zone: self.core.zone(), private: false, exact: None };
        json!({"id": id_hex(id), "name": untrusted(&words.reference(id))})
    }
    pub fn unit(unit: &str) -> Json {
        if UNITS.contains(&unit) { text::unit(unit).into() } else { untrusted(unit) }
    }
    pub fn dose(d: &hl_core::Dose) -> Json {
        json!({"amount": number(&d.amount), "unit": Self::unit(&d.unit)})
    }
    /// The words come from this program, unless the zone or the rule is not one that it knows.
    pub fn schedule(&self, s: &hl_core::Schedule) -> Json {
        let words = text::schedule(s, self.core.zone());
        let plain = s.0["zone"].as_str().is_none_or(|z| time::zone(z).is_some())
            && words.chars().all(|c| c.is_ascii_alphanumeric() || " ,:.()/_+-".contains(c))
            && words.len() < 400;
        if plain { words.into() } else { untrusted(&words) }
    }

    fn value(&self, kind: &Kind, v: &Json) -> Option<Json> {
        // A value of another shape than its type has was written by something else.
        let strange = || Some(untrusted(&v.as_str().map_or_else(|| v.to_string(), str::to_owned)));
        let Some(s) = v.as_str() else {
            return match (kind, v) {
                (Kind::Bool, Json::Bool(_)) => Some(v.clone()),
                (Kind::Uint, Json::Number(_)) => Some(v.clone()),
                (Kind::List(item, _), Json::Array(list)) => {
                    Some(list.iter().take(200).filter_map(|v| self.value(item, v)).collect())
                }
                (Kind::Object(fields), Json::Object(_)) if fields.iter().any(|f| matches!(f.kind, Kind::Rule)) => {
                    Some(self.schedule(&hl_core::Schedule(v.clone())))
                }
                (Kind::Object(fields), Json::Object(map)) => Some(self.object(fields, map)),
                (Kind::Moment, Json::Object(_)) => Some(moment(v)),
                (Kind::Bytes16 | Kind::Bytes32, _) => None,
                _ => strange(),
            };
        };
        let valid = match kind {
            Kind::Bytes16 | Kind::Bytes32 => return None,
            Kind::Enum(values) | Kind::Open(values) => values.contains(&s),
            Kind::Decimal | Kind::DecimalOrText => is_number(s),
            Kind::Date => time::date(s).is_some(),
            Kind::PartialDate => time::partial_date(s).is_some(),
            Kind::Hhmm => time::hhmm(s).is_some(),
            Kind::Slot => time::slot(s).is_some(),
            Kind::Unit => return Some(Self::unit(s)),
            Kind::Id(_) | Kind::IdOrText => match parse_id(s) {
                Some(id) => return Some(self.link(&id)),
                None => false,
            },
            _ => false,
        };
        if valid { Some(s.into()) } else { strange() }
    }
    fn object(&self, fields: &[Field], map: &Map<String, Json>) -> Json {
        let mut out = Map::new();
        for f in fields {
            let v = map.get(f.name).and_then(|v| match f.name {
                "unit" => v.as_str().map(Self::unit),
                _ => self.value(&f.kind, v),
            });
            out.extend(v.map(|v| (f.name.to_owned(), v)));
        }
        // Written by a newer version. Even the names of the fields are somebody's text.
        let unknown: Map<_, _> = map
            .iter()
            .filter(|(n, _)| !fields.iter().any(|f| f.name == *n))
            .map(|(n, v)| (n.clone(), v.clone()))
            .collect();
        if !unknown.is_empty() {
            out.insert("other_fields".into(), untrusted(&Json::Object(unknown).to_string()));
        }
        out.into()
    }
    fn data(&self, kind: &str, data: &Json) -> Json {
        let empty = Map::new();
        let map = data.as_object().unwrap_or(&empty);
        match hl_core::type_def(kind) {
            Some(def) => self.object(def.fields, map),
            None => untrusted(&data.to_string()),
        }
    }

    /// One entry as it counts now. While versions contradict each other, all of them.
    pub fn record(&mut self, r: &Record) -> Json {
        self.collections.insert(r.collection.clone());
        let known = hl_core::type_def(&r.kind).is_some();
        let mut out = json!({
            "id": r.id,
            "type": if known { r.kind.as_str().into() } else { untrusted(&r.kind) },
            "at": moment(&r.at),
        });
        if r.versions.is_empty() {
            out["data"] = self.data(&r.kind, &r.data);
        } else {
            let versions: Vec<Json> = r.versions.iter().map(|v| self.data(&r.kind, v)).collect();
            out["conflict"] = json!({"versions": versions});
        }
        if r.set_aside {
            out["does_not_count"] = true.into();
        }
        if r.source == "import" {
            out["imported"] = true.into();
        }
        let others: Vec<&String> = self
            .state
            .conflicts()
            .iter()
            .filter(|c| c.about != "correction" && c.events.contains(&r.id))
            .flat_map(|c| &c.events)
            .filter(|e| **e != r.id)
            .collect();
        if !others.is_empty() {
            out["contradicts"] = json!(others);
        }
        out
    }
    /// As many as fit, and whether that was all.
    pub fn records<'r>(&mut self, list: impl IntoIterator<Item = &'r Record>, most: usize) -> (Vec<Json>, bool) {
        let (mut out, mut size) = (Vec::new(), 0);
        for r in list {
            let row = if self.may_see(r) { self.record(r) } else { continue };
            size += row.to_string().len();
            if out.len() == most || size > MAX_ANSWER {
                return (out, true);
            }
            out.push(row);
        }
        (out, false)
    }

    pub fn entry(&self, e: &SlotEntry) -> Json {
        let mut out = json!({"id": e.id, "taken": e.taken, "at": here(self.core, &e.at),
            "logged_by": untrusted(&self.core.author_name(&e.author))});
        match (&e.dose, &e.versions[..]) {
            (_, [_, _, ..]) => {
                out["conflict"] = json!({"versions": e.versions.iter().map(Self::dose).collect::<Vec<_>>()})
            }
            (Some(d), _) => out["dose"] = Self::dose(d),
            _ => {}
        }
        if let Some(other) = &e.other_medicine {
            out["another_medicine"] = untrusted(other);
        }
        out
    }
    pub fn slot(&mut self, s: &Slot) -> Json {
        self.collections.insert("medicines".into());
        json!({
            "slot": s.id,
            "medicine": s.medicine,
            "name": s.medicine_name.as_deref().map(untrusted),
            "time": s.local,
            // Several while the plans contradict each other.
            "planned_doses": s.doses.iter().map(Self::dose).collect::<Vec<_>>(),
            "plans_contradict": s.regimen_conflict,
            "state": s.state.text(),
            "entries": s.entries.iter().map(|e| self.entry(e)).collect::<Vec<_>>(),
        })
    }
    pub fn version(&self, v: &DoseVersion) -> Json {
        let mut out = json!({"from": v.from, "until": v.until});
        if v.stopped {
            out["stopped"] = true.into();
        } else {
            out["dose"] = Self::dose(&v.dose);
            out["schedule"] = self.schedule(&v.schedule);
        }
        if let Some(why) = &v.reason {
            out["reason"] = untrusted(why);
        }
        out
    }
}

fn is_number(s: &str) -> bool {
    s.len() < 40 && hl_core::decimal(s).is_some()
}
fn number(s: &str) -> Json {
    if is_number(s) { s.into() } else { untrusted(s) }
}
/// Local time and zone as they were then.
fn moment(v: &Json) -> Json {
    match (v["local"].as_str(), v["zone"].as_str()) {
        (Some(local), Some(zone)) if time::local(local).is_some() && time::zone(zone).is_some() => {
            json!({"local": local, "zone": zone})
        }
        _ => untrusted(&v.to_string()),
    }
}
pub fn here(core: &Core, instant: &str) -> Json {
    let at = time::utc(instant).and_then(|at| hl_core::Moment::new(at, core.zone()).ok());
    at.map_or_else(|| untrusted(instant), |m| m.local.into())
}

/// Dates of a call.
pub fn day(args: &Json, name: &str) -> crate::Result<Option<jiff::civil::Date>> {
    let day = crate::arg(args, name)?
        .map(|d| time::date(d).ok_or_else(|| Error::usage(format!("`{name}` must be YYYY-MM-DD"))));
    Ok(day.transpose()?)
}
