//! Defects that a second independent review found. Every test states what must hold.
mod kit;
use hl_account::{Account, Role, build};
use hl_core::{Core, Env, Id, KeyFile, Pairing, Problem, RecoveryFile, parse_id};
use hl_crypto::{admin::SignedAdmin, entry::Entry};
use hl_schema::{Value, cbor};
use hl_server::{Config, Server, http, memory::Memory, push::LocalSink};
use hl_sync::{Request, Response, Result, Transport};
use kit::*;
use serde_json::{Value as Json, json};
use std::{
    collections::BTreeMap,
    io::{Read as _, Write as _},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::Duration,
};

fn env(l: &Local<Memory>, n: u64) -> Env {
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    Env { clock: Box::new(now), random: Box::new(hl_sim::Rng::new(n)), zone: "UTC".into() }
}
fn local() -> Local<Memory> {
    Local::new(runtime(), Memory::default(), 1_000_000)
}
fn honest(l: &Local<Memory>, n: u64) -> (Mutex<Core>, Id) {
    let mut core = Core::in_memory(env(l, n)).unwrap();
    let p = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
    let core = Mutex::new(core);
    hl_core::connect(&core, l, "memory", None).unwrap();
    hl_core::sync(&core, l).unwrap();
    (core, p)
}
/// Another honest account, let in with a role.
fn guest(l: &Local<Memory>, owner: &Mutex<Core>, p: &Id, role: Role, n: u64) -> Mutex<Core> {
    let c = Mutex::new(Core::in_memory(env(l, n)).unwrap());
    hl_core::connect(&c, l, "memory", None).unwrap();
    let id = c.lock().unwrap().account_id();
    hl_core::share(owner, l, p, &id, role).unwrap();
    hl_core::sync(&c, l).unwrap();
    hl_core::accept(&c, l, p).unwrap();
    hl_core::sync(&c, l).unwrap();
    c
}
fn pair(l: &Local<Memory>, old: &Mutex<Core>, n: u64) -> Mutex<Core> {
    let mut e = env(l, n);
    let x = Pairing::start(&mut e, l).unwrap();
    hl_core::approve_pairing(old, l, &x.code()).unwrap();
    Mutex::new(x.finish_in_memory(e, l).unwrap().unwrap())
}
fn write(core: &Mutex<Core>, p: &Id, kind: &str, data: Json) -> String {
    let draft = hl_core::Draft::from_json(kind, &data, "cli").unwrap();
    core.lock().unwrap().add(p, draft).unwrap().id
}
fn note(core: &Mutex<Core>, p: &Id, text: &str) -> String {
    write(core, p, "NoteAdded", json!({ "text": text }))
}
fn notes(c: &Mutex<Core>, p: &Id) -> Vec<String> {
    let list = c.lock().unwrap().state(p).unwrap().list("NoteAdded");
    let mut out: Vec<String> = list.iter().map(|r| r.data["text"].as_str().unwrap().to_owned()).collect();
    out.sort();
    out
}
fn field<'a>(v: &'a mut Value, n: &str) -> &'a mut Value {
    let Value::Map(m) = v else { panic!() };
    &mut m.iter_mut().find(|(k, _)| k.as_text() == Some(n)).unwrap().1
}
fn accounts(bad: &Raw, p: &Id) -> BTreeMap<[u8; 32], Account> {
    let members = bad.see(p).members;
    members
        .iter()
        .map(|m| (m.account, Account::replay(&bad.api().account_log(&m.account, 0).unwrap()).unwrap()))
        .collect()
}
/// A member changes the vault key; `edit` changes what is sealed to each member, given the new epoch.
fn rotate(bad: &mut Raw, p: &Id, edit: impl Fn(&mut Value, &BTreeMap<[u8; 32], Account>, u32, &mut hl_sim::Rng)) {
    let (v, accounts) = (bad.see(p), accounts(bad, p));
    let key = bad.epochs(&v).current().unwrap().clone();
    let k = bad.keys();
    let how = build::Rotation {
        remove: Default::default(),
        retire: Default::default(),
        last: &|_| -1,
        accounts: &accounts,
        me: bad.account.id,
    };
    let (e, _) = build::rotate_vault(&v, &key, how, &k.sign, &mut bad.rng).unwrap();
    let open = e.open().unwrap();
    let mut payload = open.payload.clone();
    let Value::Array(ms) = field(&mut payload, "members") else { panic!() };
    for m in ms {
        edit(m, &accounts, v.epoch + 1, &mut bad.rng);
    }
    let e = SignedAdmin::sign(open.seq, open.prev, "rotate", &payload, &k.sign);
    bad.append(p, &v, e).unwrap();
}

