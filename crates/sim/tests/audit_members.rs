//! What a hostile member can do to the others, found in an audit. Real clients, real server; every test states what
//! must hold.
mod kit;
use hl_account::{build::*, *};
use hl_core::{Core, Draft, Env, Id, parse_id, sync};
use hl_crypto::{
    Secret,
    admin::SignedAdmin,
    keys,
    seal::{self, Purpose},
};
use hl_schema::{Value, cbor};
use hl_server::memory::Memory;
use kit::*;
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

type Shared = Mutex<Core>;
static SEED: AtomicU64 = AtomicU64::new(7000);
fn table() -> Local<Memory> {
    Local::new(runtime(), Memory::default(), 100_000)
}
fn env(l: &Local<Memory>) -> Env {
    let clock = l.clock.clone();
    let now = move || jiff::Timestamp::from_second(clock.load(Relaxed) as i64).unwrap();
    Env {
        clock: Box::new(now),
        random: Box::new(hl_sim::Rng::new(SEED.fetch_add(1, Relaxed) << 20)),
        zone: "UTC".into(),
    }
}
fn honest(l: &Local<Memory>) -> Shared {
    let core = Mutex::new(Core::in_memory(env(l)).unwrap());
    hl_core::connect(&core, l, "memory", None).unwrap();
    sync(&core, l).unwrap();
    core
}
fn person(core: &Shared, n: &str) -> Id {
    parse_id(&core.lock().unwrap().add_person(n, "cli").unwrap().id).unwrap()
}
fn note(core: &Shared, p: &Id, text: &str) -> hl_core::Result<()> {
    core.lock().unwrap().add(p, Draft::from_json("NoteAdded", &json!({"text": text}), "cli")?).map(drop)
}
fn notes(core: &Shared, p: &Id) -> Vec<String> {
    let l = core.lock().unwrap().export_events(p).unwrap();
    let mut v: Vec<String> =
        l.iter().filter(|e| e["type"] == "NoteAdded").map(|e| e["data"]["text"].as_str().unwrap().into()).collect();
    v.sort();
    v
}
fn claim(eve: &mut Raw, key: [u8; 32]) {
    let k = eve.keys();
    let ak = open_account(&eve.account, &k).unwrap().current().unwrap().clone();
    let new = NewUnlocker { kind: UnlockerKind::Device, kem_pk: k.kem.public(), sign_pk: key, credential_id: None };
    let e = add_unlocker(&eve.account, &ak, new, &k.sign, &mut eve.rng).unwrap();
    eve.api().append_account(eve.account.head.seq + 1, std::slice::from_ref(&e)).unwrap();
    eve.account.apply(&e).unwrap();
    eve.log.push(e);
}
fn grant(who: &mut Raw, p: &Id, write: bool) {
    let app = keys::unlocker(&Secret::new([77; 32]));
    let v = who.see(p);
    let g = Grant {
        sign_pk: app.sign.public(),
        kem_pk: app.kem.public(),
        collections: BTreeSet::from(["care".to_owned()]),
        write,
        history: true,
    };
    let e = grant_app(&v, &who.epochs(&v), g, &who.keys().sign, &mut who.rng).unwrap();
    who.append(p, &v, e).unwrap();
}

