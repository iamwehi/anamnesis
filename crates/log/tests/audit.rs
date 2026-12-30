//! Defects that an audit found in what a record says. Every test states what must hold.
mod kit;
use hl_log::*;
use hl_schema::{parse_id, time};
use kit::*;
use serde_json::json;

fn slots(w: &World, d: &str, z: &str, now: &str) -> Vec<(String, String, String, SlotState, usize)> {
    let z = time::zone(z).unwrap();
    w.state()
        .slots(day(d), &z, at(now))
        .into_iter()
        .map(|s| (s.id[33..].into(), s.local, s.instant, s.state, s.doses.len()))
        .collect()
}

/// A pause, then a real stop before it: the medicine must not start again.
#[test]
fn stop_before_a_planned_pause() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.stop(0, &r, "2027-01-15");
    w.change(0, &r, "2027-01-20", "50");
    w.stop(0, &r, "2027-01-12");
    assert!(slots(&w, "2027-01-25", ZONE, "2027-01-13T00:00:00Z").is_empty(), "stopped last, yet planned again");
}

/// The plan moved to another zone: a dose must be on one day only.
#[test]
fn zone_of_plan_changed() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    let sched = |z: &str| json!({"rule": {"kind": "daily"}, "times": [{"at": "08:00"}], "zone": z, "follow": "zone"});
    let r = w.regimen(0, &m, sched("Asia/Tokyo"));
    w.write(
        0,
        "RegimenChanged",
        json!({"regimen": r, "effective": "2027-01-05", "schedule": sched("America/New_York")}),
    );
    w.take(0, &m, &format!("{r}/2027-01-10T08:00"));
    let ny = "America/New_York";
    let (a, b) =
        (slots(&w, "2027-01-09", ny, "2027-01-10T14:00:00Z"), slots(&w, "2027-01-10", ny, "2027-01-10T14:00:00Z"));
    let taken = |l: &[(String, String, String, SlotState, usize)]| l.iter().filter(|s| s.3 == SlotState::Taken).count();
    assert_eq!((taken(&a), taken(&b)), (0, 1));
}

#[test]
fn set_aside_comes_back_after_retraction() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    let s = format!("{r}/2027-01-10T08:00");
    let (a, b) = (w.take(0, &m, &s), w.take(0, &m, &s));
    w.resolve(0, &[&a, &b], &[]);
    let see = |w: &World| slots(w, "2027-01-10", ZONE, "2027-01-10T14:00:00Z")[0].3;
    assert_eq!(see(&w), SlotState::NotLogged);
    w.write(0, "EventRetracted", json!({"target": a}));
    // The same record on a device that joined after the content of `a` was deleted.
    let gone: Vec<Item> = w.items.iter().filter(|i| i.event.id != parse_id(&a).unwrap()).cloned().collect();
    let other = State::new(&gone).slots(day("2027-01-10"), &berlin(), at("2027-01-10T14:00:00Z"))[0].state;
    assert_eq!((see(&w), other), (SlotState::NotLogged, SlotState::NotLogged));
}

#[test]
fn regimen_choice_comes_back_after_retraction() {
    let mut w = World::new(2);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.sync_all();
    let (a, b) = (w.change(0, &r, "2027-01-05", "100"), w.change(1, &r, "2027-01-05", "25"));
    w.sync_all();
    w.resolve(0, &[&a, &b], &[&a]);
    w.write(0, "EventRetracted", json!({"target": a}));
    let s = w.state();
    let g = &s.regimens()[0];
    assert_eq!(g.on(day("2027-01-10")).unwrap().dose.amount, "50");
}

/// One AllergyEnded with two contradicting corrections ends both allergies.
#[test]
fn split_end_hides_both_allergies() {
    let mut w = World::new(2);
    let al = |w: &mut World, n: &str| w.write(0, "AllergyRecorded", json!({"substance": n, "kind": "allergy"}));
    let (x, y) = (al(&mut w, "Penicillin"), al(&mut w, "Latex"));
    let e = w.write(0, "AllergyEnded", json!({"allergy": x}));
    w.sync_all();
    w.write(0, "EventCorrected", json!({"target": e, "data": {"allergy": y}}));
    w.write(1, "EventCorrected", json!({"target": e, "data": {"allergy": x, "reason": "tested"}}));
    let s = w.state();
    assert!(matches!(s.allergies(), Allergies::Active { .. }));
}

/// Many corrections that contradict each other must not make everybody else compute every mix of them.
#[test]
fn contradicting_corrections_stay_quick() {
    let mut w = World::new(3);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    let c: Vec<String> = (0..20).map(|i| w.change(0, &r, "2027-01-05", &(i + 1).to_string())).collect();
    w.sync_all();
    for (i, c) in c.iter().enumerate() {
        for d in [1, 2] {
            let dose = json!({"amount": (100 * d + i).to_string(), "unit": "mg"});
            let data = json!({"regimen": r, "effective": format!("2027-01-{:02}", 5 + i), "dose": dose});
            w.write(d, "EventCorrected", json!({"target": c, "data": data}));
        }
    }
    let s = w.state();
    let start = std::time::Instant::now();
    let slots = s.slots(day("2027-01-30"), &berlin(), at("2027-01-10T14:00:00Z"));
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
    assert!(slots[0].regimen_conflict && slots[0].doses.len() > 1);
}
/// Readers accept a list that names one time again and again.
#[test]
fn a_time_that_is_repeated_stays_quick() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    w.regimen(0, &m, daily(&["08:00"]));
    let times: Vec<_> = (0..4000).map(|i| json!({"at": "08:00", "amount": (i + 1).to_string()})).collect();
    let schedule = json!({"rule": {"kind": "daily"}, "times": times, "zone": ZONE, "follow": "zone"});
    let data =
        json!({"medicine": m, "dose": {"amount": "1", "unit": "mg"}, "start": "2027-01-01", "schedule": schedule});
    let def = hl_schema::type_def("RegimenStarted").unwrap();
    w.items[1].event.data = hl_schema::json::data_from_json(def, &data, None).unwrap();
    let s = w.state();
    let start = std::time::Instant::now();
    s.slots(day("2027-01-30"), &berlin(), at("2027-01-10T14:00:00Z"));
    assert!(start.elapsed().as_secs() < 5, "{:?}", start.elapsed());
}

#[test]
fn a_ring_of_claims_hides_a_correction() {
    // Device 0 is honest; 1 and 2 belong to one editor who lies in `seen`.
    let mut w = World::new(3);
    let bt = |v: &str| json!({"blood_type": v});
    w.sync_all();
    w.write(1, "PersonDetailsUpdated", bt("A+"));
    let l2 = w.devices[2].log;
    w.items.last_mut().unwrap().event.seen.insert(l2, 0);
    w.sync(1, 0);
    w.devices[0].seen.remove(&l2);
    w.write(0, "PersonDetailsUpdated", bt("0-"));
    let honest = (w.devices[0].log, w.devices[0].next - 1);
    w.write(2, "PersonDetailsUpdated", bt("B+"));
    w.items.last_mut().unwrap().event.seen = [honest].into();
    let s = w.state();
    assert!(!s.details().is_empty());
}
