//! The doses of one day, matched with what was logged.
use super::{DoseState, PlannedDose, RecordView, dates, history::facts, plan, timeline::{self, Began, Step}};
use crate::model::*;
use jiff::{civil::{Date, DateTime}, tz::TimeZone};

struct Planned<'a> {
    step: &'a Step,
    /// Local time; for hourly schedules, the local reading of the exact moment.
    local: DateTime,
    at: Timestamp,
    approximate: bool,
    dose: Option<Quantity>,
}

struct Logged {
    id: Id,
    intake: Intake,
    used: bool,
}

/// Planned doses of one local day, by time.
///
/// - Clock times follow the wall clock. A time skipped by a clock change moves forward; a repeated one
///   counts once. "Every N hours" counts real hours from the start, so it crosses midnight and drifts
///   against the clock when the clocks change.
/// - Nothing is planned when the day itself would be a guess; see `needs_exact_start`. While it is
///   unclear whether a change of dose has happened yet, the dose is empty.
/// - "As needed" plans nothing. A logged dose that no longer fits the plan is still listed.
/// - A dose without an intake is Upcoming until its time, then NotLogged, never Skipped (rule 9).
pub fn doses_for_day(day: &str, time_zone: &str, now: Timestamp, view: &dyn RecordView) -> Vec<PlannedDose> {
    let (Some(day), Some(tz)) = (dates::date(day), dates::zone(time_zone)) else { return vec![] };
    let intakes: Vec<(Id, Intake)> = facts(view, RecordKind::Intake)
        .into_iter()
        .filter_map(|r| match r.body {
            Body::Intake { value } => Some((r.envelope.id, value)),
            _ => None,
        })
        .collect();
    let mut out = Vec::new();
    for course in facts(view, RecordKind::Course) {
        let id = &course.envelope.id;
        let Body::Course { value } = &course.body else { continue };
        let steps = timeline::dated(timeline::regimens_of(id, view), &tz, 0);
        let mut logged: Vec<Logged> = intakes
            .iter()
            .filter(|(_, i)| i.course.as_ref() == Some(id))
            .map(|(id, i)| Logged { id: id.clone(), intake: i.clone(), used: false })
            .collect();
        let row = |step: &Step, at, approximate, dose, found: Option<&Logged>| PlannedDose {
            course: id.clone(),
            regimen: step.record.envelope.id.clone(),
            product: step.regimen.product.clone(),
            name: name(value, step.regimen.product.as_ref(), view),
            planned_for: at,
            approximate,
            dose,
            state: match found.map(|l| l.intake.status) {
                Some(IntakeStatus::Taken) => DoseState::Taken,
                Some(IntakeStatus::PartlyTaken) => DoseState::PartlyTaken,
                Some(IntakeStatus::Skipped) => DoseState::Skipped,
                None if at > now => DoseState::Upcoming,
                None => DoseState::NotLogged,
            },
            intake: found.map(|l| l.id.clone()),
        };
        for p in planned(&steps, day, &tz) {
            let found = logged.iter_mut().find(|l| !l.used && answers(l, &p));
            let found = found.map(|l| {
                l.used = true;
                &*l
            });
            out.push(row(p.step, p.at, p.approximate, p.dose, found));
        }
        // Logged against a plan that has since changed: still shown, once, on its own day.
        for l in logged.iter().filter(|l| !l.used) {
            let Some(at) = l.intake.planned_for else { continue };
            let Some(local) = dates::from_ms(at).map(|t| tz.to_datetime(t)) else { continue };
            let elsewhere = own_local(&l.intake).is_some_and(|own| own.date() != day && planned(&steps, own.date(), &tz).iter().any(|p| answers(l, p)));
            if local.date() != day || elsewhere {
                continue;
            }
            let step = steps.iter().find(|(s, _)| Some(&s.record.envelope.id) == l.intake.regimen.as_ref());
            let step = step.or_else(|| steps.iter().rev().find(|(_, b)| b.surely <= local)).or(steps.first());
            if let Some((step, b)) = step {
                if is_once(&step.regimen) && b.exact && b.surely.date() != day {
                    continue; // Shown on the day it was planned.
                }
                out.push(row(step, at, false, plan::dose_on(&step.regimen, b.exact.then_some(b.surely), day), Some(l)));
            }
        }
    }
    out.sort_by(|a, b| (a.planned_for, &a.name, &a.regimen).cmp(&(b.planned_for, &b.name, &b.regimen)));
    out
}

