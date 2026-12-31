use crate::{Refusal, Result, Session, arg, flag, hex_id, is_recordable, may_see, medicine, view::View};
use hl_core::{
    Core, Dose, Draft, Error, Id, Kind, Moment, Record, Slot, Take, id_hex, parse_dose, parse_id, text, time,
};
use serde_json::{Value as Json, json};

/// One entry that waits for the user. Nothing of it is in the record.
#[derive(Clone)]
pub struct Proposal {
    pub id: String,
    pub person: String,
    pub kind: String,
    /// As in `hl add TYPE --json -`, with whole moments.
    pub data: Json,
    /// When it happened: what was said, or the moment of the proposal, because the yes can come hours later. `None`
    /// (the moment of saving) for plans, which have a time of their own.
    pub at: Option<Moment>,
    pub refs: Vec<String>,
    /// Entries of the dose that the card shows. If there is another one by the time of saving, nothing is saved.
    pub known: Vec<String>,
    /// What the user has to know before they say yes.
    pub notes: Vec<String>,
    /// Entries of one visit. Those saved later refer to the first.
    pub group: Option<String>,
}

const NOT_AFTER: i64 = 60;

fn new_id() -> Result<String> {
    use hl_core::Random;
    let mut id = [0; 16];
    hl_core::SystemRandom.fill(&mut id).map_err(|_| Refusal::new("the system gave no random numbers"))?;
    Ok(hex::encode(id))
}

/// When it happened. Nothing can have happened in the future.
fn happened(core: &Core, args: &Json) -> Result<Option<Moment>> {
    let Some(local) = arg(args, "time")? else {
        return Ok(Some(Moment::new(core.now(), core.zone()).map_err(Error::from)?));
    };
    let at = core.moment_of(local).map_err(|_| Refusal::new("`time` must be YYYY-MM-DDTHH:MM"))?;
    match at.timestamp() {
        Some(t) if t.as_second() > core.now().as_second() + NOT_AFTER => {
            Err(Refusal::new("this time is in the future; only what has happened can be logged"))
        }
        _ => Ok(Some(at)),
    }
}

pub fn call(core: &mut Core, s: &Session, name: &str, args: &Json) -> Result<Vec<Proposal>> {
    match name {
        "log_dose" => Ok(vec![dose(core, s, args)?]),
        "log_symptom" => {
            let data = take(args, &["name", "severity", "scale_max", "onset", "body_site", "suspected", "note"]);
            let at = happened(core, args)?;
            Ok(vec![entry(core, s, "SymptomObserved", data, at, None)?])
        }
        "plan_appointment" => {
            let data = take(args, &["starts", "clinician", "purpose", "questions"]);
            Ok(vec![entry(core, s, "AppointmentPlanned", data, None, None)?])
        }
        "log_visit" => visit(core, s, args),
        _ => {
            let kind = arg(args, "type")?.unwrap_or_default();
            if matches!(kind, "DoseTaken" | "DoseSkipped") {
                return Err(Refusal::new("use log_dose for this"));
            }
            let at = happened(core, args)?;
            Ok(vec![entry(core, s, kind, args["data"].clone(), at, None)?])
        }
    }
}

/// A document is often older than the day it is read on. Without a time, the entry would quietly say "now".
pub fn note_missing_time(args: &Json, new: &mut [Proposal]) {
    if args["time"].as_str().is_some_and(|t| !t.trim().is_empty()) {
        return;
    }
    for p in new.iter_mut().filter(|p| p.at.is_some()) {
        let dated = |f: &hl_core::Field| {
            matches!(f.kind, Kind::Date | Kind::PartialDate | Kind::Moment) && !p.data[f.name].is_null()
        };
        if !hl_core::type_def(&p.kind).is_some_and(|t| t.fields.iter().any(dated)) {
            p.notes.push("No date was read for this entry, so it would be saved with the time of now.".into());
        }
    }
}

fn take(args: &Json, names: &[&str]) -> Json {
    names.iter().filter(|n| !args[**n].is_null()).map(|n| ((*n).to_owned(), args[*n].clone())).collect()
}
/// Models fill what they do not know with null or an empty text. Both mean that it is missing.
fn prune(v: &mut Json) {
    let empty = |v: &Json| v.is_null() || v.as_str().is_some_and(|s| s.trim().is_empty()) || *v == json!({});
    match v {
        Json::Object(map) => {
            map.values_mut().for_each(prune);
            // A test without a unit says so with an empty one.
            map.retain(|name, v| name == "unit" && v.is_string() || !empty(v));
        }
        Json::Array(list) => {
            list.iter_mut().for_each(prune);
            list.retain(|v| !empty(v));
        }
        _ => {}
    }
}

