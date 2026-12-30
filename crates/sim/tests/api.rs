//! Every rule of the server, on both kinds of storage.
mod kit;
use hl_account::{build::*, *};
use hl_crypto::{Secret, keys, sha256};
use hl_schema::{Id, cbor};
use hl_server::{
    memory::Memory,
    push::Push,
    storage::{Storage, Tx},
};
use hl_sync::{Transport, pairing};
use kit::*;
use object_store::ObjectStoreExt;
use serde_json::json;

#[test]
fn in_memory() {
    all(|| Local::new(runtime(), Memory::default(), 100_000));
    rate_limits(&Local::new(runtime(), Memory::default(), 10));
    room(&Local::with_room(runtime(), Memory::default(), 100_000, ROOM));
}

#[test]
fn in_postgres() {
    let cluster = runtime().block_on(database::Cluster::start());
    all(|| {
        let r = runtime();
        let storage = r.block_on(cluster.connect());
        Local::new(r, storage, 100_000)
    });
    let r = runtime();
    r.block_on(cluster.connect());
    // Starting twice on one database is fine.
    let storage = r.block_on(cluster.connect());
    rate_limits(&Local::new(r, storage, 10));

    let r = runtime();
    let storage = r.block_on(cluster.connect());
    room(&Local::with_room(r, storage, 100_000, ROOM));
    // A database from before there was a limit: the first start counts what is there.
    let r = runtime();
    r.block_on(async {
        let (db, connection) = tokio_postgres::connect(&cluster.url(), tokio_postgres::NoTls).await.unwrap();
        tokio::spawn(connection);
        let sql = "select vault, log, bytes from log_bytes where bytes > 0 order by 1, 2";
        let read = async || {
            let rows = db.query(sql, &[]).await.unwrap();
            rows.iter().map(|r| (r.get(0), r.get(1), r.get(2))).collect::<Vec<(Vec<u8>, Vec<u8>, i64)>>()
        };
        let counted = read().await;
        assert!(counted.len() > 3, "{}", counted.len());
        db.batch_execute("drop table log_bytes").await.unwrap();
        cluster.connect().await;
        assert_eq!(read().await, counted);
        cluster.connect().await;
        assert_eq!(read().await, counted);
    });
}

const ROOM: (u64, u64) = (60_000, 20_000);
/// Nobody can fill the server, and nobody but an owner the whole record.
fn room<S: Storage>(l: &Local<S>) {
    let (mut a, mut eve) = (Raw::joined(l, &l.clock), Raw::joined(l, &l.clock));
    let (v, log) = a.vault();
    a.invite(&v, &eve.account, Role::Logger);
    let hers = eve.open_log(&v);
    // Writes until the server refuses, and returns what it took.
    let fill = |who: &mut Raw, log: Id, sent: &mut Vec<hl_crypto::entry::Entry>, text: &str| {
        let from = sent.len();
        loop {
            let e = who.seal(&v, log, sent, "NoteAdded", json!({"text": text})).1;
            match why(who.send(&v, std::slice::from_ref(&e))) {
                (200, _) => sent.push(e),
                refused => break assert_eq!(refused, (403, "record_full".into())),
            }
            assert!(sent.len() < 500, "no limit");
        }
        let size = |e: &hl_crypto::entry::Entry| e.header.len() + 64 + e.body.as_ref().unwrap().len();
        sent[from..].iter().map(size).sum::<usize>()
    };
    let long = "x".repeat(5000);
    let (mut of_eve, mut of_ann) = (vec![], vec![]);
    let first = fill(&mut eve, hers, &mut of_eve, &long);
    assert!((10_000..=20_000).contains(&first), "{first}");
    assert!(eve.api().entries(&v, 0).unwrap().used >= 80);
    assert!(a.api().entries(&v, 0).unwrap().used < 40);
    // There is still room for a dose, but not for any number.
    let small = fill(&mut eve, hers, &mut of_eve, "x");
    assert!((19_000..=22_000).contains(&(first + small)), "{first} {small}");
    // The owner has what is left.
    let owner = fill(&mut a, log, &mut of_ann, &long);
    assert!((50_000..=60_000).contains(&(first + small + owner)), "{owner}");
    // What was refused left nothing behind, and an entry sent twice counts once.
    a.send(&v, &of_ann[..1]).unwrap();
    let (_, next) = a.seal(&v, log, &of_ann, "NoteAdded", json!({"text": long}));
    assert_eq!(why(a.send(&v, std::slice::from_ref(&next))).0, 403);
    // Without the content of another one there is room again.
    a.api().delete_body(&v, &log, 0).unwrap();
    a.api().delete_body(&v, &log, 0).unwrap();
    a.send(&v, &[next]).unwrap();
}

