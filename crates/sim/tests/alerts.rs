//! Alerts for caregivers, from the plan to the push and back to the text on the phone.
mod kit;
use hl_core::*;
use hl_server::{memory::Memory, push::Push};
use kit::*;
use serde_json::json;
use std::sync::{Mutex, atomic::Ordering::Relaxed};

fn phone(l: &Local<Memory>, n: u64) -> Mutex<Core> {
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    let env = Env { clock: Box::new(now), random: Box::new(hl_sim::Rng::new(n)), zone: "UTC".into() };
    let core = Mutex::new(Core::in_memory(env).unwrap());
    connect(&core, l, "memory", None).unwrap();
    core
}
fn add(core: &Mutex<Core>, p: &Id, kind: &str, data: serde_json::Value) -> String {
    core.lock().unwrap().add(p, Draft::from_json(kind, &data, "cli").unwrap()).unwrap().id
}
struct World {
    l: Local<Memory>,
    patient: Mutex<Core>,
    caregiver: Mutex<Core>,
    p: Id,
    regimen: String,
}
impl World {
    /// The caregiver wants to hear of the dose at 08:00. It is 07:00 on 11 January 2027.
    fn new() -> Self {
        let l = Local::new(runtime(), Memory::default(), 100_000);
        l.clock.store("2027-01-11T07:00:00Z".parse::<jiff::Timestamp>().unwrap().as_second() as u64, Relaxed);
        let (patient, caregiver) = (phone(&l, 1), phone(&l, 2));
        let p = parse_id(&patient.lock().unwrap().add_person("Mum", "cli").unwrap().id).unwrap();
        let medicine = add(&patient, &p, "MedicineDefined", json!({"name": "Metoprolol"}));
        let schedule = json!({"rule": {"kind": "daily"}, "times": [{"at": "08:00"}], "zone": "UTC", "follow": "zone"});
        let dose = json!({"amount": "50", "unit": "mg"});
        let data = json!({"medicine": medicine, "dose": dose, "schedule": schedule, "start": "2027-01-01"});
        let regimen = add(&patient, &p, "RegimenStarted", data);
        sync(&patient, &l).unwrap();
        let theirs = caregiver.lock().unwrap().account_id();
        share(&patient, &l, &p, &theirs, Role::Editor).unwrap();
        sync(&caregiver, &l).unwrap();
        accept(&caregiver, &l, &p).unwrap();
        sync(&caregiver, &l).unwrap();
        set_push(&caregiver, &l, Some(("apns", "caregiver-phone"))).unwrap();
        let alert = Alert { grace_minutes: 58, accounts: vec![hex::encode(theirs)] };
        caregiver.lock().unwrap().set_alert(&p, &parse_id(&regimen).unwrap(), Some(alert)).unwrap();
        sync(&caregiver, &l).unwrap();
        Self { l, patient, caregiver, p, regimen }
    }
    fn pushes(&self) -> Vec<Id> {
        self.l.runtime.block_on(self.l.server.tick());
        let list = std::mem::take(&mut *self.l.push.0.lock().unwrap());
        list.into_iter().filter_map(|(_, p)| if let Push::Timer(id) = p { Some(id) } else { None }).collect()
    }
    fn slot(&self) -> String {
        format!("{}/2027-01-11T08:00", self.regimen)
    }
}

#[test]
fn an_alert_comes_and_says_what_is_known() {
    let w = World::new();
    w.l.pass(119 * 60);
    // The sync just before it fires must not take it back.
    sync(&w.caregiver, &w.l).unwrap();
    assert!(w.pushes().is_empty(), "58 minutes are rounded up to 09:00");
    w.l.pass(60);
    sync(&w.caregiver, &w.l).unwrap();
    let [timer] = w.pushes()[..] else { panic!("one alert") };
    let text = w.caregiver.lock().unwrap().alert_text(&timer).unwrap().text;
    assert_eq!(text, "Mum: 08:00 dose not logged");
    assert!(!PUSH_TEXT.contains("dose"));
    assert!(w.caregiver.lock().unwrap().alert_text(&[9; 16]).is_none());
    w.l.pass(3600);
    assert!(w.pushes().is_empty(), "once");
}

