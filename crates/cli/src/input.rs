//! Turns what a person types into the values of the schema.
use crate::args::ScheduleArgs;
use hl_core::{Core, Error, Moment, Result, time};
use jiff::{ToSpan, civil::Date};
use serde_json::{Value as Json, json};
use std::io::{BufRead, IsTerminal, Read, Write};

pub fn date(core: &Core, text: Option<&str>) -> Result<Date> {
    let Some(text) = text else { return Ok(core.today()) };
    match text {
        "today" => Ok(core.today()),
        "tomorrow" => core.today().tomorrow().map_err(|_| bad_date()),
        "yesterday" => core.today().yesterday().map_err(|_| bad_date()),
        _ => time::date(text).ok_or_else(bad_date),
    }
}
fn bad_date() -> Error {
    Error::usage("write a date as YYYY-MM-DD")
}

/// "08:15" today, or "2027-01-31 08:15", on this device's clock.
pub fn moment(core: &Core, text: &str) -> Result<Moment> {
    let text = text.trim().replace(' ', "T");
    let local = match time::hhmm(&text) {
        Some(t) => Some(core.today().to_datetime(t)),
        None => time::local(&text),
    };
    let local = local.ok_or_else(|| Error::usage("write a time as HH:MM or \"YYYY-MM-DD HH:MM\""))?;
    Ok(Moment::from_local(local, core.zone())?)
}
pub fn moment_json(m: &Moment) -> Json {
    json!({"instant": m.instant, "zone": m.zone, "local": m.local})
}

/// The first moment of `--since`.
pub fn since(core: &Core, text: &str) -> Result<jiff::Timestamp> {
    if let Some(d) = time::date(text) {
        return core.time_zone().to_timestamp(d.to_datetime(jiff::civil::Time::midnight())).map_err(|_| bad_date());
    }
    let wrong = || Error::usage("write --since as 30d, 12h or YYYY-MM-DD");
    let (number, unit) = text.split_at_checked(text.len().saturating_sub(1)).ok_or_else(wrong)?;
    let n: i64 = number.parse().ok().filter(|n| (0..=100_000).contains(n)).ok_or_else(wrong)?;
    let hours = match unit {
        "h" => n,
        "d" => n * 24,
        "w" => n * 24 * 7,
        _ => return Err(wrong()),
    };
    core.now().checked_sub(hours.hours()).map_err(|_| wrong())
}

const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

/// `before` is the schedule that is being changed.
pub fn schedule(core: &Core, a: &ScheduleArgs, from: Date, before: Option<&Json>) -> Result<Option<Json>> {
    let rule = if a.daily {
        json!({"kind": "daily"})
    } else if !a.days.is_empty() {
        let number = |d: &String| {
            let d = d.trim().to_lowercase();
            let found = DAYS.iter().position(|n| d.starts_with(n)).map(|i| i + 1);
            found.ok_or_else(|| Error::usage("write days as mon,tue,wed,thu,fri,sat,sun"))
        };
        json!({"kind": "weekdays", "days": a.days.iter().map(number).collect::<Result<Vec<_>>>()?})
    } else if let Some(n) = a.every {
        json!({"kind": "every_n_days", "n": n, "anchor": from.to_string()})
    } else if a.as_needed {
        let mut rule = json!({"kind": "as_needed"});
        if let Some(max) = &a.max_per_day {
            rule["max_per_day"] = json!(max);
        }
        rule
    } else if a.at.is_empty() {
        return Ok(None);
    } else {
        return Err(Error::usage("say how often: --daily, --days, --every or --as-needed"));
    };
    let time_of = |t: &String| match time::hhmm(t.trim()) {
        Some(_) => Ok(json!({"at": t.trim()})),
        None => Err(Error::usage("write times as HH:MM, such as --at 08:00,20:00")),
    };
    let times = a.at.iter().map(time_of).collect::<Result<Vec<_>>>()?;
    if !a.as_needed && times.is_empty() {
        return Err(Error::usage("say at which times, such as --at 08:00,20:00"));
    }
    // A change keeps the zone of the plan unless another one was asked for.
    let old = |f: &str| before.map(|b| b[f].clone()).filter(|_| !a.follow_traveller && !a.follow_zone);
    let follow = if a.follow_traveller { "traveller" } else { "zone" };
    let (zone, follow) = (old("zone").unwrap_or(json!(core.zone())), old("follow").unwrap_or(json!(follow)));
    Ok(Some(json!({"rule": rule, "times": times, "zone": zone, "follow": follow})))
}