fn all<S: Storage>(new: impl Fn() -> Local<S>) {
    let l = &new();
    requests(l);
    accounts(l);
    vaults(l);
    entries(l);
    closed_logs(l);
    removed_members(l);
    blobs(l);
    pairings(l);
    timers(l);
    deleting(l);
    long_logs(l);
}

/// A log comes in parts, and every part starts with what was asked for.
fn long_logs<S: Storage>(l: &Local<S>) {
    let mut a = Raw::joined(l, &l.clock);
    let (v, _) = a.vault();
    for n in 1..4u64 {
        let vault = a.see(&v);
        let log = a.id();
        let e = add_log(&vault, log, a.owner(), &a.keys().sign);
        a.api().append_vault(&v, n, 0, &[e]).unwrap();
    }
    let whole = a.api().vault_log(&v, 0).unwrap();
    assert_eq!(whole.len(), 4);
    let first = whole[1].entry.len() as u64;
    let id = a.account.id;
    l.runtime.block_on(async {
        let mut tx = l.server.storage().begin_read().await.unwrap();
        for (bytes, n) in [(1, 1), (first, 1), (first + 1, 2), (1 << 20, 3)] {
            assert!(tx.vault_page(&v, 1, bytes).await.unwrap() == whole[1..=n], "{bytes}");
        }
        assert!(tx.vault_page(&v, 4, 1).await.unwrap().is_empty());
        assert_eq!(tx.account_page(&id, 0, 1).await.unwrap().map(|p| p.len()), Some(1));
        assert_eq!(tx.account_page(&id, 9, 1).await.unwrap().map(|p| p.len()), Some(0));
        assert!(tx.account_page(&[0; 32], 0, 1).await.unwrap().is_none());
        tx.rollback().await;
    });
}

fn requests<S: Storage>(l: &Local<S>) {
    let a = Raw::joined(l, &l.clock);
    a.api().vaults().unwrap();
    let again = l.last.lock().unwrap().clone().unwrap();
    assert_eq!(l.send(&again).unwrap().status, 401, "a repeated request");

    let mut r = a.api().sign("GET", "/v1/vaults".into(), vec![]).unwrap();
    r.path = "/v1/vaults?x".into();
    assert_eq!(l.send(&r).unwrap().status, 401, "a changed path");
    let mut r = a.api().sign("GET", "/v1/vaults".into(), vec![]).unwrap();
    r.body = vec![1];
    assert_eq!(l.send(&r).unwrap().status, 401, "a changed body");
    r.signature = None;
    assert_eq!(l.send(&r).unwrap().status, 401, "no signature");

    let old = a.api().sign("GET", "/v1/vaults".into(), vec![]).unwrap();
    l.pass(301);
    assert_eq!(l.send(&old).unwrap().status, 401, "too old");
    // The client learns the time of the server and asks again.
    let fixed = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(START - 5000));
    assert!(Raw::joined(l, &fixed).api().vaults().unwrap().is_empty());
    for body in [&b""[..], b"\xff", b"\xa0", &[0x9f; 50]] {
        for path in ["/v1/vaults", "/v1/account/log", "/v1/timers"] {
            let r = a.api().sign("POST", path.into(), body.to_vec()).unwrap();
            assert_eq!(l.send(&r).unwrap().status, 400, "{path}");
        }
    }
}

fn accounts<S: Storage>(l: &Local<S>) {
    let mut a = Raw::new(l, &l.clock);
    assert_eq!(why(a.api().vaults()).0, 401);
    a.api().create_account(&a.log).unwrap();
    a.api().create_account(&a.log).unwrap();
    let b = Raw::new(l, &l.clock);
    assert_eq!(why(a.api().create_account(&b.log)), (401, "not_a_device".into()));

    let key = open_account(&a.account, &a.keys()).unwrap().current().unwrap().clone();
    let phone = keys::unlocker(&Secret::random(&mut a.rng).unwrap());
    let add = |a: &mut Raw, u: &keys::Unlocker| {
        let signer = a.keys().sign;
        add_unlocker(&a.account, &key, NewUnlocker::of(UnlockerKind::Device, u), &signer, &mut a.rng).unwrap()
    };
    let first = add(&mut a, &phone);
    a.api().append_account(1, std::slice::from_ref(&first)).unwrap();
    a.api().append_account(1, &[first]).unwrap();
    let other = keys::unlocker(&Secret::random(&mut a.rng).unwrap());
    let late = add(&mut a, &other);
    assert_eq!(why(a.api().append_account(1, &[late])), (409, "log_moved".into()));
    assert_eq!(a.api().account_log(&a.account.id, 0).unwrap().len(), 2);
    assert_eq!(a.api().account_log(&a.account.id, 1).unwrap().len(), 1);
    assert_eq!(why(a.api().account_log(&[9; 32], 0)).0, 404);
}

