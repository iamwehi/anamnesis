//! Attacks that an independent review found, by the server and by members.
mod kit;
use hl_account::{Role, Vault, build};
use hl_core::{Core, Env, Id, Pairing, parse_id};
use hl_schema::{Value, cbor};
use hl_server::memory::Memory;
use hl_sync::{Request, Response, Result, Transport};
use kit::*;
use serde_json::{Value as Json, json};
use std::sync::{Mutex, atomic::Ordering::Relaxed};

fn env(l: &Local<Memory>, n: u64) -> Env {
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    Env { clock: Box::new(now), random: Box::new(hl_sim::Rng::new(n)), zone: "UTC".into() }
}
fn local() -> Local<Memory> {
    Local::new(runtime(), Memory::default(), 100_000)
}
fn honest(l: &Local<Memory>, n: u64) -> (Mutex<Core>, Id) {
    let mut core = Core::in_memory(env(l, n)).unwrap();
    let p = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
    let core = Mutex::new(core);
    hl_core::connect(&core, l, "memory", None).unwrap();
    hl_core::sync(&core, l).unwrap();
    (core, p)
}
fn pair(l: &Local<Memory>, old: &Mutex<Core>, n: u64) -> Mutex<Core> {
    let mut e = env(l, n);
    let x = Pairing::start(&mut e, l).unwrap();
    hl_core::approve_pairing(old, l, &x.code()).unwrap();
    let c = Mutex::new(x.finish_in_memory(e, l).unwrap().unwrap());
    hl_core::sync(&c, l).unwrap();
    c
}
fn write(core: &Mutex<Core>, p: &Id, kind: &str, data: Json) -> String {
    let draft = hl_core::Draft::from_json(kind, &data, "cli").unwrap();
    core.lock().unwrap().add(p, draft).unwrap().id
}
fn count(c: &Mutex<Core>, p: &Id, k: &str) -> usize {
    c.lock().unwrap().state(p).unwrap().list(k).len()
}

struct Hook<'a, F>(&'a Local<Memory>, F);
impl<F: Fn(&Request, Response) -> Response + Send + Sync> Transport for Hook<'_, F> {
    fn send(&self, r: &Request) -> Result<Response> {
        Ok((self.1)(r, self.0.send(r)?))
    }
}
fn edit(r: &Request, mut a: Response, part: &str, f: impl Fn(&mut Value)) -> Response {
    if r.method == "GET" && r.path.contains(part) && a.status == 200 {
        let mut v = cbor::decode(&a.body).unwrap();
        f(&mut v);
        a.body = cbor::encode(&v);
    }
    a
}
fn field<'a>(v: &'a mut Value, n: &str) -> &'a mut Value {
    let Value::Map(m) = v else { panic!() };
    &mut m.iter_mut().find(|(k, _)| k.as_text() == Some(n)).unwrap().1
}

/// removal under a server that merely causes a warning
#[test]
fn removed_device_reads_on() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let b = pair(&l, &a, 6);
    write(&b, &p, "NoteAdded", json!({"text": "from b"}));
    hl_core::sync(&b, &l).unwrap();
    hl_core::sync(&a, &l).unwrap();
    let key = {
        let c = b.lock().unwrap();
        c.devices().unwrap().into_iter().find(|d| d.this).unwrap().id
    };
    let key = a.lock().unwrap().find_device(&key).unwrap();
    // Leaves out the last entry whenever everything is read.
    let bad = Hook(&l, |r: &Request, x| {
        edit(r, x, "/entries?after=", |v| {
            *field(v, "cursor") = cbor::uint(0);
        })
    });
    let r = hl_core::remove_device(&a, &bad, &key);
    write(&a, &p, "NoteAdded", json!({"text": "after removal"}));
    let s = hl_core::sync(&a, &bad).unwrap();
    assert!(r.is_err() && s.sent == 0, "a new entry went out under the key of the removed device");
    // Honest again: the key changes, and the note follows under the new one.
    assert_eq!(hl_core::sync(&a, &l).unwrap().sent, 1);
    let backup = a.lock().unwrap().backup().unwrap();
    let account = hl_account::Account::replay(&backup.account_log).unwrap();
    let accounts = std::collections::BTreeMap::from([(account.id, account.clone())]);
    let v = Vault::replay(&backup.vault_logs[0], &accounts).unwrap();
    assert_eq!((v.epoch, v.members[0].account_epoch), (2, account.epoch));
}

