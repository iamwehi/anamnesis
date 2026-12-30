//! Defects that an audit found in the sync. Every test states what must hold.
mod kit;
use hl_account::{Account, build};
use hl_core::*;
use hl_server::memory::Memory;
use hl_sync::{Request, Response};
use kit::*;
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

type Shared = Mutex<Core>;
static SEED: AtomicU64 = AtomicU64::new(9000);
fn env(l: &Local<Memory>) -> Env {
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    let random = Box::new(hl_sim::Rng::new(SEED.fetch_add(1, Relaxed) << 20));
    Env { clock: Box::new(now), random, zone: "UTC".into() }
}
fn table() -> Local<Memory> {
    Local::new(runtime(), Memory::default(), 100_000)
}
fn phone(l: &Local<Memory>) -> Shared {
    let core = Mutex::new(Core::in_memory(env(l)).unwrap());
    connect(&core, l, "memory", None).unwrap();
    core
}
fn account(core: &Shared) -> Hash {
    core.lock().unwrap().account_id()
}
fn add(core: &Shared, p: &Id, kind: &str, data: Json) -> String {
    core.lock().unwrap().add(p, Draft::from_json(kind, &data, "cli").unwrap()).unwrap().id
}
fn note(core: &Shared, p: &Id, text: &str) -> String {
    add(core, p, "NoteAdded", json!({"text": text}))
}
fn person(core: &Shared, name: &str) -> Id {
    parse_id(&core.lock().unwrap().add_person(name, "cli").unwrap().id).unwrap()
}
fn texts(core: &Shared, p: &Id) -> Vec<String> {
    let list = core.lock().unwrap().export_events(p).unwrap();
    list.iter().filter_map(|e| e["data"]["text"].as_str().map(str::to_owned)).collect()
}
fn member(l: &Local<Memory>, owner: &Shared, p: &Id, role: Role) -> Shared {
    let new = phone(l);
    share(owner, l, p, &account(&new), role).unwrap();
    sync(&new, l).unwrap();
    accept(&new, l, p).unwrap();
    sync(&new, l).unwrap();
    new
}
fn accounts(core: &Shared) -> BTreeMap<Hash, Account> {
    let b = core.lock().unwrap().backup().unwrap();
    let logs = b.other_account_logs.iter().chain([&b.account_log]);
    logs.map(|l| Account::replay(l).unwrap()).map(|a| (a.id, a)).collect()
}
/// Stands between a device and the server.
struct Hook<'a, F>(&'a Local<Memory>, F);
impl<F: Fn(&Request) -> bool + Send + Sync> hl_sync::Transport for Hook<'_, F> {
    fn send(&self, r: &Request) -> hl_sync::Result<Response> {
        if (self.1)(r) { self.0.send(r) } else { Err(hl_sync::Error::Offline) }
    }
}

// ---- A file that does not get through

#[test]
fn a_slow_file_does_not_hold_back_other_records() {
    let l = table();
    let me = phone(&l);
    let mut two = [person(&me, "Mum"), person(&me, "Dad")];
    two.sort();
    let [first, second] = two;
    sync(&me, &l).unwrap();
    me.lock().unwrap().attach(&first, "scan.pdf", "application/pdf", &[1; 1000], None, "cli").unwrap();
    note(&me, &second, "important");
    // The upload runs into the time limit; everything else works.
    let slow = Hook(&l, |r: &Request| !(r.method == "PUT" && r.path.contains("/blobs/")));
    let results: Vec<_> = (0..5).map(|_| sync(&me, &slow).map(|r| r.sent)).collect();
    let left = me.lock().unwrap().unsent(&second).unwrap();
    assert_eq!(left, 0, "the other record was never synced: {results:?}");
}

