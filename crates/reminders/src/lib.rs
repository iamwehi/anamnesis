//! Section 11: from plans to a list of notifications for the platform, and the times of the alerts for caregivers.
//! No I/O; the clock and the zone come from the caller. Nothing here judges a dose, and nothing says "missed".
use hl_log::{Slot, State};
use hl_schema::{Id, id_hex, time};
use jiff::{Timestamp, ToSpan, tz::TimeZone};
use serde::Serialize;
use std::collections::BTreeMap;

/// iOS keeps 64 pending notifications of an app. Four stay free for the notice at the end and for appointments.
pub const IOS_LIMIT: usize = 60;
/// Android refuses more than 500 alarms of an app.
pub const ANDROID_LIMIT: usize = 400;

/// So many days are planned ahead. More would remind of plans that someone else may have changed since.
const DAYS: i64 = 30;
/// After them, this many are searched for a slot that would come without a notification, such as an injection twice a
/// year.
const BEYOND: i64 = 370;

pub const KEEP_ON: &str = "Open the app to keep reminders on";
/// The text of every push, before the phone has found out what it is about.
pub const PUSH_TEXT: &str = "You have a reminder";

pub struct Patient<'a> {
    pub id: Id,
    pub name: String,
    pub color: &'static str,
    pub state: &'a State,
}

/// The slots of one person at one minute.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Reminder {
    /// The same for the same person and minute, so planning again replaces it.
    pub id: String,
    pub person: String,
    pub name: String,
    pub color: &'static str,
    pub instant: String,
    /// On the clock of this device.
    pub local: String,
    pub slots: Vec<Slot>,
    /// With medicines. For the lock screen only if the user wants that.
    pub text: String,
    /// Without medicines.
    pub short_text: String,
}

/// Where the queue ends although the plans go on.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct End {
    pub instant: String,
    pub local: String,
    pub text: &'static str,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Queue {
    /// Not logged yet although it was time in the last 24 hours. A device that was off, or late, can still tell.
    pub due: Vec<Reminder>,
    pub reminders: Vec<Reminder>,
    /// One more notification, at the time of the first slot that has no place in the queue.
    pub end: Option<End>,
}

fn reminder(p: &Patient, at: Timestamp, slots: Vec<Slot>) -> Reminder {
    let one = |s: &Slot| {
        let name = s.medicine_name.as_deref().unwrap_or("unknown medicine");
        match &s.doses[..] {
            _ if s.regimen_conflict => format!("{name} (contradicting plans)"),
            [d] => format!("{name} {} {}", d.amount, d.unit),
            _ => name.to_owned(),
        }
    };
    let local = slots.first().map(|s| s.local.clone()).unwrap_or_default();
    let clock = local.get(11..16).unwrap_or_default().to_owned();
    let count = if slots.len() == 1 { "1 dose".into() } else { format!("{} doses", slots.len()) };
    Reminder {
        id: format!("{}/{}", id_hex(&p.id), at.as_second()),
        person: id_hex(&p.id),
        name: p.name.clone(),
        color: p.color,
        instant: time::utc_text(at),
        text: format!("{}: {clock} {}", p.name, slots.iter().map(one).collect::<Vec<_>>().join(", ")),
        short_text: format!("{}: {clock}, {count}", p.name),
        local,
        slots,
    }
}

/// Every open slot after `now`, nearest first, at most `limit` notifications.
pub fn plan(people: &[Patient], now: Timestamp, zone: &TimeZone, limit: usize) -> Queue {
    let today = zone.to_datetime(now).date();
    let mut queue = Queue::default();
    let mut left_out = None;
    let mut due: BTreeMap<(Timestamp, usize), Vec<Slot>> = BTreeMap::new();
    for (i, p) in people.iter().enumerate() {
        for day in [today.yesterday().ok(), Some(today)].into_iter().flatten() {
            for slot in p.state.slots(day, zone, now).into_iter().filter(|s| s.state.is_open()) {
                let at = time::utc(&slot.instant).filter(|at| *at <= now && now.as_second() - at.as_second() < 86_400);
                if let Some(at) = at {
                    due.entry((at, i)).or_default().push(slot);
                }
            }
        }
    }
    queue.due = due.into_iter().map(|((at, i), slots)| reminder(&people[i], at, slots)).collect();
    for n in 0..DAYS + BEYOND {
        let Ok(day) = today.checked_add(n.days()) else { break };
        let mut groups: BTreeMap<(Timestamp, usize), Vec<Slot>> = BTreeMap::new();
        for (i, p) in people.iter().enumerate() {
            for slot in p.state.slots(day, zone, now) {
                let at = time::utc(&slot.instant).filter(|at| *at > now && slot.state.is_open());
                if let Some(at) = at {
                    groups.entry((at, i)).or_default().push(slot);
                }
            }
        }
        for ((at, i), slots) in groups {
            if n >= DAYS || queue.reminders.len() >= limit {
                left_out = Some(at);
                break;
            }
            queue.reminders.push(reminder(&people[i], at, slots));
        }
        if left_out.is_some() {
            break;
        }
    }
    queue.end = left_out.map(|at| End {
        instant: time::utc_text(at),
        local: zone.to_datetime(at).strftime("%Y-%m-%dT%H:%M").to_string(),
        text: KEEP_ON,
    });
    queue
}

pub const DEFAULT_GRACE_MINUTES: u32 = 60;

/// When the server alerts caregivers: some time after the slot, on a full five minutes, so that it says less about
/// the plan.
pub fn alert_time(slot: Timestamp, grace_minutes: u32) -> u64 {
    let at = u64::try_from(slot.as_second()).unwrap_or(0) + u64::from(grace_minutes) * 60;
    at.div_ceil(300) * 300
}

/// Slots of the coming days that an alert can be set for.
pub fn open_slots(state: &State, now: Timestamp, zone: &TimeZone, days: std::ops::Range<i64>) -> Vec<Slot> {
    let today = zone.to_datetime(now).date();
    let days = days.filter_map(|n| today.checked_add(n.days()).ok());
    days.flat_map(|d| state.slots(d, zone, now)).filter(|s| s.state.is_open()).collect()
}