fn vaults<S: Storage>(l: &Local<S>) {
    let (mut a, b) = (Raw::joined(l, &l.clock), Raw::joined(l, &l.clock));
    let (v, _) = a.vault();
    assert_eq!(a.api().vaults().unwrap().len(), 1);
    // For others it does not exist.
    assert_eq!(why(b.api().vault_log(&v, 0)).0, 404);
    assert_eq!(why(b.api().entries(&v, 0)).0, 404);
    assert_eq!(why(b.api().delete_vault(&v)).0, 404);
    a.invite(&v, &b.account, Role::Viewer);
    assert_eq!(b.see(&v).members.len(), 2);
    // A viewer cannot invite, whatever its program does.
    let c = Raw::joined(l, &l.clock);
    let mut b = b;
    let (seen, k) = (b.see(&v), b.keys());
    let key = b.epochs(&seen).current().unwrap().clone();
    let e = add_member(&seen, &key, &c.account, Role::Owner, &k.sign, &mut b.rng).unwrap();
    assert!(matches!(why(b.append(&v, &seen, e)).0, 400 | 403));
    let e = set_role(&seen, b.account.id, Role::Owner, &|_| -1, &k.sign);
    assert!(matches!(why(b.append(&v, &seen, e)).0, 400 | 403));
    for _ in 1..20 {
        a.vault();
    }
    let (id, log, k) = (a.id(), a.id(), a.keys());
    let (g, _) = create_vault(id, log, &a.account, &k.sign, &mut a.rng).unwrap();
    assert_eq!(why(a.api().create_vault(&[g])), (403, "too_many_vaults".into()));
}

fn entries<S: Storage>(l: &Local<S>) {
    let mut a = Raw::joined(l, &l.clock);
    let (v, log) = a.vault();
    let mut list = Vec::new();
    for i in 0..5 {
        let (_, e) = a.seal(&v, log, &list, "NoteAdded", json!({"text": format!("{i}")}));
        list.push(e);
    }
    assert_eq!(why(a.send(&v, &list[1..2])), (409, "does_not_continue".into()));
    a.send(&v, &list[..3]).unwrap();
    a.send(&v, &list).unwrap();
    let (_, other) = a.seal(&v, log, &list[..2], "NoteAdded", json!({"text": "another"}));
    assert_eq!(why(a.send(&v, &[other])), (409, "entry_differs".into()));
    assert_eq!(why(a.api().add_entries(&v, 7, &list)), (409, "log_moved".into()));
    let mut broken = list[4].clone();
    broken.signature[0] ^= 1;
    assert_eq!(why(a.send(&v, &[broken])).0, 400);
    let mut broken = list[4].clone();
    broken.body.as_mut().unwrap()[0] ^= 1;
    assert_eq!(why(a.send(&v, &[broken])).0, 400);

    let page = a.api().entries(&v, 0).unwrap();
    assert_eq!((page.cursor, page.more, page.entries.len()), (5, false, 5));
    assert!(page.entries.iter().map(|(_, e)| e).eq(&list));
    assert_eq!(a.api().entries(&v, 3).unwrap().entries.len(), 2);

    a.api().delete_body(&v, &log, 1).unwrap();
    a.api().delete_body(&v, &log, 1).unwrap();
    let page = a.api().entries(&v, 5).unwrap();
    assert_eq!((page.cursor, page.entries.len()), (6, 1));
    let gone = &page.entries[0].1;
    assert!(gone.body.is_none() && gone.header == list[1].header, "the header stays, so the chain still verifies");

    let mut b = Raw::joined(l, &l.clock);
    a.invite(&v, &b.account, Role::Logger);
    assert_eq!(why(b.api().delete_body(&v, &log, 2)), (403, "not_your_entry".into()));
    let (_, e) = b.seal(&v, log, &list, "NoteAdded", json!({"text": "in the log of another"}));
    assert_eq!(why(b.send(&v, &[e])), (403, "not_your_log".into()));

    // More than a page.
    for _ in 0..6 {
        let before = list.len();
        for i in 0..100 {
            let (_, e) = a.seal(&v, log, &list, "NoteAdded", json!({"text": format!("{i}")}));
            list.push(e);
        }
        a.send(&v, &list[before..]).unwrap();
    }
    let page = a.api().entries(&v, 0).unwrap();
    assert!(page.more && page.entries.len() == 500);
    let rest = a.api().entries(&v, page.entries[499].0).unwrap();
    assert!(!rest.more && rest.entries.len() == 105);
}