/// a viewer blocks its own removal
#[test]
fn viewer_blocks_removal() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let mut bad = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &bad.account.id, Role::Viewer).unwrap();
    let log = bad.open_log(&p);
    bad.seen.insert([9; 16], 5);
    let (_, e) = bad.seal(&p, log, &[], "AccessLogged", json!({"accessor": "x", "collections": ["notes"]}));
    bad.send(&p, &[e]).unwrap();
    let r = hl_core::remove_member(&a, &l, &p, &bad.account.id);
    assert!(r.is_ok(), "the owner cannot remove a viewer: {r:?}");
}

/// a viewer erases an entry by reusing its ID
#[test]
fn viewer_hides_a_medicine() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let m = write(&a, &p, "MedicineDefined", json!({"name": "Losartan"}));
    hl_core::sync(&a, &l).unwrap();
    let mut bad = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &bad.account.id, Role::Viewer).unwrap();
    bad.next_id = Some([0; 16]);
    let log = bad.open_log(&p);
    bad.next_id = parse_id(&m);
    let (_, e) = bad.seal(&p, log, &[], "AccessLogged", json!({"accessor": "x", "collections": ["notes"]}));
    bad.send(&p, &[e]).unwrap();
    assert_eq!(count(&a, &p, "MedicineDefined"), 1, "the medicine is gone");
}

/// a viewer undoes the owner's retraction
#[test]
fn viewer_undoes_a_retraction() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let m = write(&a, &p, "MedicineDefined", json!({"name": "Losartan"}));
    a.lock().unwrap().retract(&p, &parse_id(&m).unwrap(), None, "cli").unwrap();
    hl_core::sync(&a, &l).unwrap();
    assert_eq!(count(&a, &p, "MedicineDefined"), 0);
    let mut bad = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &bad.account.id, Role::Viewer).unwrap();
    bad.next_id = Some([0xff; 16]);
    let log = bad.open_log(&p);
    bad.next_id = parse_id(&m);
    // Not even allowed for a viewer.
    let (_, e) = bad.seal(&p, log, &[], "NoteAdded", json!({"text": "x"}));
    bad.send(&p, &[e]).unwrap();
    assert_eq!(count(&a, &p, "MedicineDefined"), 0, "the retracted medicine is back");
}

/// the server strips bodies
#[test]
fn stripped_body_is_reported() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let b = pair(&l, &a, 6);
    write(&a, &p, "NoteAdded", json!({"text": "important"}));
    hl_core::sync(&a, &l).unwrap();
    let bad = Hook(&l, |r: &Request, x| {
        edit(r, x, "/entries?after=", |v| {
            let Value::Array(list) = field(v, "entries") else { panic!() };
            for e in list {
                let Value::Array(pair) = e else { panic!() };
                let Value::Array(entry) = &mut pair[1] else { panic!() };
                entry[2] = Value::Null;
            }
        })
    });
    let r = hl_core::sync(&b, &bad).unwrap();
    let later = hl_core::sync(&b, &l).unwrap();
    assert!(later.problems.is_empty() && count(&b, &p, "NoteAdded") == 1);
    assert!(!r.problems.is_empty(), "a hidden body was not reported");
}

/// a cursor that is too large
#[test]
fn a_huge_cursor() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let _ = p;
    let bad = Hook(&l, |r: &Request, x| {
        let x = edit(r, x, "/entries?after=", |v| *field(v, "cursor") = cbor::uint(u64::MAX));
        if r.path != "/v1/vaults" {
            return x;
        }
        edit(r, x, "/v1/vaults", |v| {
            let Value::Array(list) = v else { panic!() };
            *field(&mut list[0], "cursor") = cbor::uint(77);
        })
    });
    let refused = hl_core::sync(&a, &bad).unwrap();
    assert!(!refused.problems.is_empty());
    let mut last = None;
    for _ in 0..3 {
        let r = hl_core::sync(&a, &l).unwrap();
        last = Some(r);
    }
    assert!(last.unwrap().failed.is_empty(), "never syncs again");
}

