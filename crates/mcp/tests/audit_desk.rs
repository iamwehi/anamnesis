//! Defects that an audit found in the cards of AI programs. Every test states what must hold.
use hl_core::{Core, Env, KeyFile, id_hex, parse_id};
use hl_mcp::Desk;
use serde_json::{Value as Json, json};
use std::sync::Mutex;

/// What `App::look` in the desktop app does every two seconds.
fn look(desk: &mut Desk, core: &mut Core) -> hl_core::Result<Vec<Json>> {
    desk.look(core)?;
    desk.list().iter().flat_map(|e| e.cards()).map(|c| c.shown(core)).collect()
}

#[test]
fn one_card_of_a_deleted_record_does_not_hide_the_others() {
    let d = tempfile::tempdir().unwrap();
    let env = Env::system(Some("Europe/Berlin".into())).unwrap();
    let mut core = Core::create(d.path(), &KeyFile(d.path().join("key")), env).unwrap();
    let mum = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
    let tom = parse_id(&core.add_person("Tom", "cli").unwrap().id).unwrap();
    for p in [mum, tom] {
        core.allow_ai("Claude", &p, true, None).unwrap();
    }
    let mut desk = Desk::open(d.path()).unwrap().unwrap();
    core.ask_app(&mum, "Claude", "log_symptom", &json!({"person": id_hex(&mum), "name": "Cough"})).unwrap();
    assert_eq!(look(&mut desk, &mut core).unwrap().len(), 1);
    let core = Mutex::new(core);
    hl_core::delete_record(&core, None, &mum).unwrap();
    let mut core = core.into_inner().unwrap();
    core.ask_app(&tom, "Claude", "log_symptom", &json!({"person": id_hex(&tom), "name": "Fever"})).unwrap();
    assert_eq!(look(&mut desk, &mut core).unwrap().len(), 1, "Tom's card is not shown");
}
