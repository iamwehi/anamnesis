use crate::{
    Id, Map, Moment, Result, bad,
    cbor::{Read, Value},
    time,
    types::{Field, Kind, TypeDef},
};
use rust_decimal::Decimal;
use std::collections::BTreeSet;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Types of known fields only. Values and fields from newer versions pass.
    Read,
    /// Everything section 6 asks for, except that references exist.
    Write,
}

/// The number behind a decimal text, for comparing. The text itself is what gets stored and shown.
pub fn decimal(s: &str) -> Option<Decimal> {
    is_decimal(s).then(|| Decimal::from_str_exact(s).ok()).flatten().map(|d| d.normalize())
}

fn is_decimal(s: &str) -> bool {
    let s = s.strip_prefix('-').unwrap_or(s);
    let (whole, fraction) = s.split_once('.').map_or((s, None), |(w, f)| (w, Some(f)));
    let digits = |p: &str| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit());
    digits(whole) && (whole == "0" || !whole.starts_with('0')) && fraction.is_none_or(digits)
}

pub fn validate_data(def: &TypeDef, data: &Map, mode: Mode) -> Result<()> {
    fields(def.fields, |k| data.get(k), "", mode)?;
    if mode == Mode::Read {
        return Ok(());
    }
    match def.name {
        "RegimenChanged" if !["dose", "schedule", "end"].iter().any(|k| data.contains_key(*k)) => {
            bad("data", "a change needs a new dose, schedule or end")
        }
        "ConflictResolved" => {
            let ids = |k: &str| -> Result<Vec<Id>> {
                data.get(k).map_or(Ok(vec![]), |v| v.as_list()?.iter().map(Read::as_fixed).collect())
            };
            let conflict = ids("conflict")?;
            if conflict.iter().collect::<BTreeSet<_>>().len() != conflict.len() {
                return bad("conflict", "the same entry twice");
            }
            if ids("keep")?.iter().any(|k| !conflict.contains(k)) {
                return bad("keep", "only entries of the conflict can be kept");
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

fn fields<'a>(defs: &[Field], get: impl Fn(&str) -> Option<&'a Value>, path: &str, mode: Mode) -> Result<()> {
    for f in defs {
        let name = if path.is_empty() { f.name.to_owned() } else { format!("{path}.{}", f.name) };
        match get(f.name) {
            Some(v) => check(&f.kind, v, &name, mode)?,
            None if f.required => return bad(name, "is missing"),
            None => {}
        }
    }
    Ok(())
}

fn check(kind: &Kind, value: &Value, path: &str, mode: Mode) -> Result<()> {
    let write = mode == Mode::Write;
    let text = |problem| value.as_text().map_or_else(|| bad(path, problem), Ok);
    let when = |ok: bool, problem| if ok { Ok(()) } else { bad(path, problem) };
    match kind {
        Kind::Text => {
            let s = text("expected text")?;
            when(!write || !s.trim().is_empty(), "is empty")
        }
        Kind::Unit => text("expected a unit").map(drop),
        Kind::Open(_) => text("expected text").and_then(|s| when(!write || !s.trim().is_empty(), "is empty")),
        Kind::Enum(allowed) => {
            let s = text("expected text")?;
            when(!write || allowed.contains(&s), "is not one of the allowed values")
        }
        Kind::Bool => when(value.is_bool(), "expected true or false"),
        Kind::Uint => when(value.as_u64().is_ok(), "expected a whole number"),
        Kind::Bytes16 | Kind::Id(_) => when(value.as_fixed::<16>().is_ok(), "expected an ID"),
        Kind::Bytes32 => when(value.as_fixed::<32>().is_ok(), "expected 32 bytes"),
        Kind::Date => when(text("expected a date")?.pipe(time::date).is_some(), "expected a date such as 2027-01-31"),
        Kind::PartialDate => when(
            text("expected a date")?.pipe(time::partial_date).is_some(),
            "expected a date such as 2027-01-31, 2027-01 or 2027",
        ),
        Kind::Decimal => {
            let s = text("expected a number written as text")?;
            when(is_decimal(s) && (!write || decimal(s).is_some()), "expected a number such as 2.5")
        }
        Kind::Hhmm => when(text("expected a time")?.pipe(time::hhmm).is_some(), "expected a time such as 08:00"),
        Kind::Slot => when(text("expected a slot")?.pipe(time::slot).is_some(), "expected a slot ID"),
        Kind::Moment => {
            let m = Moment::from_value(value).or_else(|_| bad(path, "expected a moment"))?;
            when(!write || m.is_consistent(), "the local time does not match the instant and zone")
        }
        Kind::IdOrText => when(value.as_fixed::<16>().is_ok() || value.is_text(), "expected an ID or text"),
        Kind::DecimalOrText => text("expected text").map(drop),
        Kind::List(item, least) => {
            let items = value.as_list().or_else(|_| bad(path, "expected a list"))?;
            when(items.len() >= *least, "has too few items")?;
            items.iter().enumerate().try_for_each(|(i, v)| check(item, v, &format!("{path}[{i}]"), mode))
        }
        Kind::AnyMap => when(value.as_map().is_some_and(|m| m.iter().all(|(k, _)| k.is_text())), "expected fields"),
        Kind::Rule => rule(value, path, mode),
        Kind::Object(defs) => {
            when(value.is_map(), "expected fields")?;
            fields(defs, |k| value.get(k), path, mode)?;
            if write && defs.iter().any(|f| matches!(f.kind, Kind::Rule)) {
                schedule(value, path)?;
            }
            Ok(())
        }
    }
}

fn rule(value: &Value, path: &str, mode: Mode) -> Result<()> {
    let Some(kind) = value.get("kind").and_then(Value::as_text) else { return bad(path, "needs a kind") };
    if mode == Mode::Read {
        // Only the types. A value that makes no sense plans no slots, but it must not count as damage.
        let whole = |v: &Value| v.as_u64().is_ok();
        let date = |v: &Value| v.as_text().and_then(time::date).is_some();
        let good = match kind {
            "weekdays" => value.get("days").and_then(Value::as_array).is_some_and(|d| d.iter().all(whole)),
            "every_n_days" => value.get("n").is_some_and(whole) && value.get("anchor").is_some_and(date),
            "as_needed" => value.get("max_per_day").is_none_or(|m| check(&Kind::Decimal, m, path, mode).is_ok()),
            _ => true,
        };
        return if good { Ok(()) } else { bad(path, "has a field of the wrong type") };
    }
    match kind {
        "daily" => Ok(()),
        "weekdays" => {
            let days = value.get("days").and_then(Value::as_array);
            let good = days.is_some_and(|d| {
                let set: BTreeSet<_> =
                    d.iter().filter_map(|v| v.as_u64().ok()).filter(|n| (1..=7).contains(n)).collect();
                !d.is_empty() && set.len() == d.len()
            });
            if good { Ok(()) } else { bad(path, "expected weekdays from 1 (Monday) to 7, each once") }
        }
        "every_n_days" => {
            let n = value.get("n").and_then(|v| v.as_u64().ok()).filter(|n| (1..=36_500).contains(n));
            let anchor = value.get("anchor").and_then(Value::as_text).and_then(time::date);
            if n.is_some() && anchor.is_some() {
                Ok(())
            } else {
                bad(path, "expected a number of days and a first date")
            }
        }
        "as_needed" => match value.get("max_per_day") {
            Some(max) => check(&Kind::Decimal, max, &format!("{path}.max_per_day"), mode),
            None => Ok(()),
        },
        _ => bad(path, "unknown kind of schedule"),
    }
}

fn schedule(value: &Value, path: &str) -> Result<()> {
    let as_needed = value.get("rule").and_then(|r| r.get("kind")).and_then(Value::as_text) == Some("as_needed");
    let times = value.need("times")?.as_list()?;
    if as_needed != times.is_empty() {
        return bad(path, if as_needed { "an as-needed medicine has no times" } else { "needs at least one time" });
    }
    let distinct: BTreeSet<_> = times.iter().filter_map(|t| t.get("at")?.as_text()).collect();
    if distinct.len() != times.len() {
        return bad(path, "the same time twice");
    }
    match value.get("zone").and_then(Value::as_text).and_then(time::zone) {
        Some(_) => Ok(()),
        None => bad(path, "unknown time zone"),
    }
}

/// Every event an entry points to, with the types it may have there. Empty list: any type.
pub fn references(def: &TypeDef, data: &Map) -> Vec<(Id, &'static [&'static str])> {
    fn collect(kind: &'static Kind, value: &Value, out: &mut Vec<(Id, &'static [&'static str])>) {
        match kind {
            Kind::Id(types) => out.extend(value.as_fixed().ok().map(|id| (id, *types))),
            Kind::IdOrText => out.extend(value.as_fixed().ok().map(|id| (id, &[] as &[_]))),
            Kind::Slot => {
                let slot = value.as_text().and_then(time::slot);
                out.extend(slot.map(|(id, _)| (id, &["RegimenStarted"] as &[_])));
            }
            Kind::List(item, _) => value.as_array().into_iter().flatten().for_each(|v| collect(item, v, out)),
            _ => {}
        }
    }
    let mut out = Vec::new();
    let fields: &'static [Field] = def.fields;
    for f in fields {
        if let Some(v) = data.get(f.name) {
            collect(&f.kind, v, &mut out);
        }
    }
    out
}

trait Pipe: Copy {
    fn pipe<T>(self, f: impl FnOnce(Self) -> T) -> T {
        f(self)
    }
}
impl Pipe for &str {}
