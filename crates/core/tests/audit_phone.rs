//! Defects that an audit found in plans and slots. Every test states what must hold.
#![allow(dead_code)]
use hl_core::*;
use serde_json::{Value as Json, json};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering::Relaxed},
};

struct Phone {
    core: Core,
    clock: Arc<AtomicI64>,
}
fn seconds(text: &str) -> i64 {
    text.parse::<jiff::Timestamp>().unwrap().as_second()
}
impl Phone {
    fn new(zone: &str, now: &str) -> Self {
        let clock = Arc::new(AtomicI64::new(seconds(now)));
        let c = clock.clone();
        let mut env = Env::system(Some(zone.into())).unwrap();
        env.clock = Box::new(move || jiff::Timestamp::from_second(c.load(Relaxed)).unwrap());
        Self { core: Core::in_memory(env).unwrap(), clock }
    }
    fn person(&mut self, name: &str) -> Id {
        parse_id(&self.core.add_person(name, "cli").unwrap().id).unwrap()
    }
    fn add(&mut self, p: &Id, kind: &str, data: Json) -> String {
        self.core.add(p, Draft::from_json(kind, &data, "cli").unwrap()).unwrap().id
    }
    #[allow(clippy::too_many_arguments)]
    fn plan(
        &mut self,
        p: &Id,
        name: &str,
        rule: Json,
        times: &[&str],
        zone: &str,
        follow: &str,
        start: &str,
    ) -> String {
        let medicine = self.add(p, "MedicineDefined", json!({ "name": name }));
        let times: Vec<Json> = times.iter().map(|t| json!({ "at": t })).collect();
        let schedule = json!({"rule": rule, "times": times, "zone": zone, "follow": follow});
        let dose = json!({"amount": "50", "unit": "mg"});
        let data = json!({"medicine": medicine, "dose": dose, "schedule": schedule, "start": start});
        self.add(p, "RegimenStarted", data)
    }
    fn at(&self, now: &str) {
        self.clock.store(seconds(now), Relaxed);
    }
    fn queue(&mut self, limit: usize) -> Queue {
        self.core.reminders(limit).unwrap()
    }
    /// Moment and local time of the next ones.
    fn next(&mut self, n: usize) -> Vec<(String, String)> {
        let list = self.queue(IOS_LIMIT).reminders;
        list.into_iter().take(n).map(|r| (r.instant, r.local)).collect()
    }
}
fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
}
fn daily() -> Json {
    json!({"kind": "daily"})
}

#[test]
fn a_stopped_medicine_does_not_remind_again() {
    let mut a = Phone::new("Europe/Berlin", "2027-01-05T06:00:00Z");
    let p = a.person("Mum");
    let r = a.plan(&p, "Losartan", daily(), &["08:00"], "Europe/Berlin", "zone", "2027-01-01");
    // A pause around an operation.
    a.add(&p, "RegimenStopped", json!({"regimen": r, "effective": "2027-01-15", "reason": "operation"}));
    a.add(
        &p,
        "RegimenChanged",
        json!({"regimen": r, "effective": "2027-01-20", "dose": {"amount": "50", "unit": "mg"}}),
    );
    // The doctor ends it for good, before the pause.
    a.at("2027-01-12T10:00:00Z");
    a.add(&p, "RegimenStopped", json!({"regimen": r, "effective": "2027-01-12", "reason": "kidneys"}));
    let next = a.next(3);
    assert!(next.is_empty());
}

/// The person moved. In the app, the form of a change starts with the zone of the phone.
#[test]
fn a_dose_is_shown_on_one_day() {
    let mut a = Phone::new("America/New_York", "2027-01-10T14:00:00Z");
    let p = a.person("Mum");
    let r = a.plan(&p, "Losartan", daily(), &["08:00"], "Asia/Tokyo", "zone", "2027-01-01");
    let s = json!({"rule": daily(), "times": [{"at": "08:00"}], "zone": "America/New_York", "follow": "zone"});
    a.add(&p, "RegimenChanged", json!({"regimen": r, "effective": "2027-01-05", "schedule": s}));
    let day = |d: &str| d.parse().unwrap();
    let slot = a.core.slots(&p, day("2027-01-10")).unwrap().remove(0);
    let m = parse_id(slot.medicine.as_deref().unwrap()).unwrap();
    a.core
        .take(&p, Take { medicine: m, dose: None, slot: Some(slot.id), at: None, note: None, known: vec![] }, "ui")
        .unwrap();
    assert!(a.core.slots(&p, day("2027-01-09")).unwrap().iter().all(|s| s.entries.is_empty()));
}

#[test]
fn a_slot_is_found_two_days_off() {
    let mut a = Phone::new("Pacific/Pago_Pago", "2027-01-09T14:00:00Z");
    let p = a.person("Mum");
    a.plan(&p, "Losartan", daily(), &["00:30"], "Pacific/Kiritimati", "zone", "2027-01-01");
    let s = a.core.slots(&p, "2027-01-08".parse().unwrap()).unwrap().remove(0);
    assert!(a.core.slot(&p, &s.id).unwrap().is_some());
}
