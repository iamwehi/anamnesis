//! Turns a schedule into the doses planned on one day.
use super::{dates, timeline::Began};
use crate::model::*;
use jiff::civil::{Date, DateTime, Time};
use jiff::tz::TimeZone;

/// Stand-in times, always reported as approximate.
const NO_TIME: Time = Time::constant(8, 0, 0, 0);
fn meal_time(meal: Meal) -> Time {
    match meal {
        Meal::Breakfast => Time::constant(8, 0, 0, 0),
        Meal::Lunch => Time::constant(12, 0, 0, 0),
        Meal::Dinner => Time::constant(18, 0, 0, 0),
        Meal::Bedtime => Time::constant(22, 0, 0, 0),
    }
}
/// About a century of days: more than any schedule, and a bound on counting.
const MAX_DAYS: i64 = 40_000;

/// One planned time of day.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Slot {
    pub time: Time,
    pub approximate: bool,
}

/// How many calendar days a schedule lasts, counted from the day it began.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Length {
    Open,
    Days(i64),
    /// It ends, but the end cannot be worked out without the exact day it began.
    Unsure,
}

fn slots(times: &[String]) -> Vec<Slot> {
    if times.is_empty() {
        return vec![Slot { time: NO_TIME, approximate: true }];
    }
    let mut out: Vec<Slot> = times.iter().filter_map(|t| dates::time(t)).map(|time| Slot { time, approximate: false }).collect();
    out.sort_by_key(|s| s.time);
    out
}

fn weekday(d: Date) -> Weekday {
    use jiff::civil::Weekday as W;
    match d.weekday() {
        W::Monday => Weekday::Monday,
        W::Tuesday => Weekday::Tuesday,
        W::Wednesday => Weekday::Wednesday,
        W::Thursday => Weekday::Thursday,
        W::Friday => Weekday::Friday,
        W::Saturday => Weekday::Saturday,
        W::Sunday => Weekday::Sunday,
    }
}

/// True when the doses depend on counting days from the start, so a vague start date gives no plan.
fn counts_days(s: &Schedule) -> bool {
    match s.kind {
        ScheduleKind::Once { .. } | ScheduleKind::Cycle { .. } | ScheduleKind::Steps { .. } => true,
        ScheduleKind::IntervalDays { every, .. } => every > 1,
        _ => false,
    }
}

/// The app should ask for the exact day this regimen began: without it, some or all doses cannot be
/// planned, because the day of a cycle, taper, interval or limited course would be a guess.
pub fn needs_exact_start(regimen: &Regimen) -> bool {
    let exact = matches!(regimen.effective_from.precision, Precision::Day | Precision::Minute);
    let limited = |s: &Schedule| matches!(s.end, Some(ScheduleEnd::AfterDays { .. } | ScheduleEnd::AfterDoses { .. }));
    !exact && regimen.schedule.as_ref().is_some_and(|s| counts_days(s) || limited(s))
}

/// Clock-time slots `n` days after the start, on `day`. Hourly and as-needed schedules have none.
/// `began` is None when the exact day is unknown.
fn slots_on(s: &Schedule, began: Option<DateTime>, exact_time: bool, day: Date) -> Vec<Slot> {
    let n = match began {
        Some(b) => dates::days_between(b.date(), day),
        None if counts_days(s) => return vec![],
        None => 0,
    };
    if n < 0 {
        return vec![];
    }
    match &s.kind {
        ScheduleKind::Once { time } if n == 0 => match (time, began) {
            (None, Some(b)) if exact_time => vec![Slot { time: b.time(), approximate: false }],
            _ => slots(time.as_slice()),
        },
        ScheduleKind::Daily { times, meals } if times.is_empty() && !meals.is_empty() => {
            let mut out: Vec<Slot> = meals.iter().map(|m| Slot { time: meal_time(*m), approximate: true }).collect();
            out.sort_by_key(|s| s.time);
            out
        }
        ScheduleKind::Daily { times, .. } => slots(times),
        ScheduleKind::IntervalDays { every, times } if *every > 0 && n % i64::from(*every) == 0 => slots(times),
        ScheduleKind::Weekly { days, times } if days.contains(&weekday(day)) => slots(times),
        ScheduleKind::Cycle { days_on, days_off, times } => {
            let (on, all) = (i64::from(*days_on), i64::from(*days_on) + i64::from(*days_off));
            if all > 0 && n % all < on { slots(times) } else { vec![] }
        }
        ScheduleKind::Steps { steps, times } if step_at(steps, n).is_some() => slots(times),
        _ => vec![],
    }
}

