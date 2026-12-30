//! The HTTP adapter and the stream of hints, on a real port.
mod kit;
use hl_account::Role;
use hl_server::{Config, Server, http, memory::Memory, push::LocalSink};
use hl_sync::{Hint, Http, Request, Stream, Transport};
use kit::*;
use serde_json::json;
use std::{
    sync::{Arc, atomic::AtomicU64},
    time::Duration,
};

#[test]
fn hints_arrive_and_strangers_do_not_get_them() {
    let runtime = runtime();
    let blobs = Arc::new(object_store::memory::InMemory::new());
    let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), Config::default());
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    runtime.spawn(http::serve(http::Http::new(Arc::new(server), 0), listener, std::future::pending()));

    let t = Http::new(&url).unwrap();
    let clock = Arc::new(AtomicU64::new(jiff::Timestamp::now().as_second() as u64));
    let (mut a, b) = (Raw::joined(&t, &clock), Raw::joined(&t, &clock));
    let open = |r: &Raw| Stream::open(&url, &r.api().sign("GET", Stream::PATH.into(), vec![]).unwrap());
    let (mut mine, mut theirs) = (open(&a).unwrap(), open(&b).unwrap());
    let unsigned = Request { method: "GET", path: Stream::PATH.into(), signature: None, body: vec![] };
    assert!(Stream::open(&url, &unsigned).is_err());

    let second = Duration::from_secs(1);
    let (v, log) = a.vault();
    assert_eq!(mine.next(second * 5).unwrap(), Some(Hint { vault: v, cursor: 0 }));
    let (_, e) = a.seal(&v, log, &[], "NoteAdded", json!({"text": "x"}));
    a.send(&v, &[e]).unwrap();
    assert_eq!(mine.next(second * 5).unwrap(), Some(Hint { vault: v, cursor: 1 }));
    assert_eq!(theirs.next(second / 2).unwrap(), None);
    a.invite(&v, &b.account, Role::Viewer);
    assert_eq!(theirs.next(second * 5).unwrap(), Some(Hint { vault: v, cursor: 1 }));

    // Too large, and not a path of ours.
    let big = a.api().sign("POST", "/v1/vaults".into(), vec![0; 3 << 20]).unwrap();
    assert!(!matches!(t.send(&big), Ok(r) if r.status == 200));
    // The server closes the connection of the large request, and this can be noticed only by the next one.
    let lost = Request { method: "GET", path: "/other".into(), signature: None, body: vec![] };
    let answer = t.send(&lost).or_else(|_| t.send(&lost)).unwrap();
    assert_eq!(answer.status, 404);
}
