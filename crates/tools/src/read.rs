use crate::{
    Answer, Refusal, Result, Session,
    view::{View, day, untrusted},
};
use hl_core::{Allergies, Core, Record, id_hex, time};
use jiff::civil::Date;
use serde_json::{Value as Json, json};

const MOST: usize = 200;

pub fn call(core: &Core, s: &Session, name: &str, args: &Json) -> Result<Answer> {
    let mut v = View::new(core, s)?;
    let mut result = match name {
        "list_medicines" => medicines(&mut v)?,
        "medicine_history" => history(&mut v, args)?,
        "list_appointments" => appointments(&mut v),
        "list_background" => background(&mut v),
        "timeline" => timeline(&mut v, args)?,
        _ => summary(&mut v, args)?,
    };
    result["person"] = id_hex(s.person()).into();
    if core.person_info(s.person())?.damaged {
        result["damaged"] = "part of this record is damaged, so something may be missing; tell the user".into();
    }
    Ok(Answer::Read { result, collections: v.collections })
}

/// The day on the clock where it happened.
fn day_of(r: &Record) -> Option<Date> {
    r.at["local"].as_str().and_then(|l| l.get(..10)).and_then(time::date)
}

fn plans(v: &mut View, only: Option<&str>, all: bool) -> Vec<Json> {
    let today = v.core.today();
    let mut out = Vec::new();
    for r in v.state.regimens() {
        if only.is_some_and(|m| r.medicine.as_deref() != Some(m)) || !(all || r.is_current(today)) {
            continue;
        }
        v.collections.insert("medicines".into());
        let mut plan = json!({"id": r.id, "medicine": r.medicine,
            "name": r.medicine_name.as_deref().map(untrusted), "current": r.is_current(today)});
        let now = r.on(today);
        if r.conflict.is_some() {
            plan["conflict"] = json!({"versions": r.versions.iter().map(|x| v.version(x)).collect::<Vec<_>>()});
        } else if all {
            plan["versions"] = r.versions.iter().map(|x| v.version(x)).collect();
        } else {
            plan["now"] = now.map(|x| v.version(x)).into();
            let later = r.versions.iter().filter(|x| time::date(&x.from).is_some_and(|d| d > today));
            plan["planned_changes"] = later.map(|x| v.version(x)).collect();
        }
        out.push(plan);
    }
    out
}

fn medicines(v: &mut View) -> Result<Json> {
    let (core, state) = (v.core, v.state);
    let list = state.medicines();
    let (list, more) = v.records(&list, MOST);
    let slots = core.slots(v.s.person(), core.today())?;
    let today: Vec<Json> = slots.iter().map(|s| v.slot(s)).collect();
    let as_needed: Vec<Json> = state
        .as_needed(core.today(), &core.time_zone())
        .iter()
        .map(|a| {
            json!({"plan": a.regimen, "medicine": a.medicine, "name": a.medicine_name.as_deref().map(untrusted),
                "doses": a.doses.iter().map(View::dose).collect::<Vec<_>>(), "logged_today": a.logged_today,
                "prescribed_most_per_day": a.max_per_day})
        })
        .collect();
    let plans = plans(v, None, false);
    Ok(json!({"medicines": list, "more": more, "current_plans": plans, "today": today, "as_needed": as_needed}))
}

fn history(v: &mut View, args: &Json) -> Result<Json> {
    let id = id_hex(&crate::medicine(v.core, v.s, args)?);
    let (from, to) = (day(args, "from")?, day(args, "to")?);
    let mut doses = v.state.timeline();
    doses.reverse();
    let state = v.state;
    doses.retain(|r| {
        let of_slot = || {
            let (plan, _) = time::slot(r.data["slot"].as_str()?)?;
            state.regimen(&plan)?.medicine
        };
        let is_dose = match r.kind.as_str() {
            "DoseTaken" => r.data["medicine"].as_str() == Some(&id),
            "DoseSkipped" => of_slot().as_ref() == Some(&id),
            _ => false,
        };
        is_dose && within(r, from, to)
    });
    let plans = plans(v, Some(&id), true);
    let (doses, more) = v.records(&doses, MOST);
    Ok(json!({"medicine": id, "plans": plans, "doses": doses, "more": more}))
}
fn within(r: &Record, from: Option<Date>, to: Option<Date>) -> bool {
    let day = day_of(r);
    from.is_none_or(|f| day.is_some_and(|d| d >= f)) && to.is_none_or(|t| day.is_some_and(|d| d <= t))
}

fn appointments(v: &mut View) -> Json {
    let mut out = Vec::new();
    for a in v.state.appointments() {
        let id = a["appointment"]["id"].as_str().and_then(hl_core::parse_id);
        let Some(r) = id.and_then(|id| v.state.record(&id)).filter(|r| v.may_see(r)) else { continue };
        let mut row = v.record(&r);
        row["status"] = a["status"].clone();
        let zone = |s: &Json| s["zone"].as_str().and_then(time::zone).is_some();
        let starts = a["starts"].as_array().into_iter().flatten();
        let starts: Vec<Json> =
            starts.filter(|s| zone(s)).map(|s| json!({"local": s["local"], "zone": s["zone"]})).collect();
        // More than one: moved to different times on different devices.
        row["starts"] = starts.into();
        out.push(row);
    }
    let more = out.len() > MOST;
    // The newest are the ones that matter.
    let out = out.split_off(out.len().saturating_sub(MOST));
    json!({"appointments": out, "more": more})
}

