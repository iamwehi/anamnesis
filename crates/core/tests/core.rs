mod kit;
use hl_core::*;
use kit::*;
use serde_json::json;

fn filled(dir: &std::path::Path) -> (Core, Id) {
    let (mut core, p) = create(dir);
    let m = add(&mut core, &p, "MedicineDefined", json!({"name": "Losartan"}));
    let schedule =
        json!({"rule": {"kind": "daily"}, "times": [{"at": "08:00"}], "zone": "Europe/Berlin", "follow": "zone"});
    let r = add(
        &mut core,
        &p,
        "RegimenStarted",
        json!({"medicine": m, "dose": {"amount": "50", "unit": "mg"}, "schedule": schedule, "start": "2027-01-01"}),
    );
    add(
        &mut core,
        &p,
        "DoseTaken",
        json!({"medicine": m, "amount": "50", "unit": "mg", "slot": format!("{r}/2027-01-10T08:00")}),
    );
    add(&mut core, &p, "AllergyRecorded", json!({"substance": "Penicillin", "kind": "allergy"}));
    let n = add(&mut core, &p, "NoteAdded", json!({"text": "MARKER-IN-A-NOTE"}));
    core.correct(&p, &parse_id(&n).unwrap(), &json!({"text": "corrected"}), None, "cli").unwrap();
    (core, p)
}

#[test]
fn backup_wipe_restore() {
    let old = tempfile::tempdir().unwrap();
    let new = tempfile::tempdir().unwrap();
    let (mut core, p) = filled(old.path());
    let second = parse_id(&core.add_person("Dad", "cli").unwrap().id).unwrap();
    core.export_recovery(&old.path().join("recovery")).unwrap();
    let before = (snapshot(&core, &p), snapshot(&core, &second));
    core.save_backup(&new.path().join("backup")).unwrap();
    std::fs::rename(old.path().join("recovery"), new.path().join("recovery")).unwrap();
    drop(core);
    drop(old);

    let bytes = std::fs::read(new.path().join("backup")).unwrap();
    assert!(!bytes.windows(6).any(|w| w == b"MARKER"));
    let backup = Backup::load(&new.path().join("backup")).unwrap();
    let recovery = RecoveryFile::load(&new.path().join("recovery")).unwrap();
    let restore = |recovery: &RecoveryFile, backup: &Backup, dir: &std::path::Path| {
        Core::restore(&dir.join("data"), &KeyFile(dir.join("key")), env(), backup, recovery)
    };
    // The backup alone opens nothing.
    let stranger = RecoveryFile { account: recovery.account, secret: Secret::new([1; 32]) };
    assert!(restore(&stranger, &backup, new.path()).is_err());
    assert!(!new.path().join("data/health.db").exists() && !new.path().join("key").exists());

    let restored = restore(&recovery, &backup, new.path()).unwrap();
    assert!(!restored.damaged);
    let mut core = restored.core;
    assert_eq!((snapshot(&core, &p), snapshot(&core, &second)), before);
    note(&mut core, &p, "after the restore").unwrap();
    let after = snapshot(&core, &p);
    drop(core);
    assert_eq!(snapshot(&open(new.path()), &p), after);
    assert!(restore(&recovery, &backup, new.path()).is_err(), "never over an existing record");
}

#[test]
fn a_changed_backup_is_noticed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = filled(dir.path());
    core.export_recovery(&dir.path().join("recovery")).unwrap();
    let recovery = RecoveryFile::load(&dir.path().join("recovery")).unwrap();
    let good = core.backup().unwrap();
    let restore = |n: u8, b: &Backup| {
        let d = dir.path().join(n.to_string());
        std::fs::create_dir(&d).unwrap();
        Core::restore(&d.join("data"), &KeyFile(d.join("key")), env(), b, &recovery)
    };
    let mut b = Backup::decode(&good.encode()).unwrap();
    b.entries[2].body.as_mut().unwrap()[60] ^= 1;
    assert!(restore(1, &b).unwrap().damaged);
    let mut b = Backup::decode(&good.encode()).unwrap();
    b.entries.remove(2);
    // The only copy may have a hole. What comes before it is kept.
    let restored = restore(2, &b).unwrap();
    assert!(restored.damaged);
    assert!(restored.core.find_medicine(&restored.core.choose_person(None).unwrap(), "Losartan").is_ok());
    let mut b = Backup::decode(&good.encode()).unwrap();
    b.vault_logs[0][0].signature[3] ^= 1;
    assert!(restore(3, &b).is_err());
    let mut b = Backup::decode(&good.encode()).unwrap();
    b.vault_logs.clear();
    assert!(restore(4, &b).is_err());
}

