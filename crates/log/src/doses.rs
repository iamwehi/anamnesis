//! Regimens and the slots they plan. Nothing here suggests, adds up or judges a dose.
use crate::{Conflict, Record, State};
use hl_schema::{Id, Map, Read, Value, decimal, id_hex, json, parse_id, time};
use jiff::{Timestamp, ToSpan, civil::Date, civil::DateTime, tz::TimeZone};
use serde::Serialize;
use serde_json::Value as Json;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct Dose {
    /// As entered; compare with [`Dose::same`].
    pub amount: String,
    pub unit: String,
}

impl Dose {
    fn read(v: Option<&Value>) -> Option<Self> {
        let v = v?;
        Some(Self { amount: v.get("amount")?.as_text()?.into(), unit: v.get("unit")?.as_text()?.into() })
    }
    pub fn same(&self, other: &Self) -> bool {
        self.unit == other.unit
            && match (decimal(&self.amount), decimal(&other.amount)) {
                (Some(a), Some(b)) => a == b,
                _ => self.amount == other.amount,
            }
    }
}

/// A schedule as stored. Only the slot planner looks inside.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Schedule(pub Json);

impl Schedule {
    fn rule(&self) -> &str {
        self.0["rule"]["kind"].as_str().unwrap_or("")
    }
    pub fn is_as_needed(&self) -> bool {
        self.rule() == "as_needed"
    }
    pub fn max_per_day(&self) -> Option<&str> {
        self.0["rule"]["max_per_day"].as_str()
    }
    /// The zone its times are in: that of the plan, or of the device while travelling.
    pub fn zone(&self, device: &TimeZone) -> TimeZone {
        match self.0["follow"].as_str() {
            Some("traveller") => device.clone(),
            _ => self.0["zone"].as_str().and_then(time::zone).unwrap_or_else(|| device.clone()),
        }
    }
    fn is_on(&self, day: Date) -> bool {
        let rule = &self.0["rule"];
        match self.rule() {
            "daily" => true,
            "weekdays" => {
                rule["days"].as_array().is_some_and(|d| d.contains(&Json::from(day.weekday().to_monday_one_offset())))
            }
            "every_n_days" => {
                let anchor = rule["anchor"].as_str().and_then(time::date);
                let n = rule["n"].as_i64().filter(|n| *n > 0);
                match (anchor, n) {
                    (Some(a), Some(n)) => a.until(day).is_ok_and(|s| i64::from(s.get_days()) % n == 0),
                    _ => false,
                }
            }
            _ => false,
        }
    }
    fn times(&self) -> impl Iterator<Item = (jiff::civil::Time, Option<String>)> {
        self.0["times"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|t| Some((time::hhmm(t["at"].as_str()?)?, t["amount"].as_str().map(Into::into))))
    }
    /// The rule is from a newer version, so no slots can be planned from it.
    pub fn is_unknown(&self) -> bool {
        !matches!(self.rule(), "daily" | "weekdays" | "every_n_days" | "as_needed")
    }
}