fn entry(
    core: &mut Core,
    s: &Session,
    kind: &str,
    mut data: Json,
    at: Option<Moment>,
    group: Option<&str>,
) -> Result<Proposal> {
    if !is_recordable(kind) {
        return Err(Refusal::new("this type cannot be proposed"));
    }
    if !data.is_object() {
        return Err(Refusal::new("`data` must be an object"));
    }
    prune(&mut data);
    if has(&data, "code") {
        return Err(Refusal::new("leave out `code`; use the words of the user"));
    }
    if let Some(number) = unclear(&data) {
        return Err(Refusal::new(format!("{number} can mean two numbers; ask the user which one")));
    }
    make(core, s, new_id()?, kind, data, at, vec![], group.map(str::to_owned))
}
fn has(v: &Json, name: &str) -> bool {
    match v {
        Json::Object(map) => map.iter().any(|(n, v)| n == name || has(v, name)),
        Json::Array(list) => list.iter().any(|v| has(v, name)),
        _ => false,
    }
}
/// `1,000` is not a valid decimal. `1.000` is one, and nobody can tell whether a thousand was meant.
fn unclear(v: &Json) -> Option<String> {
    match v {
        Json::Object(map) => map.iter().find_map(|(name, v)| match v {
            Json::String(s) if matches!(name.as_str(), "amount" | "value" | "left") && hl_core::is_unclear(s) => {
                Some(s.clone())
            }
            _ => unclear(v),
        }),
        Json::Array(list) => list.iter().find_map(unclear),
        _ => None,
    }
}

/// Checks everything that saving will check, and works out what the card must say. Also after every change of a card.
#[allow(clippy::too_many_arguments)]
pub(crate) fn make(
    core: &mut Core,
    s: &Session,
    id: String,
    kind: &str,
    mut data: Json,
    at: Option<Moment>,
    refs: Vec<String>,
    group: Option<String>,
) -> Result<Proposal> {
    core.complete_form(kind, &mut data)?;
    let draft = Draft::from_json(kind, &data, s.source)?;
    let def = hl_core::type_def(kind).ok_or(Refusal::new("this type cannot be proposed"))?;
    let state = core.state(s.person())?;
    for (target, _) in hl_core::references(def, &draft.data) {
        if state.collection(&target).is_some_and(|c| !may_see(s, &target, c)) || state.is_retracted(&target) {
            return Err(Refusal::new("there is no such entry"));
        }
    }
    core.check(s.person(), draft.at(at.clone()))?;
    let mut p = Proposal {
        id,
        person: hex_id(s.person()),
        kind: kind.into(),
        data,
        at,
        refs,
        known: vec![],
        notes: vec![],
        group,
    };
    match kind {
        "DoseTaken" | "DoseSkipped" => about_dose(core, s, &mut p)?,
        "AppointmentPlanned" | "AppointmentMoved" => {
            let starts = p.data["starts"]["instant"].as_str().and_then(time::utc);
            if starts.is_some_and(|t| t < core.now()) {
                p.notes.push("This time has passed already.".into());
            }
        }
        "NoKnownAllergies" => {
            if let hl_core::Allergies::Active { .. } = core.state(s.person())?.allergies() {
                p.notes.push("Allergies are recorded. They stay until each of them is ended.".into());
            }
        }
        _ => {}
    }
    Ok(p)
}

