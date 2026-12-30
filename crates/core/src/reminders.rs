//! Notifications of this device, and alerts for caregivers through the server (section 11).
use crate::{
    Core, Error, Result,
    model::{Model, Person, color_of},
    sync::{Session, stamp},
};
use hl_crypto::{Hash, Secret, keys, sha256};
use hl_log::{Slot, SlotState};
use hl_reminders::{Patient, Queue, alert_time, open_slots, plan};
use hl_schema::{Id, id_hex, time};
use hl_store::Tx;
use hl_sync::{Timer, Transport};
use jiff::{ToSpan, civil::Date};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Mutex};

/// Timers are set for so many days, a little less than the server allows. Each sync sets them again.
const TIMER_DAYS: i64 = 28;
/// Under so many of the last vault keys a timer is looked for to cancel it.
const OLD_KEYS: usize = 5;
/// In place of a slot: the timer that asks to open the app, because no later ones are set.
const LAST: &str = "last";
/// Below the server's limit, so that other devices have room.
const MAX_TIMERS: usize = 250;

fn quiet_meta(vault: &Id) -> String {
    format!("quiet/{}", id_hex(vault))
}
fn alerts_meta(vault: &Id) -> String {
    format!("alerts/{}", id_hex(vault))
}
/// Set while this device may have timers on the server.
fn timers_meta(vault: &Id) -> String {
    format!("timers/{}", id_hex(vault))
}
/// Slots that this device logged and whose timer is still to be cancelled.
fn cancel_meta(vault: &Id, slot: &str) -> String {
    format!("cancel/{}/{slot}", id_hex(vault))
}

/// "Tell these people if this is not logged in time."
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Alert {
    pub grace_minutes: u32,
    /// Accounts in the record, in hex.
    pub accounts: Vec<String>,
}
type Alerts = BTreeMap<String, Alert>;

/// What an alert is about, once the phone has found it out.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AlertText {
    pub person: String,
    pub name: String,
    pub color: &'static str,
    /// None: the alerts run out unless the app is opened.
    pub slot: Option<Slot>,
    pub text: String,
}

fn read<T: Default + serde::de::DeserializeOwned>(tx: &Tx, name: &str) -> Result<T> {
    let Some(bytes) = tx.meta(name)? else { return Ok(T::default()) };
    serde_json::from_slice(&bytes).map_err(|_| Error::Damaged("the settings of reminders".into()))
}
fn write<T: Serialize>(tx: &Tx, name: &str, value: &T) -> Result<()> {
    let text = serde_json::to_vec(value).map_err(|_| Error::Damaged("the settings of reminders".into()))?;
    Ok(tx.set_meta(name, &text)?)
}

/// Called for every dose and skip this device writes, also by a correction.
pub(crate) fn note_logged(m: &Model, tx: &Tx, person: &Id, slot: Option<&str>) -> Result<()> {
    if let Some(slot) = slot.filter(|_| m.server.is_some()) {
        tx.set_meta(&cancel_meta(person, slot), &[])?;
    }
    Ok(())
}

impl Core {
    /// The notifications to schedule, nearest first. Call it whenever the app runs, after a sync, a new entry, a
    /// restart, and a change of the clock or the zone, and replace all that were scheduled before.
    pub fn reminders(&mut self, limit: usize) -> Result<Queue> {
        self.refresh()?;
        let quiet = self.db.read(|tx| tx.metas("quiet/"))?;
        let shown = |(id, p): &(&Id, &Person)| {
            p.has_access() && !p.is_new() && !quiet.iter().any(|(name, _)| *name == quiet_meta(id))
        };
        let people: Vec<Patient> = self
            .m
            .vaults
            .iter()
            .filter(shown)
            .map(|(id, p)| Patient { id: *id, name: p.name(), color: color_of(id), state: &p.state })
            .collect();
        Ok(plan(&people, self.now(), &self.time_zone(), limit))
    }

    /// Whether this device reminds of this person's doses. On at first.
    pub fn reminds_of(&mut self, person: &Id) -> Result<bool> {
        self.m.person(person)?;
        Ok(self.db.read(|tx| tx.meta(&quiet_meta(person)))?.is_none())
    }
    pub fn set_reminders(&mut self, person: &Id, on: bool) -> Result<()> {
        self.m.person(person)?;
        let name = quiet_meta(person);
        self.change(|_, tx| {
            let done = if on { tx.delete_meta(&name) } else { tx.set_meta(&name, &[]) };
            Ok(done?)
        })
    }