/// `Hb=13.9 g/dL [12.0-16.0]`: the reference stays as the laboratory printed it.
pub fn test_result(text: &str) -> Result<Json> {
    let wrong = || Error::usage("write a result as \"Hb=13.9 g/dL [12.0-16.0]\"");
    let (name, rest) = text.split_once('=').ok_or_else(wrong)?;
    let (rest, reference) = match rest.split_once('[') {
        Some((r, reference)) => (r, Some(reference.trim_end().strip_suffix(']').ok_or_else(wrong)?)),
        None => (rest, None),
    };
    let (value, unit) = rest.trim().split_once(char::is_whitespace).unwrap_or((rest.trim(), ""));
    if name.trim().is_empty() || value.is_empty() {
        return Err(wrong());
    }
    let mut out = json!({"name": name.trim(), "value": value});
    if !unit.trim().is_empty() {
        out["unit"] = json!(unit.trim());
    }
    if let Some(r) = reference {
        out["reference"] = json!(r.trim());
    }
    Ok(out)
}

/// Pairs of `NAME=VALUE` and `UNIT`.
pub fn measurements(values: &[String]) -> Result<Vec<Json>> {
    let wrong = || Error::usage("write a measurement as NAME=VALUE UNIT, such as systolic=120 mmHg");
    if !values.len().is_multiple_of(2) {
        return Err(wrong());
    }
    let one = |pair: &[String]| {
        let (name, value) = pair[0].split_once('=').ok_or_else(wrong)?;
        Ok(json!({"name": name, "value": value, "unit": pair[1]}))
    };
    values.chunks(2).map(one).collect()
}

/// `6/10` as severity and scale.
pub fn severity(text: &str) -> Result<(Json, Option<Json>)> {
    Ok(match text.split_once('/') {
        Some((n, max)) => (json!(n.trim()), Some(json!(max.trim()))),
        None => (json!(text.trim()), None),
    })
}

pub fn json_from_stdin() -> Result<Json> {
    let mut text = String::new();
    let read = std::io::stdin().take(1 << 20).read_to_string(&mut text);
    read.map_err(|_| Error::usage("cannot read standard input"))?;
    serde_json::from_str(&text)
        .map_err(|e| Error::usage(format!("not valid JSON at line {}, column {}", e.line(), e.column())))
}

pub fn is_interactive() -> bool {
    std::io::stdin().is_terminal() && std::io::stderr().is_terminal()
}

/// Asks on the terminal. Without one the answer is no.
pub fn confirm(question: &str) -> bool {
    is_interactive() && matches!(ask(&format!("{question} [y/N] ")).to_lowercase().as_str(), "y" | "yes")
}
/// For steps with consequences: yes on the terminal, or `--yes`.
pub fn agree(question: &str, yes: bool) -> Result<()> {
    if yes || confirm(question) {
        Ok(())
    } else if is_interactive() {
        Err(Error::Refused("nothing was changed"))
    } else {
        Err(Error::usage("this needs a confirmation; add --yes"))
    }
}
pub fn ask(question: &str) -> String {
    let mut err = std::io::stderr();
    let _ = write!(err, "{question}").and_then(|()| err.flush());
    let mut line = String::new();
    let _ = std::io::stdin().lock().read_line(&mut line);
    line.trim().to_owned()
}