#[test]
fn references_must_exist_and_fit() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = filled(dir.path());
    let m = hl_core::id_hex(&core.find_medicine(&p, "losartan").unwrap());
    let before = snapshot(&core, &p);
    let mut refused = |kind: &str, data| {
        let draft = Draft::from_json(kind, &data, "cli").unwrap();
        assert!(core.add(&p, draft).is_err(), "{kind} {data}");
    };
    refused("SymptomResolved", json!({"symptom": m}));
    refused("AllergyEnded", json!({"allergy": "00".repeat(16)}));
    refused("RegimenStopped", json!({"regimen": m, "effective": "2027-01-01"}));
    refused("DoseSkipped", json!({"slot": format!("{m}/2027-01-10T08:00")}));
    refused("EventRetracted", json!({"target": "00".repeat(16)}));
    refused("NoteAdded", json!({"text": "x".repeat(8192)}));
    assert_eq!(snapshot(&core, &p), before);
    drop(core);
    assert_eq!(snapshot(&open(dir.path()), &p), before, "nothing was written");
}

#[test]
fn people_are_never_guessed() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = create(dir.path());
    assert_eq!(core.choose_person(None).unwrap(), p);
    core.add_person("Dad", "cli").unwrap();
    assert!(core.choose_person(None).is_err());
    assert_eq!(core.choose_person(Some("mum")).unwrap(), p);
    assert!(core.choose_person(Some("mu")).is_err());
    assert!(core.add_person(" MUM ", "cli").is_err());
}

#[test]
fn a_planned_dose_needs_a_slot_of_its_plan() {
    let a = tempfile::tempdir().unwrap();
    let (mut one, p) = filled(a.path());
    let m = one.find_medicine(&p, "Losartan").unwrap();
    let r = one.state(&p).unwrap().regimens()[0].id.clone();
    let slot = format!("{r}/2027-01-11T08:00");
    let take = |slot: &str, dose: Option<&str>| Take {
        medicine: m,
        dose: dose.map(|d| parse_dose(d).unwrap()),
        slot: Some(slot.into()),
        at: None,
        note: None,
        known: vec![],
    };
    assert_eq!(one.take(&p, take(&slot, None), "cli").unwrap().data["amount"], "50");
    let other = "11".repeat(16);
    assert!(one.take(&p, take(&format!("{other}/2027-01-11T08:00"), None), "cli").is_err());
    assert!(one.take(&p, take(&format!("{r}/2027-01-11T09:00"), None), "cli").is_err(), "no such time in the plan");
}

#[test]
fn a_dose_that_nobody_saw_is_never_joined() {
    let a = tempfile::tempdir().unwrap();
    let (mut core, p) = filled(a.path());
    let m = core.find_medicine(&p, "Losartan").unwrap();
    let slot = format!("{}/2027-01-11T08:00", core.state(&p).unwrap().regimens()[0].id);
    let take = |known: &[&str]| Take {
        medicine: m,
        dose: None,
        slot: Some(slot.clone()),
        at: None,
        note: None,
        known: known.iter().map(|k| (*k).to_owned()).collect(),
    };
    // Another process logs the dose after this one looked.
    let first = open(a.path()).take(&p, take(&[]), "cli").unwrap().id;
    assert!(matches!(core.take(&p, take(&[]), "cli"), Err(Error::Refused(_))));
    assert!(matches!(core.skip(&p, &slot, None, None, &[], "cli"), Err(Error::Refused(_))));
    let second = core.take(&p, take(&[&first]), "cli").unwrap().id;

    // Now the slot was logged twice, and one of the two can be set aside.
    let ids = [parse_id(&first).unwrap(), parse_id(&second).unwrap()];
    let note = parse_id(&core.state(&p).unwrap().list("NoteAdded")[0].id).unwrap();
    assert!(core.resolve(&p, &[ids[0], note], &ids[..1], None, "cli").is_err(), "not about the same thing");
    assert!(core.resolve(&p, &ids, &[note], None, "cli").is_err());
    core.resolve(&p, &ids, &ids[..1], None, "cli").unwrap();
    let entries = core.state(&p).unwrap().slot_entries(&slot);
    assert_eq!(entries.iter().map(|e| &e.id).collect::<Vec<_>>(), [&first]);
}