/// The key of the second record must change although the file of the first one does not get through.
#[test]
fn a_slow_file_does_not_keep_the_old_key() {
    let l = table();
    let me = phone(&l);
    let mut two = [person(&me, "Mum"), person(&me, "Dad")];
    two.sort();
    let [first, second] = two;
    sync(&me, &l).unwrap();
    let lost = Raw::paired(&l, &l.clock, &me);
    me.lock().unwrap().attach(&first, "scan.pdf", "application/pdf", &[1; 1000], None, "cli").unwrap();
    let slow = Hook(&l, |r: &Request| !(r.method == "PUT" && r.path.contains("/blobs/")));
    let removed = remove_device(&me, &slow, &lost.keys().sign.public());
    for _ in 0..3 {
        let _ = sync(&me, &slow);
    }
    let raw = me.lock().unwrap().backup().unwrap();
    let all = accounts(&me);
    let epoch = |p: &Id| {
        let vaults = raw.vault_logs.iter().map(|l| hl_account::Vault::replay(l, &all).unwrap());
        vaults.into_iter().find(|v| v.id == *p).unwrap().epoch
    };
    assert_eq!((epoch(&first), epoch(&second)), (2, 2), "{removed:?}");
}

/// The same for a server that says that the storage is full: a member can still be removed.
#[test]
fn a_full_storage_does_not_stop_a_removal() {
    struct Full<'a>(&'a Local<Memory>);
    impl hl_sync::Transport for Full<'_> {
        fn send(&self, r: &Request) -> hl_sync::Result<Response> {
            if r.method == "PUT" && r.path.contains("/blobs/") {
                // What `blob_in` answers at MAX_BLOB_BYTES.
                let body = hl_schema::cbor::map([("error", hl_schema::cbor::text("storage_full"))]);
                return Ok(Response { status: 403, body: hl_schema::cbor::encode(&body) });
            }
            self.0.send(r)
        }
    }
    let l = table();
    let owner = phone(&l);
    let p = person(&owner, "Mum");
    sync(&owner, &l).unwrap();
    let former = member(&l, &owner, &p, Role::Viewer);
    sync(&owner, &l).unwrap();
    owner.lock().unwrap().attach(&p, "scan.pdf", "application/pdf", b"a scan", None, "cli").unwrap();
    let removed = remove_member(&owner, &Full(&l), &p, &account(&former));
    note(&owner, &p, "not for the former member");
    let r = sync(&owner, &Full(&l)).unwrap();
    sync(&former, &l).unwrap();
    let reads = texts(&former, &p).contains(&"not for the former member".to_owned());
    assert!(removed.is_ok() && !reads, "removed: {removed:?}; the former member reads the new note: {reads}; {r:?}");
}

// ---- Someone else takes the place of a file

#[test]
fn a_member_cannot_take_the_place_of_a_file() {
    let l = table();
    let owner = phone(&l);
    let p = person(&owner, "Mum");
    sync(&owner, &l).unwrap();
    let mut eve = Raw::joined(&l, &l.clock);
    share(&owner, &l, &p, &eve.account.id, Role::Logger).unwrap();
    eve.open_log(&p);
    sync(&owner, &l).unwrap();
    let ann = member(&l, &owner, &p, Role::Viewer);

    let file = {
        let mut core = owner.lock().unwrap();
        core.attach(&p, "scan.pdf", "application/pdf", b"a scan", None, "cli").unwrap().id
    };
    // Entries go first. Eve reads the ID of the file in the entry and is faster than the upload.
    let hook = Hook(&l, |r: &Request| {
        if r.method == "PUT" && r.path.contains("/blobs/") {
            let blob = parse_id(r.path.rsplit('/').next().unwrap()).unwrap();
            let _ = eve.api().put_blob(&p, &blob, b"nothing");
        }
        true
    });
    let first = sync(&owner, &hook).unwrap();
    let later: Vec<_> = (0..3).map(|_| sync(&owner, &l).unwrap().failed).collect();
    let waiting = owner.lock().unwrap().unsent_files(&p).unwrap();
    let removed = remove_member(&owner, &l, &p, &eve.account.id);
    sync(&ann, &l).unwrap();
    let there = attachment(&ann, &l, &p, &parse_id(&file).unwrap());
    assert!(
        waiting == 0 && there.is_ok() && removed.is_ok(),
        "removing Eve: {removed:?}; files waiting: {waiting}; first {:?}; later {later:?}; others get {:?}",
        first.failed,
        there.map(|d| d.len())
    );
}

// ---- A copied ID and a closed log

