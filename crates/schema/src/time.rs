//! Dates, zones and moments. Zone rules are the ones compiled into the program, so every device computes the same.
use crate::{Moment, Result, bad};
use jiff::{Timestamp, civil, tz::TimeZone, tz::TimeZoneDatabase};
use std::sync::LazyLock;

static ZONES: LazyLock<TimeZoneDatabase> = LazyLock::new(TimeZoneDatabase::bundled);

/// IANA names only: no POSIX strings, offsets or paths.
pub fn zone(name: &str) -> Option<TimeZone> {
    ZONES.get(name).ok().filter(|z| z.iana_name().is_some_and(|n| n == name))
}

fn digits(s: &str, pattern: &str) -> bool {
    s.len() == pattern.len()
        && s.bytes().zip(pattern.bytes()).all(|(c, p)| if p == b'0' { c.is_ascii_digit() } else { c == p })
}

pub fn utc(s: &str) -> Option<Timestamp> {
    digits(s, "0000-00-00T00:00:00Z").then(|| s.parse().ok()).flatten()
}
pub fn date(s: &str) -> Option<civil::Date> {
    digits(s, "0000-00-00").then(|| s.parse().ok()).flatten()
}
pub fn local(s: &str) -> Option<civil::DateTime> {
    if digits(s, "0000-00-00T00:00") {
        return format!("{s}:00").parse().ok();
    }
    digits(s, "0000-00-00T00:00:00").then(|| s.parse().ok()).flatten()
}
pub fn hhmm(s: &str) -> Option<civil::Time> {
    if !digits(s, "00:00") {
        return None;
    }
    let (h, m) = (s[..2].parse().ok()?, s[3..].parse().ok()?);
    civil::Time::new(h, m, 0, 0).ok()
}
/// The first day a partial date can mean.
pub fn partial_date(s: &str) -> Option<civil::Date> {
    if digits(s, "0000") {
        date(&format!("{s}-01-01"))
    } else if digits(s, "0000-00") {
        date(&format!("{s}-01"))
    } else {
        date(s)
    }
}

/// Splits a slot ID into the regimen and the planned local time.
pub fn slot(s: &str) -> Option<([u8; 16], civil::DateTime)> {
    let (regimen, at) = s.split_once('/')?;
    if regimen.bytes().any(|b| b.is_ascii_uppercase()) || !digits(at, "0000-00-00T00:00") {
        return None;
    }
    let mut id = [0; 16];
    hex::decode_to_slice(regimen, &mut id).ok()?;
    Some((id, local(at)?))
}
pub fn slot_id(regimen: &[u8; 16], at: civil::DateTime) -> String {
    format!("{}/{}", hex::encode(regimen), at.strftime("%Y-%m-%dT%H:%M"))
}

pub fn utc_text(t: Timestamp) -> String {
    t.strftime("%Y-%m-%dT%H:%M:%SZ").to_string()
}

impl Moment {
    pub fn new(at: Timestamp, zone_name: &str) -> Result<Self> {
        let Some(tz) = zone(zone_name) else { return bad("zone", "unknown time zone") };
        let Ok(at) = Timestamp::from_second(at.as_second()) else { return bad("instant", "time out of range") };
        Ok(Self {
            instant: utc_text(at),
            zone: zone_name.into(),
            local: tz.to_datetime(at).strftime("%Y-%m-%dT%H:%M:%S").to_string(),
            extra: Default::default(),
        })
    }

    /// A time as a person reads it on a clock. A skipped time moves forward, a repeated one is the first.
    pub fn from_local(at: civil::DateTime, zone_name: &str) -> Result<Self> {
        let Some(tz) = zone(zone_name) else { return bad("zone", "unknown time zone") };
        match tz.to_timestamp(at) {
            Ok(t) => Self::new(t, zone_name),
            Err(_) => bad("local", "time out of range"),
        }
    }

    pub fn timestamp(&self) -> Option<Timestamp> {
        utc(&self.instant)
    }

    /// `local` in `zone` must be `instant`.
    pub fn is_consistent(&self) -> bool {
        match (self.timestamp(), zone(&self.zone), local(&self.local)) {
            (Some(t), Some(z), Some(l)) => z.to_datetime(t) == l,
            _ => false,
        }
    }
}
