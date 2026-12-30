mod kit;
use hl_log::{Allergies, SlotState, State};
use hl_schema::parse_id;
use kit::*;
use serde_json::json;

fn slot_states(s: &State, d: &str, now: &str) -> Vec<(String, SlotState)> {
    s.slots(day(d), &berlin(), at(now)).into_iter().map(|s| (s.planned, s.state)).collect()
}
fn dose_on(s: &State, regimen: &str, d: &str) -> Option<String> {
    s.regimen(&parse_id(regimen).unwrap()).unwrap().on(day(d)).map(|v| v.dose.amount.clone())
}

#[test]
fn every_slot_state() {
    let mut w = World::new(2);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00", "20:00"]));
    w.sync_all();
    let morning = format!("{r}/2027-01-10T08:00");
    let one = |w: &World| w.state().slots(day("2027-01-10"), &berlin(), at("2027-01-10T12:00:00Z")).remove(0);

    assert_eq!(one(&w).state, SlotState::NotLogged);
    assert_eq!(slot_states(&w.state(), "2027-01-10", "2027-01-10T12:00:00Z")[1].1, SlotState::Upcoming);
    // Exactly at the planned minute the time is reached.
    assert_eq!(slot_states(&w.state(), "2027-01-10", "2027-01-10T07:00:00Z")[0].1, SlotState::NotLogged);

    let first = w.take(0, &m, &morning);
    assert_eq!(one(&w).state, SlotState::Taken);
    let second = w.take(1, &m, &morning);
    let twice = one(&w);
    assert_eq!(twice.state, SlotState::LoggedTwice);
    assert_eq!(twice.entries.len(), 2, "both are kept and shown");
    assert_ne!(twice.entries[0].author, twice.entries[1].author);
    w.sync_all();
    w.write(0, "EventRetracted", json!({"target": second}));
    assert_eq!(one(&w).state, SlotState::Taken);

    let skipped = w.skip(1, &morning);
    assert_eq!(one(&w).state, SlotState::Conflict);
    assert_eq!(w.state().conflicts().len(), 1);
    w.sync_all();
    w.resolve(0, &[&first, &skipped], &[&skipped]);
    assert_eq!(one(&w).state, SlotState::Skipped);
    assert!(w.state().conflicts().is_empty());
}

#[test]
fn a_new_entry_concurrent_with_the_resolution_opens_the_conflict_again() {
    let mut w = World::new(3);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.sync_all();
    let slot = format!("{r}/2027-01-10T08:00");
    let (a, b) = (w.take(0, &m, &slot), w.skip(1, &slot));
    w.sync_all();
    w.resolve(0, &[&a, &b], &[&a]);
    assert!(w.state().conflicts().is_empty());
    let c = w.skip(2, &slot);
    let s = w.state();
    let mut all = vec![a.clone(), b.clone(), c.clone()];
    all.sort();
    assert_eq!(s.conflicts()[0].events, all);
    w.sync_all();
    w.resolve(1, &[&a, &b, &c], &[&a]);
    assert!(w.state().conflicts().is_empty());
}

#[test]
fn contradicting_resolutions_drop_nothing() {
    let mut w = World::new(2);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.sync_all();
    let slot = format!("{r}/2027-01-10T08:00");
    let (a, b) = (w.take(0, &m, &slot), w.skip(1, &slot));
    w.sync_all();
    w.resolve(0, &[&a, &b], &[&a]);
    w.resolve(1, &[&a, &b], &[&b]);
    let s = w.state();
    assert_eq!(s.conflicts().len(), 1);
    assert_eq!(s.slots(day("2027-01-10"), &berlin(), at("2027-01-10T12:00:00Z"))[0].entries.len(), 2);
}

#[test]
fn an_earlier_decision_about_others_stays() {
    let mut w = World::new(2);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.sync_all();
    let slot = format!("{r}/2027-01-10T08:00");
    let (a, b) = (w.take(0, &m, &slot), w.skip(1, &slot));
    w.sync_all();
    w.resolve(0, &[&a, &b], &[&a]);
    w.sync_all();
    let c = w.skip(1, &slot);
    w.sync_all();
    w.resolve(0, &[&a, &c], &[&a]);
    let entries = w.state().slots(day("2027-01-10"), &berlin(), at("2027-01-10T12:00:00Z")).remove(0).entries;
    assert_eq!(entries.iter().map(|e| e.id.clone()).collect::<Vec<_>>(), [a], "b does not come back");
}

