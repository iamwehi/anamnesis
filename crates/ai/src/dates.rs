//! Calendar arithmetic on `YYYY-MM-DD` and checks on dates a model read.
use crate::text::Text;
use anamnesis_core::model::{FuzzyDate, Precision};

/// Days since 1970-01-01 (Howard Hinnant's civil calendar algorithm).
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, doy - (153 * mp + 2) / 5 + 1)
}
fn parts(date: &str) -> Option<Vec<i64>> {
    let parts: Vec<i64> = date.split('-').map(|p| p.parse().ok()).collect::<Option<_>>()?;
    let ok = match parts[..] {
        [y] => y > 1800,
        [y, m] => y > 1800 && (1..=12).contains(&m),
        [y, m, d] => y > 1800 && (1..=12).contains(&m) && civil(days(y, m, d)) == (y, m, d),
        _ => false,
    };
    ok.then_some(parts)
}

pub fn minus_days(date: &str, n: i64) -> Option<String> {
    let [y, m, d] = parts(date)?[..] else { return None };
    let (y, m, d) = civil(days(y, m, d) - n);
    Some(format!("{y:04}-{m:02}-{d:02}"))
}
/// Midnight UTC, in milliseconds.
pub fn to_millis(date: &str) -> Option<i64> {
    let [y, m, d] = parts(date)?[..] else { return None };
    Some(days(y, m, d) * 86_400_000)
}
pub fn from_millis(ms: i64) -> String {
    let (y, m, d) = civil(ms.div_euclid(86_400_000));
    let minute = ms.rem_euclid(86_400_000) / 60_000;
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02} UTC", minute / 60, minute % 60)
}

const MONTHS: [&str; 12] = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
/// English month named in the text, 1 to 12.
pub fn month_named(text: &str) -> Option<i64> {
    const FULL: [&str; 12] =
        ["january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november", "december"];
    let norm = Text::new(text);
    let mut words = norm.norm().split(|c: char| !c.is_alphabetic());
    words.find_map(|w| (0..12).find(|&i| w == FULL[i] || w == MONTHS[i] || (i == 8 && w == "sept"))).map(|i| i as i64 + 1)
}

pub struct Checked {
    pub date: FuzzyDate,
    /// The words can be read as another date too.
    pub ambiguous: bool,
}

/// Accept the model's reading `iso` only if `written` can mean it.
pub fn check(written: &str, iso: &str) -> Option<Checked> {
    let parts = parts(iso)?;
    let text = Text::new(written);
    let tokens: Vec<i64> = text.norm().split(|c: char| !c.is_ascii_digit()).filter_map(|t| t.parse().ok()).collect();
    let mut rest = tokens.clone();
    let mut take = |ok: &dyn Fn(i64) -> bool| rest.iter().position(|t| ok(*t)).map(|i| rest.remove(i)).is_some();
    let y = parts[0];
    // Thai documents use the Buddhist year.
    if !(take(&|t| t == y || t == y + 543) || take(&|t| t < 100 && (t == y % 100 || t == (y + 543) % 100))) {
        return None;
    }
    let mut ambiguous = false;
    if let Some(&m) = parts.get(1) {
        match month_named(written) {
            Some(named) if named != m => return None,
            Some(_) => {}
            None if take(&|t| t == m) => {
                let year_first = tokens.first().is_some_and(|t| *t > 31);
                ambiguous = !year_first && parts.get(2).is_some_and(|&d| d <= 12 && d != m);
            }
            // A month name in another language, or no month at all.
            None if text.norm().contains(char::is_alphabetic) => ambiguous = true,
            None => return None,
        }
    }
    if let Some(&d) = parts.get(2)
        && !take(&|t| t == d)
    {
        return None;
    }
    let (start, precision) = match parts[..] {
        [y, m, d] => (format!("{y:04}-{m:02}-{d:02}"), Precision::Day),
        [y, m] => (format!("{y:04}-{m:02}"), Precision::Month),
        _ => (format!("{y:04}"), Precision::Year),
    };
    Some(Checked { date: FuzzyDate { start: Some(start), end: None, precision, time_zone: None }, ambiguous })
}

pub fn unknown() -> FuzzyDate {
    FuzzyDate { start: None, end: None, precision: Precision::Unknown, time_zone: None }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calendar() {
        assert_eq!(to_millis("1970-01-01"), Some(0));
        assert_eq!(minus_days("2026-03-01", 1).as_deref(), Some("2026-02-28"));
        assert_eq!(minus_days("2024-03-01", 1).as_deref(), Some("2024-02-29"));
        assert_eq!(from_millis(1_772_485_200_000), "2026-03-02 21:00 UTC");
        assert_eq!(to_millis("2026-02-30"), None);
    }

    #[test]
    fn dates_must_match_the_words() {
        let ok = |w: &str, iso: &str| check(w, iso).map(|c| c.ambiguous);
        assert_eq!(ok("10 March 2026", "2026-03-10"), Some(false));
        assert_eq!(ok("2026-03-10", "2026-03-10"), Some(false));
        assert_eq!(ok("03/04/2026", "2026-04-03"), Some(true));
        assert_eq!(ok("23/04/26", "2026-04-23"), Some(false));
        assert_eq!(ok("10 มีนาคม 2569", "2026-03-10"), Some(true));
        assert_eq!(ok("10 March 2026", "2026-04-10"), None);
        assert_eq!(ok("10 March 2026", "2025-03-10"), None);
        assert_eq!(ok("in six months", "2026-09-10"), None);
        assert_eq!(ok("March 2026", "2026-03-01"), None);
    }
}