/// Exactly one of three states, and never just an empty list.
fn allergies(v: &mut View) -> Json {
    let found = v.state.allergies();
    let headline = found.headline();
    match found {
        Allergies::Active { allergies } => {
            let (list, more) = v.records(&allergies, MOST);
            json!({"state": "active", "headline": headline, "allergies": list, "more": more})
        }
        Allergies::NoneKnown { event } => {
            json!({"state": "none_known", "headline": headline, "entry": v.record(&event)})
        }
        Allergies::NotRecorded => {
            json!({"state": "not_recorded", "headline": headline,
                "meaning": "nobody has written down whether there are allergies; this does not mean that there are none"})
        }
    }
}

fn background(v: &mut View) -> Json {
    let state = v.state;
    let lists = [
        ("active_diagnoses", state.active_diagnoses()),
        ("implants", state.implants()),
        ("open_recommendations", state.open_recommendations()),
        ("details", state.list("PersonDetailsUpdated")),
        ("contacts", state.list("ContactRecorded")),
        ("vaccinations", state.list("VaccinationRecorded")),
        ("procedures", state.list("ProcedureRecorded")),
        ("hospital_stays", state.list("HospitalStayRecorded")),
        ("family_history", state.list("FamilyHistoryRecorded")),
        ("lifestyle", state.list("LifestyleRecorded")),
        ("care_wishes", state.list("CareWishRecorded")),
    ];
    let mut out = json!({"allergies": allergies(v)});
    let mut cut = Vec::new();
    for (name, mut list) in lists {
        list.reverse();
        let (rows, more) = v.records(&list, 40);
        out[name] = rows.into();
        if more {
            cut.push(name);
        }
    }
    if !cut.is_empty() {
        out["more_with_timeline"] = json!(cut);
    }
    out
}

fn timeline(v: &mut View, args: &Json) -> Result<Json> {
    let (from, to) = (day(args, "from")?, day(args, "to")?);
    let types: Vec<&str> = match &args["types"] {
        Json::Null => vec![],
        Json::Array(list) => list.iter().filter_map(Json::as_str).collect(),
        _ => return Err(Refusal::new("`types` must be a list")),
    };
    if let Some(unknown) = types.iter().find(|t| hl_core::type_def(t).is_none()) {
        return Err(Refusal::new(format!(
            "there is no type {}",
            hl_core::text::clean(&crate::view::clip(unknown, 40))
        )));
    }
    let limit = match &args["limit"] {
        Json::Null => MOST,
        n => n.as_u64().filter(|n| (1..=MOST as u64).contains(n)).ok_or(Refusal::new("`limit` must be 1 to 200"))?
            as usize,
    };
    let mut list = v.state.timeline();
    list.reverse();
    list.retain(|r| (types.is_empty() || types.contains(&r.kind.as_str())) && within(r, from, to));
    let (rows, more) = v.records(&list, limit);
    Ok(json!({"entries": rows, "more": more}))
}

fn summary(v: &mut View, args: &Json) -> Result<Json> {
    let today = v.core.today();
    let since = match day(args, "since")? {
        Some(d) => d,
        // Three months, unless the user says something else.
        None => today.checked_sub(jiff::Span::new().days(91)).unwrap_or(today),
    };
    let state = v.state;
    let mut recent = state.timeline();
    recent.reverse();
    recent.retain(|r| within(r, Some(since), None));
    let of = |types: &[&str]| recent.iter().filter(|r| types.contains(&r.kind.as_str())).collect::<Vec<_>>();
    let next = appointments(v);
    let planned = next["appointments"].as_array().into_iter().flatten();
    let next: Vec<Json> = planned.filter(|a| a["status"] == "planned").take(3).cloned().collect();
    let current = plans(v, None, false);
    let mut out = json!({"since": since.to_string(), "allergies": allergies(v), "current_plans": current,
        "next_appointments": next});
    let lists = [
        ("active_diagnoses", state.active_diagnoses().iter().collect()),
        ("implants", state.implants().iter().collect()),
        ("open_recommendations", state.open_recommendations().iter().collect()),
        ("symptoms", of(&["SymptomObserved", "SymptomResolved"])),
        ("measurements", of(&["MeasurementRecorded"])),
        ("test_results", of(&["TestResultRecorded"])),
        ("changes_of_medicines", of(&["RegimenStarted", "RegimenChanged", "RegimenStopped"])),
        ("skipped_doses", of(&["DoseSkipped"])),
        ("visits", of(&["VisitResultRecorded", "HospitalStayRecorded", "ProcedureRecorded"])),
    ]
    .map(|(name, list): (&str, Vec<&Record>)| (name, v.records(list, 25)));
    let mut cut = Vec::new();
    for (name, (rows, more)) in lists {
        out[name] = rows.into();
        if more {
            cut.push(name);
        }
    }
    if !cut.is_empty() {
        out["more_with_timeline"] = json!(cut);
    }
    Ok(out)
}
