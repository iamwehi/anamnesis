//! Defects that an audit found with entries that point to themselves. Every test states what must hold.
mod kit;
use hl_account::Role;
use hl_core::{Core, Env, Id, parse_id};
use hl_server::memory::Memory;
use kit::*;
use serde_json::json;
use std::sync::{Mutex, atomic::Ordering::Relaxed};

fn attacked(l: &Local<Memory>, loops: bool) -> (Core, Id) {
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    let env = Env { clock: Box::new(now), random: Box::new(hl_sim::Rng::new(5)), zone: "UTC".into() };
    let mut core = Core::in_memory(env).unwrap();
    let p = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
    let core = Mutex::new(core);
    hl_core::connect(&core, l, "memory", None).unwrap();
    hl_core::sync(&core, l).unwrap();
    // Only a logger.
    let mut bad = Raw::joined(l, &l.clock);
    hl_core::share(&core, l, &p, &bad.account.id, Role::Logger).unwrap();
    let log = bad.open_log(&p);
    let me = [0x42; 16];
    let target = if loops { "42".repeat(16) } else { "43".repeat(16) };
    bad.next_id = Some(me);
    let (id, e) = bad.seal(&p, log, &[], "SymptomResolved", json!({"symptom": target}));
    assert_eq!(id, me);
    bad.send(&p, &[e]).unwrap();
    let r = hl_core::sync(&core, l).unwrap();
    assert!(r.failed.is_empty());
    let mut core = core.into_inner().unwrap();
    let v = core.verify().unwrap();
    assert!(v[0].damaged.is_empty() && v[0].ignored.is_empty(), "accepted as valid");
    (core, p)
}
fn lines(loops: bool) {
    let l = Local::new(runtime(), Memory::default(), 100_000);
    let (core, p) = attacked(&l, loops);
    for r in core.state(&p).unwrap().timeline() {
        assert!(!core.words(&p, false).unwrap().line(&r).is_empty());
    }
}
#[test]
fn control_an_unknown_target_is_harmless() {
    lines(false);
}
#[test]
fn an_entry_that_points_to_itself_does_not_end_the_program() {
    lines(true);
}
#[test]
fn and_the_tools_of_the_chat_and_mcp() {
    let l = Local::new(runtime(), Memory::default(), 100_000);
    let (mut core, p) = attacked(&l, true);
    let mut chat = hl_chat::Chat::new(&core, p, hl_chat::Config::default()).unwrap();
    chat.say("What is new?").unwrap();
    let args = json!({"person": hl_core::id_hex(&p)}).to_string();
    let reply = json!({"choices": [{"finish_reason": "tool_calls", "message": {"content": null, "tool_calls":
        [{"id": "1", "type": "function", "function": {"name": "timeline", "arguments": args}}]}}]});
    let next = chat.take(&mut core, reply.to_string().as_bytes()).unwrap();
    assert_eq!(next, hl_chat::Next::Ask);
}
