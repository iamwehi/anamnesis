//! Dates as people remember them, turned into the range of moments they can mean.
use crate::model::{Decimal, FuzzyDate, Precision, Timestamp};
use jiff::civil::{Date, DateTime, Time};
use jiff::{Timestamp as Instant, ToSpan, tz::TimeZone};
use std::cmp::Ordering;

/// First and last minute that a date can mean, in the local time it was written in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Range {
    pub lo: DateTime,
    pub hi: DateTime,
}

fn digits(s: &str) -> Option<i16> {
    (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok())?
}

/// Strict `YYYY-MM-DD`.
pub(crate) fn date(s: &str) -> Option<Date> {
    if s.len() != 10 || !s.is_ascii() || &s[4..5] != "-" || &s[7..8] != "-" {
        return None;
    }
    Date::new(digits(&s[..4])?, i8::try_from(digits(&s[5..7])?).ok()?, i8::try_from(digits(&s[8..])?).ok()?).ok()
}

/// Strict 24-hour `HH:MM`.
pub(crate) fn time(s: &str) -> Option<Time> {
    if s.len() != 5 || !s.is_ascii() || &s[2..3] != ":" {
        return None;
    }
    Time::new(i8::try_from(digits(&s[..2])?).ok()?, i8::try_from(digits(&s[3..])?).ok()?, 0, 0).ok()
}

/// One end of a `FuzzyDate`, which must be shortened exactly to `precision`.
fn point(s: &str, precision: Precision) -> Option<Range> {
    let days = |from: Date, to: Date| Range { lo: from.at(0, 0, 0, 0), hi: to.at(23, 59, 0, 0) };
    let month = |s: &str| date(&format!("{s}-01"));
    Some(match precision {
        Precision::Minute => {
            let (d, t) = s.split_once('T')?;
            let at = date(d)?.to_datetime(time(t)?);
            Range { lo: at, hi: at }
        }
        Precision::Day => date(s).map(|d| days(d, d))?,
        Precision::Month => month(s).map(|d| days(d, d.last_of_month()))?,
        Precision::Season => {
            let first = month(s)?;
            days(first, first.checked_add(2.months()).ok()?.last_of_month())
        }
        Precision::Year => date(&format!("{s}-01-01")).map(|d| days(d, d.last_of_year()))?,
        Precision::Unknown => return None,
    })
}

/// When it began. None when unknown or not readable.
pub(crate) fn start(f: &FuzzyDate) -> Option<Range> {
    point(f.start.as_deref()?, f.precision)
}
/// When it ended, if an end was given.
pub(crate) fn end(f: &FuzzyDate) -> Option<Range> {
    point(f.end.as_deref()?, f.precision)
}

/// Everything wrong with how a date is written.
pub(crate) fn problem(f: &FuzzyDate) -> Option<&'static str> {
    if f.time_zone.as_deref().is_some_and(|z| zone(z).is_none()) {
        return Some("the time zone is not a known IANA name");
    }
    if f.precision == Precision::Unknown {
        return (f.start.is_some() || f.end.is_some()).then_some("a date of unknown precision has no start or end");
    }
    let Some(s) = f.start.as_deref() else { return Some("a start is needed unless the date is unknown") };
    let Some(s) = point(s, f.precision) else { return Some("the start does not match its precision, or is not a real date") };
    match f.end.as_deref().map(|e| point(e, f.precision)) {
        Some(None) => Some("the end does not match its precision, or is not a real date"),
        Some(Some(e)) if e.lo < s.lo => Some("the end is before the start"),
        _ => None,
    }
}

/// True only when every reading of `a` starts before every reading of `b`.
pub(crate) fn surely_before(a: &FuzzyDate, b: &FuzzyDate) -> bool {
    if let (Some(x), Some(y)) = (instant(a), instant(b)) {
        return x < y;
    }
    matches!((start(a), start(b)), (Some(x), Some(y)) if x.hi < y.lo)
}

fn instant(f: &FuzzyDate) -> Option<Instant> {
    if f.precision != Precision::Minute {
        return None;
    }
    to_instant(start(f)?.lo, &zone(f.time_zone.as_deref()?)?)
}

/// The start in the local time of `tz`. Only exact times that name their zone need converting.
pub(crate) fn start_in(f: &FuzzyDate, tz: &TimeZone) -> Option<Range> {
    match instant(f) {
        Some(at) => {
            let at = tz.to_datetime(at);
            Some(Range { lo: at, hi: at })
        }
        None => start(f),
    }
}