/// a viewer's rotation that nobody can open
#[test]
fn viewer_locks_the_vault() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let mut bad = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &bad.account.id, Role::Viewer).unwrap();
    let v: Vault = bad.see(&p);
    let mut accounts = std::collections::BTreeMap::new();
    for m in &v.members {
        accounts
            .insert(m.account, hl_account::Account::replay(&bad.api().account_log(&m.account, 0).unwrap()).unwrap());
    }
    let key = bad.epochs(&v).current().unwrap().clone();
    let how = build::Rotation {
        remove: Default::default(),
        retire: Default::default(),
        last: &|_| -1,
        accounts: &accounts,
        me: bad.account.id,
    };
    let k = bad.keys();
    let (e, _) = build::rotate_vault(&v, &key, how, &k.sign, &mut bad.rng).unwrap();
    // The same, with a broken seal for the owner.
    let open = e.open().unwrap();
    let mut payload = open.payload.clone();
    let Value::Array(ms) = field(&mut payload, "members") else { panic!() };
    for m in ms {
        *field(m, "sealed_vault_key") = cbor::bytes(vec![7u8; 1168]);
    }
    let e = hl_crypto::admin::SignedAdmin::sign(open.seq, open.prev, "rotate", &payload, &k.sign);
    bad.append(&p, &v, e).unwrap();
    write(&a, &p, "NoteAdded", json!({"text": "under which key?"}));
    let r = hl_core::remove_member(&a, &l, &p, &bad.account.id);
    assert!(r.is_ok(), "{r:?}");
    hl_core::sync(&a, &l).unwrap();
    assert_eq!((count(&a, &p, "NoteAdded"), a.lock().unwrap().unsent(&p).unwrap()), (1, 0));
}

/// entries cut off by a role change, with the help of the server
#[test]
fn entries_cut_off() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let mut e = env(&l, 11);
    let _ = &mut e;
    let b = Mutex::new(Core::in_memory(e).unwrap());
    hl_core::connect(&b, &l, "memory", None).unwrap();
    let theirs = b.lock().unwrap().account_id();
    hl_core::share(&a, &l, &p, &theirs, Role::Editor).unwrap();
    hl_core::sync(&b, &l).unwrap();
    hl_core::accept(&b, &l, &p).unwrap();
    write(&b, &p, "NoteAdded", json!({"text": "one"}));
    hl_core::sync(&b, &l).unwrap();
    hl_core::sync(&a, &l).unwrap();
    write(&b, &p, "NoteAdded", json!({"text": "two"}));
    // The server hides "two" from a, and accepts the older cursor in its place.
    let real = std::sync::atomic::AtomicU64::new(0);
    let bad = Hook(&l, |r: &Request, x| {
        edit(r, x, "/entries?after=", |v| {
            let c = field(v, "cursor").as_integer().unwrap();
            real.store(u64::try_from(c).unwrap(), Relaxed);
            let Value::Array(list) = field(v, "entries") else { panic!() };
            // Only the newest entry is "two".
            let top = u64::try_from(c).unwrap();
            list.retain(|e| u64::try_from(e.as_array().unwrap()[0].as_integer().unwrap()).unwrap() < top);
        })
    });
    hl_core::set_role(&a, &bad, &p, &theirs, Role::Logger).unwrap();
    let r = hl_core::sync(&b, &l).unwrap();
    assert!(
        !r.problems.is_empty() || count(&b, &p, "NoteAdded") == 2,
        "a saved and sent entry vanished without a word"
    );
}

/// a member's removed device gets the new key from an owner who does not look
#[test]
fn stale_account_key() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let b = Mutex::new(Core::in_memory(env(&l, 11)).unwrap());
    hl_core::connect(&b, &l, "memory", None).unwrap();
    let theirs = b.lock().unwrap().account_id();
    let b2 = pair(&l, &b, 12);
    let c = Mutex::new(Core::in_memory(env(&l, 13)).unwrap());
    hl_core::connect(&c, &l, "memory", None).unwrap();
    let carol = c.lock().unwrap().account_id();
    hl_core::share(&a, &l, &p, &theirs, Role::Editor).unwrap();
    hl_core::share(&a, &l, &p, &carol, Role::Editor).unwrap();
    hl_core::sync(&b, &l).unwrap();
    hl_core::accept(&b, &l, &p).unwrap();
    let key = {
        let c = b2.lock().unwrap();
        c.devices().unwrap().into_iter().find(|d| d.this).unwrap().id
    };
    let key = b.lock().unwrap().find_device(&key).unwrap();
    // b loses the network right after the account entry.
    struct Cut<'a>(&'a Local<Memory>, std::sync::atomic::AtomicBool);
    impl Transport for Cut<'_> {
        fn send(&self, r: &Request) -> Result<Response> {
            if self.1.load(Relaxed) {
                return Err(hl_sync::Error::Offline);
            }
            let x = self.0.send(r)?;
            if r.method == "POST" && r.path == "/v1/account/log" && x.status == 200 {
                self.1.store(true, Relaxed);
            }
            Ok(x)
        }
    }
    let _ = hl_core::remove_device(&b, &Cut(&l, false.into()), &key);
    hl_core::sync(&a, &l).unwrap();
    hl_core::remove_member(&a, &l, &p, &carol).unwrap();
    // Look at the vault as the server has it.
    let looker = Raw::joined(&l, &l.clock);
    hl_core::share(&a, &l, &p, &looker.account.id, Role::Viewer).unwrap();
    let v = looker.see(&p);
    let now = hl_account::Account::replay(&looker.api().account_log(&theirs, 0).unwrap()).unwrap().epoch;
    let used = v.member(&theirs).unwrap().account_epoch;
    assert_eq!(used, now, "the new vault key was sealed to a key that the removed device has");
}