/// The co-owner closes the member's log before its first entry. DECISIONS.md: "A device that finds that entries it
/// had sent were cut off writes them again in a new log."
fn cut_off(copies_ids: bool) -> (Vec<String>, String) {
    let l = table();
    let mut eve = Raw::joined(&l, &l.clock);
    let (p, log) = eve.vault();
    let ann = phone(&l);
    let other = accounts(&ann)[&account(&ann)].clone();
    eve.invite(&p, &other, Role::Editor);
    sync(&ann, &l).unwrap();
    accept(&ann, &l, &p).unwrap();
    let id = note(&ann, &p, "she fell again");
    sync(&ann, &l).unwrap();
    assert_eq!(ann.lock().unwrap().unsent(&p).unwrap(), 0);

    let v = eve.see(&p);
    if copies_ids {
        eve.next_id = parse_id(&id);
        let (_, e) = eve.seal(&p, log, &[], "NoteAdded", json!({"text": "all is well"}));
        eve.send(&p, &[e]).unwrap();
    }
    let theirs = *v.logs.iter().find(|(id, _)| **id != log).unwrap().0;
    let known = BTreeMap::from([(other.id, other), (eve.account.id, eve.account.clone())]);
    let how = build::Rotation {
        remove: BTreeSet::new(),
        retire: BTreeSet::from([theirs]),
        last: &|_| -1,
        accounts: &known,
        me: eve.account.id,
    };
    let (old, k) = (eve.epochs(&v).current().unwrap().clone(), eve.keys());
    let e = build::rotate_vault(&v, &old, how, &k.sign, &mut eve.rng).unwrap().0;
    eve.append(&p, &v, e).unwrap();

    let reports: Vec<_> = (0..3).map(|_| sync(&ann, &l).unwrap()).map(|r| (r.sent, r.problems, r.failed)).collect();
    (texts(&ann, &p), format!("{reports:?}"))
}
#[test]
fn control_a_log_that_was_cut_off() {
    let (texts, why) = cut_off(false);
    assert!(texts.contains(&"she fell again".to_owned()), "{texts:?} {why}");
}
#[test]
fn a_copied_id_does_not_hide_a_log_that_was_cut_off() {
    let (texts, why) = cut_off(true);
    assert!(texts.contains(&"she fell again".to_owned()), "{texts:?} {why}");
}

// ---- A long entry that has to be written again

fn long_note(shorter: usize) -> (usize, String) {
    let l = table();
    let owner = phone(&l);
    let p = person(&owner, "Mum");
    sync(&owner, &l).unwrap();
    let ann = member(&l, &owner, &p, Role::Editor);
    note(&ann, &p, "sent");
    sync(&ann, &l).unwrap();
    // Offline: a short note, and one that just fits.
    note(&ann, &p, "short");
    let fits = (1..8200).rev().find(|n| {
        let draft = Draft::from_json("NoteAdded", &json!({"text": "x".repeat(*n)}), "cli").unwrap();
        let mut core = ann.lock().unwrap();
        // Only a try: what is saved is the note below.
        let mut copy = core.duplicate(env(&l)).unwrap();
        copy.add(&p, draft).is_ok()
    });
    let fits = fits.unwrap();
    note(&ann, &p, &"x".repeat(fits - shorter));
    set_role(&owner, &l, &p, &account(&ann), Role::Logger).unwrap();
    let failed: Vec<_> = (0..4).map(|_| sync(&ann, &l).unwrap().failed).collect();
    note_after(&ann, &p);
    let r = sync(&ann, &l).unwrap();
    (ann.lock().unwrap().unsent(&p).unwrap(), format!("longest {fits}; {failed:?}; {r:?}"))
}
fn note_after(core: &Shared, p: &Id) {
    let draft = Draft::from_json("NoteAdded", &json!({"text": "later"}), "cli").unwrap();
    let _ = core.lock().unwrap().add(p, draft);
}
#[test]
fn control_a_shorter_note() {
    let (left, why) = long_note(200);
    assert_eq!(left, 0, "{why}");
}
#[test]
fn a_long_note_does_not_stop_the_sync() {
    let (left, why) = long_note(0);
    assert_eq!(left, 0, "{why}");
}
