mod kit;
use hl_log::State;
use kit::*;
use proptest::prelude::*;
use serde_json::json;

#[derive(Debug, Clone)]
enum Step {
    Sync(usize, usize),
    Write(usize, u8, usize, u8),
}

fn step() -> impl Strategy<Value = Step> {
    prop_oneof![
        1 => (0usize..4, 0usize..4).prop_map(|(a, b)| Step::Sync(a, b)),
        3 => (0usize..4, 0u8..14, any::<usize>(), any::<u8>()).prop_map(|(d, k, t, n)| Step::Write(d, k, t, n)),
    ]
}

/// Runs the steps on the given number of devices. Targets are chosen from what the device knows.
fn play(devices: usize, steps: &[Step]) -> World {
    let mut w = World::new(devices);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00", "20:00"]));
    w.sync_all();
    for s in steps {
        let (d, kind, pick, n) = match *s {
            Step::Sync(a, b) => {
                w.sync(a % devices, b % devices);
                continue;
            }
            Step::Write(d, kind, pick, n) => (d % devices, kind, pick, n),
        };
        let known: Vec<_> = w
            .items
            .iter()
            .filter(|i| w.devices[d].seen.get(&i.log).is_some_and(|s| *s >= i.seq))
            .filter(|i| !hl_schema::is_meta(&i.event.kind) || i.event.kind == "EventCorrected")
            .map(|i| (hl_schema::id_hex(&i.event.id), i.event.kind.clone(), i.collection.clone()))
            .collect();
        let of = |k: &str| {
            let list: Vec<_> = known.iter().filter(|i| i.1 == k).collect();
            (!list.is_empty()).then(|| list[pick % list.len()].0.clone())
        };
        let date = format!("2027-01-{:02}", 5 + n % 8);
        let slot = format!("{r}/2027-01-{:02}T08:00", 9 + n % 3);
        match kind {
            0 | 1 => drop(w.change(d, &r, &date, &(n % 5 + 1).to_string())),
            2 => drop(w.stop(d, &r, &date)),
            3 | 4 => drop(w.take(d, &m, &slot)),
            5 => drop(w.skip(d, &slot)),
            6 => drop(w.write(d, "AllergyRecorded", json!({"substance": n.to_string(), "kind": "allergy"}))),
            7 => drop(w.write(d, "NoKnownAllergies", json!({}))),
            8 => {
                if let Some(a) = of("AllergyRecorded") {
                    w.write(d, "AllergyEnded", json!({"allergy": a}));
                }
            }
            9 | 10 => {
                let amount = n.to_string();
                if let Some(t) = of("RegimenChanged") {
                    let data = json!({"regimen": r, "effective": date, "dose": {"amount": amount, "unit": "mg"}});
                    w.write(d, "EventCorrected", json!({"target": t, "data": data}));
                } else if let Some(t) = of("MedicineDefined") {
                    w.write(d, "EventCorrected", json!({"target": t, "data": {"name": amount}}));
                }
            }
            11 => {
                let targets: Vec<_> = known.iter().filter(|i| i.1 != "EventCorrected").collect();
                if pick % 3 == 0 && !targets.is_empty() {
                    w.write(d, "EventRetracted", json!({"target": targets[pick % targets.len()].0}));
                }
            }
            12 => drop(w.write(d, "PersonDetailsUpdated", json!({"display_name": n.to_string()}))),
            _ => {
                let conflicts = w.state().conflicts().to_vec();
                let ids: Vec<&String> = known.iter().map(|k| &k.0).collect();
                let visible: Vec<_> = conflicts.iter().filter(|c| c.events.iter().all(|e| ids.contains(&e))).collect();
                if !visible.is_empty() {
                    let events: Vec<&str> = visible[pick % visible.len()].events.iter().map(String::as_str).collect();
                    let keep = &events[..usize::from(n) % (events.len() + 1)];
                    if events.len() > 1 {
                        w.resolve(d, &events, keep);
                    }
                }
            }
        }
    }
    w
}

proptest! {
    #![proptest_config(ProptestConfig { cases: std::env::var("HL_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(400), failure_persistence: None, ..ProptestConfig::default() })]

    #[test]
    fn arrival_order_does_not_matter(devices in 1usize..=4,
                                     steps in proptest::collection::vec(step(), 1..45),
                                     order in any::<[u8; 32]>()) {
        let w = play(devices, &steps);
        let snapshot = |s: &State| s.snapshot(day("2027-01-10"), &berlin(), at("2027-01-10T12:00:00Z"));
        let expected = snapshot(&w.state());
        let mut items = w.items.clone();
        for round in 0..3u64 {
            items.sort_by_key(|i| hl_crypto::sha256(&[&order[..], &i.event.id, &round.to_be_bytes()].concat()));
            prop_assert_eq!(&snapshot(&State::new(&items)), &expected);
        }
        items.reverse();
        prop_assert_eq!(&snapshot(&State::new(&items)), &expected);

        // Whatever happened, a regimen in conflict never has "the" dose.
        for r in w.state().regimens() {
            prop_assert_eq!(r.conflict.is_some() && r.on(day("2027-01-10")).is_some(), false);
        }
    }

    #[test]
    fn a_resolution_ends_every_conflict_it_lists(devices in 2usize..=4, steps in proptest::collection::vec(step(), 1..40)) {
        let mut w = play(devices, &steps);
        for _ in 0..12 {
            w.sync_all();
            let Some(c) = w.state().conflicts().first().cloned() else { return Ok(()) };
            let events: Vec<&str> = c.events.iter().map(String::as_str).collect();
            w.resolve(0, &events, &events[..1]);
        }
        prop_assert!(w.state().conflicts().is_empty(), "{:?}", w.state().conflicts());
    }
}