#[test]
fn regimen_versions_apply_from_their_day() {
    let mut w = World::new(2);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.change(0, &r, "2027-02-01", "75");
    w.change(0, &r, "2027-01-15", "60");
    let s = w.state();
    assert_eq!(dose_on(&s, &r, "2026-12-31"), None);
    assert_eq!(dose_on(&s, &r, "2027-01-14").as_deref(), Some("50"));
    assert_eq!(dose_on(&s, &r, "2027-01-15").as_deref(), Some("60"));
    assert_eq!(dose_on(&s, &r, "2027-02-01").as_deref(), Some("75"));
    // The same day again: the later knowledge wins, also over a stop.
    w.change(0, &r, "2027-02-01", "80");
    assert_eq!(dose_on(&w.state(), &r, "2027-02-01").as_deref(), Some("80"));
    w.stop(0, &r, "2027-02-01");
    assert_eq!(dose_on(&w.state(), &r, "2027-02-01"), None);
    assert!(!w.state().regimen(&parse_id(&r).unwrap()).unwrap().is_current(day("2027-02-01")));
}

#[test]
fn a_stop_ends_changes_planned_before_it() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.change(0, &r, "2027-03-01", "75");
    w.stop(0, &r, "2027-02-10");
    assert_eq!(dose_on(&w.state(), &r, "2027-03-02"), None, "the medicine must not start again by itself");
    assert!(slot_states(&w.state(), "2027-03-02", "2027-01-10T12:00:00Z").is_empty());
    w.change(0, &r, "2027-04-01", "25");
    assert_eq!(dose_on(&w.state(), &r, "2027-04-01").as_deref(), Some("25"), "written after the stop, on purpose");
}

#[test]
fn an_end_date_is_the_last_day() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.write(0, "RegimenChanged", json!({"regimen": r, "effective": "2027-01-05", "end": "2027-01-10"}));
    assert_eq!(slot_states(&w.state(), "2027-01-10", "2027-01-10T00:00:00Z").len(), 1);
    assert_eq!(slot_states(&w.state(), "2027-01-11", "2027-01-10T00:00:00Z").len(), 0);
}

#[test]
fn concurrent_changes_show_every_version_and_choose_none() {
    let mut w = World::new(2);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.sync_all();
    let a = w.change(0, &r, "2027-01-05", "75");
    let b = w.change(1, &r, "2027-03-05", "25");
    let s = w.state();
    let reg = s.regimen(&parse_id(&r).unwrap()).unwrap();
    assert!(reg.conflict.is_some() && reg.on(day("2027-01-10")).is_none());
    let mut doses: Vec<_> = reg.versions.iter().map(|v| v.dose.amount.as_str()).collect();
    doses.sort();
    assert_eq!(doses, ["25", "50", "75"]);
    let slot = s.slots(day("2027-01-10"), &berlin(), at("2027-01-10T00:00:00Z")).remove(0);
    assert!(slot.regimen_conflict);
    assert_eq!(slot.doses.len(), 2, "75 in one version, still 50 in the other");

    // A later change does not decide for the user. Only a resolution does.
    w.sync_all();
    let c = w.change(0, &r, "2027-04-01", "10");
    assert_eq!(w.state().conflicts()[0].events.len(), 2);
    w.resolve(0, &[&a, &b], &[&b]);
    let s = w.state();
    assert!(s.conflicts().is_empty());
    assert_eq!(dose_on(&s, &r, "2027-01-10").as_deref(), Some("50"));
    assert_eq!(dose_on(&s, &r, "2027-03-10").as_deref(), Some("25"));
    let _ = c;
}

#[test]
fn both_changes_can_be_kept_unless_they_begin_on_the_same_day() {
    for (second_day, still) in [("2027-03-05", false), ("2027-01-05", true)] {
        let mut w = World::new(2);
        let m = w.medicine(0);
        let r = w.regimen(0, &m, daily(&["08:00"]));
        w.sync_all();
        let (a, b) = (w.change(0, &r, "2027-01-05", "75"), w.change(1, &r, second_day, "25"));
        w.sync_all();
        w.resolve(0, &[&a, &b], &[&a, &b]);
        assert_eq!(!w.state().conflicts().is_empty(), still);
    }
}