#[test]
fn entries_without_effect_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = filled(dir.path());
    let plan = core.state(&p).unwrap().regimens()[0].clone();
    let m = parse_id(plan.medicine.as_ref().unwrap()).unwrap();
    let other = add(&mut core, &p, "MedicineDefined", json!({"name": "Metformin"}));
    let mut add = |kind: &str, data| core.add(&p, Draft::from_json(kind, &data, "cli").unwrap());
    let slot = format!("{}/2027-01-11T08:00", plan.id);
    assert!(add("DoseTaken", json!({"medicine": other, "amount": "1", "unit": "mg", "slot": slot})).is_err());
    let dose = json!({"amount": "75", "unit": "mg"});
    let change = |from: &str, end: Option<&str>| {
        let mut d = json!({"regimen": plan.id, "effective": from, "dose": dose});
        end.into_iter().for_each(|e| d["end"] = json!(e));
        d
    };
    assert!(add("RegimenChanged", change("2027-01-20", Some("2027-01-19"))).is_err());
    add("RegimenChanged", change("2027-01-20", Some("2027-01-25"))).unwrap();
    assert!(add("RegimenChanged", change("2027-01-26", None)).is_err(), "the plan is over by then");
    add("RegimenChanged", change("2027-01-26", Some("2027-01-30"))).unwrap();
    // A plan must not lose its medicine.
    assert!(core.retract(&p, &m, None, "cli").is_err());
    core.retract(&p, &parse_id(&plan.id).unwrap(), None, "cli").unwrap();
    core.retract(&p, &m, None, "cli").unwrap();
}

#[test]
fn after_damage_new_entries_go_to_a_new_log() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = create(dir.path());
    let dad = parse_id(&core.add_person("Dad", "cli").unwrap().id).unwrap();
    note(&mut core, &p, "one").unwrap();
    note(&mut core, &p, "two").unwrap();
    drop(core);
    let edit = |f: &dyn Fn(&hl_store::Tx) -> hl_store::Result<()>| {
        let key = KeyFile(dir.path().join("key")).load().unwrap();
        let mut db = hl_store::Database::open(&dir.path().join("data"), &key.database).unwrap();
        db.write::<_, hl_store::Error>(|tx| f(tx)).unwrap();
    };
    edit(&|tx| {
        let mut e = tx.entries(&p)?.pop().unwrap();
        tx.remove_unsent(&p, &e.log, e.seq)?;
        e.entry.body.as_mut().unwrap()[50] ^= 1;
        tx.add_entry(&p, &e)
    });
    let notes = |core: &Core| core.state(&p).unwrap().list("NoteAdded").len();
    let mut core = open(dir.path());
    assert_eq!(notes(&core), 1);
    assert!(core.person_info(&p).unwrap().damaged);
    note(&mut core, &p, "three").unwrap();
    note(&mut core, &p, "four").unwrap();
    drop(core);
    let mut core = open(dir.path());
    assert_eq!(notes(&core), 3, "what is saved must still be there after a restart");
    let results = core.verify().unwrap();
    assert_eq!(results.iter().filter(|v| !v.damaged.is_empty()).count(), 1);
    drop(core);

    // A record whose own log is broken does not lock the other one.
    edit(&|tx| {
        let log = tx.vault_log(&p)?;
        tx.add_vault_entry(&p, log.len() as u64, &log[0])
    });
    let mut core = open(dir.path());
    assert_eq!(core.broken_records().len(), 1);
    assert!(core.choose_person(None).is_err(), "there are still two people");
    note(&mut core, &dad, "fine").unwrap();
}

#[test]
fn a_recovery_file_newer_than_the_backup_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, _) = create(dir.path());
    assert!(!core.has_recovery());
    let early = core.backup().unwrap();
    core.export_recovery(&dir.path().join("recovery")).unwrap();
    assert!(core.has_recovery());
    let recovery = RecoveryFile::load(&dir.path().join("recovery")).unwrap();
    let to = dir.path().join("new");
    let Err(e) = Core::restore(&to, &KeyFile(dir.path().join("key2")), env(), &early, &recovery) else { panic!() };
    assert!(e.to_string().contains("newer than the backup"), "{e}");
}

#[test]
fn an_unknown_time_zone_is_an_error() {
    assert!(Env::system(Some("CET-1CEST".into())).is_err());
}
