use hl_core::{
    Allergies, Core, DoseVersion, Id, Record, Regimen, Result, Slot, SlotEntry, parse_id,
    text::{self, Words},
    time,
};

pub fn entry_line(core: &Core, person: &Id, words: Words, r: &Record) -> String {
    format!("{}  {}  {}\n", text::moment(&r.at), words.line(r), core.short_id(person, &r.id))
}

pub fn slot_entry(core: &Core, e: &SlotEntry) -> String {
    let what = match (&e.dose, e.taken) {
        _ if !e.versions.is_empty() => {
            let all: Vec<_> = e.versions.iter().map(text::dose).collect();
            format!("taken, {} [conflict]", all.join(" / "))
        }
        (Some(d), _) => format!("taken, {}", text::dose(d)),
        (None, true) => "taken".into(),
        (None, false) => "skipped".into(),
    };
    let what = match &e.other_medicine {
        Some(m) => format!("{what} of ANOTHER MEDICINE, {}", text::clean(m)),
        None => what,
    };
    format!("{what}, at {} by {}", e.local.replace('T', " ").get(..16).unwrap_or(&e.local), core.author_name(&e.author))
}

pub fn slot(core: &Core, person: &Id, s: &Slot) -> String {
    let doses: Vec<_> = s.doses.iter().map(text::dose).collect();
    let dose = if doses.is_empty() { "not in the plan any more".into() } else { doses.join(" or ") };
    let mut time = s.local.get(11..).unwrap_or(&s.local).to_owned();
    if s.local != s.planned {
        let zone = parse_id(&s.regimen)
            .and_then(|r| core.state(person).ok()?.regimen(&r))
            .and_then(|r| Some(r.versions.last()?.schedule.0["zone"].as_str()?.to_owned()));
        time +=
            &format!(" ({} {})", s.planned.replace('T', " "), text::clean(zone.as_deref().unwrap_or("in the plan")));
    }
    let name = text::clean(s.medicine_name.as_deref().unwrap_or("unknown medicine"));
    let mut out = format!("{time}  {name}, {dose}: {}", s.state.text());
    if s.regimen_conflict {
        out += " [the plan has contradicting versions, see `hl conflicts`]";
    }
    for e in &s.entries {
        out += &format!("\n         {}", slot_entry(core, e));
    }
    out
}

pub fn regimen(core: &Core, person: &Id, r: &Regimen, all_versions: bool) -> String {
    let id = core.short_id(person, &r.id);
    let line = |v: &DoseVersion| {
        let mut out = if v.stopped {
            format!("from {}: stopped", v.from)
        } else {
            format!("from {}: {}, {}", v.from, text::dose(&v.dose), text::schedule(&v.schedule, core.zone()))
        };
        if let Some(until) = v.until.as_ref().filter(|_| !v.stopped) {
            out += &format!(", until {until}");
        }
        if let Some(reason) = &v.reason {
            out += &format!(" ({})", text::clean(reason));
        }
        out
    };
    let today = core.today();
    let current = r.on(today);
    let later = |v: &&DoseVersion| time::date(&v.from).is_some_and(|f| f > today);
    let mut out = String::new();
    if r.conflict.is_some() {
        out += &format!("  plan {id}: contradicting versions, none is chosen\n");
    } else if let (Some(v), false) = (current, all_versions) {
        out = format!("  plan {id}: {}\n", line(v));
        // What is planned already belongs next to what counts now.
        for v in r.versions.iter().filter(later) {
            out += &format!("    then {}\n", line(v));
        }
        return out;
    } else {
        out += &format!("  plan {id}:\n");
    }
    for v in &r.versions {
        out += &format!("    {}\n", line(v));
    }
    out
}

pub fn allergies(core: &Core, person: &Id) -> Result<String> {
    let state = core.state(person)?;
    Ok(match state.allergies() {
        Allergies::Active { allergies } => {
            let mut out = "Allergies\n".to_owned();
            for a in &allergies {
                for data in text::versions(a) {
                    let mut line = text::clean(data["substance"].as_str().unwrap_or("?"));
                    let known = |f: &str| data[f].as_str().filter(|v| *v != "unknown").map(text::clean);
                    let kind = known("kind").filter(|k| k != "allergy");
                    let more: Vec<_> = [kind, known("severity"), known("reaction")].into_iter().flatten().collect();
                    if !more.is_empty() {
                        line += &format!(" ({})", more.join(", "));
                    }
                    out += &format!("  {line}{}  {}\n", text::marks(a), core.short_id(person, &a.id));
                }
            }
            out
        }
        Allergies::NoneKnown { event } => {
            let by = event.data["confirmed_by"].as_str();
            let by = by.map(|b| format!(", confirmed by {}", text::clean(b))).unwrap_or_default();
            let (at, author) = (text::moment(&event.at), core.author_name(&event.author));
            format!("Allergies\n  No known allergies, recorded {at} by {author}{by}\n")
        }
        Allergies::NotRecorded => "Allergies\n  Not recorded\n".into(),
    })
}