#[test]
fn corrections() {
    let mut w = World::new(2);
    let m = w.write(0, "MedicineDefined", json!({"name": "Losratan"}));
    let id = parse_id(&m).unwrap();
    let correct =
        |w: &mut World, d, name: &str| w.write(d, "EventCorrected", json!({"target": m, "data": {"name": name}}));
    correct(&mut w, 0, "Losartan");
    w.sync_all();
    correct(&mut w, 1, "Losartan 50");
    assert_eq!(w.state().medicine_name(&id).unwrap(), "Losartan 50");
    let a = correct(&mut w, 0, "Valsartan");
    let s = w.state();
    assert_eq!(s.conflicts()[0].about, "correction");
    assert_eq!(s.record(&id).unwrap().versions.len(), 2);
    w.sync_all();
    correct(&mut w, 1, "Losartan");
    assert!(w.state().conflicts().is_empty(), "one written after both wins");
    assert_eq!(s.history(&id)[0].data["name"], "Losratan");
    let _ = a;
    w.sync_all();
    let (a, b) = (correct(&mut w, 0, "Lisinopril"), correct(&mut w, 1, "Losartan 50"));
    assert_eq!(w.state().conflicts().len(), 1);
    w.sync_all();
    w.resolve(1, &[&a, &b], &[&a]);
    assert!(w.state().conflicts().is_empty(), "a resolution lists the corrections");
    assert_eq!(w.state().medicine_name(&id).unwrap(), "Lisinopril");
    w.sync_all();
    w.write(0, "EventRetracted", json!({"target": m}));
    let s = w.state();
    assert_eq!(s.medicine_name(&id), None);
    assert!(s.medicines().is_empty());
    assert_eq!(s.history(&id).len(), 9, "history keeps everything");
}

#[test]
fn allergies_have_three_states() {
    let mut w = World::new(2);
    let state = |w: &World| w.state().allergies().headline();
    assert_eq!(state(&w), "Not recorded");
    w.write(0, "NoKnownAllergies", json!({}));
    assert_eq!(state(&w), "No known allergies");
    // Concurrent with the statement: it no longer holds, even after this allergy ends.
    let a = w.write(1, "AllergyRecorded", json!({"substance": "Penicillin", "kind": "allergy"}));
    assert!(matches!(w.state().allergies(), Allergies::Active { allergies } if allergies.len() == 1));
    w.sync_all();
    w.write(0, "AllergyEnded", json!({"allergy": a}));
    assert_eq!(state(&w), "Not recorded");
    w.write(0, "NoKnownAllergies", json!({}));
    assert_eq!(state(&w), "No known allergies");
    let b = w.write(0, "AllergyRecorded", json!({"substance": "Nuts", "kind": "allergy"}));
    w.write(0, "NoKnownAllergies", json!({}));
    assert_eq!(state(&w), "Allergies", "an active allergy is always shown");
    w.write(0, "EventRetracted", json!({"target": b}));
    assert_eq!(state(&w), "No known allergies", "entered by mistake");
}

#[test]
fn as_needed_shows_two_numbers() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    w.regimen(
        0,
        &m,
        json!({"rule": {"kind": "as_needed", "max_per_day": "2"}, "times": [], "zone": ZONE, "follow": "zone"}),
    );
    for _ in 0..3 {
        w.write(0, "DoseTaken", json!({"medicine": m, "amount": "50", "unit": "mg"}));
    }
    let a = w.state().as_needed(day("2027-01-10"), &berlin()).remove(0);
    assert_eq!((a.logged_today, a.max_per_day.as_deref()), (3, Some("2")));
    assert!(w.state().slots(day("2027-01-10"), &berlin(), at("2027-01-10T12:00:00Z")).is_empty());
}

#[test]
fn clock_changes_in_berlin() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    w.regimen(0, &m, daily(&["02:30"]));
    let s = w.state();
    let slot = |d| s.slots(day(d), &berlin(), at("2027-01-10T00:00:00Z")).remove(0);
    let spring = slot("2027-03-28");
    assert_eq!((spring.planned.as_str(), spring.instant.as_str()), ("2027-03-28T02:30", "2027-03-28T01:30:00Z"));
    assert!(spring.id.ends_with("/2027-03-28T02:30"), "03:30 on the clock, but the ID keeps the plan");
    let autumn = slot("2027-10-31");
    assert_eq!(autumn.instant, "2027-10-31T00:30:00Z", "the first of the two");
    assert_eq!(s.slots(day("2027-10-31"), &berlin(), at("2027-01-10T00:00:00Z")).len(), 1);
}

