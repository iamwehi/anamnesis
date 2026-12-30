//! A client that was changed to ignore the rules of section 5.2. The server lets its entries through, because it
//! cannot read them. Honest clients must ignore them and say so.
mod kit;
use hl_account::Role;
use hl_core::{Core, Env, Id, id_hex, parse_id};
use hl_server::memory::Memory;
use kit::*;
use serde_json::{Value as Json, json};
use std::sync::{Mutex, atomic::Ordering::Relaxed};

struct Table {
    l: Local<Memory>,
}
impl Table {
    fn new() -> Self {
        Self { l: Local::new(runtime(), Memory::default(), 100_000) }
    }
    fn honest(&self) -> (Mutex<Core>, Id) {
        let clock = self.l.clock.clone();
        let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
        let env = Env { clock: Box::new(now), random: Box::new(hl_sim::Rng::new(5)), zone: "UTC".into() };
        let mut core = Core::in_memory(env).unwrap();
        let person = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
        let core = Mutex::new(core);
        hl_core::connect(&core, &self.l, "memory", None).unwrap();
        hl_core::sync(&core, &self.l).unwrap();
        (core, person)
    }
}

fn write(core: &Mutex<Core>, p: &Id, kind: &str, data: Json) -> String {
    let draft = hl_core::Draft::from_json(kind, &data, "cli").unwrap();
    core.lock().unwrap().add(p, draft).unwrap().id
}

/// One entry of each kind of right.
fn attempts(theirs: &str) -> Vec<(&'static str, Json)> {
    let dose = json!({"medicine": theirs, "amount": "1", "unit": "mg"});
    vec![
        ("NoteAdded", json!({"text": "hello"})),
        ("SymptomObserved", json!({"name": "headache"})),
        ("DoseTaken", dose),
        ("MedicineDefined", json!({"name": "Aspirin"})),
        ("NoKnownAllergies", json!({})),
        ("EventRetracted", json!({"target": theirs})),
        ("EventCorrected", json!({"target": theirs, "data": {"name": "Poison"}})),
        ("AccessLogged", json!({"accessor": "x", "collections": ["notes"]})),
    ]
}

#[test]
fn others_ignore_what_a_role_does_not_allow() {
    for (role, allowed) in [
        (Role::Viewer, &["AccessLogged"][..]),
        (Role::Logger, &["NoteAdded", "SymptomObserved", "DoseTaken", "AccessLogged"]),
        (
            Role::Editor,
            &["NoteAdded", "SymptomObserved", "DoseTaken", "MedicineDefined", "NoKnownAllergies", "AccessLogged"],
        ),
    ] {
        let t = Table::new();
        let (core, p) = t.honest();
        let medicine = write(&core, &p, "MedicineDefined", json!({"name": "Losartan"}));
        hl_core::sync(&core, &t.l).unwrap();
        let mut bad = Raw::joined(&t.l, &t.l.clock);
        hl_core::share(&core, &t.l, &p, &bad.account.id, role).unwrap();
        let log = bad.open_log(&p);
        let mut sent = Vec::new();
        let mut ids = Vec::new();
        for (kind, data) in attempts(&medicine) {
            // The last two would change the medicine that the others build on.
            if role == Role::Editor && kind.starts_with("Event") {
                continue;
            }
            let (id, e) = bad.seal(&p, log, &sent, kind, data);
            sent.push(e);
            ids.push((kind, id_hex(&id)));
        }
        bad.send(&p, &sent).unwrap();
        assert!(hl_core::sync(&core, &t.l).unwrap().problems.is_empty());

        let mut core = core.lock().unwrap();
        let ignored = core.verify().unwrap()[0].ignored.len();
        assert_eq!(ignored, ids.len() - allowed.len(), "{role:?}");
        let state = core.state(&p).unwrap();
        for (kind, id) in ids {
            let counts = state.event(&parse_id(&id).unwrap()).is_some();
            assert_eq!(counts, allowed.contains(&kind), "{role:?} {kind}");
        }
        let name = state.medicine_name(&parse_id(&medicine).unwrap());
        assert_eq!(name.as_deref(), Some("Losartan"), "{role:?}");
    }
}

#[test]
fn nobody_signs_as_another_or_writes_to_a_closed_log() {
    let t = Table::new();
    let (core, p) = t.honest();
    let me = core.lock().unwrap().account_id();
    let mut bad = Raw::joined(&t.l, &t.l.clock);
    hl_core::share(&core, &t.l, &p, &bad.account.id, Role::Editor).unwrap();
    let log = bad.open_log(&p);
    bad.author = Some(me);
    let (_, forged) = bad.seal(&p, log, &[], "NoteAdded", json!({"text": "Mum said so"}));
    bad.author = None;
    let (_, good) = bad.seal(&p, log, std::slice::from_ref(&forged), "NoteAdded", json!({"text": "mine"}));
    bad.send(&p, &[forged.clone(), good.clone()]).unwrap();
    hl_core::sync(&core, &t.l).unwrap();
    assert_eq!(core.lock().unwrap().state(&p).unwrap().list("NoteAdded").len(), 1);

    hl_core::set_role(&core, &t.l, &p, &bad.account.id, Role::Viewer).unwrap();
    let (_, late) = bad.seal(&p, log, &[forged, good], "NoteAdded", json!({"text": "late"}));
    assert_eq!(why(bad.send(&p, &[late])), (409, "log_closed".into()));
    let log = bad.open_log(&p);
    let (_, e) = bad.seal(&p, log, &[], "NoteAdded", json!({"text": "as a viewer"}));
    bad.send(&p, &[e]).unwrap();
    hl_core::sync(&core, &t.l).unwrap();
    assert_eq!(core.lock().unwrap().state(&p).unwrap().list("NoteAdded").len(), 1);
}