#[test]
fn logging_on_another_phone_stops_it() {
    let w = World::new();
    w.l.pass(3600 + 60);
    add(&w.patient, &w.p, "DoseSkipped", json!({"slot": w.slot()}));
    sync(&w.patient, &w.l).unwrap();
    w.l.pass(2 * 3600);
    assert!(w.pushes().is_empty());
}

#[test]
fn alerts_survive_a_new_vault_key_and_end_with_the_membership() {
    let w = World::new();
    // The patient lets in a third person and removes them: the key changes and the server drops all timers.
    let third = phone(&w.l, 3);
    let theirs = third.lock().unwrap().account_id();
    share(&w.patient, &w.l, &w.p, &theirs, Role::Viewer).unwrap();
    remove_member(&w.patient, &w.l, &w.p, &theirs).unwrap();
    sync(&w.caregiver, &w.l).unwrap();
    w.l.pass(2 * 3600 + 60);
    let [timer] = w.pushes()[..] else { panic!("one alert") };
    assert!(w.caregiver.lock().unwrap().alert_text(&timer).is_some());

    let caregiver = w.caregiver.lock().unwrap().account_id();
    remove_member(&w.patient, &w.l, &w.p, &caregiver).unwrap();
    w.l.pass(24 * 3600);
    assert!(w.pushes().is_empty(), "no alerts for someone who was removed");
}

/// "Delete this chat" means its content, on the server and on the phones of the others.
#[test]
fn a_deleted_chat_is_gone_everywhere() {
    let w = World::new();
    let keep = |c: &Mutex<Core>| c.lock().unwrap().chats(&w.p).unwrap();
    {
        let mut core = w.patient.lock().unwrap();
        core.keep_chats(&w.p, true).unwrap();
        core.save_chat(&w.p, &[1; 16], &[("user", "SECRET one"), ("assistant", "an answer")]).unwrap();
        core.save_chat(&w.p, &[2; 16], &[("user", "stays")]).unwrap();
    }
    sync(&w.patient, &w.l).unwrap();
    sync(&w.caregiver, &w.l).unwrap();
    assert_eq!(keep(&w.caregiver).len(), 2);
    let deleted: Vec<Id> = {
        let mut core = w.patient.lock().unwrap();
        let chat = "01".repeat(16);
        let ids = core.chats(&w.p).unwrap().into_iter().find(|c| c.id == chat).unwrap().messages;
        core.delete_chat(&w.p, &chat).unwrap();
        ids.iter().map(|m| parse_id(&m.id).unwrap()).collect()
    };
    // Twice: a sync that ends before the content is deleted goes on with it the next time.
    for core in [&w.patient, &w.caregiver, &w.patient, &w.caregiver] {
        let r = sync(core, &w.l).unwrap();
        assert!(r.problems.is_empty() && r.failed.is_empty(), "{:?} {:?}", r.problems, r.failed);
    }
    for core in [&w.patient, &w.caregiver] {
        assert_eq!(keep(core).len(), 1);
        let core = core.lock().unwrap();
        for id in &deleted {
            assert!(core.state(&w.p).unwrap().history(id).is_empty(), "its content can still be read");
        }
        assert!(core.export_events(&w.p).unwrap().iter().all(|e| !e.to_string().contains("SECRET")));
    }
    // A new device cannot get it either.
    let entries = w.patient.lock().unwrap().backup().unwrap().entries;
    assert_eq!(entries.iter().filter(|e| e.body.is_none()).count(), 2);
}

/// Without this right every answer would come with "this chat was not kept".
#[test]
fn a_logger_cannot_keep_chats() {
    let w = World::new();
    let theirs = w.caregiver.lock().unwrap().account_id();
    set_role(&w.patient, &w.l, &w.p, &theirs, Role::Logger).unwrap();
    sync(&w.caregiver, &w.l).unwrap();
    assert!(w.caregiver.lock().unwrap().keep_chats(&w.p, true).is_err());
}
