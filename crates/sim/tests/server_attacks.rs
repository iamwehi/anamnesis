//! Attacks on the server that an independent review found.
mod kit;
use hl_account::{build::*, *};
use hl_crypto::{Hash, sha256};
use hl_schema::{Id, cbor};
use hl_server::{
    Config, Server,
    memory::Memory,
    push::LocalSink,
    storage::{PasskeyRow, PushRow, Storage, Tx},
};
use hl_sync::{Transport, pairing};
use kit::*;
use serde_json::json;
use std::{
    collections::BTreeMap,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

fn mem() -> (Memory, Local<Memory>) {
    let m = Memory::default();
    (m.clone(), Local::new(runtime(), m, 100_000))
}
fn again(m: &Memory, old: &Local<Memory>) -> Local<Memory> {
    let l = Local::new(runtime(), m.clone(), 100_000);
    l.clock.store(old.clock.load(Relaxed), Relaxed);
    l
}
fn call(t: &dyn Transport, r: &Raw, method: &'static str, path: &str, body: cbor::Value) -> (u16, String) {
    let q = r.api().sign(method, path.into(), cbor::encode(&body)).unwrap();
    let a = t.send(&q).unwrap();
    (a.status, String::from_utf8_lossy(&a.body).into_owned())
}
fn remove(a: &mut Raw, v: &Vault, accounts: &BTreeMap<Hash, Account>, who: Hash) -> hl_crypto::admin::SignedAdmin {
    let how = Rotation { remove: [who].into(), retire: Default::default(), last: &|_| -1, accounts, me: a.account.id };
    let key = a.epochs(v).current().unwrap().clone();
    let k = a.keys();
    rotate_vault(v, &key, how, &k.sign, &mut a.rng).unwrap().0
}

#[test]
fn stranger_deletes_push_and_passkey() {
    let (m, l) = mem();
    let victim = Raw::joined(&l, &l.clock);
    let body = cbor::map([("platform", cbor::text("apns")), ("token", cbor::text("victim-token"))]);
    assert_eq!(call(&l, &victim, "PUT", "/v1/devices/push", body).0, 200);
    l.runtime.block_on(async {
        let mut tx = m.begin().await.ok().unwrap();
        tx.add_passkey(&PasskeyRow {
            credential_id: b"cred".to_vec(),
            account: victim.account.id,
            user_id: vec![1],
            data: "x".into(),
        })
        .await
        .ok();
        tx.commit().await.ok();
    });
    let mut evil = Raw::joined(&l, &l.clock);
    let key = open_account(&evil.account, &evil.keys()).unwrap().current().unwrap().clone();
    // public data from the victim's account log
    let u = evil.api().account_log(&victim.account.id, 0).unwrap();
    let u = Account::replay(&u).unwrap().unlockers[0].clone();
    let new = NewUnlocker {
        kind: UnlockerKind::Passkey,
        kem_pk: u.kem_pk,
        sign_pk: u.sign_pk,
        credential_id: Some(b"cred".to_vec()),
    };
    let s = evil.keys().sign;
    let e = add_unlocker(&evil.account, &key, new, &s, &mut evil.rng).unwrap();
    evil.api().append_account(1, std::slice::from_ref(&e)).unwrap();
    evil.account.apply(&e).unwrap();
    let r = rotate_account(&evil.account, &key, &[u.sign_pk].into(), &s, &mut evil.rng).unwrap().0;
    evil.api().append_account(2, &[r]).unwrap();
    let (push, pass): (Vec<PushRow>, _) = l.runtime.block_on(async {
        let mut tx = m.begin().await.ok().unwrap();
        (tx.push_of(&[victim.account.id]).await.ok().unwrap(), tx.passkeys_of(&victim.account.id).await.ok().unwrap())
    });
    assert!(push.len() == 1 && pass.len() == 1, "a stranger removed them");
}

#[test]
fn vault_bricked_by_batch_add_remove() {
    let (m, l) = mem();
    let mut a = Raw::joined(&l, &l.clock);
    let (v, _) = a.vault();
    let ghost = Raw::joined(&l, &l.clock);
    let mut vault = a.see(&v);
    let accounts: BTreeMap<Hash, Account> =
        [(a.account.id, a.account.clone()), (ghost.account.id, ghost.account.clone())].into();
    let key = a.epochs(&vault).current().unwrap().clone();
    let k = a.keys();
    let add = add_member(&vault, &key, &ghost.account, Role::Viewer, &k.sign, &mut a.rng).unwrap();
    vault.apply(&add, &accounts).unwrap();
    let rm = remove(&mut a, &vault, &accounts, ghost.account.id);
    a.api().append_vault(&v, 1, 0, &[add, rm]).unwrap();
    ghost.api().delete_account().unwrap();
    let l2 = again(&m, &l);
    let r = a.api().sign("GET", format!("/v1/vaults/{}/entries?after=0", hex::encode(v)), vec![]).unwrap();
    let s = l2.send(&r).unwrap().status;
    assert_eq!(s, 200);
}

#[test]
fn blob_mismatch() {
    use object_store::{
        memory::InMemory,
        throttle::{ThrottleConfig, ThrottledStore},
    };
    let (_, mut l) = mem();
    let store = ThrottledStore::new(
        InMemory::new(),
        ThrottleConfig { wait_put_per_call: Duration::from_millis(30), ..Default::default() },
    );
    let clock = l.clock.clone();
    let cfg = Config {
        clock: Box::new(move || clock.load(Relaxed)),
        requests_per_minute: 1000000,
        anonymous_per_minute: 1000000,
        ..Config::default()
    };
    l.server = Server::new(Memory::default(), Arc::new(store), Arc::new(LocalSink::default()), cfg);
    let l = &l;
    let mut a = Raw::joined(l, &l.clock);
    let (v, _) = a.vault();
    let mut bad = 0;
    for i in 0..40u8 {
        let id: Id = [i; 16];
        let (x, y) = (vec![1u8; 100], vec![2u8; 100]);
        let one =
            a.api().sign("PUT", format!("/v1/vaults/{}/blobs/{}", hex::encode(v), hex::encode(id)), x.clone()).unwrap();
        let two =
            a.api().sign("PUT", format!("/v1/vaults/{}/blobs/{}", hex::encode(v), hex::encode(id)), y.clone()).unwrap();
        let (s1, s2) = std::thread::scope(|s| {
            let p = s.spawn(|| l.send(&one).unwrap().status);
            let q = s.spawn(|| l.send(&two).unwrap().status);
            (p.join().unwrap(), q.join().unwrap())
        });
        let got = a.api().blob(&v, &id).unwrap();
        let accepted = if s1 == 200 { &x } else { &y };
        assert!(s1 != s2);
        if &got != accepted {
            bad += 1;
        }
    }
    assert_eq!(bad, 0);
}

#[test]
fn uninvited_vaults_block_victim() {
    let (_, l) = mem();
    let mut evil = Raw::joined(&l, &l.clock);
    let mut victim = Raw::joined(&l, &l.clock);
    for _ in 0..20 {
        let (v, _) = evil.vault();
        evil.invite(&v, &victim.account, Role::Viewer);
    }
    let (id, log, k) = (victim.id(), victim.id(), victim.keys());
    let (g, _) = create_vault(id, log, &victim.account, &k.sign, &mut victim.rng).unwrap();
    let r = why(victim.api().create_vault(&[g]));
    assert_eq!(r.0, 200);
}

/// Neither a second registration nor a cached state brings it back.
#[test]
fn a_deleted_account_stays_deleted() {
    let (_, l) = mem();
    let a = Raw::joined(&l, &l.clock);
    a.api().vaults().unwrap();
    a.api().delete_account().unwrap();
    assert_eq!(why(a.api().create_account(&a.log)), (409, "deleted".into()));
    assert_eq!(why(a.api().vaults()).0, 401);
}

#[test]
fn ipv4_mapped_share_one_bucket() {
    let l = Local::new(runtime(), Memory::default(), 10);
    let mut codes = vec![];
    for i in 0..15u8 {
        *l.ip.lock().unwrap() = Some(format!("::ffff:203.0.{i}.1").parse().unwrap());
        codes.push(why(pairing::start(&l, &[i; 16], &[1; 1216])).0);
    }
    assert!(!codes.contains(&429));
}

#[test]
fn replay_after_restart() {
    let (m, l) = mem();
    let a = Raw::joined(&l, &l.clock);
    let ahead = Arc::new(std::sync::atomic::AtomicU64::new(START + 200));
    let _ = &ahead;
    l.clock.fetch_add(200, Relaxed); // the client's clock is 200 s ahead
    let r = a.api().sign("GET", "/v1/vaults".into(), vec![]).unwrap();
    l.clock.fetch_sub(200, Relaxed);
    let first = l.send(&r).unwrap().status;
    let second = l.send(&r).unwrap().status;
    let l2 = Local::new(runtime(), m.clone(), 1000);
    l2.clock.store(START + 60, Relaxed);
    let now = l2.clock.clone();
    let mut l2 = l2;
    l2.server = Server::new(
        m,
        Arc::new(object_store::memory::InMemory::new()),
        Arc::new(LocalSink::default()),
        Config {
            clock: Box::new(move || now.load(Relaxed)),
            requests_per_minute: 100,
            anonymous_per_minute: 100,
            ..Config::default()
        },
    );
    let third = l2.send(&r).unwrap().status;
    assert_eq!((first, second, third), (200, 401, 401));
}

#[test]
fn strangers_are_not_limited() {
    let l = Local::new(runtime(), Memory::default(), 10);
    *l.ip.lock().unwrap() = Some("203.0.113.1".parse().unwrap());
    let x = Raw::new(&l, &l.clock);
    let codes: Vec<u16> = (0..2000).map(|_| why(x.api().vaults()).0).collect();
    assert!(codes.contains(&429));
}

#[test]
fn fake_signature_gets_27mb() {
    let rt = runtime();
    let server = Server::new(
        Memory::default(),
        Arc::new(object_store::memory::InMemory::new()),
        Arc::new(LocalSink::default()),
        Config::default(),
    );
    let li = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let address = li.local_addr().unwrap();
    rt.spawn(hl_server::http::serve(hl_server::http::Http::new(Arc::new(server), 0), li, std::future::pending()));
    // Announces a file and never sends it. A client that does send it may see the connection close before the answer.
    let mut stream = std::net::TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
    let (id, key, long) = ("0".repeat(32), "0".repeat(64), "0".repeat(128));
    let head = format!(
        "PUT /v1/vaults/{id}/blobs/{id} HTTP/1.1\r\nhost: {address}\r\ncontent-length: {}\r\nhl-account: {key}\r\n\
         hl-key: {key}\r\nhl-time: 0\r\nhl-nonce: {id}\r\nhl-signature: {long}\r\nhl-body: {key}\r\n\r\n",
        26 << 20
    );
    std::io::Write::write_all(&mut stream, head.as_bytes()).unwrap();
    let mut answer = [0; 12];
    std::io::Read::read_exact(&mut stream, &mut answer).unwrap();
    assert_eq!(&answer, b"HTTP/1.1 401", "before the body was read");
}

#[test]
fn viewer_floods_vault_log() {
    let (m, l) = mem();
    let mut a = Raw::joined(&l, &l.clock);
    let (v, _) = a.vault();
    let mut b = Raw::joined(&l, &l.clock);
    a.invite(&v, &b.account, Role::Viewer);
    let accounts: BTreeMap<Hash, Account> =
        [(a.account.id, a.account.clone()), (b.account.id, b.account.clone())].into();
    let mut vault = b.see(&v);
    let k = b.keys();
    let mut answers = vec![];
    for _ in 0..11 {
        let (mut batch, seq) = (vec![], vault.head().seq + 1);
        for _ in 0..4 {
            let id = b.id();
            batch.push(add_log(&vault, id, b.owner(), &k.sign));
            vault = vault.extend(&batch[batch.len() - 1..], &accounts).unwrap();
        }
        answers.push(why(b.api().append_vault(&v, seq, 0, &batch)).0);
    }
    assert_eq!((answers.iter().filter(|c| **c == 200).count(), answers[10]), (10, 403));
    let fresh = again(&m, &l);
    let r = a.api().sign("GET", format!("/v1/vaults/{}/entries?after=0", hex::encode(v)), vec![]).unwrap();
    let start = Instant::now();
    assert_eq!(fresh.send(&r).unwrap().status, 200);
    assert!(start.elapsed() < Duration::from_secs(5), "{:?}", start.elapsed());
}

#[test]
fn viewer_fills_timers() {
    let (_, l) = mem();
    let mut a = Raw::joined(&l, &l.clock);
    let (v, _) = a.vault();
    let mut b = Raw::joined(&l, &l.clock);
    a.invite(&v, &b.account, Role::Viewer);
    let who = a.account.id;
    let timers = |r: &mut Raw, n: usize| {
        let one = |id: Id| {
            cbor::map([
                ("id", cbor::bytes(id)),
                ("fire", cbor::uint(START + 86400 * 30)),
                ("cancel_hash", cbor::bytes(sha256(b"?"))),
                ("accounts", cbor::array([cbor::bytes(who)])),
            ])
        };
        let list: Vec<_> = (0..n).map(|_| one(r.id())).collect();
        cbor::map([("vault", cbor::bytes(v)), ("timers", cbor::array(list))])
    };
    let list = timers(&mut b, 1001);
    assert_eq!(call(&l, &b, "POST", "/v1/timers", list).0, 403);
    for _ in 0..3 {
        let list = timers(&mut b, 1000);
        assert_eq!(call(&l, &b, "POST", "/v1/timers", list).0, 200);
    }
    let list = timers(&mut a, 1);
    let r = call(&l, &a, "POST", "/v1/timers", list);
    assert_eq!(r.0, 200);
}

#[test]
fn removed_member_brings_deleted_vault_back() {
    let (_, l) = mem();
    let mut a = Raw::joined(&l, &l.clock);
    let (v, _) = a.vault();
    let b = Raw::joined(&l, &l.clock);
    a.invite(&v, &b.account, Role::Editor);
    let old = b.api().vault_log(&v, 0).unwrap();
    let accounts: BTreeMap<Hash, Account> =
        [(a.account.id, a.account.clone()), (b.account.id, b.account.clone())].into();
    let vault = a.see(&v);
    let e = remove(&mut a, &vault, &accounts, b.account.id);
    a.append(&v, &vault, e).unwrap();
    a.api().delete_vault(&v).unwrap();
    let r = why(b.api().create_vault(&old));
    assert_ne!(r.0, 200);
}

/// What only real, parallel transactions can get wrong.
#[test]
fn in_postgres() {
    let cluster = runtime().block_on(database::Cluster::start());
    let new = || {
        let r = runtime();
        let s = r.block_on(cluster.connect());
        Local::new(r, s, 10_000_000)
    };
    let l = &new();
    // A page never holds more than its own cursor says.
    let mut a = Raw::joined(l, &l.clock);
    let (v, log) = a.vault();
    let mut list = vec![];
    for i in 0..300 {
        let e = a.seal(&v, log, &list, "NoteAdded", json!({"text": format!("{i}")})).1;
        list.push(e);
    }
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        s.spawn(|| {
            for e in &list {
                a.api().add_entries(&v, 0, std::slice::from_ref(e)).unwrap();
            }
            stop.store(true, Relaxed);
        });
        while !stop.load(Relaxed) {
            let p = a.api().entries(&v, 0).unwrap();
            assert!(p.entries.last().is_none_or(|(c, _)| *c <= p.cursor), "a page from two moments");
        }
    });
    for token in ["x".repeat(3000), "a\0b".into(), "ä".into()] {
        let body = cbor::map([("platform", cbor::text("fcm")), ("token", cbor::text(token))]);
        assert_eq!(call(l, &a, "PUT", "/v1/devices/push", body).0, 400);
    }
    // Someone deletes their account while they are being added to a record.
    let mut o = Raw::joined(l, &l.clock);
    let (v, _) = o.vault();
    let x = Raw::joined(l, &l.clock);
    let seen = o.see(&v);
    let (key, k) = (o.epochs(&seen).current().unwrap().clone(), o.keys());
    let add = add_member(&seen, &key, &x.account, Role::Viewer, &k.sign, &mut o.rng).unwrap();
    // Holds back the insert into vault_members, between the check and the commit.
    let (client, conn) = l.runtime.block_on(tokio_postgres::connect(&cluster.url(), tokio_postgres::NoTls)).unwrap();
    l.runtime.spawn(conn);
    l.runtime.block_on(client.batch_execute("begin; lock table vault_members in share mode")).unwrap();
    std::thread::scope(|s| {
        let adds = s.spawn(|| why(o.api().append_vault(&v, 1, 0, &[add])));
        std::thread::sleep(Duration::from_millis(500));
        let deletes = s.spawn(|| why(x.api().delete_account()));
        std::thread::sleep(Duration::from_millis(500));
        l.runtime.block_on(client.batch_execute("commit")).unwrap();
        assert_eq!((adds.join().unwrap().0, deletes.join().unwrap().0), (200, 200));
    });
    let l2 = &new();
    for path in [format!("/v1/vaults/{}/entries?after=0", hex::encode(v)), "/v1/vaults".into()] {
        let r = o.api().sign("GET", path, vec![]).unwrap();
        assert_eq!(l2.send(&r).unwrap().status, 200, "after a restart");
    }
}