/// The taper step in force `n` days after the start. After the last one there is none.
fn step_at(steps: &[DoseStep], n: i64) -> Option<&DoseStep> {
    let mut end = 0;
    steps.iter().find(|s| {
        end += i64::from(s.days);
        n < end
    })
}

/// The dose on `day`. Never carried over from another regimen or step (rule 5).
pub(crate) fn dose_on(r: &Regimen, began: Option<DateTime>, day: Date) -> Option<Quantity> {
    match r.schedule.as_ref().map(|s| &s.kind) {
        Some(ScheduleKind::Steps { steps, .. }) => step_at(steps, dates::days_between(began?.date(), day)).map(|s| s.dose.clone()),
        _ => r.dose.clone(),
    }
}

/// Slots from the start up to, not including, `day`.
fn slots_before(s: &Schedule, began: DateTime, exact_time: bool, day: Date) -> u64 {
    let mut count = 0;
    let mut d = began.date();
    while d < day {
        count += slots_on(s, Some(began), exact_time, d).iter().filter(|x| d.to_datetime(x.time) >= began).count() as u64;
        match d.tomorrow() {
            Ok(next) => d = next,
            Err(_) => break,
        }
    }
    count
}

pub(crate) fn length(s: &Schedule, b: &Began, exact_time: bool) -> Length {
    let own = match &s.kind {
        ScheduleKind::Once { .. } => Length::Days(1),
        ScheduleKind::Steps { steps, .. } => Length::Days(steps.iter().map(|x| i64::from(x.days)).sum()),
        _ => Length::Open,
    };
    let given = match &s.end {
        Some(ScheduleEnd::AfterDays { days }) => Length::Days(i64::from(*days)),
        Some(ScheduleEnd::AfterDoses { doses }) => after_doses(s, b, exact_time, *doses),
        // A date needs no counting; see `Limits`.
        Some(ScheduleEnd::On { .. }) | None => Length::Open,
    };
    match (own, given) {
        (Length::Days(a), Length::Days(b)) => Length::Days(a.min(b)),
        (Length::Open, x) | (x, Length::Open) => x,
        _ => Length::Unsure,
    }
}

fn after_doses(s: &Schedule, b: &Began, exact_time: bool, doses: u32) -> Length {
    let doses = i64::from(doses.max(1));
    match &s.kind {
        // Nothing is planned, so there is nothing to count.
        ScheduleKind::AsNeeded { .. } => Length::Open,
        ScheduleKind::IntervalHours { every } => {
            let hours = (doses - 1) * i64::from(*every);
            let first = if exact_time { b.surely.hour() } else { NO_TIME.hour() };
            Length::Days((i64::from(first) + hours) / 24 + 1)
        }
        _ if b.exact => {
            let (mut count, mut day) = (0, b.surely.date());
            for n in 1..=MAX_DAYS {
                count += slots_on(s, Some(b.surely), exact_time, day).iter().filter(|x| day.to_datetime(x.time) >= b.surely).count() as i64;
                if count >= doses {
                    return Length::Days(n);
                }
                let Ok(next) = day.tomorrow() else { break };
                day = next;
            }
            Length::Open
        }
        ScheduleKind::Daily { times, meals } => {
            let per_day = if times.is_empty() { meals.len() } else { times.len() }.max(1) as i64;
            Length::Days((doses + per_day - 1) / per_day)
        }
        _ => Length::Unsure,
    }
}

/// The last day of a schedule: the earliest and the latest it can be. None when open.
pub(crate) struct Limits {
    /// Doses are surely still planned up to this day. None: not sure on any day.
    pub surely_until: Option<Date>,
    /// The schedule is surely over after this day. None: cannot tell.
    pub over_after: Option<Date>,
}