/// Control = false: Eve claims the key. Control = true: the same story without the claim.
fn editor_story(claims: bool) -> (Vec<(String, String)>, Option<String>, bool) {
    let l = table();
    let ann = honest(&l);
    let p = person(&ann, "Mum");
    let other = person(&ann, "Dad");
    note(&ann, &p, "important").unwrap();
    note(&ann, &other, "about Dad, never shared").unwrap();
    sync(&ann, &l).unwrap();
    ann.lock().unwrap().export_recovery(std::path::Path::new("/dev/null/x")).err();
    let recovery = hl_core::new_recovery(&ann).unwrap();
    hl_core::add_recovery(&ann, Some(&l), &recovery).unwrap();

    let (mut bob, mut eve) = (Raw::joined(&l, &l.clock), Raw::joined(&l, &l.clock));
    hl_core::share(&ann, &l, &p, &bob.account.id, Role::Editor).unwrap();
    hl_core::share(&ann, &l, &p, &eve.account.id, Role::Editor).unwrap();
    bob.open_log(&p);
    eve.open_log(&p);
    grant(&mut bob, &p, false);
    sync(&ann, &l).unwrap();
    hl_core::remove_member(&ann, &l, &p, &bob.account.id).unwrap();
    let r = sync(&ann, &l).unwrap();
    assert!(r.failed.is_empty() && r.problems.is_empty());

    if claims {
        claim(&mut eve, bob.keys().sign.public());
    }
    // An ordinary change by Ann, which fetches the newest account logs of the members.
    let cat = Raw::joined(&l, &l.clock);
    hl_core::share(&ann, &l, &p, &cat.account.id, Role::Viewer).unwrap();
    let failed = sync(&ann, &l).unwrap().failed;
    ann.lock().unwrap().refresh().ok();

    // A backup is written without a word, and the whole of it is refused, Dad's record too.
    let backup = ann.lock().unwrap().backup().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let restored =
        Core::restore(&dir.path().join("d"), &hl_core::KeyFile(dir.path().join("k")), env(&l), &backup, &recovery);
    let err = restored.as_ref().err().map(|e| e.to_string());
    let dad = restored.is_ok_and(|r| r.core.state(&other).is_ok());
    (failed, err, dad)
}
#[test]
fn control_without_the_claim() {
    let (failed, err, dad) = editor_story(false);
    assert!(failed.is_empty() && err.is_none() && dad);
}
#[test]
fn an_editor_cannot_make_the_record_unreadable() {
    let (_, err, dad) = editor_story(true);
    assert!(err.is_none() && dad, "the backup cannot be restored: {err:?}");
}

/// A viewer is enough if the owner who changed the key joined after her.
#[test]
fn a_viewer_cannot_make_the_vault_log_invalid() {
    let l = table();
    let (mut ann, mut eve, mut cat, mut bob) =
        (Raw::joined(&l, &l.clock), Raw::joined(&l, &l.clock), Raw::joined(&l, &l.clock), Raw::joined(&l, &l.clock));
    let (p, _) = ann.vault();
    let (e, c, b) = (eve.account.clone(), cat.account.clone(), bob.account.clone());
    ann.invite(&p, &e, Role::Viewer);
    ann.invite(&p, &c, Role::Editor);
    ann.invite(&p, &b, Role::Owner);
    cat.open_log(&p);
    bob.open_log(&p);
    grant(&mut cat, &p, false);
    let v = cat.see(&p);
    cat.append(&p, &v, leave(&v, cat.account.id, &|_| -1, &cat.keys().sign)).unwrap();
    let v = bob.see(&p);
    let accounts: BTreeMap<_, _> = [&ann, &eve, &cat, &bob].map(|x| (x.account.id, x.account.clone())).into();
    let how =
        Rotation { remove: BTreeSet::new(), retire: BTreeSet::new(), last: &|_| -1, accounts: &accounts, me: b.id };
    let key = bob.epochs(&v).current().unwrap().clone();
    let r = rotate_vault(&v, &key, how, &bob.keys().sign, &mut bob.rng).unwrap().0;
    bob.append(&p, &v, r).unwrap();
    grant(&mut bob, &p, false);
    let log = ann.api().vault_log(&p, 0).unwrap();
    assert!(Vault::replay(&log, &accounts).is_ok());
    claim(&mut eve, bob.keys().sign.public());
    let mut after = accounts;
    after.insert(eve.account.id, eve.account.clone());
    assert_eq!(Vault::replay(&log, &after).err(), None);
}

/// Every entry names all logs that have something in them, and must fit into 8191 bytes.
#[test]
fn a_viewer_cannot_stop_everybody_from_writing() {
    let l = table();
    let ann = honest(&l);
    let p = person(&ann, "Mum");
    sync(&ann, &l).unwrap();
    let mut eve = Raw::joined(&l, &l.clock);
    hl_core::share(&ann, &l, &p, &eve.account.id, Role::Viewer).unwrap();
    let mut n = 0;
    let refused = loop {
        let v = eve.see(&p);
        let (log, k) = (eve.id(), eve.keys());
        let e = add_log(&v, log, eve.owner(), &k.sign);
        match why(eve.append(&p, &v, e)) {
            (200, _) => n += 1,
            refused => break refused,
        }
    };
    assert_eq!((n, refused), (hl_server::MAX_LOGS, (403, "too_many_logs".into())));
    note(&ann, &p, "still possible").unwrap();
    sync(&ann, &l).unwrap();
    // Even if all places are taken, there is room for a note.
    const { assert!(hl_server::MAX_ALL_LOGS * 22 < 8191 - 3000) };
}