    /// Off at first. Kept on this device, which sets the timers at every sync.
    pub fn alert(&mut self, person: &Id, regimen: &Id) -> Result<Option<Alert>> {
        let p = self.m.person(person)?;
        let mut all: Alerts = self.db.read(|tx| read(tx, &alerts_meta(person)))?;
        // Someone who left the record gets nothing any more.
        let still = |mut a: Alert| {
            a.accounts.retain(|x| account(p, x).is_some());
            (!a.accounts.is_empty()).then_some(a)
        };
        Ok(all.remove(&id_hex(regimen)).and_then(still))
    }
    pub fn set_alert(&mut self, person: &Id, regimen: &Id, alert: Option<Alert>) -> Result<()> {
        self.change(|m, tx| {
            let p = m.person(person)?;
            if p.state.regimen(regimen).is_none() {
                return Err(Error::NotFound("this plan".into()));
            }
            let mut all: Alerts = read(tx, &alerts_meta(person))?;
            match alert {
                None => drop(all.remove(&id_hex(regimen))),
                Some(a) => {
                    if m.server.is_none() {
                        return Err(Error::Refused("an alert needs a server"));
                    }
                    if !(5..=24 * 60).contains(&a.grace_minutes) {
                        return Err(Error::usage("the time to wait must be between 5 minutes and 24 hours"));
                    }
                    if a.accounts.is_empty() || !a.accounts.iter().all(|x| account(p, x).is_some()) {
                        return Err(Error::usage("an alert goes to people who share this record"));
                    }
                    all.insert(id_hex(regimen), a);
                }
            }
            write(tx, &alerts_meta(person), &all)
        })
    }

    /// Finds what a push is about. Sync first; the dose may have been logged on another phone.
    pub fn alert_text(&self, timer: &Id) -> Option<AlertText> {
        let (now, zone) = (self.now(), self.time_zone());
        let today = self.today();
        let days: Vec<Date> = (-3..=1).filter_map(|n| today.checked_add(n.days()).ok()).collect();
        for (id, p) in &self.m.vaults {
            // A timer that was set just before the key changed has an ID of the old key.
            let Some(epochs) = &p.keys else { continue };
            if epochs.iter().any(|(_, key)| keys::timer_id(key, id, LAST) == *timer) {
                let name = p.name();
                let text = format!("{name}: open the app to keep alerts on");
                return Some(AlertText { person: id_hex(id), name, color: color_of(id), slot: None, text });
            }
            for slot in days.iter().flat_map(|d| p.state.slots(*d, &zone, now)) {
                if !epochs.iter().any(|(_, key)| keys::timer_id(key, id, &slot.id) == *timer) {
                    continue;
                }
                let name = p.name();
                let state = match slot.state {
                    SlotState::Upcoming | SlotState::NotLogged => "dose not logged",
                    SlotState::Skipped => "dose was skipped",
                    _ => "dose was logged",
                };
                let text = format!("{name}: {} {state}", slot.local.get(11..16).unwrap_or_default());
                return Some(AlertText { person: id_hex(id), name, color: color_of(id), slot: Some(slot), text });
            }
        }
        None
    }
}

fn account(p: &Person, hex: &str) -> Option<Hash> {
    p.vault.members.iter().map(|m| m.account).find(|a| hex::encode(a) == hex)
}

/// Tells the server where to send the alerts of this device: `apns`, `apns-sandbox` or `fcm` with a token. `None`
/// ends them.
pub fn set_push(core: &Mutex<Core>, transport: &dyn Transport, token: Option<(&str, &str)>) -> Result<()> {
    let stamp = stamp(core);
    Ok(Session::new(core, transport, &stamp).api.set_push(token)?)
}

