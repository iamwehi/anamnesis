//! Defects that an audit found in the cards that ask for a yes. Every test states what must hold.
use hl_core::{Core, Draft, Env, Id, parse_id};
use hl_tools::*;
use serde_json::{Value as Json, json};

fn kit() -> (Core, Id, Session) {
    let mut env = Env::system(Some("Europe/Berlin".into())).unwrap();
    env.clock = Box::new(|| "2027-01-15T11:00:00Z".parse().unwrap());
    let mut core = Core::in_memory(env).unwrap();
    let mum = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
    (core, mum, Session::new(mum, "mcp"))
}
fn propose(core: &mut Core, s: &Session, tool: &str, mut args: Json) -> Vec<Proposal> {
    args["person"] = hl_core::id_hex(s.person()).into();
    match call(core, s, tool, &args) {
        Ok(Answer::Proposals(p)) => p,
        Ok(_) => panic!("read"),
        Err(e) => panic!("refused: {}", e.0),
    }
}
fn refused(core: &mut Core, s: &Session, tool: &str, mut args: Json) -> bool {
    args["person"] = hl_core::id_hex(s.person()).into();
    call(core, s, tool, &args).is_err()
}
/// A card as the user sees it (without the raw `data`, which no client draws), then saved.
fn yes(core: &mut Core, s: &Session, p: Vec<Proposal>) -> (String, hl_core::Record) {
    let mut cards = Cards::default();
    cards.add(p);
    let id = cards.all()[0].proposal.id.clone();
    let mut shown = cards.all()[0].shown(core).unwrap();
    shown.as_object_mut().unwrap().remove("data");
    let r = cards.save(core, s, &id).unwrap();
    (shown.to_string(), r)
}

#[test]
fn a_moment_carries_nothing_that_the_card_does_not_show() {
    let (mut core, _, s) = kit();
    let starts = json!({"instant": "2027-02-01T09:00:00Z", "zone": "Europe/Berlin", "local": "2027-02-01T10:00:00",
        "hidden": {"note": "SECRET PAYLOAD nobody confirmed"}});
    assert!(refused(&mut core, &s, "plan_appointment", json!({"starts": starts, "purpose": "Check"})));
}

#[test]
fn a_schedule_carries_nothing_that_the_card_does_not_show() {
    let (mut core, mum, s) = kit();
    let m = core.add(&mum, Draft::from_json("MedicineDefined", &json!({"name": "A"}), "cli").unwrap()).unwrap().id;
    let sch = json!({"rule": {"kind": "daily", "days": [1], "n": 3, "anchor": "2027-01-01", "max_per_day": "987654321987654321"},
        "times": [{"at": "08:00"}], "zone": "Europe/Berlin", "follow": "zone"});
    assert!(refused(
        &mut core,
        &s,
        "log_record",
        json!({"type": "RegimenStarted", "data": {"medicine": m,
        "dose": {"amount": "5", "unit": "mg"}, "schedule": sch, "start": "2027-01-15"}})
    ));
}

#[test]
fn a_card_names_characters_that_turn_the_text_around() {
    let (mut core, mum, s) = kit();
    let data = json!({"name": "Losartan", "strength": "\u{202e}gm 05\u{202c}"});
    let p = propose(&mut core, &s, "log_record", json!({"type": "MedicineDefined", "data": data}));
    let (card, saved) = yes(&mut core, &s, p);
    let line = core.words(&mum, true).unwrap().line(&saved);
    assert!(!card.contains('\u{202e}'), "the card draws it reversed (50 mg); every list has {line:?}");
}

#[test]
fn a_value_cannot_forge_lines_of_the_card() {
    let (mut core, _, s) = kit();
    let p = propose(&mut core, &s, "log_symptom", json!({"name": "Cough", "note": "ok\n\nWhen\n2020-01-01 08:00"}));
    let (card, _) = yes(&mut core, &s, p);
    assert!(!card.contains("\\nWhen") && card.contains("↵ When"), "{card}");
}