/// A viewer gives one member another vault key than the rest. That member does not use it and says so,
/// and after the owner changed the key everyone reads everything.
#[test]
fn a_viewer_splits_the_record() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let b = guest(&l, &a, &p, Role::Editor, 6);
    let theirs = b.lock().unwrap().account_id();
    let mut bad = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &bad.account.id, Role::Viewer).unwrap();
    rotate(&mut bad, &p, |m, accounts, epoch, rng| {
        if *field(m, "account") == cbor::bytes(theirs) {
            let other = hl_crypto::Secret::random(rng).unwrap();
            let purpose = hl_crypto::seal::Purpose::VaultKey { vault: &p, epoch };
            let sealed = hl_crypto::seal::seal(accounts[&theirs].kem_pk(), &purpose, &other, rng).unwrap();
            *field(m, "sealed_vault_key") = cbor::bytes(sealed);
        }
    });
    let mut reports = vec![hl_core::sync(&a, &l).unwrap(), hl_core::sync(&b, &l).unwrap()];
    note(&a, &p, "from a");
    // B cannot use the key and is told so, instead of writing what nobody else can read.
    let draft = hl_core::Draft::from_json("NoteAdded", &json!({"text": "from b"}), "cli").unwrap();
    assert!(b.lock().unwrap().add(&p, draft).err().unwrap().to_string().contains("an owner has to sync"));
    for _ in 0..2 {
        reports.extend([hl_core::sync(&a, &l).unwrap(), hl_core::sync(&b, &l).unwrap()]);
    }
    assert!(reports.iter().any(|r| r.problems.iter().any(|(_, p)| *p == Problem::Locked)));
    // The owner repairs what can be repaired.
    hl_core::remove_member(&a, &l, &p, &bad.account.id).unwrap();
    for _ in 0..2 {
        hl_core::sync(&a, &l).unwrap();
        hl_core::sync(&b, &l).unwrap();
    }
    note(&b, &p, "from b");
    hl_core::sync(&b, &l).unwrap();
    hl_core::sync(&a, &l).unwrap();
    let both = vec!["from a".to_owned(), "from b".to_owned()];
    let after = (notes(&a, &p), notes(&b, &p));
    assert_eq!(after, (both.clone(), both), "still split after the owner changed the key");
}

/// A viewer breaks the vault key and then puts a public key into their own account that nothing can be sealed to.
/// The owner has to change the key before anything else, cannot because of the viewer, and cannot remove the viewer.
#[test]
fn a_viewer_locks_the_owner_out_for_good() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let mut bad = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &bad.account.id, Role::Viewer).unwrap();
    rotate(&mut bad, &p, |m, _, _, _| *field(m, "sealed_vault_key") = cbor::bytes(vec![7u8; 1168]));
    bad_account_key(&mut bad);
    let s = hl_core::sync(&a, &l).unwrap();
    let r = hl_core::remove_member(&a, &l, &p, &bad.account.id);
    let w = a.lock().unwrap().add(&p, hl_core::Draft::from_json("NoteAdded", &json!({"text": "x"}), "cli").unwrap());
    assert!(r.is_ok(), "sync: {:?}; removing: {r:?}; writing: {:?}", s.failed, w.map(|r| r.id));
}
/// The same without a broken vault key: someone else left, so the key has to change.
#[test]
fn a_bad_account_key_stops_every_sync_after_someone_left() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let b = guest(&l, &a, &p, Role::Editor, 6);
    let mut bad = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &bad.account.id, Role::Viewer).unwrap();
    bad_account_key(&mut bad);
    hl_core::leave(&b, &l, &p).unwrap();
    note(&a, &p, "waits");
    let s = hl_core::sync(&a, &l).unwrap();
    let r = hl_core::remove_member(&a, &l, &p, &bad.account.id);
    let sent = hl_core::sync(&a, &l).unwrap().sent;
    assert!(r.is_ok(), "sync: {:?}; removing: {r:?}; sent later: {sent}", s.failed);
}
fn bad_account_key(bad: &mut Raw) {
    let k = bad.keys();
    let key = build::open_account(&bad.account, &k).unwrap().current().unwrap().clone();
    let (e, _) = build::rotate_account(&bad.account, &key, &Default::default(), &k.sign, &mut bad.rng).unwrap();
    let open = e.open().unwrap();
    let mut payload = open.payload.clone();
    *field(&mut payload, "kem_pk") = cbor::bytes(vec![0xffu8; 1216]);
    let e = SignedAdmin::sign(open.seq, open.prev, "rotate", &payload, &k.sign);
    assert!(bad.api().append_account(open.seq, std::slice::from_ref(&e)).is_err(), "nothing can be sealed to this key");
    assert!(bad.account.clone().apply(&e).is_err(), "clients refuse it as well");
}