pub(crate) fn limits(s: &Schedule, b: &Began, exact_time: bool) -> Limits {
    let last = |from: Date, days: i64| dates::add_days(from, days.min(i64::from(i32::MAX)) - 1).unwrap_or(Date::MAX);
    let mut l = match length(s, b, exact_time) {
        Length::Open => Limits { surely_until: Some(Date::MAX), over_after: None },
        Length::Days(n) => Limits { surely_until: b.earliest.map(|e| last(e.date(), n)), over_after: Some(last(b.surely.date(), n)) },
        Length::Unsure => Limits { surely_until: None, over_after: None },
    };
    if let Some(on) = match &s.end {
        Some(ScheduleEnd::On { date }) => dates::date(date),
        _ => None,
    } {
        l.surely_until = l.surely_until.map(|d| d.min(on));
        l.over_after = Some(l.over_after.map_or(on, |d| d.min(on)));
    }
    l
}

/// First moment of an hourly schedule, and whether its clock time is a guess.
fn hourly_anchor(b: &Began, exact_time: bool) -> (DateTime, bool) {
    if exact_time { (b.surely, false) } else { (b.surely.date().to_datetime(NO_TIME), true) }
}

/// One planned moment of a day.
pub(crate) struct Moment {
    /// Clock time in the zone the day is seen from.
    pub local: DateTime,
    pub at: Timestamp,
    pub approximate: bool,
}

/// Everything a schedule plans on `day`, as seen in `tz`. `home` is the zone its start day was in.
pub(crate) fn moments(s: &Schedule, b: &Began, exact_time: bool, home: &TimeZone, day: Date, tz: &TimeZone) -> Vec<Moment> {
    if limits(s, b, exact_time).surely_until.is_none_or(|last| day > last) {
        return vec![];
    }
    let most = match s.end {
        Some(ScheduleEnd::AfterDoses { doses }) => Some(u64::from(doses)),
        _ => None,
    };
    if let ScheduleKind::IntervalHours { every } = s.kind {
        return hourly(b, exact_time, i64::from(every), most, home, day, tz).unwrap_or_default();
    }
    let began = b.exact.then_some(b.surely);
    // With a vague start, `limits` has already kept to the days that surely count.
    let left = match (most, began) {
        (Some(most), Some(from)) => most.saturating_sub(slots_before(s, from, exact_time, day)),
        _ => u64::MAX,
    };
    let once = matches!(s.kind, ScheduleKind::Once { .. });
    slots_on(s, began, exact_time, day)
        .into_iter()
        .filter(|x| once || day.to_datetime(x.time) >= b.surely)
        .take(usize::try_from(left).unwrap_or(usize::MAX))
        .filter_map(|x| {
            let local = day.to_datetime(x.time);
            Some(Moment { local, at: dates::to_instant(local, tz)?.as_millisecond(), approximate: x.approximate })
        })
        .collect()
}

/// Every N real hours from the first one.
fn hourly(b: &Began, exact_time: bool, every: i64, most: Option<u64>, home: &TimeZone, day: Date, tz: &TimeZone) -> Option<Vec<Moment>> {
    if every < 1 {
        return None;
    }
    let (first, approximate) = hourly_anchor(b, exact_time);
    let anchor = dates::to_instant(first, if exact_time { tz } else { home })?.as_millisecond();
    let from = dates::to_instant(day.at(0, 0, 0, 0), tz)?.as_millisecond();
    let to = dates::to_instant(day.tomorrow().ok()?.at(0, 0, 0, 0), tz)?.as_millisecond();
    let gap = every * 3_600_000;
    let mut n = if from <= anchor { 0 } else { (from - anchor + gap - 1) / gap };
    let mut out = Vec::new();
    while anchor + n * gap < to && most.is_none_or(|most| (n as u64) < most) {
        let at = anchor + n * gap;
        out.push(Moment { local: tz.to_datetime(dates::from_ms(at)?), at, approximate });
        n += 1;
    }
    Some(out)
}