#[test]
fn home_time_and_travel_time() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    w.regimen(0, &m, daily(&["08:00"]));
    let mut traveller = daily(&["08:00"]);
    traveller["follow"] = json!("traveller");
    w.regimen(0, &m, traveller);
    let tokyo = hl_schema::time::zone("Asia/Tokyo").unwrap();
    let slots = w.state().slots(day("2027-01-10"), &tokyo, at("2027-01-09T00:00:00Z"));
    let instants: Vec<_> = slots.iter().map(|s| s.instant.as_str()).collect();
    assert_eq!(instants, ["2027-01-09T23:00:00Z", "2027-01-10T07:00:00Z"]);
    // Berlin 08:00 is the evening before in Honolulu, but still one slot a day.
    let honolulu = hl_schema::time::zone("Pacific/Honolulu").unwrap();
    assert_eq!(w.state().slots(day("2027-01-10"), &honolulu, at("2027-01-09T00:00:00Z")).len(), 2);
}

#[test]
fn schedule_rules() {
    let on = |rule: serde_json::Value, from: &str, days: u32| {
        let mut w = World::new(1);
        let m = w.medicine(0);
        w.regimen(
            0,
            &m,
            json!({"rule": rule, "times": [{"at": "08:00", "amount": "1"}], "zone": ZONE, "follow": "zone"}),
        );
        let s = w.state();
        let mut d = day(from);
        let mut out = vec![];
        for _ in 0..days {
            if !s.slots(d, &berlin(), at("2027-01-01T00:00:00Z")).is_empty() {
                out.push(d.day());
            }
            d = d.tomorrow().unwrap();
        }
        out
    };
    // 2027-01-04 is a Monday.
    assert_eq!(on(json!({"kind": "weekdays", "days": [1, 7]}), "2027-01-04", 8), [4, 10, 11]);
    assert_eq!(on(json!({"kind": "every_n_days", "n": 3, "anchor": "2027-01-02"}), "2027-01-01", 10), [2, 5, 8]);
}

#[test]
fn a_logged_dose_stays_visible_when_the_plan_changes() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00"]));
    w.take(0, &m, &format!("{r}/2027-01-10T08:00"));
    w.write(0, "RegimenChanged", json!({"regimen": r, "effective": "2027-01-02", "schedule": daily(&["09:00"])}));
    let states = slot_states(&w.state(), "2027-01-10", "2027-01-10T12:00:00Z");
    assert_eq!(
        states,
        [("2027-01-10T08:00".into(), SlotState::Taken), ("2027-01-10T09:00".into(), SlotState::NotLogged)]
    );
}

#[test]
fn moved_twice_at_once() {
    let mut w = World::new(2);
    let moment = |h: &str| json!({"instant": format!("2027-02-01T{h}:00:00Z"), "zone": "UTC", "local": format!("2027-02-01T{h}:00")});
    let a = w.write(0, "AppointmentPlanned", json!({"starts": moment("09")}));
    w.sync_all();
    w.write(0, "AppointmentMoved", json!({"appointment": a, "starts": moment("10")}));
    assert_eq!(w.state().appointments()[0]["starts"].as_array().unwrap().len(), 1);
    w.write(1, "AppointmentMoved", json!({"appointment": a, "starts": moment("11")}));
    assert_eq!(w.state().appointments()[0]["starts"].as_array().unwrap().len(), 2);
    assert_eq!(w.state().conflicts()[0].about, "appointment");
}

#[test]
fn a_reused_id_cannot_hide_the_original() {
    let mut w = World::new(2);
    let a = w.write(0, "AllergyRecorded", json!({"substance": "Penicillin", "kind": "allergy"}));
    w.sync_all();
    w.write(1, "AllergyRecorded", json!({"substance": "Nothing", "kind": "allergy"}));
    let id = parse_id(&a).unwrap();
    w.items[1].event.id = id;
    let s = w.state();
    assert_eq!(s.record(&id).unwrap().data["substance"], "Penicillin");
    assert_eq!(s.reused_ids().len(), 1);
}