/// The dose and schedule from one day on.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DoseVersion {
    pub event: String,
    pub from: String,
    pub dose: Dose,
    pub schedule: Schedule,
    /// Last day, included.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until: Option<String>,
    pub stopped: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl DoseVersion {
    fn is_active(&self, day: Date) -> bool {
        !self.stopped && self.until.as_deref().and_then(time::date).is_none_or(|end| day <= end)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Regimen {
    pub id: String,
    pub medicine: Option<String>,
    /// `None` is shown as "unknown".
    pub medicine_name: Option<String>,
    pub start: String,
    /// In conflict: the versions of every alternative, and none of them is "the" one.
    pub versions: Vec<DoseVersion>,
    pub conflict: Option<Conflict>,
}

impl Regimen {
    /// The version in force on a day. `None` before the start, after the end, and during a conflict.
    pub fn on(&self, day: Date) -> Option<&DoseVersion> {
        if self.conflict.is_some() {
            return None;
        }
        let begun = self.versions.iter().rfind(|v| time::date(&v.from).is_some_and(|f| f <= day))?;
        begun.is_active(day).then_some(begun)
    }
    /// Whether the regimen belongs in a list of current medicines on that day.
    pub fn is_current(&self, day: Date) -> bool {
        if self.conflict.is_some() {
            return true;
        }
        // One that starts later is current too: it is planned.
        self.on(day).is_some()
            || self.versions.iter().any(|v| time::date(&v.from).is_some_and(|f| f > day && v.is_active(f)))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SlotState {
    Upcoming,
    NotLogged,
    Taken,
    Skipped,
    LoggedTwice,
    Conflict,
}

impl SlotState {
    /// The only words clients use for a state.
    pub fn text(self) -> &'static str {
        match self {
            Self::Upcoming => "upcoming",
            Self::NotLogged => "not logged",
            Self::Taken => "taken",
            Self::Skipped => "skipped",
            Self::LoggedTwice => "logged twice",
            Self::Conflict => "conflict",
        }
    }
    pub fn is_open(self) -> bool {
        matches!(self, Self::Upcoming | Self::NotLogged)
    }
}

/// What someone logged for a slot.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SlotEntry {
    pub id: String,
    pub taken: bool,
    pub dose: Option<Dose>,
    /// Another medicine than the plan of the slot has. Never shown as the planned one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other_medicine: Option<String>,
    /// All doses while corrections contradict each other.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub versions: Vec<Dose>,
    pub at: String,
    pub local: String,
    pub author: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Slot {
    pub id: String,
    pub regimen: String,
    pub medicine: Option<String>,
    pub medicine_name: Option<String>,
    /// Planned local time in the zone of the plan. The slot ID keeps it even when clocks change.
    pub planned: String,
    /// The same moment on the clock of this device. Show this one.
    pub local: String,
    /// The real moment, after clock changes.
    pub instant: String,
    /// Several while the regimen is in conflict. Empty when the plan no longer has this slot.
    pub doses: Vec<Dose>,
    pub state: SlotState,
    pub entries: Vec<SlotEntry>,
    pub regimen_conflict: bool,
}

/// Two numbers next to each other, and no conclusion.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AsNeeded {
    pub regimen: String,
    pub medicine: Option<String>,
    pub medicine_name: Option<String>,
    pub doses: Vec<Dose>,
    pub logged_today: usize,
    pub max_per_day: Option<String>,
}

/// Of the mixes of contradicting changes, and of the doses of a slot. The plan is in conflict long before that many, and
/// nobody may make the others compute them all.
const MOST: usize = 64;

/// One consistent history of a regimen: the conflicting changes are in different timelines.
type Timeline = Vec<DoseVersion>;

fn local_text(at: Timestamp, zone: &TimeZone) -> String {
    zone.to_datetime(at).strftime("%Y-%m-%dT%H:%M").to_string()
}

impl State {
    fn date(&self, m: &Map, field: &str) -> Option<Date> {
        m.get(field)?.as_text().and_then(time::date)
    }
    pub(crate) fn changes_of(&self, regimen: usize) -> Vec<usize> {
        let mut out = self.pointing("RegimenChanged", "regimen", regimen);
        out.extend(self.pointing("RegimenStopped", "regimen", regimen));
        out
    }

    /// The changes that count, and those among them that contradict each other.
    fn settled_changes(&self, regimen: usize) -> (Vec<usize>, BTreeSet<usize>) {
        let settled = self.graph.settle(&self.changes_of(regimen), &self.topic(regimen));
        let mut split: BTreeSet<usize> = settled.reopened.clone();
        let effective = |i: usize| self.date(self.data(i), "effective");
        for (n, a) in settled.counts.iter().enumerate() {
            if self.is_split(*a) {
                split.insert(*a);
            }
            for b in &settled.counts[n + 1..] {
                // Two kept on purpose are fine, unless both begin on the same day: then nobody knows which one counts.
                let decided = settled.kept_together(*a, *b) && effective(*a) != effective(*b);
                if self.graph.concurrent(*a, *b) && !decided {
                    split.extend([*a, *b]);
                }
            }
        }
        (settled.counts, split)
    }

    pub(crate) fn find_regimen_conflicts(&mut self) {
        let mut found = Vec::new();
        for r in self.all("RegimenStarted") {
            let (_, split) = self.settled_changes(r);
            if !split.is_empty() {
                let events: Vec<usize> = split.into_iter().collect();
                found.push(self.conflict("regimen", id_hex(&self.node(r).event.id), &events));
            }
        }
        self.conflicts.extend(found);
    }

    /// One timeline, or one per alternative while there is a conflict.
    fn timelines<'a>(&'a self, regimen: usize) -> Vec<Timeline> {
        let (counts, split) = self.settled_changes(regimen);
        let fixed: Vec<usize> = counts.iter().copied().filter(|c| !split.contains(c)).collect();
        let split: Vec<usize> = split.into_iter().collect();
        let mut out: Vec<Timeline> = Vec::new();
        for base in self.versions(regimen) {
            let plain: Vec<(usize, &Map)> = fixed.iter().map(|c| (*c, self.data(*c))).collect();
            // One alternative per author: their last change with all those they knew of. Never a mix nobody wrote.
            let mut alternatives: Vec<Vec<(usize, &Map)>> = Vec::new();
            for last in self.graph.latest(&split) {
                let branch: Vec<usize> =
                    split.iter().copied().filter(|s| *s == last || self.graph.before(*s, last)).collect();
                let mixes = branch.iter().fold(1usize, |n, c| n.saturating_mul(self.versions(*c).len()));
                if mixes > MOST {
                    // Too many to show every mix. Still every version of every change is in one of them.
                    let most = branch.iter().map(|c| self.versions(*c).len()).max().unwrap_or(1);
                    alternatives.extend((0..most).map(|n| {
                        let one = |c: &usize| (*c, &self.versions(*c)[n % self.versions(*c).len()]);
                        plain.iter().copied().chain(branch.iter().map(one)).collect()
                    }));
                    continue;
                }
                let mut lists = vec![plain.clone()];
                for change in branch {
                    let longer = |l: &Vec<(usize, &'a Map)>, v: &'a Map| [&l[..], &[(change, v)]].concat();
                    let versions = self.versions(change).iter();
                    lists = versions.flat_map(|v| lists.iter().map(move |l| longer(l, v))).collect();
                }
                alternatives.extend(lists);
            }
            if alternatives.is_empty() {
                alternatives.push(plain);
            }
            for changes in alternatives {
                let t = self.fold(regimen, base, changes);
                if !out.contains(&t) {
                    out.push(t);
                }
            }
        }
        out
    }

    fn fold(&self, regimen: usize, base: &Map, changes: Vec<(usize, &Map)>) -> Timeline {
        let start = base.get("start").and_then(Value::as_text).unwrap_or_default().to_owned();
        let mut now = DoseVersion {
            event: id_hex(&self.node(regimen).event.id),
            from: start.clone(),
            dose: Dose::read(base.get("dose")).unwrap_or_else(|| Dose { amount: String::new(), unit: String::new() }),
            schedule: Schedule(base.get("schedule").map(json::to_json).unwrap_or(Json::Null)),
            until: base.get("end").and_then(Value::as_text).map(Into::into),
            stopped: false,
            reason: base.get("reason").and_then(Value::as_text).map(Into::into),
        };
        let mut out = vec![now.clone()];
        let mut stops: Vec<usize> = Vec::new();
        for (i, data) in self.in_order(changes) {
            let stop = self.node(i).event.kind == "RegimenStopped";
            if stop {
                now.stopped = true;
                stops.push(i);
            } else {
                // A change planned before the stop ends with it. Only one written after every stop starts the medicine
                // again: a planned pause does not undo a stop that somebody wrote later.
                if stops.iter().any(|s| !self.graph.before(*s, i)) {
                    continue;
                }
                stops.clear();
                now.stopped = false;
                if let Some(d) = Dose::read(data.get("dose")) {
                    now.dose = d;
                }
                if let Some(s) = data.get("schedule") {
                    now.schedule = Schedule(json::to_json(s));
                }
                if let Some(e) = data.get("end").and_then(Value::as_text) {
                    now.until = Some(e.into());
                }
            }
            now.event = id_hex(&self.node(i).event.id);
            now.reason = data.get("reason").and_then(Value::as_text).map(Into::into);
            // A change that begins before the regimen counts from its first day.
            let effective = data.get("effective").and_then(Value::as_text).unwrap_or_default();
            now.from = effective.max(start.as_str()).to_owned();
            if out.last().is_some_and(|l| l.from == now.from) {
                out.pop();
            }
            out.push(now.clone());
        }
        out
    }

    /// By effective date; on the same day, the one written with knowledge of the other comes later.
    fn in_order<'a>(&self, mut changes: Vec<(usize, &'a Map)>) -> Vec<(usize, &'a Map)> {
        changes.sort_by_key(|(i, m)| (self.date(m, "effective"), self.node(*i).display_key()));
        let mut out = Vec::new();
        while !changes.is_empty() {
            let day = self.date(changes[0].1, "effective");
            let same_day = changes.iter().take_while(|c| self.date(c.1, "effective") == day).count();
            let bucket = &changes[..same_day];
            let first = bucket.iter().position(|a| !bucket.iter().any(|b| self.graph.before(b.0, a.0))).unwrap_or(0);
            out.push(changes.remove(first));
        }
        out
    }

    fn medicine_of(&self, m: &Map) -> (Option<String>, Option<String>) {
        let id = m.get("medicine").and_then(|v| v.as_fixed::<16>().ok());
        (id.map(|i| id_hex(&i)), id.and_then(|i| self.medicine_name(&i)))
    }
    /// `None`: unknown, because the entry is missing or was retracted.
    pub fn medicine_name(&self, id: &Id) -> Option<String> {
        let i = self.index(id).filter(|_| !self.is_retracted(id))?;
        let mut names: Vec<&str> = self.versions(i).iter().filter_map(|m| m.get("name")?.as_text()).collect();
        names.dedup();
        Some(names.join(" / ").replace(char::is_control, " "))
    }

    pub fn regimens(&self) -> Vec<Regimen> {
        self.all("RegimenStarted").into_iter().map(|i| self.regimen_of(i)).collect()
    }
    pub fn regimen(&self, id: &Id) -> Option<Regimen> {
        let i = self.index(id).filter(|i| self.node(*i).event.kind == "RegimenStarted" && !self.is_retracted(id))?;
        Some(self.regimen_of(i))
    }
    fn regimen_of(&self, i: usize) -> Regimen {
        let id = id_hex(&self.node(i).event.id);
        let (medicine, medicine_name) = self.medicine_of(self.data(i));
        let mut versions: Vec<DoseVersion> = Vec::new();
        for v in self.timelines(i).into_iter().flatten() {
            if !versions.contains(&v) {
                versions.push(v);
            }
        }
        versions.sort_by(|a, b| a.from.cmp(&b.from));
        let start = self.data(i).get("start").and_then(Value::as_text).unwrap_or_default().to_owned();
        Regimen { medicine, medicine_name, start, versions, conflict: self.conflict_about(&id).cloned(), id }
    }

    /// All slots of one day on this device's clock, with what was logged for them.
    pub fn slots(&self, day: Date, zone: &TimeZone, now: Timestamp) -> Vec<Slot> {
        // By ID and moment: contradicting plans can give one slot two moments, and both are shown.
        let mut out: BTreeMap<(String, String), Slot> = BTreeMap::new();
        for r in self.all("RegimenStarted") {
            let regimen = self.node(r).event.id;
            let conflict = self.conflict_about(&id_hex(&regimen)).is_some();
            let (medicine, medicine_name) = self.medicine_of(self.data(r));
            for (planned, at, dose) in self.planned(r, day, zone) {
                let key = (time::slot_id(&regimen, planned), time::utc_text(at));
                let slot = out.entry(key).or_insert_with_key(|(id, _)| Slot {
                    id: id.clone(),
                    regimen: id_hex(&regimen),
                    medicine: medicine.clone(),
                    medicine_name: medicine_name.clone(),
                    planned: planned.strftime("%Y-%m-%dT%H:%M").to_string(),
                    local: local_text(at, zone),
                    instant: time::utc_text(at),
                    doses: vec![],
                    state: SlotState::Upcoming,
                    entries: vec![],
                    regimen_conflict: conflict,
                });
                if slot.doses.len() < MOST && !slot.doses.iter().any(|d| d.same(&dose)) {
                    slot.doses.push(dose);
                }
            }
        }
        // What was logged stays visible even if the plan was changed later.
        let logged = self.logged_slots();
        let mut timelines: BTreeMap<usize, Vec<Timeline>> = BTreeMap::new();
        for id in logged.keys() {
            let Some((regimen, planned)) = time::slot(id) else { continue };
            // Zones are up to 26 hours apart.
            let near = day.until(planned.date()).is_ok_and(|s| s.get_days().abs() <= 2);
            if !near || out.keys().any(|(known, _)| known == id) {
                continue;
            }
            let index = self.index(&regimen);
            let plan = index.map(|i| self.data(i));
            // In the zone that the plan had on that day, so that no other day shows it, too.
            let zone_of_plan = index.filter(|i| self.node(*i).event.kind == "RegimenStarted").and_then(|i| {
                let all = timelines.entry(i).or_insert_with(|| self.timelines(i));
                let on = |t: &Timeline| {
                    let v = t.iter().rfind(|v| time::date(&v.from).is_some_and(|f| f <= planned.date()));
                    v.or(t.first()).cloned()
                };
                let has = |v: &DoseVersion| {
                    let (d, at) = (planned.date(), planned.time());
                    v.is_active(d) && v.schedule.is_on(d) && v.schedule.times().any(|(t, _)| t == at)
                };
                let versions: Vec<DoseVersion> = all.iter().filter_map(on).collect();
                versions.iter().find(|v| has(v)).or(versions.first()).map(|v| v.schedule.zone(zone))
            });
            let zone_of_plan = zone_of_plan.unwrap_or_else(|| zone.clone());
            let Ok(at) = zone_of_plan.to_timestamp(planned) else { continue };
            if zone.to_datetime(at).date() != day {
                continue;
            }
            let (medicine, medicine_name) = plan.map_or((None, None), |m| self.medicine_of(m));
            let slot = Slot {
                regimen: id_hex(&regimen),
                medicine,
                medicine_name,
                planned: planned.strftime("%Y-%m-%dT%H:%M").to_string(),
                local: local_text(at, zone),
                instant: time::utc_text(at),
                doses: vec![],
                state: SlotState::Upcoming,
                entries: vec![],
                regimen_conflict: false,
                id: id.clone(),
            };
            out.insert((id.clone(), slot.instant.clone()), slot);
        }
        let mut out: Vec<Slot> = out.into_values().collect();
        for slot in &mut out {
            let group = logged.get(&slot.id).map_or(&[][..], Vec::as_slice);
            let in_future = time::utc(&slot.instant).is_some_and(|t| t > now);
            (slot.state, slot.entries) = self.state_of_group(&slot.id, group, in_future);
        }
        // Not in the plan any more, and nothing that was logged for it counts.
        out.retain(|s| !s.doses.is_empty() || !s.entries.is_empty());
        out.sort_by(|a, b| (&a.instant, &a.medicine_name, &a.id).cmp(&(&b.instant, &b.medicine_name, &b.id)));
        out
    }

    /// Planned local time, real moment and dose of the slots that fall on `day` for this device.
    fn planned(&self, regimen: usize, day: Date, zone: &TimeZone) -> Vec<(DateTime, Timestamp, Dose)> {
        let mut out = Vec::new();
        for timeline in self.timelines(regimen) {
            // The plan may be in another zone. Zones are up to 26 hours apart, so its date can be two off.
            for d in (-2..=2).filter_map(|n| day.checked_add(n.days()).ok()) {
                let in_force = timeline.iter().rfind(|v| time::date(&v.from).is_some_and(|f| f <= d));
                let Some(v) = in_force.filter(|v| v.is_active(d) && v.schedule.is_on(d)) else { continue };
                let plan_zone = v.schedule.zone(zone);
                for (t, amount) in v.schedule.times() {
                    let planned = d.to_datetime(t);
                    let Ok(at) = plan_zone.to_timestamp(planned) else { continue };
                    if zone.to_datetime(at).date() == day {
                        let dose = Dose { amount: amount.unwrap_or_else(|| v.dose.amount.clone()), ..v.dose.clone() };
                        out.push((planned, at, dose));
                    }
                }
            }
        }
        out
    }

    /// Doses and skips by slot. An entry with several versions is listed under each of its slots.
    pub(crate) fn logged_slots(&self) -> BTreeMap<String, Vec<usize>> {
        let mut out: BTreeMap<String, Vec<usize>> = BTreeMap::new();
        for i in self.all("DoseTaken").into_iter().chain(self.all("DoseSkipped")) {
            let slots: BTreeSet<&str> = self.versions(i).iter().filter_map(|m| m.get("slot")?.as_text()).collect();
            for s in slots {
                out.entry(s.to_owned()).or_default().push(i);
            }
        }
        out
    }

    /// What was logged for a slot and counts.
    pub fn slot_entries(&self, slot: &str) -> Vec<SlotEntry> {
        let group = self.logged_slots().remove(slot).unwrap_or_default();
        self.state_of_group(slot, &group, false).1
    }

    fn state_of_group(&self, slot: &str, group: &[usize], in_future: bool) -> (SlotState, Vec<SlotEntry>) {
        let settled = self.graph.settle(group, slot);
        let mut entries: Vec<usize> = settled.counts.clone();
        entries.sort_by_key(|i| self.node(*i).display_key());
        let taken = entries.iter().filter(|i| self.is_taken(**i)).count();
        let skipped = entries.len() - taken;
        let state = if entries.iter().any(|i| self.is_split(*i)) || (taken > 0 && skipped > 0) {
            SlotState::Conflict
        } else {
            match (taken, skipped) {
                (0, 0) if in_future => SlotState::Upcoming,
                (0, 0) => SlotState::NotLogged,
                (1, 0) => SlotState::Taken,
                (0, _) => SlotState::Skipped,
                _ => SlotState::LoggedTwice,
            }
        };
        (state, entries.into_iter().map(|i| self.slot_entry(i)).collect())
    }

    fn is_taken(&self, i: usize) -> bool {
        self.node(i).event.kind == "DoseTaken"
    }
    fn slot_entry(&self, i: usize) -> SlotEntry {
        let e = &self.node(i).event;
        let taken = self.is_taken(i);
        let dose = |m: &Map| {
            let text = |f: &str| m.get(f).and_then(Value::as_text).map(str::to_owned);
            text("amount").zip(text("unit")).map(|(amount, unit)| Dose { amount, unit })
        };
        let slot = self.data(i).get("slot").and_then(Value::as_text).and_then(time::slot);
        let planned = slot.and_then(|(r, _)| self.index(&r)).and_then(|r| self.medicine_of(self.data(r)).0);
        let (medicine, name) = self.medicine_of(self.data(i));
        let differs = taken && planned.is_some() && planned != medicine;
        SlotEntry {
            id: id_hex(&e.id),
            taken,
            dose: if taken { dose(self.data(i)) } else { None },
            other_medicine: differs.then(|| name.unwrap_or_else(|| "unknown medicine".into())),
            versions: if self.is_split(i) { self.versions(i).iter().filter_map(dose).collect() } else { vec![] },
            at: e.at.instant.clone(),
            local: e.at.local.clone(),
            author: hex::encode(e.author),
        }
    }

    pub(crate) fn find_slot_conflicts(&mut self) {
        let mut found = Vec::new();
        for (slot, group) in self.logged_slots() {
            let (state, entries) = self.state_of_group(&slot, &group, false);
            if state == SlotState::Conflict {
                let ids: Vec<usize> =
                    entries.iter().filter_map(|e| parse_id(&e.id)).filter_map(|id| self.index(&id)).collect();
                // One entry with two corrections is already listed as a correction conflict.
                if ids.len() > 1 {
                    found.push(self.conflict("slot", slot, &ids));
                }
            }
        }
        self.conflicts.extend(found);
    }

    /// As-needed medicines with what was logged on that day.
    pub fn as_needed(&self, day: Date, zone: &TimeZone) -> Vec<AsNeeded> {
        let mut out = Vec::new();
        for i in self.all("RegimenStarted") {
            let (medicine, medicine_name) = self.medicine_of(self.data(i));
            let mut doses: Vec<Dose> = Vec::new();
            let mut max: Vec<&str> = Vec::new();
            let timelines = self.timelines(i);
            for t in &timelines {
                let v = t.iter().rfind(|v| time::date(&v.from).is_some_and(|f| f <= day));
                if let Some(v) = v.filter(|v| v.is_active(day) && v.schedule.is_as_needed()) {
                    if !doses.contains(&v.dose) {
                        doses.push(v.dose.clone());
                    }
                    max.extend(v.schedule.max_per_day().filter(|m| !max.contains(m)));
                }
            }
            if !doses.is_empty() {
                let logged_today = medicine.as_ref().map_or(0, |m| self.taken_on(m, day, zone).len());
                out.push(AsNeeded {
                    regimen: id_hex(&self.node(i).event.id),
                    medicine,
                    medicine_name,
                    doses,
                    logged_today,
                    max_per_day: (!max.is_empty()).then(|| max.join(" / ")),
                });
            }
        }
        out
    }

    /// Doses of a medicine logged on a day, with or without a slot.
    pub fn taken_on(&self, medicine: &str, day: Date, zone: &TimeZone) -> Vec<SlotEntry> {
        let id = parse_id(medicine).map(|i| i.to_vec());
        self.all("DoseTaken")
            .into_iter()
            .filter(|i| !self.is_aside(*i))
            .filter(|i| self.data(*i).get("medicine").and_then(Value::as_bytes) == id.as_ref())
            .filter(|i| time::utc(&self.node(*i).event.at.instant).is_some_and(|t| zone.to_datetime(t).date() == day))
            .map(|i| self.slot_entry(i))
            .collect()
    }

    pub fn medicines(&self) -> Vec<Record> {
        self.list("MedicineDefined")
    }

    /// Everything a person could see, in one value. Two devices with the same events must get the same.
    pub fn snapshot(&self, day: Date, zone: &TimeZone, now: Timestamp) -> Json {
        let days: Vec<Date> = (-1..=1).filter_map(|n| day.checked_add(n.days()).ok()).collect();
        serde_json::json!({
            "timeline": self.timeline(),
            "conflicts": self.conflicts(),
            "regimens": self.regimens(),
            "slots": days.iter().map(|d| self.slots(*d, zone, now)).collect::<Vec<_>>(),
            "as_needed": self.as_needed(day, zone),
            "allergies": self.allergies(),
            "diagnoses": self.active_diagnoses(),
            "implants": self.implants(),
            "symptoms": self.open_symptoms(),
            "recommendations": self.open_recommendations(),
            "appointments": self.appointments(),
            "details": self.details(),
            "history": self.ids().map(|id| self.history(id)).collect::<Vec<_>>(),
            "reused": self.reused_ids().iter().map(|(l, s)| format!("{}:{s}", id_hex(l))).collect::<Vec<_>>(),
        })
    }
}
