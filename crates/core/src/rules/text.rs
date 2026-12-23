//! Short English wording shared by the summary and the export. Values appear exactly as stored (rule 12).
use super::dates;
use crate::model::*;

pub(crate) fn quantity(q: &Quantity) -> String {
    let sign = match q.comparator {
        None => "",
        Some(Comparator::Less) => "< ",
        Some(Comparator::LessOrEqual) => "≤ ",
        Some(Comparator::Greater) => "> ",
        Some(Comparator::GreaterOrEqual) => "≥ ",
    };
    // "1" marks a number that has no unit.
    let unit = if q.unit.trim() == "1" { String::new() } else { format!(" {}", q.unit) };
    format!("{sign}{}{unit}", q.value)
}

pub(crate) fn date(f: &FuzzyDate) -> String {
    let one = |s: &str| match f.precision {
        Precision::Season => format!("the season from {s}"),
        Precision::Minute => s.replace('T', " "),
        _ => s.to_string(),
    };
    match (&f.start, &f.end) {
        (Some(s), Some(e)) => format!("{} to {}", one(s), one(e)),
        (Some(s), None) => one(s),
        _ => "date unknown".into(),
    }
}

pub(crate) fn day_of(at: Timestamp) -> String {
    dates::from_ms(at).map_or_else(|| "date unknown".into(), |t| jiff::tz::TimeZone::UTC.to_datetime(t).date().to_string())
}

pub(crate) fn schedule(s: &Schedule) -> String {
    let at = |times: &[String]| if times.is_empty() { String::new() } else { format!(" at {}", times.join(", ")) };
    let days = |n: u32| if n == 1 { "1 day".to_string() } else { format!("{n} days") };
    let main = match &s.kind {
        ScheduleKind::Once { time } => format!("once{}", at(time.as_slice())),
        ScheduleKind::Daily { times, meals } if times.is_empty() && !meals.is_empty() => {
            let meals: Vec<_> = meals.iter().map(|m| match m {
                Meal::Breakfast => "breakfast",
                Meal::Lunch => "lunch",
                Meal::Dinner => "dinner",
                Meal::Bedtime => "bedtime",
            }).collect();
            format!("daily with {}", meals.join(", ")).replace("with bedtime", "at bedtime").replace(", bedtime", " and at bedtime")
        }
        ScheduleKind::Daily { times, .. } => format!("daily{}", at(times)),
        ScheduleKind::IntervalHours { every: 1 } => "every hour".into(),
        ScheduleKind::IntervalHours { every } => format!("every {every} hours"),
        ScheduleKind::IntervalDays { every: 1, times } => format!("every day{}", at(times)),
        ScheduleKind::IntervalDays { every, times } => format!("every {every} days{}", at(times)),
        ScheduleKind::Weekly { days, times } => {
            let days: Vec<_> = days.iter().map(|d| format!("{d:?}")).collect();
            format!("every {}{}", days.join(", "), at(times))
        }
        ScheduleKind::Cycle { days_on, days_off, times } => format!("{} on, {} off{}", days(*days_on), days(*days_off), at(times)),
        ScheduleKind::Steps { steps, times } => {
            let steps: Vec<_> = steps.iter().map(|s| format!("{} for {}", quantity(&s.dose), days(s.days))).collect();
            format!("{}{}", steps.join(", then "), at(times))
        }
        ScheduleKind::AsNeeded { condition, minimum_gap_hours, daily_maximum } => {
            let mut t = "as needed".to_string();
            if !condition.trim().is_empty() {
                t += &format!(" for {condition}");
            }
            if let Some(h) = minimum_gap_hours {
                t += &format!(", at least {h} h apart");
            }
            if let Some(q) = daily_maximum {
                t += &format!(", at most {} a day", quantity(q));
            }
            t
        }
    };
    match &s.end {
        None => main,
        Some(ScheduleEnd::On { date }) => format!("{main}, until {date}"),
        Some(ScheduleEnd::AfterDays { days: n }) => format!("{main}, for {}", days(*n)),
        Some(ScheduleEnd::AfterDoses { doses: 1 }) => format!("{main}, 1 dose"),
        Some(ScheduleEnd::AfterDoses { doses }) => format!("{main}, {doses} doses"),
    }
}

/// Dose and schedule of a regimen. Says so when either was left empty.
pub(crate) fn regimen(r: &Regimen) -> String {
    let steps = matches!(r.schedule.as_ref().map(|s| &s.kind), Some(ScheduleKind::Steps { .. }));
    let mut parts = Vec::new();
    match &r.dose {
        _ if steps => {}
        Some(d) => parts.push(quantity(d)),
        None => parts.push("dose not recorded".into()),
    }
    parts.push(r.schedule.as_ref().map_or_else(|| "schedule not recorded".into(), schedule));
    if let Some(route) = &r.route {
        parts.push(route.text.clone());
    }
    parts.join(", ")
}

pub(crate) fn change(c: RegimenChange) -> &'static str {
    match c {
        RegimenChange::Start => "started",
        RegimenChange::Increase => "dose increased",
        RegimenChange::Decrease => "dose lowered",
        RegimenChange::SwitchProduct => "product changed",
        RegimenChange::Reschedule => "schedule changed",
        RegimenChange::Pause => "paused",
        RegimenChange::Resume => "resumed",
        RegimenChange::Stop => "stopped",
    }
}

pub(crate) fn result(v: &ResultValue) -> String {
    match v {
        ResultValue::Number { quantity: q } => quantity(q),
        ResultValue::Coded { code } if code.label.trim().is_empty() => code.code.clone(),
        ResultValue::Coded { code } => code.label.clone(),
        ResultValue::Text { text } => text.clone(),
        ResultValue::Positive => "positive".into(),
        ResultValue::Negative => "negative".into(),
    }
}

/// `snake_case` names of simple choices, in words.
pub(crate) fn words(choice: impl std::fmt::Debug) -> String {
    let mut out = String::new();
    for c in format!("{choice:?}").chars() {
        if c.is_uppercase() && !out.is_empty() {
            out.push(' ');
        }
        out.extend(c.to_lowercase());
    }
    out
}
