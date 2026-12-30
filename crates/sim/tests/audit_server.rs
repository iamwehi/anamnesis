//! Defects of the server that an audit found. Every test states what must hold.
mod kit;
use hl_account::{build::*, *};
use hl_crypto::{Secret, admin::SignedAdmin, keys, sign::SignKey};
use hl_schema::cbor::{self, Value};
use hl_server::{Config, Server, http, memory::Memory, push::LocalSink};
use hl_sync::{Api, Http, Stream, Transport};
use kit::*;
use std::{
    io::{Read, Write},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};

static N: AtomicU64 = AtomicU64::new(1 << 40);
fn stamp(clock: Arc<AtomicU64>) -> impl Fn() -> hl_sync::Result<(u64, [u8; 16])> + Sync {
    move || {
        let mut nonce = [9; 16];
        nonce[..8].copy_from_slice(&N.fetch_add(1, Relaxed).to_be_bytes());
        Ok((clock.load(Relaxed), nonce))
    }
}
fn with_passkey(a: &mut Raw) -> SignKey {
    let secret = Secret::random(&mut a.rng).unwrap();
    let k = keys::unlocker(&secret);
    let new = NewUnlocker { credential_id: Some(vec![1; 16]), ..NewUnlocker::of(UnlockerKind::Passkey, &k) };
    let key = open_account(&a.account, &a.keys()).unwrap().current().unwrap().clone();
    let s = a.keys().sign;
    let e = add_unlocker(&a.account, &key, new, &s, &mut a.rng).unwrap();
    a.api().append_account(1, std::slice::from_ref(&e)).unwrap();
    a.account.apply(&e).unwrap();
    k.sign
}

/// DECISIONS: "A request signed with the key of a passkey counts only with a ticket, and only for adding one device."
#[test]
fn passkey_key_without_ticket() {
    let l = Local::new(runtime(), Memory::default(), 100_000);
    let mut a = Raw::joined(&l, &l.clock);
    let (v, _) = a.vault();
    let path = format!("/v1/vaults/{}/blobs/{}", hex::encode(v), hex::encode([5; 16]));
    assert_eq!(l.send(&a.api().sign("PUT", path.clone(), vec![1; 100]).unwrap()).unwrap().status, 200);
    let sign = with_passkey(&mut a);
    let st = stamp(l.clock.clone());
    let p = Api::new(&l, a.account.id, sign, &st);
    let go = |m: &'static str, path: &str, b: Vec<u8>| l.send(&p.sign(m, path.into(), b).unwrap()).unwrap().status;
    assert_eq!(go("GET", "/v1/vaults", vec![]), 401);
    for method in ["GET", "DELETE", "PUT"] {
        assert_eq!(go(method, &path, vec![2; 100]), 401, "{method}");
    }
    assert_eq!(a.api().blob(&v, &[5; 16]).unwrap(), [1; 100]);
}
#[test]
fn passkey_key_opens_the_stream() {
    let rt = runtime();
    let blobs = Arc::new(object_store::memory::InMemory::new());
    let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), Config::default());
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    rt.spawn(http::serve(http::Http::new(Arc::new(server), 0), listener, std::future::pending()));
    let t = Http::new(&url).unwrap();
    let clock = Arc::new(AtomicU64::new(jiff::Timestamp::now().as_second() as u64));
    let mut a = Raw::joined(&t, &clock);
    let sign = with_passkey(&mut a);
    let st = stamp(clock.clone());
    let p = Api::new(&t, a.account.id, sign, &st);
    assert!(Stream::open(&url, &p.sign("GET", Stream::PATH.into(), vec![]).unwrap()).is_err());
    assert!(Stream::open(&url, &a.api().sign("GET", Stream::PATH.into(), vec![]).unwrap()).is_ok());
}