/// A device is restored from a backup with an entry that was never sent, and the old device is gone from the account.
/// The key has to change; the old log is closed behind the entry that the server never had, which it refuses.
#[test]
fn a_restored_device_never_syncs() {
    struct Cut<'a>(&'a Local<Memory>, AtomicBool);
    impl Transport for Cut<'_> {
        fn send(&self, r: &Request) -> Result<Response> {
            if self.1.load(Relaxed) {
                return Err(hl_sync::Error::Offline);
            }
            let x = self.0.send(r)?;
            self.1.store(r.method == "POST" && r.path == "/v1/account/log" && x.status == 200, Relaxed);
            Ok(x)
        }
    }
    let l = local();
    let d = tempfile::tempdir().unwrap();
    let mut core = Core::create(&d.path().join("one"), &KeyFile(d.path().join("k1")), env(&l, 5)).unwrap();
    let p = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
    core.export_recovery(&d.path().join("rec")).unwrap();
    let a = Mutex::new(core);
    hl_core::connect(&a, &l, "memory", None).unwrap();
    hl_core::sync(&a, &l).unwrap();
    let b = pair(&l, &a, 6);
    hl_core::sync(&b, &l).unwrap();
    note(&a, &p, "only in the backup");
    let backup = a.lock().unwrap().backup().unwrap();
    let old = a.lock().unwrap().devices().unwrap().into_iter().find(|d| d.this).unwrap().id;
    let old = b.lock().unwrap().find_device(&old).unwrap();
    // b loses the network after the account entry, and is never seen again.
    let _ = hl_core::remove_device(&b, &Cut(&l, false.into()), &old);
    let rec = RecoveryFile::load(&d.path().join("rec")).unwrap();
    let r = Core::restore(&d.path().join("two"), &KeyFile(d.path().join("k2")), env(&l, 7), &backup, &rec).unwrap();
    let c = Mutex::new(r.core);
    hl_core::connect(&c, &l, "memory", Some(&rec)).unwrap();
    let mut last = hl_core::sync(&c, &l).unwrap();
    for _ in 0..4 {
        last = hl_core::sync(&c, &l).unwrap();
    }
    let unsent = c.lock().unwrap().unsent(&p).unwrap();
    assert!(
        last.problems.is_empty() && unsent == 0,
        "after five syncs: {:?} {:?}, {unsent} unsent",
        last.problems,
        last.failed
    );
}

/// Bodies that were deleted without a retraction. A new device says that they are missing, and goes on.
#[test]
fn deleted_entries_make_a_new_device_accuse_the_server() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let mut other = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &other.account.id, Role::Logger).unwrap();
    let log = other.open_log(&p);
    let mut sent: Vec<Entry> = Vec::new();
    for i in 0..12 {
        let (_, e) = other.seal(&p, log, &sent, "NoteAdded", json!({"text": format!("{i}")}));
        sent.push(e);
    }
    other.send(&p, &sent).unwrap();
    for seq in [1, 3, 5, 7, 9] {
        other.api().delete_body(&p, &log, seq).unwrap();
    }
    let new = pair(&l, &a, 6);
    let mut said = Vec::new();
    for _ in 0..10 {
        let r = hl_core::sync(&new, &l).unwrap();
        let can_write = new
            .lock()
            .unwrap()
            .add(&p, hl_core::Draft::from_json("NoteAdded", &json!({"text": "x"}), "cli").unwrap())
            .is_ok();
        said.push((r.problems.iter().map(|(_, p)| *p).collect::<Vec<Problem>>(), can_write));
    }
    assert!(
        said.iter().all(|(p, w)| p.iter().all(|p| *p == Problem::NoContent) && *w),
        "problems, and whether it can write, per sync: {said:?}"
    );
}
/// The same with one entry only, which its author retracted first.
#[test]
fn one_retracted_and_deleted_entry_is_held_against_the_server() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let id = note(&a, &p, "private");
    a.lock().unwrap().retract(&p, &parse_id(&id).unwrap(), None, "cli").unwrap();
    hl_core::sync(&a, &l).unwrap();
    let (log, seq) = a.lock().unwrap().places(&p).unwrap()[&id][0];
    let me = Raw::paired(&l, &l.clock, &a);
    me.api().delete_body(&p, &log, seq).unwrap();
    assert!(hl_core::sync(&a, &l).unwrap().problems.is_empty());
    let new = pair(&l, &a, 6);
    hl_core::sync(&new, &l).unwrap();
    let r = hl_core::sync(&new, &l).unwrap();
    assert!(r.problems.is_empty(), "{:?}", r.problems);
}

