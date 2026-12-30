//! Third-party apps, section 10: the same client with an app identity, and a real server in one process.
mod kit;
use hl_core::{AppGrant, AppRequest, Core, Draft, Env, Id, Role, grant_app, parse_id, sync};
use hl_server::memory::Memory;
use hl_sim::Rng;
use kit::*;
use serde_json::{Value as Json, json};
use std::{
    collections::BTreeSet,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

type Shared = Mutex<Core>;
static SEED: AtomicU64 = AtomicU64::new(9000);
const DAY: u64 = 86_400;

fn table() -> Local<Memory> {
    Local::new(runtime(), Memory::default(), 100_000)
}
fn env(l: &Local<Memory>) -> Env {
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    Env { clock: Box::new(now), random: Box::new(Rng::new(SEED.fetch_add(1, Relaxed) << 20)), zone: "UTC".into() }
}
fn member(l: &Local<Memory>) -> Shared {
    let core = Mutex::new(Core::in_memory(env(l)).unwrap());
    hl_core::connect(&core, l, "memory", None).unwrap();
    synced(&core, l);
    core
}
fn app(l: &Local<Memory>) -> Shared {
    Mutex::new(Core::app_in_memory(env(l), "memory").unwrap())
}
fn synced(core: &Shared, l: &Local<Memory>) {
    let r = sync(core, l).unwrap();
    assert!(r.problems.is_empty() && r.failed.is_empty(), "{:?} {:?}", r.problems, r.failed);
}
fn person(core: &Shared) -> Id {
    parse_id(&core.lock().unwrap().add_person("Mum", "cli").unwrap().id).unwrap()
}
fn add(core: &Shared, p: &Id, kind: &str, data: Json) -> hl_core::Result<Id> {
    let r = core.lock().unwrap().add(p, Draft::from_json(kind, &data, "cli")?)?;
    Ok(parse_id(&r.id).unwrap())
}
fn symptom(core: &Shared, p: &Id, name: &str) -> hl_core::Result<Id> {
    add(core, p, "SymptomObserved", json!({"name": name}))
}
/// The names of all symptoms, sorted.
fn symptoms(core: &Shared, p: &Id) -> Vec<String> {
    let list = core.lock().unwrap().export_events(p).unwrap();
    let mut out: Vec<String> = list.iter().filter_map(|e| Some(e["data"]["name"].as_str()?.into())).collect();
    out.sort();
    out
}
fn ask(app: &Shared, collections: &[&str]) -> AppRequest {
    let request = app.lock().unwrap().app_request("Pain diary", collections, true).unwrap();
    AppRequest::read(&request.link()).unwrap()
}
fn all(r: &AppRequest, l: &Local<Memory>, days: u64) -> AppGrant {
    let until = jiff::Timestamp::from_second((l.clock.load(Relaxed) + days * DAY) as i64).unwrap();
    AppGrant { collections: r.collections.clone(), write: true, history: true, until }
}
fn has_app(core: &Shared, p: &Id) -> bool {
    !core.lock().unwrap().apps(p).unwrap().is_empty()
}

#[test]
fn an_app_reads_and_writes_what_it_was_given() {
    let l = table();
    let (ann, diary) = (member(&l), app(&l));
    let p = person(&ann);
    symptom(&ann, &p, "Headache").unwrap();
    add(&ann, &p, "NoteAdded", json!({"text": "for me only"})).unwrap();
    add(&ann, &p, "PrivateRecordAdded", json!({"title": "secret", "text": "secret"})).unwrap();
    synced(&ann, &l);
    // Nobody connected it yet.
    assert!(sync(&diary, &l).is_err());

    let r = ask(&diary, &["symptoms"]);
    grant_app(&ann, &l, &p, &r, &all(&r, &l, 30)).unwrap();
    synced(&diary, &l);
    synced(&diary, &l);
    assert_eq!(diary.lock().unwrap().app_rights()[&p], (BTreeSet::from(["symptoms".into()]), true));
    let seen = diary.lock().unwrap().export_events(&p).unwrap();
    assert_eq!(seen.len(), 1, "{seen:?}");

    let own = symptom(&diary, &p, "Nausea").unwrap();
    diary
        .lock()
        .unwrap()
        .correct(&p, &own, &json!({"name": "Nausea", "severity": "3", "scale_max": "10"}), None, "app")
        .unwrap();
    // Not its collection, not its entry, no files.
    assert!(add(&diary, &p, "NoteAdded", json!({"text": "x"})).is_err());
    assert!(add(&diary, &p, "AccessLogged", json!({"accessor": "x", "collections": ["notes"]})).is_err());
    let theirs = parse_id(seen[0]["id"].as_str().unwrap()).unwrap();
    assert!(diary.lock().unwrap().retract(&p, &theirs, None, "app").is_err());
    assert!(diary.lock().unwrap().attach(&p, "a.txt", "text/plain", b"x", None, "app").is_err());
    synced(&diary, &l);
    synced(&ann, &l);
    assert_eq!(symptoms(&ann, &p), ["Headache", "Nausea"]);
    let core = ann.lock().unwrap();
    let info = &core.apps(&p).unwrap()[0];
    assert_eq!((info.name.as_str(), info.write), ("Pain diary", true));
    let entry = core.state(&p).unwrap().record(&own).unwrap();
    assert_eq!(entry.author, info.id);
    assert_eq!(core.author_name(&entry.author), "Pain diary (app)");
}

#[test]
fn from_now_on_hides_what_was_before() {
    let l = table();
    let (ann, diary) = (member(&l), app(&l));
    let p = person(&ann);
    symptom(&ann, &p, "Old").unwrap();
    synced(&ann, &l);
    let r = ask(&diary, &["symptoms"]);
    grant_app(&ann, &l, &p, &r, &AppGrant { history: false, ..all(&r, &l, 30) }).unwrap();
    symptom(&ann, &p, "New").unwrap();
    synced(&ann, &l);
    synced(&diary, &l);
    assert_eq!(symptoms(&diary, &p), ["New"]);
    assert_eq!(symptoms(&ann, &p), ["New", "Old"]);
}

#[test]
fn another_member_ends_the_access_on_its_day() {
    let l = table();
    let (ann, bob, diary) = (member(&l), member(&l), app(&l));
    let p = person(&ann);
    synced(&ann, &l);
    let id = bob.lock().unwrap().account_id();
    hl_core::share(&ann, &l, &p, &id, Role::Editor).unwrap();
    synced(&bob, &l);
    hl_core::accept(&bob, &l, &p).unwrap();
    let r = ask(&diary, &["symptoms"]);
    grant_app(&ann, &l, &p, &r, &all(&r, &l, 30)).unwrap();
    synced(&diary, &l);
    symptom(&diary, &p, "In time").unwrap();
    synced(&diary, &l);
    synced(&bob, &l);
    assert!(has_app(&bob, &p));

    // Ann's phone is off. Bob's program sees the end that Ann noted, and nothing happens a minute too early.
    l.clock.fetch_add(30 * DAY - 60, Relaxed);
    synced(&bob, &l);
    assert!(has_app(&bob, &p));
    l.clock.fetch_add(120, Relaxed);
    synced(&bob, &l);
    assert!(!has_app(&bob, &p));
    // Only an owner changes the key for everyone.
    synced(&ann, &l);
    symptom(&ann, &p, "Later").unwrap();
    synced(&ann, &l);

    // The app learns it from the signed log, and has nothing to show any more.
    symptom(&diary, &p, "Too late").unwrap();
    let report = sync(&diary, &l).unwrap();
    assert_eq!(report.ended.len(), 1);
    assert!(diary.lock().unwrap().people().is_empty() && symptoms(&diary, &p).is_empty());
    assert!(symptom(&diary, &p, "x").is_err());
    synced(&ann, &l);
    assert_eq!(symptoms(&ann, &p), ["In time", "Later"]);

    // It can be connected again, under a new note.
    grant_app(&ann, &l, &p, &r, &all(&r, &l, 10)).unwrap();
    synced(&diary, &l);
    symptom(&diary, &p, "Again").unwrap();
    synced(&diary, &l);
    synced(&bob, &l);
    assert!(has_app(&bob, &p));
    assert!(symptoms(&bob, &p).contains(&"Again".into()));
}

#[test]
fn an_app_survives_a_change_of_the_key() {
    let l = table();
    let (ann, bob, diary) = (member(&l), member(&l), app(&l));
    let p = person(&ann);
    synced(&ann, &l);
    let id = bob.lock().unwrap().account_id();
    hl_core::share(&ann, &l, &p, &id, Role::Logger).unwrap();
    let r = ask(&diary, &["symptoms", "medicines"]);
    grant_app(&ann, &l, &p, &r, &all(&r, &l, 30)).unwrap();
    synced(&diary, &l);
    // Written under the old key, and not sent before the key changes.
    symptom(&diary, &p, "Waiting").unwrap();
    hl_core::remove_member(&ann, &l, &p, &id).unwrap();
    symptom(&ann, &p, "New key").unwrap();
    synced(&ann, &l);
    synced(&diary, &l);
    assert_eq!(symptoms(&diary, &p), ["New key", "Waiting"]);
    synced(&ann, &l);
    assert_eq!(symptoms(&ann, &p), ["New key", "Waiting"]);
}

#[test]
fn a_restored_app_loses_nothing() {
    let l = table();
    let (ann, diary) = (member(&l), app(&l));
    let p = person(&ann);
    synced(&ann, &l);
    let r = ask(&diary, &["symptoms"]);
    grant_app(&ann, &l, &p, &r, &all(&r, &l, 30)).unwrap();
    synced(&diary, &l);
    let copy = Mutex::new(diary.lock().unwrap().duplicate(env(&l)).unwrap());
    symptom(&diary, &p, "One").unwrap();
    symptom(&copy, &p, "Two").unwrap();
    synced(&diary, &l);
    synced(&copy, &l);
    synced(&copy, &l);
    synced(&ann, &l);
    assert_eq!(symptoms(&ann, &p), ["One", "Two"]);
    assert_eq!(symptoms(&copy, &p), ["One", "Two"]);
}

#[test]
fn deleted_content_that_an_app_cannot_read_is_no_alarm() {
    let l = table();
    let (ann, diary) = (member(&l), app(&l));
    let p = person(&ann);
    {
        let mut core = ann.lock().unwrap();
        core.keep_chats(&p, true).unwrap();
        core.save_chat(&p, &[1; 16], &[("user", "hello"), ("assistant", "hello")]).unwrap();
    }
    synced(&ann, &l);
    let chat = ann.lock().unwrap().chats(&p).unwrap()[0].id.clone();
    ann.lock().unwrap().delete_chat(&p, &chat).unwrap();
    synced(&ann, &l);
    let r = ask(&diary, &["symptoms"]);
    grant_app(&ann, &l, &p, &r, &all(&r, &l, 30)).unwrap();
    synced(&diary, &l);
}

#[test]
fn nobody_gives_an_app_too_much() {
    let l = table();
    let (ann, bob, diary) = (member(&l), member(&l), app(&l));
    let p = person(&ann);
    synced(&ann, &l);
    let id = bob.lock().unwrap().account_id();
    hl_core::share(&ann, &l, &p, &id, Role::Logger).unwrap();
    synced(&bob, &l);
    hl_core::accept(&bob, &l, &p).unwrap();
    let r = ask(&diary, &["symptoms"]);
    let grant = all(&r, &l, 30);
    let refused = |who: &Shared, r: &AppRequest, g: &AppGrant| grant_app(who, &l, &p, r, g).is_err();
    assert!(refused(&bob, &r, &grant), "a logger");
    assert!(refused(&ann, &r, &AppGrant { collections: ["notes".into()].into(), ..grant.clone() }), "not asked for");
    assert!(refused(&ann, &r, &AppGrant { collections: BTreeSet::new(), ..grant.clone() }), "nothing");
    assert!(refused(&ann, &AppRequest { write: false, ..r.clone() }, &grant), "writing without asking");
    assert!(refused(&ann, &AppRequest { server: "other".into(), ..r.clone() }, &grant), "another server");
    assert!(refused(&ann, &r, &AppGrant { until: jiff::Timestamp::UNIX_EPOCH, ..grant.clone() }), "over");
    // Nothing was noted for any of these.
    assert_eq!(symptoms(&ann, &p).len() + ann.lock().unwrap().export_events(&p).unwrap().len(), 1);
    // What the app may never ask for.
    for c in ["chat", "audit", "everything"] {
        assert!(diary.lock().unwrap().app_request("x", &[c], false).is_err());
    }

    grant_app(&ann, &l, &p, &r, &AppGrant { write: false, ..grant.clone() }).unwrap();
    synced(&diary, &l);
    assert!(symptom(&diary, &p, "x").unwrap_err().to_string().contains("read only"));
    assert!(refused(&ann, &r, &grant), "a second time");
    // It cannot invite, connect or remove anyone either.
    assert!(hl_core::share(&diary, &l, &p, &id, Role::Owner).is_err());
    assert!(refused(&diary, &r, &grant));
}

#[test]
fn links_come_from_anywhere() {
    let l = table();
    let r = ask(&app(&l), &["medicines", "symptoms", "care", "background", "notes", "private"]);
    let link = r.link();
    assert!(link.len() < 1900, "{}", link.len());
    for i in 0..link.len() {
        // A changed link is refused, or it is another request; it never does harm.
        let _ = AppRequest::read(&link[..i]).is_err();
        let mut other = link.clone().into_bytes();
        other[i] ^= 1;
        let _ = String::from_utf8(other).map(|s| AppRequest::read(&s));
    }
    assert!(AppRequest::read("https://example.org").is_err());
}

/// The format of the link never changes. The keys come from the unlocker secret 0x07 × 32.
#[test]
fn the_link_of_an_app_stays_as_it_is() {
    let keys = hl_crypto::keys::unlocker(&hl_core::Secret::new([7; 32]));
    let request = AppRequest {
        name: "Pain diary".into(),
        server: "https://anamnesis.example".into(),
        sign_pk: keys.sign.public(),
        kem_pk: keys.kem.public(),
        collections: ["symptoms", "private"].map(str::to_owned).into(),
        write: true,
    };
    let link = include_str!("../../../tests-data/app-link.txt").trim();
    assert_eq!(request.link(), link);
    assert_eq!(AppRequest::read(link).unwrap(), request);
}

fn notes_of(core: &Shared, p: &Id) -> usize {
    core.lock().unwrap().export_events(p).unwrap().iter().filter(|e| e["type"] == "AccessLogged").count()
}

#[test]
fn an_app_that_is_connected_keeps_its_rights_and_its_end() {
    let l = table();
    let (ann, bob, diary) = (member(&l), member(&l), app(&l));
    let p = person(&ann);
    synced(&ann, &l);
    let id = bob.lock().unwrap().account_id();
    hl_core::share(&ann, &l, &p, &id, Role::Editor).unwrap();
    synced(&bob, &l);
    hl_core::accept(&bob, &l, &p).unwrap();
    synced(&bob, &l);
    synced(&ann, &l);
    let r = ask(&diary, &["symptoms"]);
    let short = all(&r, &l, 1);
    grant_app(&ann, &l, &p, &r, &short).unwrap();
    // Bob has not synced since. He must not hear "connected", and nothing changes.
    let long = AppGrant { write: false, ..all(&r, &l, 300) };
    assert!(grant_app(&bob, &l, &p, &r, &long).is_err());
    assert_eq!(notes_of(&bob, &p), 1);
    for core in [&bob, &ann] {
        synced(core, &l);
        let core = core.lock().unwrap();
        let info = &core.apps(&p).unwrap()[0];
        assert_eq!((info.write, info.until), (true, Some(short.until)));
    }
}

/// Lets a number of requests through, then behaves as if there were no network, or connects the app from elsewhere.
struct Then<'a> {
    inner: &'a Local<Memory>,
    left: AtomicU64,
    /// Only the answer to the last request is lost.
    arrives: bool,
    then: &'a (dyn Fn() -> bool + Sync),
}
impl hl_sync::Transport for Then<'_> {
    fn send(&self, r: &hl_sync::Request) -> hl_sync::Result<hl_sync::Response> {
        let left = self.left.try_update(Relaxed, Relaxed, |n| n.checked_sub(1)).unwrap_or(0);
        if left <= 1 && !(self.then)() {
            if self.arrives && left == 1 {
                let _ = self.inner.send(r);
            }
            return Err(hl_sync::Error::Offline);
        }
        self.inner.send(r)
    }
}