/// What is logged already, and the plan. Two numbers next to each other, and no conclusion.
fn about_dose(core: &Core, s: &Session, p: &mut Proposal) -> Result<()> {
    let at = p.at.as_ref().and_then(Moment::timestamp).unwrap_or_else(|| core.now());
    let of = |d: &Json| Some(Dose { amount: d["amount"].as_str()?.into(), unit: d["unit"].as_str()?.into() });
    if let Some(slot) = p.data["slot"].as_str() {
        let slot = core.slot(s.person(), slot)?.ok_or(Refusal::new("this dose is not planned"))?;
        for e in &slot.entries {
            p.known.push(e.id.clone());
            let what = match (e.taken, &e.dose) {
                (true, Some(d)) => format!("taken, {}", text::dose(d)),
                (true, None) => "taken".into(),
                _ => "skipped".into(),
            };
            let time = e.local.get(..16).unwrap_or(&e.local).replace('T', " ");
            p.notes.push(format!("Logged already: {what}, {time}, by {}.", text::clean(&core.author_name(&e.author))));
        }
        if let Some(d) = of(&p.data).filter(|d| !slot.doses.iter().any(|x| x.same(d))) {
            let planned: Vec<String> = slot.doses.iter().map(text::dose).collect();
            if !planned.is_empty() {
                p.notes.push(format!("The plan says {}, not {}.", planned.join(" or "), text::dose(&d)));
            }
        }
        if slot.regimen_conflict {
            p.notes.push("The plans contradict each other.".into());
        }
        return Ok(());
    }
    let medicine = p.data["medicine"].as_str().unwrap_or_default().to_owned();
    let (day, zone) = (core.time_zone().to_datetime(at).date(), core.time_zone());
    let state = core.state(s.person())?;
    let same_day = state.taken_on(&medicine, day, &zone);
    p.known = same_day.iter().map(|e| e.id.clone()).collect();
    let most = state.as_needed(day, &zone).into_iter().find(|a| a.medicine.as_ref() == Some(&medicine));
    let mut note = format!("Logged on this day already: {}.", same_day.len());
    if let Some(most) = most.and_then(|a| a.max_per_day) {
        note += &format!(" Prescribed at most: {} a day.", text::clean(&most));
    }
    p.notes.push(note);
    if core.is_scheduled(s.person(), &parse_id(&medicine).unwrap_or_default(), day)? {
        p.notes.push("This is an extra dose, beside the plan.".into());
    }
    Ok(())
}

fn dose(core: &mut Core, s: &Session, args: &Json) -> Result<Proposal> {
    let medicine = medicine(core, s, args)?;
    let at = happened(core, args)?;
    let when = at.as_ref().and_then(Moment::timestamp).unwrap_or_else(|| core.now());
    let slot = arg(args, "slot")?;
    let near = core.slots_near(s.person(), &medicine, when)?;
    let extra = flag(args, "extra_dose")?;
    let skipped = flag(args, "skipped")?;
    let open = |why: &str| {
        let mut v = match View::new(core, s) {
            Ok(v) => v,
            Err(e) => return Refusal::from(e),
        };
        let open: Vec<Json> = near.iter().filter(|x| x.state.is_open()).map(|x| v.slot(x)).collect();
        Refusal(json!({"error": why, "open_slots": open}))
    };
    match slot {
        Some(id) => {
            let found: Option<Slot> = core.slot(s.person(), id).ok().flatten();
            if found.is_none_or(|x| x.medicine != Some(id_hex(&medicine))) {
                return Err(open("this medicine has no such planned dose"));
            }
            if extra {
                return Err(Refusal::new("it is either a planned dose or an extra one"));
            }
        }
        None if skipped => return Err(open("say which planned dose was skipped; ask the user if it is not clear")),
        None if !extra && !near.is_empty() => {
            return Err(open(
                "this medicine has planned doses; say which one it was, or that it was an extra dose. Ask the user if \
                 it is not clear",
            ));
        }
        None => {}
    }
    let note = arg(args, "note")?;
    if skipped {
        if !args["amount"].is_null() {
            return Err(Refusal::new("a skipped dose has no amount"));
        }
        let mut data = json!({"slot": slot});
        data["reason"] = note.into();
        prune(&mut data);
        return make(core, s, new_id()?, "DoseSkipped", data, at, vec![], None);
    }
    let amount = match &args["amount"] {
        Json::Number(n) => Some(n.to_string()),
        _ => arg(args, "amount")?.map(str::to_owned),
    };
    let dose = match (amount, arg(args, "unit")?) {
        (Some(amount), Some(unit)) => parse_dose(&format!("{amount} {unit}"))
            .map_err(|e| Refusal::new(format!("{e}; ask the user how much it was")))?,
        (None, None) => {
            let slot = slot.map(str::to_owned);
            let take = Take { medicine, dose: None, slot, at: at.clone(), note: None, known: vec![] };
            core.planned_dose(s.person(), &take).map_err(|e| match e {
                Error::Conflict(_) => Refusal::new("the plans contradict each other; ask the user how much it was"),
                _ => Refusal::new("no single planned dose is known; ask the user how much it was"),
            })?
        }
        _ => return Err(Refusal::new("the amount and its unit belong together; ask the user what is missing")),
    };
    let mut data =
        json!({"medicine": id_hex(&medicine), "amount": dose.amount, "unit": dose.unit, "slot": slot, "note": note});
    prune(&mut data);
    make(core, s, new_id()?, "DoseTaken", data, at, vec![], None)
}