/// an honest server is accused while the same account changes
#[test]
fn honest_server_is_accused() {
    let l = local();
    let (a, p) = honest(&l, 5);
    struct During<'a>(&'a Local<Memory>, &'a Mutex<Core>, Mutex<Option<Mutex<Core>>>, std::sync::atomic::AtomicBool);
    impl Transport for During<'_> {
        fn send(&self, r: &Request) -> Result<Response> {
            // After the own account was read, another device pairs a third one, which opens its log.
            if r.path == "/v1/vaults" && !self.3.swap(true, Relaxed) {
                let c = pair(self.0, self.1, 21);
                *self.2.lock().unwrap() = Some(c);
            }
            self.0.send(r)
        }
    }
    let b = pair(&l, &a, 6);
    hl_core::sync(&a, &l).unwrap();
    let _ = p;
    let t = During(&l, &b, Mutex::default(), false.into());
    let r = hl_core::sync(&a, &t).unwrap();
    assert!(r.problems.is_empty(), "{:?}", r.problems);
}

/// entries that only a backup has, after the old device was removed
#[test]
fn backup_entries_vanish() {
    use hl_core::{KeyFile, RecoveryFile};
    let l = local();
    let d = tempfile::tempdir().unwrap();
    let mut core = Core::create(&d.path().join("one"), &KeyFile(d.path().join("k1")), env(&l, 5)).unwrap();
    let p = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
    core.export_recovery(&d.path().join("rec")).unwrap();
    let a = Mutex::new(core);
    hl_core::connect(&a, &l, "memory", None).unwrap();
    hl_core::sync(&a, &l).unwrap();
    let b = pair(&l, &a, 6);
    write(&a, &p, "NoteAdded", json!({"text": "only here"}));
    let backup = a.lock().unwrap().backup().unwrap();
    let key = {
        let c = a.lock().unwrap();
        c.devices().unwrap().into_iter().find(|d| d.this).unwrap().id
    };
    let key = b.lock().unwrap().find_device(&key).unwrap();
    hl_core::remove_device(&b, &l, &key).unwrap();
    let rec = RecoveryFile::load(&d.path().join("rec")).unwrap();
    let r = Core::restore(&d.path().join("two"), &KeyFile(d.path().join("k2")), env(&l, 7), &backup, &rec).unwrap();
    let c = Mutex::new(r.core);
    hl_core::connect(&c, &l, "memory", Some(&rec)).unwrap();
    for _ in 0..3 {}
    assert_eq!(count(&c, &p, "NoteAdded"), 1, "restored, then gone after the sync");
}

/// pages without end
#[test]
fn pages_without_end() {
    let l = local();
    let (a, p) = honest(&l, 5);
    let _ = pair(&l, &a, 6);
    write(&a, &p, "NoteAdded", json!({"text": "x"}));
    let n = std::sync::atomic::AtomicU64::new(0);
    let bad = Hook(&l, |r: &Request, x: Response| {
        if !r.path.contains("/entries?after=") || r.method != "GET" {
            return x;
        }
        let after: u64 = r.path.rsplit('=').next().unwrap().parse().unwrap();
        assert!(n.fetch_add(1, Relaxed) < 5000, "still asking after 5000 pages");
        // The first entry again and again, with new cursors.
        let q = Request { method: "GET", path: r.path.clone(), signature: None, body: vec![] };
        let _ = q;
        let mut v = cbor::decode(&x.body).unwrap();
        static FIRST: Mutex<Option<Value>> = Mutex::new(None);
        let mut first = FIRST.lock().unwrap();
        if let Value::Array(list) = field(&mut v, "entries") {
            if first.is_none() {
                *first = list.first().map(|e| e.as_array().unwrap()[1].clone());
            }
            if let Some(e) = &*first {
                *list = vec![Value::Array(vec![cbor::uint(after + 1), e.clone()])];
            }
        }
        *field(&mut v, "cursor") = cbor::uint(1 << 40);
        *field(&mut v, "more") = Value::Bool(true);
        Response { status: 200, body: cbor::encode(&v) }
    });
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| hl_core::sync(&a, &bad)));
    assert!(r.is_ok());
}
