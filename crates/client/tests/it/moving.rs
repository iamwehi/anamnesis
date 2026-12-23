//! Moving to a new account when the recovery words are lost.
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_server::test_support::{SoftPasskey, TestServer};
use serde_json::json;
use std::sync::{Arc, Mutex};

fn file(data: &[u8]) -> FileData {
    FileData { name: "x".into(), media_type: "image/png".into(), data: data.into() }
}
fn attach(device: &Device, title: &str, data: &[u8]) -> Record {
    device.attach_document(title, "letter", Collection::General, vec![file(data)]).unwrap()
}
async fn sign_up_again(server: &TestServer, device: &Device) -> NewAccount {
    let request = device.begin_move().await.unwrap();
    let (key, credential) = SoftPasskey::register(&start_of(&request), &server.url);
    let passkey = Passkey { key, prf: None };
    device.finish_move_sign_up(&request.ceremony, &passkey.answer(credential)).await.unwrap()
}
/// Every version of every record, without what a move must change.
fn content(device: &Client) -> Vec<Vec<Record>> {
    let mut out = Vec::new();
    for kind in [RecordKind::Condition, RecordKind::Course, RecordKind::Document] {
        let proposed = device.proposals().unwrap().into_iter().map(|p| p.proposed).filter(|r| r.body.kind() == kind);
        for record in device.list(kind).unwrap().into_iter().chain(proposed) {
            let mut history = device.history(&record.envelope.id).unwrap().into_iter().map(plain).collect::<Vec<_>>();
            history.sort_by_key(|r| (r.envelope.recorded_at, r.envelope.version_id.clone()));
            out.push(history);
        }
    }
    out.sort_by_key(|h| h[0].envelope.id.clone());
    out.dedup();
    out
}
fn plain(mut record: Record) -> Record {
    record.envelope.recorded_by = String::new();
    record.envelope.previous = None;
    record.envelope.version = 0;
    record
}

