//! Defects that an audit found in one record on one device. Every test states what must hold.
mod kit;
use hl_core::*;
use kit::*;
use serde_json::{Value as Json, json};
#[test]
fn what_is_saved_can_be_read_again() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = create(dir.path());
    let n = add(&mut core, &p, "NoteAdded", json!({"text": "a"}));
    let mut deep = json!("x");
    for _ in 0..70 {
        deep = json!([deep]);
    }
    let d =
        Draft::from_json("EventCorrected", &json!({"target": n, "data": {"text": "b", "more": deep}}), "app").unwrap();
    assert!(core.add(&p, d).is_err());
    for i in 0..3 {
        note(&mut core, &p, &format!("later {i}")).unwrap();
    }
    let count = |c: &Core| c.export_events(&p).unwrap().iter().filter(|e| e["type"] == "NoteAdded").count();
    let before = count(&core);
    drop(core);
    let core = open(dir.path());
    assert_eq!(before, count(&core));
}
#[test]
fn a_first_start_that_was_interrupted_can_be_repeated() {
    struct Dies(KeyFile);
    impl SecretStore for Dies {
        fn load(&self) -> std::result::Result<DeviceSecret, StoreError> {
            self.0.load()
        }
        fn save(&self, s: &DeviceSecret) -> std::result::Result<(), StoreError> {
            self.0.save(s)?;
            panic!("the power goes")
        }
        fn delete(&self) -> std::result::Result<(), StoreError> {
            self.0.delete()
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let (d, k) = (dir.path().join("data"), dir.path().join("key"));
    let died = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Core::create(&d, &Dies(KeyFile(k.clone())), env()).map(drop)
    }));
    assert!(died.is_err() && !database_path(&d).exists() && k.exists());
    let again = Core::create(&d, &KeyFile(k.clone()), env()).err().map(|e| e.to_string());
    assert_eq!(again, None);
    // Nothing is left that could delete the key of a record later.
    std::fs::rename(database_path(&d), dir.path().join("moved")).unwrap();
    assert!(Core::create(&d, &KeyFile(k.clone()), env()).is_err() && k.exists());
}

fn resources(core: &hl_core::Core, p: &hl_core::Id, kind: &str) -> Vec<Json> {
    let all: Json = serde_json::from_str(&core.export_fhir(p).unwrap()).unwrap();
    let list = all["entry"].as_array().unwrap().iter().map(|e| e["resource"].clone());
    list.filter(|r| r["resourceType"] == kind).collect()
}
fn plan(core: &mut hl_core::Core, p: &hl_core::Id) -> (String, String) {
    let m = add(core, p, "MedicineDefined", json!({"name": "Losartan"}));
    let schedule =
        json!({"rule": {"kind": "daily"}, "times": [{"at": "08:00"}], "zone": "Europe/Berlin", "follow": "zone"});
    let r = add(
        core,
        p,
        "RegimenStarted",
        json!({"medicine": m, "dose": {"amount": "50", "unit": "mg"}, "schedule": schedule, "start": "2026-01-01"}),
    );
    (m, r)
}

#[test]
fn fhir_exports_what_does_not_count() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = create(dir.path());
    let (m, r) = plan(&mut core, &p);
    let d = json!({"medicine": m, "amount": "50", "unit": "mg", "slot": format!("{r}/2026-01-02T08:00")});
    let a = add(&mut core, &p, "DoseTaken", d.clone());
    let b = add(&mut core, &p, "DoseTaken", d);
    let id = |s: &str| hl_core::parse_id(s).unwrap();
    core.resolve(&p, &[id(&a), id(&b)], &[id(&a)], None, "cli").unwrap();
    let n = resources(&core, &p, "MedicationAdministration");
    assert_eq!(n.len(), 1);
}

#[test]
fn fhir_ruled_out() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = create(dir.path());
    let d = add(&mut core, &p, "DiagnosisRecorded", json!({"name": "Epilepsy", "status": "confirmed"}));
    add(
        &mut core,
        &p,
        "DiagnosisClosed",
        json!({"diagnosis": d, "outcome": "ruled_out", "note": "was a misdiagnosis"}),
    );
    let c = &resources(&core, &p, "Condition")[0];
    assert_eq!(c["verificationStatus"]["coding"][0]["code"], "refuted");
}

#[test]
fn fhir_two_dosages_at_once() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = create(dir.path());
    let (_, r) = plan(&mut core, &p);
    add(
        &mut core,
        &p,
        "RegimenChanged",
        json!({"regimen": r, "effective": "2026-02-01", "dose": {"amount": "100", "unit": "mg"}}),
    );
    let s = &resources(&core, &p, "MedicationStatement")[0];
    let l = s["dosage"].as_array().unwrap();
    assert!(
        l.len() == 1
            || l.iter().all(|d| d.get("sequence").is_some() || d["timing"]["repeat"].get("boundsPeriod").is_some())
    );
}

#[test]
fn a_dose_is_never_a_thousandth() {
    for t in ["1 000 mg", "1\u{202f}000 mg", "1 1/2 tablets", "10 000 IU", "1 ½ tablets"] {
        assert!(hl_core::parse_dose(t).is_err(), "{t:?}");
    }
    assert_eq!(hl_core::parse_dose("2.5 ml").unwrap().amount, "2.5");
}

#[test]
fn supply_loses_its_unit() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = create(dir.path());
    let (m, _) = plan(&mut core, &p);
    let s = add(&mut core, &p, "SupplyUpdated", json!({"medicine": m, "left": "20", "unit": "ml"}));
    let r = core.state(&p).unwrap().record(&hl_core::parse_id(&s).unwrap()).unwrap();
    let line = core.words(&p, false).unwrap().line(&r);
    assert!(line.contains("ml"));
}

#[test]
fn a_broken_record_does_not_take_the_others_out_of_a_backup() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, mum) = create(dir.path());
    note(&mut core, &mum, "about Mum").unwrap();
    let tom = hl_core::parse_id(&core.add_person("Tom", "cli").unwrap().id).unwrap();
    note(&mut core, &tom, "about Tom").unwrap();
    let file = dir.path().join("recovery");
    core.export_recovery(&file).unwrap();
    let mut backup = core.backup().unwrap();
    // One bit in the first record of the file.
    backup.vault_logs[0][0].entry[40] ^= 1;
    let new = dir.path().join("new");
    let recovery = RecoveryFile::load(&file).unwrap();
    let restored = Core::restore(&new, &KeyFile(dir.path().join("key2")), env(), &backup, &recovery).unwrap();
    assert!(restored.damaged);
    let people = restored.core.people();
    assert_eq!(people.len(), 1);
    let left = hl_core::parse_id(&people[0].id).unwrap();
    assert!(restored.core.export_events(&left).unwrap().iter().any(|e| e["type"] == "NoteAdded"));
}