fn closed_logs<S: Storage>(l: &Local<S>) {
    let (mut a, mut b) = (Raw::joined(l, &l.clock), Raw::joined(l, &l.clock));
    let (v, _) = a.vault();
    a.invite(&v, &b.account, Role::Editor);
    let log = b.open_log(&v);
    let mut list = Vec::new();
    for i in 0..3 {
        let (_, e) = b.seal(&v, log, &list, "NoteAdded", json!({"text": format!("{i}")}));
        list.push(e);
    }
    b.send(&v, &list[..2]).unwrap();
    let seen = a.see(&v);
    let role = |last: i64| set_role(&seen, b.account.id, Role::Viewer, &move |_| last, &a.keys().sign);
    assert_eq!(why(a.append(&v, &seen, role(2))), (409, "closed_too_late".into()));
    let too_early = a.api().append_vault(&v, seen.head().seq + 1, 1, &[role(1)]);
    assert_eq!(why(too_early), (409, "entries_moved".into()));
    a.append(&v, &seen, role(1)).unwrap();
    assert_eq!(why(b.send(&v, &list[2..])), (409, "log_closed".into()));
}

fn removed_members<S: Storage>(l: &Local<S>) {
    let (mut a, mut b) = (Raw::joined(l, &l.clock), Raw::joined(l, &l.clock));
    let (v, _) = a.vault();
    a.invite(&v, &b.account, Role::Editor);
    let log = b.open_log(&v);
    let (_, e) = b.seal(&v, log, &[], "NoteAdded", json!({"text": "x"}));
    let seen = a.see(&v);
    let accounts = [&a, &b].map(|r| (r.account.id, r.account.clone())).into();
    let accounts: std::collections::BTreeMap<_, _> = accounts;
    let how = Rotation {
        remove: [b.account.id].into(),
        retire: Default::default(),
        last: &|_| -1,
        accounts: &accounts,
        me: a.account.id,
    };
    let (key, k) = (a.epochs(&seen).current().unwrap().clone(), a.keys());
    let (rotate, _) = rotate_vault(&seen, &key, how, &k.sign, &mut a.rng).unwrap();
    a.append(&v, &seen, rotate).unwrap();
    let c = Raw::joined(l, &l.clock);
    a.invite(&v, &c.account, Role::Viewer);
    // The proof that they were removed, and nothing after it.
    assert_eq!(b.api().vault_log(&v, 0).unwrap().len() as u64, seen.head().seq + 2);
    assert_eq!(why(b.api().entries(&v, 0)).0, 404);
    assert_eq!(why(b.api().add_entries(&v, seen.head().seq + 1, &[e])).0, 404);
    assert!(b.api().vaults().unwrap().is_empty());
}

