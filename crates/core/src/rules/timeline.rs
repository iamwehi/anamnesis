//! Puts the regimens of a course in order, including ones recorded late or with vague dates.
use super::{RecordView, dates, history::facts};
use crate::model::*;
use jiff::{civil::DateTime, tz::TimeZone};

#[derive(Debug, Clone)]
pub(crate) struct Step {
    pub record: Record,
    pub regimen: Regimen,
}

pub(crate) fn regimens_of(course: &str, view: &dyn RecordView) -> Vec<Step> {
    let steps = facts(view, RecordKind::Regimen)
        .into_iter()
        .filter_map(|record| match &record.body {
            Body::Regimen { value } if value.course == course => Some(Step { regimen: value.clone(), record }),
            _ => None,
        })
        .collect();
    in_order(steps)
}

/// Oldest first.
///
/// `start` is always first and `stop` always last, which `validate` guarantees is possible (rule 7).
/// The rest go by the earliest moment they can mean, then by when they were recorded. One with an
/// unknown date goes after those already recorded when it was written.
fn in_order(mut steps: Vec<Step>) -> Vec<Step> {
    let recorded = |s: &Step| (s.record.envelope.first_recorded_at, s.record.envelope.id.clone());
    let rank = |s: &Step| match s.regimen.change {
        RegimenChange::Start => 0,
        RegimenChange::Stop => 2,
        _ => 1,
    };
    steps.sort_by_cached_key(|s| (rank(s), dates::start(&s.regimen.effective_from).map(|r| r.lo), recorded(s)));
    let (undated, mut out): (Vec<_>, Vec<_>) =
        steps.into_iter().partition(|s| rank(s) == 1 && dates::start(&s.regimen.effective_from).is_none());
    for step in undated {
        let after = out.iter().rposition(|o| rank(o) == 0 || (rank(o) == 1 && recorded(o) <= recorded(&step)));
        out.insert(after.map_or(0, |i| i + 1), step);
    }
    out
}

/// When a regimen began, seen from the local time of `tz`.
///
/// People record vague dates about things that have already happened. So a change recorded during or
/// after the period it names is taken to be in force from the day it was recorded at the latest.
/// One recorded before its period ("from June") is a plan, sure only once the period is nearly over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Began {
    /// Earliest possible. None when the date is unknown.
    pub earliest: Option<DateTime>,
    /// In force from here on, whatever the exact date was.
    pub surely: DateTime,
    /// The day itself is known, so days can be counted from it.
    pub exact: bool,
    /// A vague date that was still ahead when it was recorded.
    pub vague_plan: bool,
}

/// `slack_days` allows for not knowing the user's time zone when reading `first_recorded_at`.
fn began(step: &Step, tz: &TimeZone, slack_days: i64) -> Option<Began> {
    let recorded = midnight(tz.to_datetime(dates::from_ms(step.record.envelope.first_recorded_at)?));
    let from = &step.regimen.effective_from;
    let Some(range) = dates::start_in(from, tz) else {
        return Some(Began { earliest: None, surely: recorded, exact: false, vague_plan: false });
    };
    if matches!(from.precision, Precision::Minute | Precision::Day) {
        return Some(Began { earliest: Some(range.lo), surely: range.lo, exact: true, vague_plan: false });
    }
    let ahead = dates::add_days(recorded.date(), slack_days)? < range.lo.date();
    let surely = if ahead { midnight(range.hi) } else { recorded.clamp(range.lo, midnight(range.hi)) };
    Some(Began { earliest: Some(range.lo), surely, exact: false, vague_plan: ahead })
}

/// The regimens of a course in order, each with when it began. Neighbours narrow each other down: a
/// start of unknown date came before the increase that is dated.
pub(crate) fn dated(steps: Vec<Step>, tz: &TimeZone, slack_days: i64) -> Vec<(Step, Began)> {
    let mut out: Vec<(Step, Began)> = steps.into_iter().filter_map(|s| began(&s, tz, slack_days).map(|b| (s, b))).collect();
    let mut latest: Option<DateTime> = None;
    for (_, b) in &mut out {
        b.earliest = b.earliest.max(latest);
        if b.exact {
            b.surely = b.surely.max(b.earliest.unwrap_or(b.surely));
        }
        latest = b.earliest;
    }
    for i in (0..out.len().saturating_sub(1)).rev() {
        let next = out[i + 1].1.surely;
        if !out[i].1.exact {
            out[i].1.surely = out[i].1.surely.min(next);
        }
    }
    for i in 1..out.len() {
        out[i].1.surely = out[i].1.surely.max(out[i - 1].1.surely);
    }
    out
}

fn midnight(at: DateTime) -> DateTime {
    at.date().to_datetime(jiff::civil::Time::midnight())
}