#[test]
fn stranger_stops_all_sync_of_a_victim() {
    let (_, l) = mem();
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    let env = hl_core::Env { clock: Box::new(now), random: Box::new(hl_sim::Rng::new(5)), zone: "UTC".into() };
    let mut core = hl_core::Core::in_memory(env).unwrap();
    core.add_person("Mum", "cli").unwrap();
    let core = std::sync::Mutex::new(core);
    hl_core::connect(&core, &l, "memory", None).unwrap();
    hl_core::sync(&core, &l).unwrap();
    let victim = core.lock().unwrap().account_id();

    let mut evil = Raw::joined(&l, &l.clock);
    let ghost = Raw::joined(&l, &l.clock);
    let victim = Account::replay(&evil.api().account_log(&victim, 0).unwrap()).unwrap();
    let (v, _) = evil.vault();
    evil.invite(&v, &victim, Role::Viewer);
    let mut vault = evil.see(&v);
    let accounts: BTreeMap<Hash, Account> = [&evil.account, &ghost.account, &victim].map(|a| (a.id, a.clone())).into();
    let (key, k) = (evil.epochs(&vault).current().unwrap().clone(), evil.keys());
    let add = add_member(&vault, &key, &ghost.account, Role::Viewer, &k.sign, &mut evil.rng).unwrap();
    vault.apply(&add, &accounts).unwrap();
    let rm = remove(&mut evil, &vault, &accounts, ghost.account.id);
    evil.api().append_vault(&v, 2, 0, &[add, rm]).unwrap();
    ghost.api().delete_account().unwrap();
    let r = hl_core::sync(&core, &l);
    assert!(r.is_ok());
}