/// A logger copies the ID of another logger's note. The owner retracts the copy, its author deletes the content, and
/// the retraction falls on the real note.
#[test]
fn a_retraction_falls_on_someone_elses_entry() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let mut good = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &good.account.id, Role::Logger).unwrap();
    let log = good.open_log(&p);
    let (id, e) = good.seal(&p, log, &[], "NoteAdded", json!({"text": "real"}));
    good.send(&p, &[e]).unwrap();
    let mut bad = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &bad.account.id, Role::Logger).unwrap();
    bad.next_id = Some([0; 16]);
    let log = bad.open_log(&p);
    bad.next_id = Some(id);
    let (_, e) = bad.seal(&p, log, &[], "NoteAdded", json!({"text": "copy"}));
    bad.send(&p, &[e]).unwrap();
    hl_core::sync(&a, &l).unwrap();
    assert_eq!(notes(&a, &p), ["copy", "real"]);
    let copy = a.lock().unwrap().state(&p).unwrap().list("NoteAdded").into_iter().find(|r| r.data["text"] == "copy");
    a.lock().unwrap().retract(&p, &parse_id(&copy.unwrap().id).unwrap(), None, "cli").unwrap();
    hl_core::sync(&a, &l).unwrap();
    assert_eq!(notes(&a, &p), ["real"]);
    bad.api().delete_body(&p, &log, 0).unwrap();
    hl_core::sync(&a, &l).unwrap();
    assert_eq!(notes(&a, &p), ["real"], "the real note is gone");
}

/// After somebody copied the ID of an honest logger's note, that logger cannot retract the note any more.
#[test]
fn a_logger_cannot_retract_an_entry_that_was_copied() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let b = guest(&l, &a, &p, Role::Logger, 6);
    let id = note(&b, &p, "wrong");
    hl_core::sync(&b, &l).unwrap();
    let mut bad = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &bad.account.id, Role::Logger).unwrap();
    bad.next_id = Some([0; 16]);
    let log = bad.open_log(&p);
    bad.next_id = parse_id(&id);
    let (_, e) = bad.seal(&p, log, &[], "NoteAdded", json!({"text": "copy"}));
    bad.send(&p, &[e]).unwrap();
    hl_core::sync(&b, &l).unwrap();
    let mine = b.lock().unwrap().state(&p).unwrap().list("NoteAdded").into_iter().find(|r| r.data["text"] == "wrong");
    b.lock().unwrap().retract(&p, &parse_id(&mine.unwrap().id).unwrap(), None, "cli").unwrap();
    assert_eq!(notes(&b, &p), ["copy"]);
    hl_core::sync(&b, &l).unwrap();
    hl_core::sync(&a, &l).unwrap();
    let ignored = a.lock().unwrap().verify().unwrap()[0].ignored.clone();
    assert_eq!(notes(&a, &p), ["copy"], "the owner still sees it; verify: {ignored:?}");
}

fn serve() -> (tokio::runtime::Runtime, std::net::SocketAddr) {
    let runtime = runtime();
    let blobs = Arc::new(object_store::memory::InMemory::new());
    let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), Config::default());
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let address = listener.local_addr().unwrap();
    runtime.spawn(http::serve(http::Http::new(Arc::new(server), 0), listener, std::future::pending()));
    (runtime, address)
}
/// The status line of a small request.
fn ask(address: std::net::SocketAddr) -> String {
    let mut c = std::net::TcpStream::connect(address).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(20))).unwrap();
    c.write_all(b"GET /v1/vaults HTTP/1.1\r\nhost: x\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").unwrap();
    let mut out = Vec::new();
    c.read_to_end(&mut out).unwrap();
    String::from_utf8_lossy(&out).lines().next().unwrap_or_default().to_owned()
}
fn announce(address: std::net::SocketAddr, head: &str, length: usize) -> std::net::TcpStream {
    let mut c = std::net::TcpStream::connect(address).unwrap();
    write!(c, "{head} HTTP/1.1\r\nhost: x\r\ncontent-length: {length}\r\n").unwrap();
    c
}

