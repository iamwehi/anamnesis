//! What a device does when the server has no more room for the entries of a record.
mod kit;
use hl_core::*;
use hl_server::memory::Memory;
use kit::*;
use serde_json::json;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering::Relaxed},
};

type Shared = Mutex<Core>;
static SEED: AtomicU64 = AtomicU64::new(77_000);

fn phone(l: &Local<Memory>) -> Shared {
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    let random = Box::new(hl_sim::Rng::new(SEED.fetch_add(1, Relaxed) << 20));
    let core = Mutex::new(Core::in_memory(Env { clock: Box::new(now), random, zone: "UTC".into() }).unwrap());
    connect(&core, l, "memory", None).unwrap();
    core
}
fn note(core: &Shared, p: &Id, text: &str) {
    let draft = Draft::from_json("NoteAdded", &json!({"text": text}), "cli").unwrap();
    core.lock().unwrap().add(p, draft).unwrap();
}
fn notes(core: &Shared, p: &Id) -> usize {
    core.lock().unwrap().state(p).unwrap().list("NoteAdded").len()
}
fn problems(core: &Shared, l: &Local<Memory>) -> Vec<Problem> {
    let r = sync(core, l).unwrap();
    assert!(r.failed.is_empty(), "{:?}", r.failed);
    r.problems.into_iter().map(|(_, p)| p).collect()
}

#[test]
fn a_full_record_warns_keeps_everything_and_recovers() {
    let l = Local::with_room(runtime(), Memory::default(), 100_000, (100_000, 50_000));
    let (ann, bob) = (phone(&l), phone(&l));
    let p = parse_id(&ann.lock().unwrap().add_person("Mum", "cli").unwrap().id).unwrap();
    sync(&ann, &l).unwrap();
    let id = bob.lock().unwrap().account_id();
    share(&ann, &l, &p, &id, Role::Editor).unwrap();
    sync(&bob, &l).unwrap();
    accept(&bob, &l, &p).unwrap();
    sync(&bob, &l).unwrap();
    ann.lock().unwrap().keep_chats(&p, true).unwrap();
    let long = "x".repeat(3000);
    let chat = [("user", long.as_str()), ("assistant", long.as_str())];
    ann.lock().unwrap().save_chat(&p, &[1; 16], &chat).unwrap();
    assert_eq!(problems(&ann, &l), []);

    // A warning before it is too late, on every sync, without loading everything each time.
    for _ in 0..8 {
        note(&ann, &p, &long);
    }
    assert_eq!(ann.lock().unwrap().unsent(&p).unwrap(), 8);
    sync(&ann, &l).unwrap();
    for _ in 0..3 {
        assert_eq!(problems(&ann, &l), [Problem::AlmostFull]);
        let last = l.last.lock().unwrap().clone().unwrap();
        assert!(!last.path.ends_with("after=0"), "{}", last.path);
    }

    // One batch that does not fit as a whole: what fits goes out, the rest waits here.
    for _ in 0..6 {
        note(&ann, &p, &long);
    }
    assert_eq!(problems(&ann, &l), [Problem::Full]);
    let waiting = ann.lock().unwrap().unsent(&p).unwrap();
    assert!((1..6).contains(&waiting), "{waiting}");
    assert_eq!(notes(&ann, &p), 14);
    assert!(ann.lock().unwrap().sync_problems()[0].1.contains("nobody else sees them"));
    sync(&bob, &l).unwrap();
    assert_eq!(notes(&bob, &p), 14 - waiting);

    // Members can still be changed.
    share(&ann, &l, &p, &phone(&l).lock().unwrap().account_id(), Role::Viewer).unwrap();

    // Clearing a chat makes room, although its deletion waits behind the notes. A chat that was not sent keeps its
    // place: without its content, nothing after it could go out.
    ann.lock().unwrap().save_chat(&p, &[2; 16], &[("user", "later")]).unwrap();
    for chat in [[2; 16], [1; 16]] {
        ann.lock().unwrap().delete_chat(&p, &id_hex(&chat)).unwrap();
    }
    let before = ann.lock().unwrap().unsent(&p).unwrap();
    for _ in 0..3 {
        assert_eq!(problems(&ann, &l), [Problem::Full]);
    }
    let left = ann.lock().unwrap().unsent(&p).unwrap();
    assert!(left < before, "{left} of {before}");
    sync(&bob, &l).unwrap();
    assert!(notes(&bob, &p) > 14 - waiting);
    assert_eq!(notes(&ann, &p), 14);
}