fn blobs<S: Storage>(l: &Local<S>) {
    let (mut a, b) = (Raw::joined(l, &l.clock), Raw::joined(l, &l.clock));
    let (v, _) = a.vault();
    let id: Id = a.id();
    a.api().put_blob(&v, &id, b"sealed").unwrap();
    a.api().put_blob(&v, &id, b"sealed").unwrap();
    assert_eq!(why(a.api().put_blob(&v, &id, b"other")), (409, "exists".into()));
    assert_eq!(a.api().blob(&v, &id).unwrap(), b"sealed");
    assert_eq!(why(b.api().blob(&v, &id)).0, 404);
    a.invite(&v, &b.account, Role::Viewer);
    assert_eq!(b.api().blob(&v, &id).unwrap(), b"sealed");
    assert_eq!(why(b.api().put_blob(&v, &[5; 16], b"x")), (403, "read_only".into()));
    assert_eq!(why(b.api().delete_blob(&v, &id)), (403, "not_your_blob".into()));

    // An app may read the notes, which name the file and hold its key, but it does not get the file.
    let app = keys::unlocker(&Secret::new([7; 32]));
    let grant = Grant {
        sign_pk: app.sign.public(),
        kem_pk: app.kem.public(),
        collections: ["notes".to_owned()].into(),
        write: true,
        history: true,
    };
    let vault = a.see(&v);
    let e = grant_app(&vault, &a.epochs(&vault), grant, &a.keys().sign, &mut a.rng).unwrap();
    a.append(&v, &vault, e).unwrap();
    let clock = l.clock.clone();
    let count = std::sync::atomic::AtomicU64::new(0);
    let stamp = move || {
        let mut nonce = [3; 16];
        nonce[..8].copy_from_slice(&count.fetch_add(1, std::sync::atomic::Ordering::Relaxed).to_be_bytes());
        Ok((clock.load(std::sync::atomic::Ordering::Relaxed), nonce))
    };
    let app_id = hl_crypto::hash::app_id(&app.sign.public(), &app.kem.public());
    let app = hl_sync::Api::new(l, app_id, app.sign, &stamp);
    app.entries(&v, 0).unwrap();
    let no = (403, "not_for_apps".to_owned());
    assert_eq!(why(app.blob(&v, &id)), no);
    assert_eq!(why(app.put_blob(&v, &[6; 16], b"x")), no);
    assert_eq!(why(app.delete_blob(&v, &id)), no);
    assert_eq!(b.api().blob(&v, &id).unwrap(), b"sealed");

    // An object without a row goes with the next sweep, once it is old enough.
    let orphan = object_store::path::Path::from(format!("{}/{}/{}", hex::encode(v), "0".repeat(32), "0".repeat(32)));
    l.runtime.block_on(l.blobs.put(&orphan, b"x".as_slice().into())).unwrap();
    let swept = l.runtime.block_on(l.server.sweep()).ok();
    assert_eq!(swept, Some(1), "the clock of the test is ahead of the object");
    assert!(l.runtime.block_on(l.blobs.head(&orphan)).is_err());
    let object = |l: &Local<S>| {
        use object_store::ObjectStore;
        let folder = object_store::path::Path::from(format!("{}/{}", hex::encode(v), hex::encode(id)));
        l.runtime.block_on(l.blobs.list_with_delimiter(Some(&folder))).unwrap().objects.len()
    };
    assert_eq!(object(l), 1);
    assert_eq!(a.api().blob(&v, &id).unwrap(), b"sealed");

    a.api().delete_blob(&v, &id).unwrap();
    a.api().delete_blob(&v, &id).unwrap();
    assert_eq!(why(a.api().blob(&v, &id)).0, 404);
}

fn pairings<S: Storage>(l: &Local<S>) {
    let mut a = Raw::joined(l, &l.clock);
    let id = a.id();
    assert_eq!(why(pairing::start(l, &id, &[0; 10])).0, 400);
    pairing::start(l, &id, &[1; 1216]).unwrap();
    assert_eq!(why(pairing::start(l, &id, &[2; 1216])), (409, "exists".into()));
    assert_eq!(pairing::get(l, &id).unwrap(), (vec![1; 1216], None));
    a.api().reply_pairing(&id, b"sealed").unwrap();
    assert_eq!(why(a.api().reply_pairing(&id, b"second")), (409, "used".into()));
    assert_eq!(pairing::get(l, &id).unwrap().1, Some(b"sealed".to_vec()));
    l.pass(300);
    assert_eq!(why(pairing::get(l, &id)).0, 404);
}

