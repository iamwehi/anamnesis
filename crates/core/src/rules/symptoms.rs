//! Rules 20 and 21: figures worked out from symptom entries, never stored.
use super::{RecordView, SymptomStats, dates, history::facts};
use crate::model::*;
use std::collections::BTreeMap;

/// Inclusive range of local days (rule 21).
///
/// - A day counts as logged when it has any entry, even one without a severity. Days without one are
///   never treated as symptom-free (rule 20).
/// - `average` is the mean of the daily means, so a day logged ten times weighs as much as one logged
///   once, and `days_logged` says how many days are behind it.
/// - An entry with an end counts on every day it covers. One dated only to a month, season or year
///   belongs to no day and is left out.
/// - `current` is the severity of the latest entry in the range that has one.
pub fn symptom_stats(symptom: &str, from: &str, to: &str, view: &dyn RecordView) -> SymptomStats {
    let mut stats = SymptomStats { current: None, average: None, worst: None, days_logged: 0, days_in_range: 0 };
    let (Some(from), Some(to)) = (dates::date(from), dates::date(to)) else { return stats };
    if from > to {
        return stats;
    }
    stats.days_in_range = u32::try_from(dates::days_between(from, to) + 1).unwrap_or(u32::MAX);
    let mut days: BTreeMap<_, Vec<u8>> = BTreeMap::new();
    let mut latest = None;
    for r in facts(view, RecordKind::SymptomEntry) {
        let Body::SymptomEntry { value: v } = r.body else { continue };
        if v.symptom != symptom || !matches!(v.happened_at.precision, Precision::Minute | Precision::Day) {
            continue;
        }
        let Some(start) = dates::start(&v.happened_at) else { continue };
        let end = dates::end(&v.happened_at).unwrap_or(start);
        let (first, last) = (start.lo.date().max(from), end.lo.date().min(to));
        if first > last {
            continue;
        }
        let severity = v.severity.filter(|s| *s <= 10);
        let mut day = first;
        while day <= last {
            days.entry(day).or_default().extend(severity);
            let Ok(next) = day.tomorrow() else { break };
            day = next;
        }
        if let Some(severity) = severity {
            stats.worst = stats.worst.max(Some(severity));
            latest = latest.max(Some((end.lo, start.lo, r.envelope.recorded_at, r.envelope.id, severity)));
        }
    }
    stats.current = latest.map(|l| l.4);
    stats.days_logged = u32::try_from(days.len()).unwrap_or(u32::MAX);
    let means: Vec<f64> = days
        .values()
        .filter(|s| !s.is_empty())
        .map(|s| s.iter().copied().map(f64::from).sum::<f64>() / s.len() as f64)
        .collect();
    if !means.is_empty() {
        stats.average = Some(means.iter().sum::<f64>() / means.len() as f64);
    }
    stats
}
