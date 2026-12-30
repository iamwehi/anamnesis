//! Devices that write events with a true `seen`, without encryption.
#![allow(dead_code)]
use hl_account::{LogOwner, Rights, Role};
use hl_log::{Item, State};
use hl_schema::{Clock, Event, Id, Moment, id_hex, json::data_from_json, new_id, time, type_def};
use jiff::{Timestamp, civil::Date, tz::TimeZone};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

pub const ZONE: &str = "Europe/Berlin";

#[derive(Clone)]
pub struct Device {
    pub log: Id,
    pub next: u64,
    pub seen: BTreeMap<Id, u64>,
    pub clock: Clock,
}

pub struct World {
    pub devices: Vec<Device>,
    pub items: Vec<Item>,
    pub now: i64,
    count: u64,
}

impl World {
    pub fn new(devices: usize) -> Self {
        let device =
            |i: usize| Device { log: [i as u8 + 1; 16], next: 0, seen: BTreeMap::new(), clock: Clock::default() };
        let now = "2027-01-10T07:00:00Z".parse::<Timestamp>().unwrap().as_second();
        Self { devices: (0..devices).map(device).collect(), items: vec![], now, count: 0 }
    }
    /// `d` receives everything `from` knows.
    pub fn sync(&mut self, from: usize, d: usize) {
        let source = self.devices[from].clone();
        for (log, seq) in source.seen {
            let s = self.devices[d].seen.entry(log).or_insert(seq);
            *s = (*s).max(seq);
        }
        self.devices[d].clock = self.devices[d].clock.max(source.clock);
    }
    pub fn sync_all(&mut self) {
        for _ in 0..2 {
            for a in 0..self.devices.len() {
                for b in 0..self.devices.len() {
                    self.sync(a, b);
                }
            }
        }
    }
    pub fn write(&mut self, d: usize, kind: &str, data: Json) -> String {
        self.now += 1;
        self.count += 1;
        let def = type_def(kind).unwrap();
        let at = Timestamp::from_second(self.now).unwrap();
        let device = &mut self.devices[d];
        device.clock = device.clock.next(self.now as u64 * 1000);
        let id = new_id(
            self.now as u64 * 1000,
            (self.count << 8 | d as u64).to_be_bytes().repeat(2)[..10].try_into().unwrap(),
        );
        let mut typed = data_from_json(def, &data, None).unwrap_or_else(|e| panic!("{kind}: {e}"));
        // The new data of a correction has the types of its target, with IDs as bytes.
        let target = data["target"].as_str().filter(|_| kind == "EventCorrected").and_then(hl_schema::parse_id);
        if let Some(t) = target.and_then(|t| self.items.iter().find(|i| i.event.id == t)) {
            let new = data_from_json(type_def(&t.event.kind).unwrap(), &data["data"], None);
            typed.insert("data".into(), hl_schema::cbor::map(new.unwrap_or_else(|e| panic!("{kind}: {e}"))));
        }
        let event = Event {
            id,
            schema: 1,
            person: [9; 16],
            at: Moment::new(at, ZONE).unwrap(),
            recorded: time::utc_text(at),
            author: [d as u8 + 1; 32],
            source: "cli".into(),
            clock: device.clock,
            seen: device.seen.clone(),
            refs: None,
            vault_head: None,
            kind: kind.into(),
            data: typed,
            extra: Default::default(),
        };
        event.validate_for_writing().unwrap_or_else(|e| panic!("{kind}: {e}"));
        let collection = def.collection.map(str::to_owned).unwrap_or_else(|| {
            let target = event.data.get("target").or_else(|| event.data["conflict"].as_array()?.first()).unwrap();
            let id = target.as_bytes().unwrap();
            self.items.iter().find(|i| i.event.id[..] == id[..]).unwrap().collection.clone()
        });
        self.items.push(Item {
            log: device.log,
            seq: device.next,
            collection,
            owner: LogOwner::Account([d as u8 + 1; 32]),
            rights: Rights::Role(Role::Owner),
            event,
        });
        device.seen.insert(device.log, device.next);
        device.next += 1;
        id_hex(&id)
    }
    pub fn state(&self) -> State {
        State::new(&self.items)
    }

    pub fn medicine(&mut self, d: usize) -> String {
        self.write(d, "MedicineDefined", json!({"name": "Losartan"}))
    }
    pub fn regimen(&mut self, d: usize, medicine: &str, schedule: Json) -> String {
        self.write(d, "RegimenStarted", json!({"medicine": medicine, "dose": {"amount": "50", "unit": "mg"}, "schedule": schedule, "start": "2027-01-01"}))
    }
    pub fn change(&mut self, d: usize, regimen: &str, from: &str, amount: &str) -> String {
        self.write(
            d,
            "RegimenChanged",
            json!({"regimen": regimen, "effective": from, "dose": {"amount": amount, "unit": "mg"}}),
        )
    }
    pub fn stop(&mut self, d: usize, regimen: &str, from: &str) -> String {
        self.write(d, "RegimenStopped", json!({"regimen": regimen, "effective": from}))
    }
    pub fn take(&mut self, d: usize, medicine: &str, slot: &str) -> String {
        self.write(d, "DoseTaken", json!({"medicine": medicine, "amount": "50", "unit": "mg", "slot": slot}))
    }
    pub fn skip(&mut self, d: usize, slot: &str) -> String {
        self.write(d, "DoseSkipped", json!({"slot": slot}))
    }
    pub fn resolve(&mut self, d: usize, conflict: &[&str], keep: &[&str]) -> String {
        self.write(d, "ConflictResolved", json!({"conflict": conflict, "keep": keep}))
    }
}

pub fn daily(times: &[&str]) -> Json {
    let times: Vec<Json> = times.iter().map(|t| json!({"at": t})).collect();
    json!({"rule": {"kind": "daily"}, "times": times, "zone": ZONE, "follow": "zone"})
}
pub fn day(s: &str) -> Date {
    s.parse().unwrap()
}
pub fn berlin() -> TimeZone {
    time::zone(ZONE).unwrap()
}
pub fn at(s: &str) -> Timestamp {
    s.parse().unwrap()
}
