//! Defects that an audit found in what the phones show. Every test states what must hold.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use hl_mobile::*;
use serde_json::{Value as Json, json};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Chain(Mutex<Option<Vec<u8>>>);
impl SecretKeeper for Chain {
    fn load(&self) -> Result<Option<Vec<u8>>, KeeperError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, secret: Vec<u8>) -> Result<(), KeeperError> {
        let mut place = self.0.lock().unwrap();
        if place.is_some() {
            return Err(KeeperError::Unavailable);
        }
        *place = Some(secret);
        Ok(())
    }
    fn delete(&self) -> Result<(), KeeperError> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}
fn read(text: String) -> Json {
    assert!(!text.to_lowercase().contains("missed"));
    serde_json::from_str(&text).unwrap()
}

#[test]
fn a_paused_medicine_does_not_look_current_on_the_card() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").display().to_string();
    let place =
        Place::new(path, "http://localhost:1".into(), "Europe/Berlin".into(), Arc::new(Chain::default())).unwrap();
    let h = place.create().unwrap();
    let mum = h.add_person("Mum".into()).unwrap();
    let add = |kind: &str, data: Json| {
        read(h.add(mum.clone(), kind.into(), data.to_string(), None, vec![]).unwrap())["record"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let m = add("MedicineDefined", json!({"name": "Warfarin"}));
    let schedule =
        json!({"rule": {"kind": "daily"}, "times": [{"at": "08:00"}], "zone": "Europe/Berlin", "follow": "zone"});
    let r = add(
        "RegimenStarted",
        json!({"medicine": m, "dose": {"amount": "5", "unit": "mg"}, "schedule": schedule, "start": "2026-01-01"}),
    );
    add("RegimenStopped", json!({"regimen": r, "effective": "2026-02-01"}));
    add("RegimenChanged", json!({"regimen": r, "effective": "2090-01-01", "dose": {"amount": "5", "unit": "mg"}}));
    let card = read(h.card(mum.clone()).unwrap());
    assert!(card.to_string().contains("paused, again from 2090-01-01"), "{card}");
}

#[test]
fn a_correction_stays_in_the_zone_of_the_entry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").display().to_string();
    let zone = "America/New_York".to_owned();
    let place = Place::new(path, "http://localhost:1".into(), zone, Arc::new(Chain::default())).unwrap();
    let h = place.create().unwrap();
    let mum = h.add_person("Mum".into()).unwrap();
    let data = json!({"starts": "2027-02-01T14:30"}).to_string();
    let r = read(h.add(mum.clone(), "AppointmentPlanned".into(), data, None, vec![]).unwrap());
    let (id, seen) = (r["record"]["id"].as_str().unwrap().to_owned(), r["record"]["data"].clone());
    h.set_zone("Europe/Berlin".into()).unwrap();
    // The form shows 14:30, and the user picks 15:00.
    let mut new = seen.clone();
    new["starts"] = json!("2027-02-01T15:00");
    h.correct(mum.clone(), id, seen.to_string(), new.to_string(), None).unwrap();
    let starts = read(h.appointments(mum).unwrap())["appointments"][0]["starts"][0].clone();
    assert_eq!((&starts["instant"], &starts["zone"]), (&json!("2027-02-01T20:00:00Z"), &json!("America/New_York")));
}