// ---- Two keys for one ciphertext. Just enough ChaCha20 and Poly1305 to solve for it.

fn rounds(s: [u32; 16]) -> [u32; 16] {
    let mut x = s;
    let mut q = |a: usize, b: usize, c: usize, d: usize| {
        for (r1, r2) in [(16, 12), (8, 7)] {
            x[a] = x[a].wrapping_add(x[b]);
            x[d] = (x[d] ^ x[a]).rotate_left(r1);
            x[c] = x[c].wrapping_add(x[d]);
            x[b] = (x[b] ^ x[c]).rotate_left(r2);
        }
    };
    for _ in 0..10 {
        q(0, 4, 8, 12);
        q(1, 5, 9, 13);
        q(2, 6, 10, 14);
        q(3, 7, 11, 15);
        q(0, 5, 10, 15);
        q(1, 6, 11, 12);
        q(2, 7, 8, 13);
        q(3, 4, 9, 14);
    }
    x
}
fn state(key: &[u8; 32], tail: &[u8; 16]) -> [u32; 16] {
    let mut s = [0x61707865, 0x3320646e, 0x79622d32, 0x6b206574, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
    for (i, w) in key.chunks(4).chain(tail.chunks(4)).enumerate() {
        s[4 + i] = u32::from_le_bytes(w.try_into().unwrap());
    }
    s
}
/// The one-time key of Poly1305 and the first 32 bytes of the key stream.
fn streams(key: &[u8; 32], nonce: &[u8; 24]) -> ([u8; 32], [u8; 32]) {
    let x = rounds(state(key, nonce[..16].try_into().unwrap()));
    let mut sub = [0; 32];
    for (i, w) in x[..4].iter().chain(&x[12..]).enumerate() {
        sub[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    let block = |n: u32| {
        let mut tail = [0; 16];
        tail[..4].copy_from_slice(&n.to_le_bytes());
        tail[8..].copy_from_slice(&nonce[16..]);
        let s = state(&sub, &tail);
        let x = rounds(s);
        let mut out = [0; 32];
        for i in 0..8 {
            out[4 * i..4 * i + 4].copy_from_slice(&x[i].wrapping_add(s[i]).to_le_bytes());
        }
        out
    };
    (block(0), block(1))
}
/// Numbers modulo 2^130 - 5 as (high, low).
#[derive(Clone, Copy, PartialEq, Debug)]
struct N(u128, u128);
const P: N = N(3, u128::MAX - 4);
fn reduce(a: N) -> N {
    if a.0 > P.0 || a.0 == P.0 && a.1 >= P.1 {
        let (l, b) = a.1.overflowing_sub(P.1);
        N(a.0 - P.0 - u128::from(b), l)
    } else {
        a
    }
}
fn add(a: N, b: N) -> N {
    let (l, c) = a.1.overflowing_add(b.1);
    reduce(N(a.0 + b.0 + u128::from(c), l))
}
fn neg(a: N) -> N {
    if a == N(0, 0) {
        return a;
    }
    let (l, b) = P.1.overflowing_sub(a.1);
    N(P.0 - a.0 - u128::from(b), l)
}
fn mul(a: N, b: N) -> N {
    let mut out = N(0, 0);
    for i in (0..130).rev() {
        out = add(out, out);
        let bit = if i >= 128 { b.0 >> (i - 128) & 1 } else { b.1 >> i & 1 };
        if bit == 1 {
            out = add(out, a);
        }
    }
    out
}
fn inverse(a: N) -> N {
    // a^(p-2), p-2 = 2^130 - 7
    let e = N(3, u128::MAX - 6);
    let mut out = N(0, 1);
    for i in (0..130).rev() {
        out = mul(out, out);
        let bit = if i >= 128 { e.0 >> (i - 128) & 1 } else { e.1 >> i & 1 };
        if bit == 1 {
            out = mul(out, a);
        }
    }
    out
}
/// 72 bytes that open under both keys, and what each of them finds.
fn two_ways(k: [&[u8; 32]; 2], aad: &[u8], rng: &mut dyn hl_crypto::Random) -> (Vec<u8>, [Secret; 2]) {
    loop {
        let (mut nonce, mut tag) = ([0; 24], [0; 16]);
        rng.fill(&mut nonce).unwrap();
        rng.fill(&mut tag).unwrap();
        let t = u128::from_le_bytes(tag);
        let mut padded = aad.to_vec();
        padded.resize(aad.len().next_multiple_of(16), 0);
        let mut row = vec![];
        for key in k {
            let (one, _) = streams(key, &nonce);
            let r = N(0, u128::from_le_bytes(one[..16].try_into().unwrap()) & 0x0ffffffc0ffffffc0ffffffc0fffffff);
            let s = u128::from_le_bytes(one[16..].try_into().unwrap());
            let mut known = N(0, 0);
            for b in padded.chunks(16) {
                known = mul(add(known, N(1, u128::from_le_bytes(b.try_into().unwrap()))), r);
            }
            let (r2, r3) = (mul(r, r), mul(mul(r, r), r));
            let known = add(mul(known, r3), mul(N(1, aad.len() as u128 | 32u128 << 64), r));
            row.push((r3, r2, add(N(0, t.wrapping_sub(s)), neg(known))));
        }
        let ((a, b, e), (c, d, f)) = (row[0], row[1]);
        let det = inverse(add(mul(a, d), neg(mul(b, c))));
        let c1 = mul(add(mul(e, d), neg(mul(b, f))), det);
        let c2 = mul(add(mul(a, f), neg(mul(e, c))), det);
        if c1.0 != 1 || c2.0 != 1 {
            continue;
        }
        let ct = [c1.1.to_le_bytes(), c2.1.to_le_bytes()].concat();
        let plain = k.map(|key| {
            let ks = streams(key, &nonce).1;
            Secret::new(std::array::from_fn(|i| ks[i] ^ ct[i]))
        });
        return ([&nonce[..], &ct, &tag].concat(), plain);
    }
}

#[test]
fn a_viewer_cannot_split_the_record_in_two() {
    let l = table();
    let (ann, bob) = (honest(&l), honest(&l));
    let p = person(&ann, "Mum");
    note(&ann, &p, "0 before").unwrap();
    sync(&ann, &l).unwrap();
    let bob_id = bob.lock().unwrap().account_id();
    hl_core::share(&ann, &l, &p, &bob_id, Role::Owner).unwrap();
    sync(&bob, &l).unwrap();
    hl_core::accept(&bob, &l, &p).unwrap();
    let mut eve = Raw::joined(&l, &l.clock);
    hl_core::share(&ann, &l, &p, &eve.account.id, Role::Viewer).unwrap();
    for c in [&ann, &bob, &ann] {
        sync(c, &l).unwrap();
    }

    let v = eve.see(&p);
    let old = eve.epochs(&v).current().unwrap().clone();
    let (k1, k2) = (Secret::random(&mut eve.rng).unwrap(), Secret::random(&mut eve.rng).unwrap());
    let ck = |k: &Secret| keys::vault_chain_key(k, &p);
    let n = v.epoch + 3;
    let aad = cbor::encode(&cbor::array([cbor::bytes(p), cbor::uint(n.into())]));
    let (last, [p1, p2]) = two_ways([ck(&k1).expose(), ck(&k2).expose()], &aad, &mut eve.rng);
    assert!(keys::open_chain(&ck(&k1), &p, n, &last).unwrap().expose() == p1.expose());
    assert!(keys::open_chain(&ck(&k2), &p, n, &last).unwrap().expose() == p2.expose());
    let chains = [
        keys::chain(&ck(&p2), &p, n - 2, &old, &mut eve.rng).unwrap(),
        keys::chain(&ck(&p1), &p, n - 1, &old, &mut eve.rng).unwrap(),
        last,
    ];
    let (mut head, mut batch) = (v.head(), vec![]);
    for (i, chain) in chains.iter().enumerate() {
        let epoch = v.epoch + 1 + i as u32;
        let members = v
            .members
            .iter()
            .map(|m| {
                let key = if i < 2 {
                    Secret::new([0; 32])
                } else if m.account == bob_id {
                    k2.clone()
                } else {
                    k1.clone()
                };
                let sealed =
                    seal::seal(&m.kem_pk, &Purpose::VaultKey { vault: &p, epoch }, &key, &mut eve.rng).unwrap();
                Member { sealed_vault_key: sealed, ..m.clone() }.to_value()
            })
            .collect();
        let payload = cbor::map([
            ("epoch", cbor::uint(epoch.into())),
            ("chain", cbor::bytes(chain)),
            ("members", Value::Array(members)),
            ("apps", cbor::array([])),
            ("remove", cbor::array([])),
            ("closed", Value::Map(vec![])),
            ("commit", cbor::bytes(keys::vault_key_commit(&k1, &p))),
        ]);
        let e = SignedAdmin::sign(head.seq + 1, head.hash, "rotate", &payload, &eve.keys().sign);
        head = Head { seq: head.seq + 1, hash: e.hash() };
        batch.push(e);
    }
    let cursor = eve.api().entries(&p, 0).unwrap().cursor;
    eve.api().append_vault(&p, v.head().seq + 1, cursor, &batch).unwrap();

    for (c, who) in [(&ann, "Ann"), (&bob, "Bob")] {
        sync(c, &l).unwrap();
        note(c, &p, &format!("1 by {who}")).unwrap();
        sync(c, &l).unwrap();
    }
    for _ in 0..3 {
        for c in [&ann, &bob] {
            sync(c, &l).unwrap();
        }
    }
    hl_core::remove_member(&ann, &l, &p, &eve.account.id).unwrap();
    for _ in 0..2 {
        for (c, who) in [(&ann, "Ann"), (&bob, "Bob")] {
            note(c, &p, &format!("2 by {who}")).ok();
            sync(c, &l).unwrap();
        }
    }
    sync(&ann, &l).unwrap();
    assert_eq!(notes(&ann, &p), notes(&bob, &p));
    assert_eq!(notes(&ann, &p).len(), 7);
}

/// After a restart: the client on disk, and the server without its cache.
#[test]
fn after_a_restart_client_and_server_can_read_the_vault_log() {
    let storage = Memory::default();
    let l = Local::new(runtime(), storage.clone(), 100_000);
    // The same storage and an empty cache.
    let l2 = Local::new(runtime(), storage, 100_000);
    let dir = tempfile::tempdir().unwrap();
    let (d, k) = (dir.path().join("d"), hl_core::KeyFile(dir.path().join("k")));
    let ann = Mutex::new(Core::create(&d, &k, env(&l)).unwrap());
    let p = person(&ann, "Mum");
    note(&ann, &p, "important").unwrap();
    hl_core::connect(&ann, &l, "memory", None).unwrap();
    sync(&ann, &l).unwrap();
    let (mut bob, mut eve) = (Raw::joined(&l, &l.clock), Raw::joined(&l, &l.clock));
    hl_core::share(&ann, &l, &p, &bob.account.id, Role::Editor).unwrap();
    hl_core::share(&ann, &l, &p, &eve.account.id, Role::Editor).unwrap();
    bob.open_log(&p);
    grant(&mut bob, &p, false);
    sync(&ann, &l).unwrap();
    hl_core::remove_member(&ann, &l, &p, &bob.account.id).unwrap();
    sync(&ann, &l).unwrap();
    claim(&mut eve, bob.keys().sign.public());
    let cat = Raw::joined(&l, &l.clock);
    hl_core::share(&ann, &l, &p, &cat.account.id, Role::Viewer).unwrap();
    hl_core::remove_member(&ann, &l, &p, &eve.account.id).unwrap();
    drop(ann);
    let ann = Mutex::new(Core::open(&d, &k, env(&l)).unwrap());
    let read = ann.lock().unwrap().state(&p).err().map(|e| e.to_string());
    assert_eq!(read, None);
    bob.t = &l2;
    assert!(bob.api().vault_log(&p, 0).is_ok());
}
