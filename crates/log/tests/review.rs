//! Cases that an independent review found.
mod kit;
use hl_log::SlotState;
use hl_schema::parse_id;
use kit::*;
use serde_json::json;

fn amounts(w: &World, d: &str) -> Vec<(String, Vec<String>)> {
    let slots = w.state().slots(day(d), &berlin(), at("2027-01-10T00:00:00Z"));
    slots.into_iter().map(|s| (s.planned[11..].into(), s.doses.into_iter().map(|d| d.amount).collect())).collect()
}
fn pair(time: &str, doses: &[&str]) -> (String, Vec<String>) {
    (time.into(), doses.iter().map(|d| (*d).into()).collect())
}

#[test]
fn every_alternative_is_a_plan_somebody_wrote() {
    let mut w = World::new(2);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.sync_all();
    w.change(0, &r, "2027-01-05", "100");
    w.write(0, "RegimenChanged", json!({"regimen": r, "effective": "2027-01-06", "schedule": daily(&["20:00"])}));
    w.change(1, &r, "2027-01-05", "25");
    assert_eq!(amounts(&w, "2027-01-10"), [pair("08:00", &["25"]), pair("20:00", &["100"])]);
    assert_eq!(w.state().conflicts()[0].events.len(), 3);
}

#[test]
fn a_correction_that_knows_everything_ends_a_reopened_conflict() {
    let mut w = World::new(3);
    let m = w.medicine(0);
    let correct = |w: &mut World, d, n: &str| w.write(d, "EventCorrected", json!({"target": m, "data": {"name": n}}));
    let name = |w: &World| w.state().medicine_name(&parse_id(&m).unwrap()).unwrap();
    w.sync_all();
    let (a, b) = (correct(&mut w, 0, "A"), correct(&mut w, 1, "B"));
    w.sync(0, 1);
    w.sync(1, 2);
    w.resolve(1, &[&a, &b], &[&a]);
    assert_eq!(name(&w), "A");
    // Device 2 knows A and B, but not the decision.
    correct(&mut w, 2, "C");
    assert_eq!(name(&w), "A / B / C");
    w.sync_all();
    correct(&mut w, 0, "FINAL");
    assert_eq!(name(&w), "FINAL");
    assert!(w.state().conflicts().is_empty());
}

#[test]
fn a_resolution_of_unrelated_entries_hides_nothing() {
    let mut w = World::new(1);
    let (m, n) = (w.medicine(0), w.medicine(0));
    let (r, s) = (w.regimen(0, &m, daily(&["08:00"])), w.regimen(0, &n, daily(&["08:00"])));
    let a = w.take(0, &m, &format!("{r}/2027-01-10T08:00"));
    let b = w.take(0, &n, &format!("{s}/2027-01-10T08:00"));
    w.resolve(0, &[&a, &b], &[&a]);
    let slots = w.state().slots(day("2027-01-10"), &berlin(), at("2027-01-10T12:00:00Z"));
    assert!(slots.iter().all(|s| s.state == SlotState::Taken));
}

#[test]
fn what_a_resolution_set_aside_counts_nowhere() {
    let mut w = World::new(2);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.sync_all();
    let slot = format!("{r}/2027-01-10T08:00");
    let (a, b) = (w.take(0, &m, &slot), w.skip(1, &slot));
    w.sync_all();
    w.resolve(0, &[&a, &b], &[&b]);
    let s = w.state();
    assert!(s.taken_on(&m, day("2027-01-10"), &berlin()).is_empty());
    let timeline = s.timeline();
    let aside: Vec<_> = timeline.iter().filter(|r| r.set_aside).map(|r| r.id.clone()).collect();
    assert_eq!(aside, [a]);
}

#[test]
fn a_slot_shows_the_clock_of_the_device() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    w.regimen(0, &m, daily(&["08:00", "02:30"]));
    let tokyo = hl_schema::time::zone("Asia/Tokyo").unwrap();
    let now = at("2027-01-10T00:00:00Z");
    let slots = w.state().slots(day("2027-01-10"), &tokyo, now);
    assert_eq!(slots.iter().map(|s| &s.local[11..]).collect::<Vec<_>>(), ["10:30", "16:00"]);
    // The night the clocks go forward: 02:30 does not exist.
    let slots = w.state().slots(day("2027-03-28"), &berlin(), now);
    assert_eq!((&slots[0].planned[11..], &slots[0].local[11..]), ("02:30", "03:30"));
}

#[test]
fn zones_more_than_a_day_apart() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    let mut plan = daily(&["00:30"]);
    plan["zone"] = json!("Pacific/Kiritimati");
    w.regimen(0, &m, plan);
    let pago = hl_schema::time::zone("Pacific/Pago_Pago").unwrap();
    let now = at("2027-01-10T00:00:00Z");
    for d in ["2027-01-09", "2027-01-10", "2027-01-11"] {
        assert_eq!(w.state().slots(day(d), &pago, now).len(), 1, "{d}");
    }
}
