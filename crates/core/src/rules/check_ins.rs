//! Reminders to log a symptom.
use super::{CheckIn, RecordView, dates, history::facts, plan, timeline::Began};
use crate::model::*;
use jiff::civil::{Date, DateTime};
use jiff::tz::TimeZone;

/// Planned check-ins of one local day, by time. Times follow the same rules as doses.
///
/// - Days are counted from the day the symptom was first recorded. A check-in with a limited length
///   (`once`, steps, or an end after some days or times) is counted from the symptom's latest version
///   instead, so that "daily for two weeks" can be added to an old symptom. Editing the symptom
///   restarts that count.
/// - There are none after the day the symptom ended.
/// - An entry answers the check-in nearest to its time. One without a time of day answers all of that
///   day, and one that lasts answers all it covers. An entry without a severity counts too (rule 20).
/// - `now` does not change the result: compare it with `planned_for` to tell due from upcoming.
pub fn check_ins_for_day(day: &str, time_zone: &str, _now: Timestamp, view: &dyn RecordView) -> Vec<CheckIn> {
    let (Some(day), Some(tz)) = (dates::date(day), dates::zone(time_zone)) else { return vec![] };
    let entries: Vec<SymptomEntry> = facts(view, RecordKind::SymptomEntry)
        .into_iter()
        .filter_map(|r| match r.body {
            Body::SymptomEntry { value } => Some(value),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    for r in facts(view, RecordKind::Symptom) {
        let Body::Symptom { value: symptom } = r.body else { continue };
        let Some(schedule) = &symptom.check_in else { continue };
        if symptom.ended.as_ref().is_some_and(|e| dates::start(e).is_none_or(|e| day > e.lo.date())) {
            continue;
        }
        let from = if is_limited(schedule) { r.envelope.recorded_at } else { r.envelope.first_recorded_at };
        let Some(from) = dates::from_ms(from).map(|t| tz.to_datetime(t).date().at(0, 0, 0, 0)) else { continue };
        let began = Began { earliest: Some(from), surely: from, exact: true, vague_plan: false };
        let planned = plan::moments(schedule, &began, false, &tz, day, &tz);
        let times: Vec<DateTime> = planned.iter().map(|m| m.local).collect();
        let mut logged = vec![false; times.len()];
        for e in entries.iter().filter(|e| e.symptom == r.envelope.id) {
            answer(&e.happened_at, day, &tz, &times, &mut logged);
        }
        out.extend(planned.into_iter().zip(logged).map(|(m, logged)| CheckIn {
            symptom: r.envelope.id.clone(),
            name: symptom.name.text.clone(),
            planned_for: m.at,
            approximate: m.approximate,
            logged,
        }));
    }
    out.sort_by(|a, b| (a.planned_for, &a.name, &a.symptom).cmp(&(b.planned_for, &b.name, &b.symptom)));
    out
}

fn is_limited(s: &Schedule) -> bool {
    matches!(s.kind, ScheduleKind::Once { .. } | ScheduleKind::Steps { .. }) || matches!(s.end, Some(ScheduleEnd::AfterDays { .. } | ScheduleEnd::AfterDoses { .. }))
}

/// Marks the check-ins that one entry answers.
fn answer(when: &FuzzyDate, day: Date, tz: &TimeZone, times: &[DateTime], logged: &mut [bool]) {
    if !matches!(when.precision, Precision::Minute | Precision::Day) {
        return; // It belongs to no particular day.
    }
    let Some(start) = dates::start_in(when, tz) else { return };
    // `start_in` reads only the start, so give it the end as one.
    let end = when.end.clone().and_then(|e| dates::start_in(&FuzzyDate { start: Some(e), end: None, ..when.clone() }, tz)).unwrap_or(start);
    for (time, logged) in times.iter().zip(logged.iter_mut()) {
        *logged |= start.lo <= *time && *time <= end.hi;
    }
    if start.lo.date() == day {
        let distance = |t: &DateTime| (i32::from(t.hour()) * 60 + i32::from(t.minute()) - i32::from(start.lo.hour()) * 60 - i32::from(start.lo.minute())).abs();
        if let Some(i) = (0..times.len()).min_by_key(|i| distance(&times[*i])) {
            logged[i] = true;
        }
    }
}