fn is_once(r: &Regimen) -> bool {
    matches!(r.schedule.as_ref().map(|s| &s.kind), Some(ScheduleKind::Once { .. }))
}

/// The planned time as the clock showed it where the dose was logged.
fn own_local(i: &Intake) -> Option<DateTime> {
    Some(dates::zone(i.happened_at.time_zone.as_deref()?)?.to_datetime(dates::from_ms(i.planned_for?)?))
}

/// The same moment, or the same clock time where it was logged, so that travelling does not turn a
/// taken dose into a missed one. The only intake of a `once` regimen always answers it.
fn answers(l: &Logged, p: &Planned) -> bool {
    if is_once(&p.step.regimen) && l.intake.regimen.as_ref() == Some(&p.step.record.envelope.id) {
        return true;
    }
    l.intake.planned_for == Some(p.at) || own_local(&l.intake) == Some(p.local)
}

fn planned<'a>(steps: &'a [(Step, Began)], day: Date, tz: &TimeZone) -> Vec<Planned<'a>> {
    let mut out = Vec::new();
    for (i, (step, b)) in steps.iter().enumerate() {
        let Some(s) = &step.regimen.schedule else { continue };
        if matches!(step.regimen.change, RegimenChange::Pause | RegimenChange::Stop) {
            continue;
        }
        let next = steps.get(i + 1);
        // A pause or stop on a vague past date may already apply; an ahead one is only a plan.
        let until = next.map(|(n, nb)| {
            let ends = matches!(n.regimen.change, RegimenChange::Pause | RegimenChange::Stop);
            if ends && !nb.vague_plan { nb.earliest.unwrap_or(b.surely).max(b.surely) } else { nb.surely }
        });
        let unclear = |at: DateTime| {
            next.is_some_and(|(n, nb)| {
                let changes = !matches!(n.regimen.change, RegimenChange::Pause | RegimenChange::Stop) && n.regimen.dose != step.regimen.dose;
                changes && nb.earliest.is_none_or(|e| e <= at)
            })
        };
        let from = &step.regimen.effective_from;
        let exact_time = from.precision == Precision::Minute;
        // An exact time was already converted to `tz`; a day alone is a day where the user was.
        let home = from.time_zone.as_deref().filter(|_| !exact_time).and_then(dates::zone);
        let began = b.exact.then_some(b.surely);
        for m in plan::moments(s, b, exact_time, home.as_ref().unwrap_or(tz), day, tz) {
            if until.is_none_or(|u| m.local < u) {
                let dose = if unclear(m.local) { None } else { plan::dose_on(&step.regimen, began, day) };
                out.push(Planned { step, local: m.local, at: m.at, approximate: m.approximate, dose });
            }
        }
    }
    out
}

pub(crate) fn join(terms: impl IntoIterator<Item = Term>) -> String {
    terms.into_iter().map(|t| t.text).collect::<Vec<_>>().join(" + ")
}

fn name(course: &Course, product: Option<&Id>, view: &dyn RecordView) -> String {
    let product = product.and_then(|id| view.get(id)).and_then(|r| match r.body {
        Body::Product { value } => Some(value),
        _ => None,
    });
    match product {
        Some(Product { brand: Some(brand), .. }) => brand.text,
        Some(p) if !p.ingredients.is_empty() => join(p.ingredients.into_iter().map(|i| i.name)),
        _ => join(course.ingredients.iter().cloned()),
    }
}