fn fatten(e: &SignedAdmin, key: &SignKey, bytes: usize) -> SignedAdmin {
    let o = e.open().unwrap();
    let Value::Map(mut m) = o.payload else { panic!() };
    m.push((cbor::text("zzzzzzzzzzzzzzzzzzzzzzzz"), cbor::bytes(vec![0; bytes])));
    SignedAdmin::sign(o.seq, o.prev, &o.operation, &Value::Map(m), key)
}
/// Any other account can ask for the log, and the server keeps it in memory.
#[test]
fn admin_logs_have_a_size_limit() {
    let l = Local::new(runtime(), Memory::default(), 100_000);
    let mut a = Raw::joined(&l, &l.clock);
    let mut rotate = |bytes: usize| {
        let key = open_account(&a.account, &a.keys()).unwrap().current().unwrap().clone();
        let s = a.keys().sign;
        let r = rotate_account(&a.account, &key, &Default::default(), &s, &mut a.rng).unwrap().0;
        let r = fatten(&r, &s, bytes);
        let done = why(a.api().append_account(a.account.head.seq + 1, std::slice::from_ref(&r)));
        if done.0 == 200 {
            a.account.apply(&r).unwrap();
        }
        done
    };
    assert_eq!(rotate(2_000_000), (413, "too_large".into()));
    let mut n = 0;
    while rotate(50_000).0 == 200 {
        n += 1;
    }
    assert_eq!(rotate(50_000), (403, "log_full".into()));
    assert!((100..200).contains(&n), "{n}");
    // It takes more than one answer.
    let stranger = Raw::joined(&l, &l.clock);
    let path = format!("/v1/accounts/{}/log", hex::encode(a.account.id));
    let first = l.send(&stranger.api().sign("GET", path, vec![]).unwrap()).unwrap();
    assert!(first.body.len() < 5 << 20, "{}", first.body.len());
    let log = stranger.api().account_log(&a.account.id, 0).unwrap();
    assert_eq!(Account::replay(&log).unwrap().head.seq, n);
}
/// A viewer can change the key, but not until nobody else can load the record any more.
#[test]
fn one_member_cannot_fill_the_log_of_a_vault() {
    let l = Local::new(runtime(), Memory::default(), 100_000);
    let (mut a, mut eve) = (Raw::joined(&l, &l.clock), Raw::joined(&l, &l.clock));
    let (p, _) = a.vault();
    a.invite(&p, &eve.account.clone(), Role::Viewer);
    let known: std::collections::BTreeMap<_, _> = [&a, &eve].map(|x| (x.account.id, x.account.clone())).into();
    let (mut v, k) = (eve.see(&p), eve.keys());
    let old = eve.epochs(&v).current().unwrap().clone();
    let mut refused = (0, String::new());
    for _ in 0..40 {
        let how =
            Rotation { remove: [].into(), retire: [].into(), last: &|_| -1, accounts: &known, me: eve.account.id };
        let e = rotate_vault(&v, &old, how, &k.sign, &mut eve.rng).unwrap().0;
        let e = fatten(&e, &k.sign, 200_000);
        refused = why(eve.api().append_vault(&p, v.head().seq + 1, 0, std::slice::from_ref(&e)));
        if refused.0 != 200 {
            break;
        }
        v = v.extend(&[e], &known).unwrap();
    }
    assert_eq!(refused, (403, "log_full".into()));
    let v = a.see(&p);
    let gone = Rotation {
        remove: [eve.account.id].into(),
        retire: [].into(),
        last: &|_| -1,
        accounts: &known,
        me: a.account.id,
    };
    let s = a.keys().sign;
    let e = rotate_vault(&v, &old, gone, &s, &mut a.rng).unwrap().0;
    a.append(&p, &v, e).unwrap();
}

fn rss_mb() -> u64 {
    let id = std::process::id().to_string();
    let run = |program: &str, args: &[&str]| {
        String::from_utf8_lossy(&std::process::Command::new(program).args(args).output().unwrap().stdout).into_owned()
    };
    let kib: String = if cfg!(windows) {
        // "name.exe","123","Console","1","12,345 K"
        let line = run("tasklist", &["/fi", &format!("PID eq {id}"), "/fo", "csv", "/nh"]);
        line.rsplit("\",\"").next().unwrap().chars().filter(char::is_ascii_digit).collect()
    } else {
        run("ps", &["-o", "rss=", "-p", &id]).trim().into()
    };
    kib.parse::<u64>().unwrap() / 1024
}
/// Clients that ask for a large blob and do not read the answer.
#[test]
fn slow_downloads_hold_memory() {
    let rt = runtime();
    let dir = tempfile::tempdir().unwrap();
    let blobs = Arc::new(object_store::local::LocalFileSystem::new_with_prefix(dir.path()).unwrap());
    let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), Config::default());
    let listener = rt.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let addr = listener.local_addr().unwrap();
    rt.spawn(http::serve(http::Http::new(Arc::new(server), 0), listener, std::future::pending()));
    let t = Http::new(&format!("http://{addr}")).unwrap();
    let clock = Arc::new(AtomicU64::new(jiff::Timestamp::now().as_second() as u64));
    let mut a = Raw::joined(&t, &clock);
    let (v, _) = a.vault();
    let id = [5; 16];
    a.api().put_blob(&v, &id, &vec![7; 26 << 20]).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let before = rss_mb();
    let mut open = vec![];
    for _ in 0..40 {
        let q =
            a.api().sign("GET", format!("/v1/vaults/{}/blobs/{}", hex::encode(v), hex::encode(id)), vec![]).unwrap();
        let mut s = std::net::TcpStream::connect(addr).unwrap();
        let mut head = format!("GET {} HTTP/1.1\r\nhost: x\r\n", q.path);
        for (n, value) in hl_sync::signature_headers(&q.signature.unwrap()) {
            head += &format!("{n}: {value}\r\n");
        }
        s.write_all((head + "\r\n").as_bytes()).unwrap();
        let mut b = [0; 12];
        s.read_exact(&mut b).unwrap();
        assert_eq!(&b, b"HTTP/1.1 200");
        open.push(s);
    }
    let after = rss_mb();
    assert!(after < before + 200, "{before} MB before, {after} MB with 40 stalled downloads");
    // One that is read arrives whole.
    drop(open);
    assert_eq!(a.api().blob(&v, &id).unwrap(), vec![7; 26 << 20]);
}