impl Session<'_> {
    /// Brings the server's timers of one record in line with its plans and with what was logged.
    pub(crate) fn update_timers(&self, id: &Id) -> Result<()> {
        for attempt in 0..4 {
            // Everything is worked out first, so that nothing is locked while the server answers.
            let Some(work) = self.lock().timers(id)? else { return Ok(()) };
            for (_, timer, token) in &work.cancel {
                self.api.cancel_timer(timer, token.expose())?;
            }
            // Remembered before it is sent: if the answer is lost, they are there and may have to be taken back.
            let flag = timers_meta(id);
            let any = !work.set.is_empty();
            self.lock().change(|_, tx| if any { Ok(tx.set_meta(&flag, &[])?) } else { Ok(()) })?;
            if any || work.had {
                // Someone may have logged the dose since our download. If that never ends, an alert too many is better
                // than one too few.
                let cursor = (attempt < 3).then_some(work.cursor);
                match self.api.set_timers(id, cursor, &work.set) {
                    Err(e) if e.is_conflict() => {
                        self.pull_again(id)?;
                        continue;
                    }
                    other => other?,
                }
            }
            return self.lock().change(|_, tx| {
                work.markers.iter().try_for_each(|m| tx.delete_meta(m))?;
                if any { Ok(()) } else { Ok(tx.delete_meta(&flag)?) }
            });
        }
        Ok(())
    }
}

struct Work {
    /// Slot, timer and token.
    cancel: Vec<(String, Id, Secret)>,
    markers: Vec<String>,
    set: Vec<Timer>,
    /// This device may have timers on the server.
    had: bool,
    cursor: u64,
}

impl Core {
    fn timers(&mut self, id: &Id) -> Result<Option<Work>> {
        let (now, zone) = (self.now(), self.time_zone());
        let me = self.m.me;
        let Some(p) = self.m.vaults.get(id) else { return Ok(None) };
        let Some(epochs) = p.keys.as_ref() else { return Ok(None) };
        let Ok(key) = epochs.current() else { return Ok(None) };
        let prefix = cancel_meta(id, "");
        let (markers, alerts, had, cursor) = self.db.read(|tx| {
            let markers: Vec<String> = tx.metas(&prefix)?.into_iter().map(|(name, _)| name).collect();
            let had = tx.meta(&timers_meta(id))?.is_some();
            Ok::<_, Error>((markers, read::<Alerts>(tx, &alerts_meta(id))?, had, tx.cursor(id)?))
        })?;
        if markers.is_empty() && alerts.is_empty() && !had {
            return Ok(None);
        }
        // Only what is still logged. Timers that were set before the key changed have IDs of an older key.
        let mut recent: Vec<_> = epochs.iter().collect();
        recent.sort_by_key(|(epoch, _)| std::cmp::Reverse(*epoch));
        recent.truncate(OLD_KEYS);
        let logged = markers.iter().map(|m| &m[prefix.len()..]).filter(|s| !p.state.slot_entries(s).is_empty());
        let tokens = |slot: &str| {
            let one =
                |key: &Secret| (slot.to_owned(), keys::timer_id(key, id, slot), keys::timer_cancel(key, id, slot));
            recent.iter().map(|(_, key)| one(key)).collect::<Vec<_>>()
        };
        let cancel = logged.flat_map(tokens).collect();

        let seconds = |t: jiff::Timestamp| u64::try_from(t.as_second()).unwrap_or(0);
        let new = |slot: &str, fire: u64, accounts: Vec<Hash>| Timer {
            id: keys::timer_id(key, id, slot),
            fire,
            cancel_hash: sha256(keys::timer_cancel(key, id, slot).expose()),
            accounts,
        };
        let mut wanted: BTreeMap<String, (u64, Vec<Hash>)> = BTreeMap::new();
        let mut left_out = None;
        let slots = if alerts.is_empty() { vec![] } else { open_slots(&p.state, now, &zone, -1..TIMER_DAYS + 31) };
        let horizon = seconds(now) + TIMER_DAYS as u64 * 24 * 3600;
        for slot in slots {
            let Some((alert, at)) = alerts.get(&slot.regimen).zip(time::utc(&slot.instant)) else { continue };
            let fire = alert_time(at, alert.grace_minutes);
            let accounts: Vec<Hash> = alert.accounts.iter().filter_map(|a| account(p, a)).collect();
            if fire <= seconds(now) || accounts.is_empty() {
                continue;
            }
            if fire > horizon || wanted.len() >= MAX_TIMERS {
                left_out = Some(fire.min(horizon));
                break;
            }
            // Contradicting plans can have two moments for one slot. Then the later one.
            let known = wanted.entry(slot.id).or_insert((fire, accounts));
            known.0 = known.0.max(fire);
        }
        let mut set: Vec<Timer> = wanted.into_iter().map(|(slot, (fire, who))| new(&slot, fire, who)).collect();
        // Only this phone can set more, so it must be opened before they run out.
        set.extend(left_out.map(|fire| new(LAST, fire, vec![me])));
        Ok(Some(Work { cancel, markers, set, had, cursor }))
    }
}