/// Looks up the bundled database only.
pub(crate) fn zone(name: &str) -> Option<TimeZone> {
    TimeZone::get(name).ok()
}

/// Wall-clock time to a moment. A time skipped by a clock change moves forward by the gap;
/// a repeated time means its first occurrence.
pub(crate) fn to_instant(at: DateTime, tz: &TimeZone) -> Option<Instant> {
    tz.to_ambiguous_timestamp(at).compatible().ok()
}

pub(crate) fn from_ms(ms: Timestamp) -> Option<Instant> {
    Instant::from_millisecond(ms).ok()
}

pub(crate) fn days_between(from: Date, to: Date) -> i64 {
    from.until(to).map_or(0, |s| i64::from(s.get_days()))
}
pub(crate) fn add_days(d: Date, n: i64) -> Option<Date> {
    d.checked_add(jiff::Span::new().try_days(n).ok()?).ok()
}

/// A plain decimal number, as FHIR and people write it: no exponent, no leading zeros, "." as separator.
pub(crate) fn is_decimal(s: &str) -> bool {
    let body = s.strip_prefix('-').unwrap_or(s);
    let (whole, frac) = body.split_once('.').map_or((body, None), |(w, f)| (w, Some(f)));
    let number = |x: &str| !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit());
    s.len() <= 40 && number(whole) && (whole == "0" || !whole.starts_with('0')) && frac.is_none_or(number)
}

/// Compares two valid decimals without rounding.
pub(crate) fn compare(a: &Decimal, b: &Decimal) -> Ordering {
    fn parts(s: &str) -> (bool, &str, &str) {
        let body = s.strip_prefix('-').unwrap_or(s);
        let (whole, frac) = body.split_once('.').unwrap_or((body, ""));
        let (whole, frac) = (whole.trim_start_matches('0'), frac.trim_end_matches('0'));
        (s.starts_with('-') && !(whole.is_empty() && frac.is_empty()), whole, frac)
    }
    let ((an, aw, af), (bn, bw, bf)) = (parts(a), parts(b));
    let size = aw.len().cmp(&bw.len()).then_with(|| aw.cmp(bw)).then_with(|| af.cmp(bf));
    match (an, bn) {
        (false, true) => Ordering::Greater,
        (true, false) => Ordering::Less,
        (false, false) => size,
        (true, true) => size.reverse(),
    }
}
pub(crate) fn is_positive(d: &Decimal) -> bool {
    compare(d, &"0".to_string()) == Ordering::Greater
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decimals() {
        for ok in ["0", "0.50", "-1.2", "120", "10.0"] {
            assert!(is_decimal(ok), "{ok}");
        }
        for bad in ["", "-", ".5", "5.", "1e3", "0,5", "007", "20-40", "?", "NaN", " 1", "+1", "1.2.3"] {
            assert!(!is_decimal(bad), "{bad}");
        }
        let c = |a: &str, b: &str| compare(&a.into(), &b.into());
        assert_eq!(c("0.5", "0.50"), Ordering::Equal);
        assert_eq!(c("9", "10"), Ordering::Less);
        assert_eq!(c("0.09", "0.1"), Ordering::Less);
        assert_eq!(c("-2", "-1"), Ordering::Less);
        assert_eq!(c("-0.0", "0"), Ordering::Equal);
        assert!(!is_positive(&"0.00".into()));
    }

    #[test]
    fn precision_is_exact() {
        let f = |s: &str, precision| FuzzyDate { start: Some(s.into()), end: None, precision, time_zone: None };
        for (s, p) in [("2019", Precision::Year), ("2019-03", Precision::Season), ("2026-06", Precision::Month), ("2024-02-29", Precision::Day), ("2026-03-02T21:00", Precision::Minute)] {
            assert_eq!(problem(&f(s, p)), None, "{s}");
        }
        for (s, p) in [("2019-01", Precision::Year), ("2026", Precision::Month), ("2026-02-29", Precision::Day), ("2026-3-2", Precision::Day), ("2026-03-02 21:00", Precision::Minute), ("2026-03-02T21:00:00", Precision::Minute), ("2026-03-02T24:00", Precision::Minute), ("2026", Precision::Unknown), ("２０２６", Precision::Year)] {
            assert!(problem(&f(s, p)).is_some(), "{s}");
        }
        let winter = start(&f("2025-12", Precision::Season)).unwrap();
        assert_eq!(winter.hi.date(), date("2026-02-28").unwrap());
    }

    #[test]
    fn zones_come_from_the_bundle() {
        assert!(zone("Asia/Ho_Chi_Minh").is_some());
        assert!(zone("Mars/Olympus").is_none());
    }
}