struct Full {
    server: TestServer,
    a: Device,
    scan: Record,
    broken: Record,
}
/// An account with some of everything.
async fn full() -> Full {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    let one = a.create(condition("One")).unwrap();
    let id = one.envelope.id.as_str();
    let two = a.update(id, &one.envelope.version_id, condition("One, better")).unwrap();
    let mistake = a.create(sensitive("Mistake")).unwrap();
    a.mark_error(&mistake.envelope.id, &mistake.envelope.version_id).unwrap();
    // A record may point to one that is gone.
    let reason = a.create(condition("Reason")).unwrap();
    a.create(course(Some(&reason.envelope.id))).unwrap();
    let scan = attach(&b, "Scan", b"scan");
    b.sync().await.unwrap();
    let broken = attach(&a, "Broken", b"lost");
    a.sync().await.unwrap();
    a.delete_forever(&reason.envelope.id).await.unwrap();
    agent.sync().await.unwrap();
    agent.propose_all(vec![condition("Idea")]).unwrap();
    agent.propose_edit(id, &two.envelope.version_id, condition("One, says the agent")).unwrap();
    agent.sync().await.unwrap();
    // A conflict on this device, and a version that it refuses.
    let both = a.create(condition("Both")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    b.update(&both.envelope.id, &both.envelope.version_id, condition("Both, from B")).unwrap();
    b.sync().await.unwrap();
    a.update(&both.envelope.id, &both.envelope.version_id, condition("Both, from A")).unwrap();
    let thief = Rogue::new(&server, &b).await;
    let (_, _, _, hash) = seen_nothing();
    let base = b.get(&both.envelope.id).unwrap().unwrap();
    let false_one = thief.record(condition("False"), Some(&base), RecordState::Confirmed);
    assert_eq!(thief.push(&thief.seal(&false_one, (0, String::new(), u64::MAX, hash))).await["status"], "accepted");
    a.sync().await.unwrap();
    assert_eq!((a.conflicts().unwrap().len(), a.problems().unwrap().len(), a.proposals().unwrap().len()), (1, 1, 2));
    Full { server, a, scan, broken }
}
/// Compares facts, proposals, conflicts and dates.
fn assert_same(old: &Client, new: &Client) {
    let facts = |c: &Client| {
        let mut all: Vec<Record> = [RecordKind::Condition, RecordKind::Course, RecordKind::Document].into_iter().flat_map(|k| c.list(k).unwrap()).map(plain).collect();
        all.sort_by_key(|r| r.envelope.id.clone());
        all
    };
    assert_eq!(facts(old), facts(new));
    let proposals = |c: &Client| c.proposals().unwrap().into_iter().map(|p| (plain(p.proposed), p.current.map(plain))).collect::<Vec<_>>();
    assert_eq!(proposals(old), proposals(new));
    let conflicts = |c: &Client| c.conflicts().unwrap().into_iter().map(|c| (c.record, plain(c.mine), plain(c.theirs))).collect::<Vec<_>>();
    assert_eq!(conflicts(old), conflicts(new));
}

#[tokio::test(flavor = "multi_thread")]
async fn everything_moves() {
    let Full { server, mut a, scan, broken } = full().await;
    // This file cannot be read from the server, and this device has no copy.
    let old = join(&server, &a, "Mover").await;
    let blob = {
        let Body::Document { value } = &broken.body else { unreachable!() };
        value.files[0].blob_id.clone()
    };
    old.proxy.lie(move |route, value| {
        if route == format!("GET /blobs/{blob}") {
            *value = json!("AAAA");
        }
    });
    old.sync().await.unwrap();
    let mut old = old;
    assert!(!old.has_old_account());
    let account = sign_up_again(&server, &old).await;
    assert_ne!(Some(&account.fingerprint), old.fingerprint().as_ref());
    // Until the copy starts, the words can be shown again, also after a restart.
    old.restart();
    assert_eq!(old.pending_move().unwrap(), Some(PendingMove { new_words: Some(account.recovery_words.clone()) }));
    assert!(matches!(old.begin_move().await, Err(ClientError::NotAllowed(_))));

    let steps = Arc::new(Mutex::new(Vec::new()));
    let seen = steps.clone();
    let (new, result) = old.run_move(move |p| seen.lock().unwrap().push(p)).await.unwrap();
    assert_eq!(result.missing_files, ["Broken"]);
    let names_of = |list: &[PrincipalInfo]| list.iter().map(|p| p.name.clone()).collect::<Vec<_>>();
    assert_eq!((names_of(&result.reconnect.devices), names_of(&result.reconnect.agents)), (vec!["A".into(), "B".into()], vec!["Agent".to_owned()]));
    let last = *steps.lock().unwrap().last().unwrap();
    assert!(last.done == last.total && last.total > 0, "{last:?}");
    assert_eq!(new.fingerprint(), Some(account.fingerprint.clone()));
    assert_same(&old, &new);
    assert_eq!(content(&new), content(&old));
    assert_eq!(new.to_reconnect().unwrap(), Some(result.reconnect));
    assert_eq!(new.sync_status().problem, None);
    // Nothing more can be written into the old one by mistake.
    assert!(matches!(old.create(condition("Late")), Err(ClientError::NotAllowed(_))));

    // The next start opens the new account.
    drop(new);
    old.restart();
    assert_eq!((old.fingerprint(), old.pending_move().unwrap(), old.has_old_account()), (Some(account.fingerprint.clone()), None, true));
    old.proxy.honest();
    let fresh = Device::new(&server, "Fresh").await;
    fresh.unlock_with_recovery(&account.recovery_words).await.unwrap();
    fresh.sync().await.unwrap();
    assert_eq!(fresh.sync_status().problem, None);
    assert_eq!(fresh.problems().unwrap(), []);
    assert_eq!(names(&fresh), names(&old));
    assert_eq!(fresh.document_file(&scan.envelope.id, 0).await.unwrap(), b"scan");

    // The old account still works, until the user deletes it.
    a.sync().await.unwrap();
    let date = old.delete_old_account().await.unwrap();
    assert!(!old.has_old_account());
    assert!(a.sync().await.is_err());
    assert_eq!(a.phase(), Phase::Closing { erase_at: date });
    old.sync().await.unwrap();
    old.restart();
    assert_eq!(old.fingerprint(), Some(account.fingerprint));
    a.restart();
    // Its place is free for another move.
    sign_up_again(&server, &old).await;
    old.abandon_move().await.unwrap();
    assert_eq!(old.pending_move().unwrap(), None);
    assert_eq!(names(&old), names(&fresh));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_move_is_interrupted_and_goes_on() {
    let Full { server, mut a, scan, .. } = full().await;
    let account = sign_up_again(&server, &a).await;
    // The network fails at each step in turn, and the app is killed.
    for (route, requests) in [("PUT /blobs", 1), ("POST /versions", 0), ("GET /versions", 2), ("GET /blobs", 1)] {
        a.proxy.fail_after(route, requests);
        let r = a.run_move(|_| ()).await;
        assert!(matches!(r, Err(ClientError::Offline)), "{route}: {:?}", r.map(|_| ()));
        a.proxy.honest();
        a.restart();
        assert_eq!(a.pending_move().unwrap(), Some(PendingMove { new_words: None }));
        assert_ne!(a.fingerprint(), Some(account.fingerprint.clone()), "the old account is in use");
        a.sync().await.unwrap();
    }

    // Meanwhile the old account goes on.
    let one = a.list(RecordKind::Condition).unwrap().into_iter().find(|r| name_of(r) == "One, better").unwrap();
    a.update(&one.envelope.id, &one.envelope.version_id, condition("One, best")).unwrap();
    a.create(condition("New")).unwrap();
    a.delete_forever(&scan.envelope.id).await.unwrap();
    let conflict = a.conflicts().unwrap().remove(0);
    a.resolve_conflict(&conflict.record, &conflict.mine.envelope.version_id, &conflict.theirs.envelope.version_id, true).unwrap();
    let (new, result) = a.run_move(|_| ()).await.unwrap();
    assert_eq!(result.missing_files, Vec::<String>::new());
    assert_same(&a, &new);
    assert!(new.conflicts().unwrap().is_empty());
    assert_eq!(names(&new), ["Both, from A", "New", "One, best"]);
    a.use_client(new);
    let fresh = Device::new(&server, "Fresh").await;
    fresh.unlock_with_recovery(&account.recovery_words).await.unwrap();
    fresh.sync().await.unwrap();
    assert_eq!((names(&fresh), fresh.sync_status().problem), (names(&a), None));
    a.forget_old_account().unwrap();
    assert!(!a.has_old_account());
}

#[tokio::test(flavor = "multi_thread")]
async fn half_a_copy_does_not_look_complete() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let drafts: Vec<_> = (0..150).map(|i| condition(&format!("{i:03}"))).collect();
    a.create_all(drafts).unwrap();
    a.sync().await.unwrap();
    let account = sign_up_again(&server, &a).await;
    // The second batch does not arrive.
    a.proxy.fail_after("POST /versions", 1);
    assert!(matches!(a.run_move(|_| ()).await, Err(ClientError::Offline)));
    a.proxy.honest();
    let fresh = Device::new(&server, "Fresh").await;
    fresh.unlock_with_recovery(&account.recovery_words).await.unwrap();
    fresh.sync().await.unwrap();
    let warning = fresh.sync_status().problem.unwrap();
    assert!(warning.contains("not complete") && warning.contains("100 of 150"), "{warning}");
    // Deleting some of it does not hide that.
    let some = fresh.list(RecordKind::Condition).unwrap().remove(0);
    fresh.delete_forever(&some.envelope.id).await.unwrap();
    assert!(fresh.sync_status().problem.unwrap().contains("not complete"));

    a.abandon_move().await.unwrap();
    assert_eq!((a.pending_move().unwrap(), names(&a).len()), (None, 150));
    assert!(fresh.sync().await.is_err());
    assert!(matches!(fresh.phase(), Phase::Closing { .. }));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_spoils_the_copy() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    attach(&a, "Scan", b"scan");
    a.sync().await.unwrap();
    let before = a.fingerprint();
    sign_up_again(&server, &a).await;
    // The upload seems to work, but something else is stored.
    a.proxy.lie(|route, value| {
        if route.starts_with("GET /blobs/") {
            *value = json!("AAAA");
        }
    });
    assert_tampering(a.run_move(|_| ()).await.map(|_| ()), "not the one that was attached");
    // The account is full.
    a.proxy.honest();
    a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    a.proxy.lie(|route, value| {
        if route == "POST /versions" {
            for result in value["results"].as_array_mut().unwrap() {
                result["outcome"] = json!({ "status": "refused", "reason": "storage_full" });
            }
        } else if route == "GET /versions" {
            value["entries"].as_array_mut().unwrap().retain(|e| e["seq"] == json!(1));
        }
    });
    assert!(a.run_move(|_| ()).await.is_err());
    assert_eq!(a.fingerprint(), before);
    a.proxy.honest();
    let (new, _) = a.run_move(|_| ()).await.unwrap();
    assert_same(&a, &new);
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_out_leaves_neither_account_here() {
    let server = TestServer::start().await;
    let (mut a, ..) = sign_up(&server, "A", None).await;
    a.create(condition("One")).unwrap();
    sign_up_again(&server, &a).await;
    let (new, _) = a.run_move(|_| ()).await.unwrap();
    new.disconnect().await.unwrap();
    assert_eq!(new.state(), State::NoAccount);
    for name in ["db_key", "principal", "account_key", "session", "words"] {
        assert!(a.secure.get(name).unwrap().is_none() && a.secure.get(&format!("second.{name}")).unwrap().is_none(), "{name}");
    }
    a.restart();
    assert_eq!(a.state(), State::NoAccount);
    assert!(!a.has_old_account());
    // The device can be used again.
    let request = a.begin_sign_up().await.unwrap();
    let (key, credential) = SoftPasskey::register(&start_of(&request), &server.url);
    a.finish_sign_up(&request.ceremony, &Passkey { key, prf: None }.answer(credential)).await.unwrap();
    a.restart();
    assert_eq!(a.state(), State::Ready);
}