/// Connections that announce a body and send nothing take all the memory for bodies. No account is needed.
#[test]
fn a_stranger_blocks_everyone() {
    let (_runtime, address) = serve();
    let before = ask(address);
    assert!(before.contains("401"), "{before}");
    let mut open = Vec::new();
    for _ in 0..256 {
        let mut c = announce(address, "POST /v1/accounts", (2 << 20) - 1);
        c.write_all(b"\r\n").unwrap();
        open.push(c);
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(ask(address), before, "256 idle connections from one address stop the server for everybody");
}
/// The check before large bodies does not look at the signature. Account IDs and device keys are public to others.
#[test]
fn a_false_signature_gets_the_memory_of_a_blob() {
    let (_runtime, address) = serve();
    let t = hl_sync::Http::new(&format!("http://{address}")).unwrap();
    let clock = Arc::new(std::sync::atomic::AtomicU64::new(jiff::Timestamp::now().as_second() as u64));
    let victim = Raw::joined(&t, &clock);
    let before = ask(address);
    let (id, key) = (hex::encode(victim.account.id), hex::encode(victim.keys().sign.public()));
    let mut open = Vec::new();
    for n in 0..19 {
        let length = if n < 18 { 27 << 20 } else { (512 * 1024 - 18 * (27 * 1024 + 1) - 1) << 10 };
        let mut c = announce(address, "PUT /v1/vaults/x/blobs/x", length);
        let (time, nonce, signature) = (jiff::Timestamp::now().as_second(), "00".repeat(16), "00".repeat(64));
        write!(c, "hl-account: {id}\r\nhl-key: {key}\r\nhl-time: {time}\r\nhl-nonce: {nonce}\r\nhl-signature: {signature}\r\n\r\n").unwrap();
        open.push(c);
    }
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(ask(address), before, "19 connections with a false signature stop the server for everybody");
}

/// A disk image was restored, so a device has to move to a new log. It loses the network after asking for one, and its
/// role changes before it comes back. It never reads or sends anything again, and says that all is well.
#[test]
fn a_copied_device_stops_for_good_after_a_role_change() {
    struct Cut<'a>(&'a Local<Memory>, AtomicBool);
    impl Transport for Cut<'_> {
        fn send(&self, r: &Request) -> Result<Response> {
            if self.1.load(Relaxed) {
                return Err(hl_sync::Error::Offline);
            }
            let x = self.0.send(r)?;
            self.1.store(r.method == "POST" && r.path.ends_with("/log") && x.status == 200, Relaxed);
            Ok(x)
        }
    }
    let l = local();
    let (a, p) = honest(&l, 5);
    let b = guest(&l, &a, &p, Role::Editor, 6);
    let copy = Mutex::new(b.lock().unwrap().duplicate(env(&l, 7)).unwrap());
    note(&copy, &p, "from the copy");
    hl_core::sync(&copy, &l).unwrap();
    note(&b, &p, "from b");
    assert!(hl_core::sync(&b, &Cut(&l, false.into())).is_err());
    let id = b.lock().unwrap().account_id();
    hl_core::set_role(&a, &l, &p, &id, Role::Logger).unwrap();
    note(&a, &p, "from a");
    hl_core::sync(&a, &l).unwrap();
    let reports: Vec<_> = (0..5).map(|_| hl_core::sync(&b, &l).unwrap()).collect();
    hl_core::sync(&a, &l).unwrap();
    let unsent = b.lock().unwrap().unsent(&p).unwrap();
    let said: Vec<_> = reports.iter().flat_map(|r| &r.problems).collect();
    let all = ["from a", "from b", "from the copy"];
    assert_eq!(
        (notes(&a, &p), notes(&b, &p)),
        (all.map(Into::into).to_vec(), all.map(Into::into).to_vec()),
        "{unsent} unsent, problems {said:?}"
    );
}
