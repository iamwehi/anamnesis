//! Rules 15 and 16, for whoever turns readings into daily summaries.
use super::dates;
use crate::model::*;

/// Below this share of the day, a summary is marked as having little data.
pub const LOW_COVERAGE_PERCENT: u8 = 50;

/// Rule 16: show this day as marked, and never fill it in. Unknown coverage is not low coverage.
pub fn has_low_coverage(summary: &DailySummary) -> bool {
    summary.coverage.is_some_and(|c| c < LOW_COVERAGE_PERCENT)
}

/// Whether the local day is over, or has passed `ends_at` ("HH:MM") when given. None when the day, the
/// zone or the time is not real.
pub fn day_is_over(day: &LocalDate, time_zone: &str, ends_at: Option<&str>, now: Timestamp) -> Option<bool> {
    let (day, zone) = (dates::date(day)?, dates::zone(time_zone)?);
    let end = match ends_at {
        Some(t) => day.to_datetime(dates::time(t)?),
        None => dates::add_days(day, 1)?.to_datetime(jiff::civil::Time::midnight()),
    };
    Some(dates::to_instant(end, &zone)? <= dates::from_ms(now)?)
}

/// A period for which one stream has readings. The end is not included.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct StreamSpan { pub stream: Id, pub priority: i32, pub began: Timestamp, pub ended: Timestamp }

/// Rule 15: which stream to use when. The larger `priority` wins wherever streams overlap, so nothing is
/// counted twice; equal priorities fall back to the stream ID, so every device picks the same one.
/// Gaps stay gaps. The result is ordered by time and never overlaps.
pub fn resolve_overlaps(spans: &[StreamSpan]) -> Vec<StreamSpan> {
    let mut edges: Vec<Timestamp> = spans.iter().flat_map(|s| [s.began, s.ended]).collect();
    edges.sort_unstable();
    edges.dedup();
    let mut out: Vec<StreamSpan> = Vec::new();
    for w in edges.windows(2) {
        let here = spans.iter().filter(|s| s.began <= w[0] && w[1] <= s.ended);
        let Some(best) = here.max_by(|a, b| a.priority.cmp(&b.priority).then_with(|| b.stream.cmp(&a.stream))) else { continue };
        match out.last_mut() {
            Some(last) if last.stream == best.stream && last.priority == best.priority && last.ended == w[0] => last.ended = w[1],
            _ => out.push(StreamSpan { stream: best.stream.clone(), priority: best.priority, began: w[0], ended: w[1] }),
        }
    }
    out
}