fn visit(core: &mut Core, s: &Session, args: &Json) -> Result<Vec<Proposal>> {
    let at = happened(core, args)?;
    let group = new_id()?;
    let data = take(args, &["appointment", "clinician", "summary", "findings", "follow_up"]);
    let mut out = vec![entry(core, s, "VisitResultRecorded", data, at.clone(), Some(&group))?];
    let list = |name: &str| match &args[name] {
        Json::Null => Ok(vec![]),
        Json::Array(list) if list.len() <= 20 => Ok(list.clone()),
        _ => Err(Refusal::new(format!("`{name}` must be a list of at most 20"))),
    };
    let named = |name: &str, e: Refusal| {
        let why = e.0["error"].as_str().unwrap_or_default().to_owned();
        Refusal::new(format!("`{name}`: {why}"))
    };
    for (name, kind) in [
        ("diagnoses", "DiagnosisRecorded"),
        ("tests_ordered", "TestOrdered"),
        ("test_results", "TestResultRecorded"),
        ("recommendations", "RecommendationRecorded"),
    ] {
        for data in list(name)? {
            out.push(entry(core, s, kind, data, at.clone(), Some(&group)).map_err(|e| named(name, e))?);
        }
    }
    for change in list("medicine_changes")? {
        let kind = change["type"].as_str().unwrap_or_default();
        if !matches!(kind, "MedicineDefined" | "RegimenStarted" | "RegimenChanged" | "RegimenStopped") {
            return Err(Refusal::new("`medicine_changes`: this type does not belong here"));
        }
        let data = change["data"].clone();
        out.push(entry(core, s, kind, data, at.clone(), Some(&group)).map_err(|e| named("medicine_changes", e))?);
    }
    Ok(out)
}

/// Saves what the user said yes to. `refs`: entries of the same visit.
pub(crate) fn save(core: &mut Core, s: &Session, p: &Proposal, refs: &[Id]) -> hl_core::Result<Record> {
    let wrong = || Error::usage("this card cannot be saved");
    let text = |name: &str| p.data[name].as_str().map(str::to_owned);
    match p.kind.as_str() {
        "DoseTaken" => {
            let medicine = text("medicine").and_then(|m| parse_id(&m)).ok_or_else(wrong)?;
            let dose = Dose { amount: text("amount").ok_or_else(wrong)?, unit: text("unit").ok_or_else(wrong)? };
            let (slot, note, known) = (text("slot"), text("note"), p.known.clone());
            if slot.is_none() {
                // The card says how many there were on that day.
                core.refresh()?;
                let at = p.at.as_ref().and_then(Moment::timestamp).unwrap_or_else(|| core.now());
                let (day, zone) = (core.time_zone().to_datetime(at).date(), core.time_zone());
                let now = core.state(s.person())?.taken_on(&id_hex(&medicine), day, &zone);
                if now.iter().any(|e| !known.contains(&e.id)) {
                    return Err(Error::Refused(
                        "another dose of this medicine was just logged for this day; nothing was saved, look again",
                    ));
                }
            }
            core.take(s.person(), Take { medicine, dose: Some(dose), slot, at: p.at.clone(), note, known }, s.source)
        }
        "DoseSkipped" => {
            let slot = text("slot").ok_or_else(wrong)?;
            core.skip(s.person(), &slot, text("reason").as_deref(), p.at.clone(), &p.known, s.source)
        }
        kind => {
            let own = p.refs.iter().filter_map(|r| parse_id(r));
            let draft =
                Draft::from_json(kind, &p.data, s.source)?.at(p.at.clone()).refs(own.chain(refs.iter().copied()));
            core.add(s.person(), draft)
        }
    }
}