#[test]
fn an_app_is_connected_or_not_wherever_the_network_ends() {
    let l = table();
    let mut connected = 0;
    for (n, arrives) in (1..40).flat_map(|n| [(n, false), (n, true)]) {
        let (ann, diary) = (member(&l), app(&l));
        let p = person(&ann);
        synced(&ann, &l);
        let r = ask(&diary, &["symptoms"]);
        let t = Then { inner: &l, left: AtomicU64::new(n), arrives, then: &|| false };
        let done = grant_app(&ann, &t, &p, &r, &all(&r, &l, 30));
        if let Err(e) = &done {
            assert!(!e.to_string().contains("sent later"), "{e}");
        }
        if n == 1 {
            assert_eq!(notes_of(&ann, &p), 0, "nothing is written when nothing was tried");
        }
        synced(&ann, &l);
        // Whoever is connected has an end.
        let core = ann.lock().unwrap();
        assert!(core.apps(&p).unwrap().iter().all(|a| a.until.is_some()));
        assert!(done.is_err() || core.apps(&p).unwrap().len() == 1);
        connected += usize::from(done.is_ok());
    }
    assert!(connected > 0);
}

#[test]
fn whoever_is_faster_decides_the_end() {
    let l = table();
    let mut lost = 0;
    for n in 1..30 {
        let (ann, bob, diary) = (member(&l), member(&l), app(&l));
        let p = person(&ann);
        synced(&ann, &l);
        let id = bob.lock().unwrap().account_id();
        hl_core::share(&ann, &l, &p, &id, Role::Editor).unwrap();
        synced(&bob, &l);
        hl_core::accept(&bob, &l, &p).unwrap();
        synced(&bob, &l);
        synced(&ann, &l);
        let r = ask(&diary, &["symptoms"]);
        let short = all(&r, &l, 1);
        // Ann connects it in the middle of what Bob does.
        let ann_first = Mutex::new(false);
        let once = || {
            let mut done = ann_first.lock().unwrap();
            if !*done {
                *done = true;
                let _ = grant_app(&ann, &l, &p, &r, &short);
            }
            true
        };
        let t = Then { inner: &l, left: AtomicU64::new(n), arrives: false, then: &once };
        let bobs = grant_app(&bob, &t, &p, &r, &AppGrant { write: false, ..all(&r, &l, 300) });
        for core in [&bob, &ann, &bob] {
            synced(core, &l);
        }
        for core in [&bob, &ann] {
            let core = core.lock().unwrap();
            let info = &core.apps(&p).unwrap()[0];
            if bobs.is_err() {
                assert_eq!((info.write, info.until), (true, Some(short.until)), "request {n}");
            } else {
                assert!(!info.write, "request {n}");
            }
        }
        lost += usize::from(bobs.is_err());
    }
    assert!(lost > 0);
}

#[test]
fn a_link_that_nobody_could_read_is_not_made() {
    let l = table();
    let long = format!("https://{}.example", "a".repeat(300));
    let diary = Core::app_in_memory(env(&l), &long).unwrap();
    assert!(diary.app_request(&"€".repeat(60), &["symptoms"], true).is_err());
}