fn timers<S: Storage>(l: &Local<S>) {
    let (mut a, b) = (Raw::joined(l, &l.clock), Raw::joined(l, &l.clock));
    let (v, _) = a.vault();
    let call = |r: &Raw, method, path: String, body: cbor::Value| {
        let r = r.api().sign(method, path, cbor::encode(&body)).unwrap();
        l.send(&r).unwrap().status
    };
    let push = cbor::map([("platform", cbor::text("apns")), ("token", cbor::text(hex::encode(v)))]);
    assert_eq!(call(&a, "PUT", "/v1/devices/push".into(), push), 200);
    let now = l.clock.load(std::sync::atomic::Ordering::Relaxed);
    let timer = |id: Id, fire, who: [u8; 32]| {
        cbor::map([
            ("id", cbor::bytes(id)),
            ("fire", cbor::uint(fire)),
            ("cancel_hash", cbor::bytes(sha256(&[7; 32]))),
            ("accounts", cbor::array([cbor::bytes(who)])),
        ])
    };
    let set = |r: &Raw, list: Vec<cbor::Value>| {
        call(r, "POST", "/v1/timers".into(), cbor::map([("vault", cbor::bytes(v)), ("timers", cbor::array(list))]))
    };
    let (one, two) = (a.id(), a.id());
    let me = a.account.id;
    assert_eq!(set(&a, vec![timer([4; 16], now + 60, me)]), 200, "replaced by the next request");
    let both = || vec![timer(one, now + 60, me), timer(two, now + 60, me)];
    assert_eq!((set(&a, both()), set(&a, both())), (200, 200));
    // A refused request leaves everything as it was.
    assert_eq!(set(&a, vec![timer([3; 16], now + 40 * 86400, me)]), 400, "too far");
    assert_eq!(set(&a, vec![timer([3; 16], now + 60, b.account.id)]), 400, "not a member");
    assert_eq!(set(&b, vec![timer([3; 16], now + 60, me)]), 404);
    let stale = [("vault", cbor::bytes(v)), ("cursor", cbor::uint(99)), ("timers", cbor::array([]))];
    assert_eq!(call(&a, "POST", "/v1/timers".into(), cbor::map(stale)), 409);
    let cancel = |token: [u8; 32]| cbor::map([("cancel", cbor::bytes(token))]);
    let path = format!("/v1/timers/{}", hex::encode(two));
    assert_eq!(call(&a, "DELETE", path.clone(), cancel([8; 32])), 403);
    assert_eq!(call(&a, "DELETE", path, cancel([7; 32])), 200);
    l.runtime.block_on(l.server.tick());
    let sent = || {
        let list = l.push.0.lock().unwrap();
        list.iter().filter(|(t, _)| *t == hex::encode(v)).map(|(_, p)| *p).collect::<Vec<_>>()
    };
    assert!(sent().is_empty());
    l.pass(61);
    l.runtime.block_on(l.server.tick());
    l.runtime.block_on(l.server.tick());
    assert_eq!(sent(), [Push::Timer(one)], "once, and not the cancelled one");
}

fn deleting<S: Storage>(l: &Local<S>) {
    let (mut a, b) = (Raw::joined(l, &l.clock), Raw::joined(l, &l.clock));
    let (v, log) = a.vault();
    let (_, e) = a.seal(&v, log, &[], "NoteAdded", json!({"text": "x"}));
    a.send(&v, &[e]).unwrap();
    let blob = a.id();
    a.api().put_blob(&v, &blob, b"sealed").unwrap();
    a.invite(&v, &b.account, Role::Editor);
    assert_eq!(why(b.api().delete_vault(&v)), (403, "owner_only".into()));
    assert_eq!(why(a.api().delete_account()), (409, "leave_first".into()));
    a.api().delete_vault(&v).unwrap();
    assert_eq!(why(b.api().vault_log(&v, 0)).0, 404);
    use object_store::ObjectStore;
    let folder = object_store::path::Path::from(hex::encode(v));
    assert!(l.runtime.block_on(l.blobs.list_with_delimiter(Some(&folder))).unwrap().common_prefixes.is_empty());
    a.vault();
    a.api().delete_account().unwrap();
    assert_eq!(why(a.api().vaults()).0, 401);
    assert_eq!(why(b.api().account_log(&a.account.id, 0)).0, 404, "no vault needs its log any more");
}

fn rate_limits<S: Storage>(l: &Local<S>) {
    *l.ip.lock().unwrap() = Some("2001:db8::1".parse().unwrap());
    let a = Raw::joined(l, &l.clock);
    let codes: Vec<u16> = (0..15).map(|_| why(a.api().vaults()).0).collect();
    assert_eq!(codes.iter().filter(|c| **c == 429).count(), 5);
    let many = (0..15).map(|i| why(pairing::start(l, &[i; 16], &[1; 1216])).0);
    assert!(many.filter(|c| *c == 429).count() >= 5);
    // The same household, and another one.
    *l.ip.lock().unwrap() = Some("2001:db8::2".parse().unwrap());
    assert_eq!(why(pairing::start(l, &[77; 16], &[1; 1216])).0, 429);
    *l.ip.lock().unwrap() = Some("2001:db8:1::2".parse().unwrap());
    assert_eq!(why(pairing::start(l, &[77; 16], &[1; 1216])).0, 200);
    l.pass(60);
    assert_eq!(why(a.api().vaults()).0, 200);
}
