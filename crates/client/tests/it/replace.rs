//! Round 3: replacing the keys after a theft, and joining again. The thief holds the old account key and
//! everything on the stolen device; the server may help.
use crate::stolen::{account_key, next_state, serve_account};
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto as crypto;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use serde_json::json;

const REPLACE: &str = "POST /account/replace-key";

fn ended(result: Result<SyncStatus>) {
    assert!(matches!(result, Err(ClientError::SignedOut)), "{result:?}");
}
/// Joins again through `by`, as the user would do it.
async fn rejoin(device: &Device, by: &Device) {
    let code = device.begin_join().await.unwrap();
    approve(by, &code, &[]).await;
    device.wait_for_approval().await.unwrap();
    assert_eq!(device.join_to_confirm(), by.fingerprint());
    device.confirm_join().await.unwrap();
}
async fn finish(device: &Device) -> Result<Reconnect> {
    device.finish_key_replacement().await
}
fn device_names(list: &[PrincipalInfo]) -> Vec<&str> {
    list.iter().map(|p| p.name.as_str()).collect()
}
fn head_of(log: &[LogEntry]) -> Seen {
    let last = log.last().unwrap();
    (0, String::new(), last.seq, last.hash.clone())
}

/// A user with two devices, an agent, and a thief who has done all they can before the user acts.
struct Theft {
    server: TestServer,
    a: Device,
    stolen: Device,
    words: String,
    key: crypto::AccountKey,
    old: AccountState,
}
async fn theft() -> Theft {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "A", Some([7; 32])).await;
    let stolen = join(&server, &a, "Stolen").await;
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    a.create(condition("One")).unwrap();
    a.create(sensitive("Secret")).unwrap();
    a.sync().await.unwrap();
    agent.sync().await.unwrap();
    agent.propose_all(vec![condition("Idea")]).unwrap();
    agent.sync().await.unwrap();
    stolen.sync().await.unwrap();
    a.sync().await.unwrap();
    let key = account_key(&stolen);
    let old = Rogue::new(&server, &stolen).await.state;
    Theft { server, a, stolen, words: account.recovery_words, key, old }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_member_replaces_the_keys() {
    let Theft { server, a, stolen, words, key, old } = theft().await;
    let before = a.fingerprint();
    a.offline(true);
    let waiting = a.create(condition("Not sent")).unwrap();
    let file = a.attach_document("Scan", "letter", Collection::General, vec![FileData { name: "x".into(), media_type: "image/png".into(), data: b"scan".to_vec() }]).unwrap();
    a.offline(false);

    assert!(matches!(a.begin_key_replacement("some words").await, Err(ClientError::Input(_))));
    let new_words = a.begin_key_replacement(&words).await.unwrap();
    assert_ne!(new_words, words);
    assert_eq!(a.phase(), Phase::Frozen);
    // Nothing the thief holds works any more, and starting again gives the same words.
    assert!(stolen.sync().await.is_err());
    assert_eq!(stolen.phase(), Phase::Frozen);
    assert_eq!(a.begin_key_replacement(&words).await.unwrap(), new_words);
    assert_eq!(a.pending_key_replacement().unwrap(), Some(PendingReplacement { new_words: new_words.clone(), sent: false }));

    let reconnect = finish(&a).await.unwrap();
    assert_eq!((device_names(&reconnect.devices), device_names(&reconnect.agents)), (vec!["Stolen"], vec!["Agent"]));
    assert_eq!((a.phase(), a.pending_key_replacement().unwrap()), (Phase::Open, None));
    assert_ne!(a.fingerprint(), before);
    assert_eq!(a.to_reconnect().unwrap(), Some(reconnect));
    a.reconnect_done().unwrap();
    assert_eq!(a.to_reconnect().unwrap(), None);

    // Everything old can be read, and what was not sent is.
    assert_eq!(names(&a), ["Not sent", "One", "Secret"]);
    assert_eq!(a.proposals().unwrap().len(), 1);
    assert_eq!(a.sync_status(), SyncStatus { last_synced: a.sync_status().last_synced, ..Default::default() });
    let now = a.get(&waiting.envelope.id).unwrap().unwrap();
    assert_eq!((now.body, now.envelope.recorded_at), (waiting.body, waiting.envelope.recorded_at));

    // The thief: no key, no session, no words, no passkey, and no way to add a device.
    ended(stolen.sync().await);
    assert_eq!(stolen.phase(), Phase::AccessEnded);
    let fresh = Device::new(&server, "Fresh").await;
    assert!(fresh.unlock_with_recovery(&words).await.is_err());
    assert_eq!(a.passkeys().await.unwrap(), []);
    serve_account(&a.proxy, next_state(&key, &old, vec![], vec![]));
    assert_tampering(a.sync().await, "another account");
    a.proxy.honest();

    // The new words work, and a new device reads all of it.
    fresh.unlock_with_recovery(&new_words).await.unwrap();
    fresh.sync().await.unwrap();
    assert_eq!(names(&fresh), ["Not sent", "One", "Secret"]);
    assert_eq!(fresh.document_file(&file.envelope.id, 0).await.unwrap(), b"scan");
    assert_eq!(fresh.sync_status().problem, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_fresh_device_replaces_the_keys_whatever_the_thief_did() {
    let Theft { server, a, stolen, words, key, .. } = theft().await;
    // The thief revokes everyone, adds a device, lies about the log, and signs keys that nobody can open.
    let helper = join(&server, &stolen, "Helper").await;
    helper.create(condition("From the helper")).unwrap();
    helper.sync().await.unwrap();
    let thief = Rogue::new(&server, &stolen).await;
    let (_, _, _, hash) = seen_nothing();
    let lie = thief.record(condition("False"), None, RecordState::Confirmed);
    assert_eq!(thief.push(&thief.seal(&lie, (u64::MAX, String::new(), u64::MAX, hash))).await["status"], "accepted");
    stolen.revoke(&a.id()).await.unwrap();
    let thief = Rogue::new(&server, &stolen).await;
    let mut manifest: Manifest = serde_json::from_str(&thief.state.manifest.manifest).unwrap();
    manifest.epoch += 1;
    manifest.previous = Some(crypto::manifest_hash(&thief.state.manifest));
    let mut wrapped = Vec::new();
    for (collection, ids) in &mut manifest.keys {
        let (listed, sent) = (crypto::CollectionKey::generate(), crypto::CollectionKey::generate());
        ids.push(listed.key_id());
        let version = u32::try_from(ids.len()).unwrap();
        wrapped.push(key.wrap_collection_key(&thief.account, &format!("collection:{collection}:{version}"), &sent.to_bytes()).unwrap());
        for cert in thief.state.certs.iter().map(|c| serde_json::from_str::<PrincipalCert>(&c.cert).unwrap()).filter(|c| c.kind == PrincipalKind::Device && c.principal != a.id()) {
            wrapped.push(key.wrap_key(&thief.account, &cert.principal, &cert.kem_public, &format!("collection:{collection}:{version}"), &sent.to_bytes()).unwrap());
        }
    }
    let update = AccountUpdate { certs: vec![], revocations: vec![], wrapped_keys: wrapped, prf_wraps: vec![], manifest: key.sign_manifest_v1(&manifest) };
    let answer = thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
    assert_eq!(answer["account"], json!(thief.account), "the server cannot see this: {answer}");

    let mut fresh = Device::new(&server, "Fresh").await;
    let new_words = fresh.begin_key_replacement(&words).await.unwrap();
    // The app is killed while the user writes the words down.
    fresh.restart_bare();
    assert_eq!(fresh.pending_key_replacement().unwrap().unwrap().new_words, new_words);
    let reconnect = finish(&fresh).await.unwrap();
    assert_eq!(device_names(&reconnect.devices), ["Stolen", "Helper"]);
    fresh.sync().await.unwrap();
    assert_eq!(names(&fresh), ["From the helper", "One", "Secret"]);
    for thief in [&stolen, &helper] {
        ended(thief.sync().await);
    }

    // What the removed devices wrote, and nothing else.
    let removed = fresh.removed_devices().unwrap();
    let helper = removed.iter().find(|p| p.name == "Helper").unwrap();
    let changes = fresh.changes_by(&helper.id, 0).unwrap();
    assert_eq!(changes.len(), 1);
    assert!(matches!(&changes[0].change, ReviewChange::Wrote { version, before: None, current: true } if name_of(version) == "From the helper"));

    // The user's own old device comes back.
    ended(a.sync().await);
    a.create(condition("Written meanwhile")).unwrap();
    rejoin(&a, &fresh).await;
    fresh.sync().await.unwrap();
    assert_eq!(names(&fresh), ["From the helper", "One", "Secret", "Written meanwhile"]);
    assert_eq!(names(&a), names(&fresh));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_is_never_lost_halfway() {
    // The request is lost, or only its answer; and the app may be killed then.
    for (sent, killed) in [(false, false), (false, true), (true, false), (true, true)] {
        let Theft { server, mut a, words, .. } = theft().await;
        a.create(condition("Mine")).unwrap();
        let new_words = a.begin_key_replacement(&words).await.unwrap();
        if sent {
            a.proxy.lose_answer(REPLACE);
            // It then asks whether that was done. That fails too.
            let (arrived, go) = a.proxy.hold(REPLACE);
            let client = a.client.clone();
            let work = tokio::spawn(async move { client.finish_key_replacement().await });
            arrived.notified().await;
            let (asked, answer) = a.proxy.hold("POST /auth/key");
            go.notify_one();
            asked.notified().await;
            work.abort();
            let _ = work.await;
            answer.notify_one();
        } else {
            let (arrived, _go) = a.proxy.hold(REPLACE);
            let client = a.client.clone();
            let work = tokio::spawn(async move { client.finish_key_replacement().await });
            arrived.notified().await;
            work.abort();
            let _ = work.await;
        }
        if killed {
            a.restart_bare();
        }
        assert_eq!(a.pending_key_replacement().unwrap(), Some(PendingReplacement { new_words: new_words.clone(), sent: true }));
        assert!(matches!(a.cancel_key_replacement().await, Err(ClientError::NotAllowed(_))));
        assert!(matches!(a.begin_key_replacement(&words).await, Err(ClientError::NotAllowed(_))));
        a.offline(true);
        assert!(matches!(finish(&a).await, Err(ClientError::Offline)));
        a.offline(false);
        let reconnect = finish(&a).await.unwrap();
        assert_eq!(device_names(&reconnect.devices), ["Stolen"], "{sent} {killed}");
        assert_eq!(names(&a), ["Mine", "One", "Secret"]);
        let bodies = a.proxy.sent_to(REPLACE);
        assert!(bodies.iter().all(|b| b == &bodies[0]), "the same request every time");
        let fresh = Device::new(&server, "Fresh").await;
        fresh.unlock_with_recovery(&new_words).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_lies_about_the_replacement() {
    // It carries the request out and says that it was refused.
    for status in [400, 409, 500] {
        let Theft { a, words, .. } = theft().await;
        a.create(condition("Mine")).unwrap();
        a.begin_key_replacement(&words).await.unwrap();
        a.proxy.change_answer(REPLACE, status, json!({ "code": "x", "message": "x" }));
        let mut result = finish(&a).await;
        if result.is_err() {
            result = finish(&a).await;
        }
        assert_eq!(device_names(&result.unwrap().devices), ["Stolen"], "{status}");
        assert_eq!(names(&a), ["Mine", "One", "Secret"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn no_replacement_on_top_of_a_false_account_or_log() {
    let Theft { server: _server, a, words, key, old, .. } = theft().await;
    let new_words = a.begin_key_replacement(&words).await.unwrap();
    let refused = |r: Result<Reconnect>, why: &str| assert_tampering(r, why);

    // An account state from before the last one this device saw.
    let mut older = next_state(&key, &old, vec![], vec![]);
    let mut manifest: Manifest = serde_json::from_str(&older.manifest.manifest).unwrap();
    manifest.epoch = 1;
    manifest.previous = None;
    older.manifest = key.sign_manifest_v1(&manifest);
    serve_account(&a.proxy, older);
    refused(finish(&a).await, "does not follow");
    // One with another key.
    let mut other = old.clone();
    other.account_sign_public = crypto::AccountKey::generate().sign_public();
    serve_account(&a.proxy, other);
    assert!(finish(&a).await.is_err());
    a.proxy.honest();

    // A log that ends early, one with a changed entry, and one that is empty.
    let cut = |f: fn(&mut Vec<serde_json::Value>)| {
        a.proxy.lie(move |route, value| {
            if route == "GET /versions" {
                f(value["entries"].as_array_mut().unwrap());
            }
        });
    };
    cut(|entries| _ = entries.pop());
    refused(finish(&a).await, "lost records");
    cut(|entries| entries.clear());
    assert!(matches!(finish(&a).await, Err(ClientError::Integrity(_))));
    cut(|entries| {
        let (seq, hash) = (entries[1]["seq"].clone(), entries[1]["hash"].clone());
        entries[1] = entries[0].clone();
        (entries[1]["seq"], entries[1]["hash"]) = (seq, hash);
    });
    refused(finish(&a).await, "hash chain");
    a.proxy.honest();
    assert_eq!(a.proxy.sent_to(REPLACE).len(), 0, "nothing was signed on top of it");
    assert_eq!(a.pending_key_replacement().unwrap(), Some(PendingReplacement { new_words, sent: false }));

    a.cancel_key_replacement().await.unwrap();
    assert_eq!(a.pending_key_replacement().unwrap(), None);
    a.sync().await.unwrap();
    assert_eq!(a.phase(), Phase::Open);
}

#[tokio::test(flavor = "multi_thread")]
async fn no_replacement_on_top_of_a_forged_log() {
    let Theft { server, a, stolen, words, .. } = theft().await;
    // The account key signs a position in the log, and one more entry follows.
    join(&server, &a, "C").await;
    a.create(condition("After")).unwrap();
    a.sync().await.unwrap();
    let thief = Rogue::new(&server, &stolen).await;
    let log = thief.log().await;
    let manifest: Manifest = serde_json::from_str(&thief.state.manifest.manifest).unwrap();
    assert_eq!((manifest.log_seq, log.len()), (3, 4));
    let items = |n: usize| log.iter().take(n).map(|e| e.item.clone()).collect::<Vec<_>>();
    let other = thief.seal(&thief.record(condition("Other"), None, RecordState::Confirmed), head_of(&log[..3]));
    let mut false_one = other.clone();
    false_one.signature = sealed_of(&log[0]).signature.clone();
    let with = |sealed: SealedVersion| chained([items(3), vec![LogItem::Version { sealed }]].concat());

    let fresh = Device::new(&server, "Fresh").await;
    fresh.begin_key_replacement(&words).await.unwrap();
    serve_log(&fresh.proxy, chained(items(2)));
    assert_tampering(finish(&fresh).await, "older than");
    serve_log(&fresh.proxy, with(false_one));
    assert_tampering(finish(&fresh).await, "bad signature");
    assert_eq!(fresh.proxy.sent_to(REPLACE).len(), 0);
    // Only a device that saw the true entry can tell this one.
    a.begin_key_replacement(&words).await.unwrap();
    serve_log(&a.proxy, with(other));
    assert_tampering(finish(&a).await, "changed its log");
    assert_eq!(a.proxy.sent_to(REPLACE).len(), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_replace_the_keys_at_once() {
    let Theft { server, a, words, .. } = theft().await;
    let b = Device::new(&server, "B").await;
    let void = b.begin_key_replacement(&words).await.unwrap();
    let good = a.begin_key_replacement(&words).await.unwrap();
    finish(&a).await.unwrap();
    match finish(&b).await {
        Err(ClientError::NotAllowed(m)) => assert!(m.contains("void") && m.contains("scan"), "{m}"),
        r => panic!("{r:?}"),
    }
    assert_eq!(b.pending_key_replacement().unwrap(), None);
    assert!(b.unlock_with_recovery(&void).await.is_err());
    b.unlock_with_recovery(&good).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_device_replaces_the_new_keys() {
    let Theft { server: _server, a, stolen: b, words, .. } = theft().await;
    let second = a.begin_key_replacement(&words).await.unwrap();
    finish(&a).await.unwrap();
    // The other device was only lost, and is found; then A is stolen. B still knows the first keys.
    b.create(condition("Mine")).unwrap();
    ended(b.sync().await);
    let third = b.begin_key_replacement(&second).await.unwrap();
    assert_eq!(device_names(&finish(&b).await.unwrap().devices), ["A"]);
    assert_eq!(names(&b), ["Mine", "One", "Secret"]);
    ended(a.sync().await);
    a.unlock_with_recovery(&third).await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(names(&a), names(&b));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_log_grows_before_the_freeze_takes_hold() {
    // Read, then changed, then sent: the server refuses, and all is made anew with the same words.
    let Theft { server, a, stolen, words, .. } = theft().await;
    let new_words = a.begin_key_replacement(&words).await.unwrap();
    let (arrived, go) = a.proxy.hold(REPLACE);
    let client = a.client.clone();
    let work = tokio::spawn(async move { client.finish_key_replacement().await });
    arrived.notified().await;
    let helper = Device::new(&server, "Lifts the freeze").await;
    helper.begin_key_replacement(&words).await.unwrap();
    helper.cancel_key_replacement().await.unwrap();
    stolen.create(condition("Late")).unwrap();
    stolen.sync().await.unwrap();
    go.notify_one();
    work.await.unwrap().unwrap();
    let sent = a.proxy.sent_to(REPLACE);
    assert_ne!(sent.first(), sent.last());
    assert_eq!(names(&a), ["Late", "One", "Secret"]);
    let fresh = Device::new(&server, "Fresh").await;
    fresh.unlock_with_recovery(&new_words).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn unsent_changes_move_over_when_a_device_joins_again() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let mut b = join(&server, &a, "B").await;
    let one = a.create(condition("One")).unwrap();
    let two = a.create(condition("Two")).unwrap();
    let gone = a.create(condition("Gone")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    let of = |r: &Record| (r.envelope.id.clone(), r.envelope.version_id.clone());
    let ((one, one_v), (two, two_v), (gone, gone_v)) = (of(&one), of(&two), of(&gone));

    b.offline(true);
    let v2 = b.update(&one, &one_v, condition("One, from B")).unwrap();
    b.update(&one, &v2.envelope.version_id, condition("One, again from B")).unwrap();
    b.update(&two, &two_v, condition("Two, from B")).unwrap();
    b.update(&gone, &gone_v, condition("Gone, from B")).unwrap();
    let file = b.attach_document("Scan", "letter", Collection::General, vec![FileData { name: "x".into(), media_type: "image/png".into(), data: b"scan".to_vec() }]).unwrap();
    b.offline(false);
    a.update(&two, &two_v, condition("Two, from A")).unwrap();
    a.delete_forever(&gone).await.unwrap();
    a.revoke(&b.id()).await.unwrap();
    ended(b.sync().await);
    b.restart();
    assert_eq!(b.phase(), Phase::AccessEnded);
    assert_eq!(names(&b).len(), 3, "it keeps everything");

    // The user says that the words differ: nothing changes.
    let code = b.begin_join().await.unwrap();
    approve(&a, &code, &[]).await;
    b.wait_for_approval().await.unwrap();
    assert_eq!(b.join_to_confirm(), a.fingerprint());
    assert_eq!(names(&b).len(), 3);
    b.cancel_join().unwrap();
    assert_eq!(b.join_to_confirm(), None);
    assert_eq!((names(&b).len(), b.phase(), b.sync_status().waiting), (3, Phase::AccessEnded, 6));

    // Once more. The app is killed before the user confirms.
    let code = b.begin_join().await.unwrap();
    assert_eq!(b.pending_join().unwrap(), Some(code.clone()));
    approve(&a, &code, &[]).await;
    b.wait_for_approval().await.unwrap();
    b.restart();
    assert_eq!((b.join_to_confirm(), b.pending_join().unwrap()), (a.fingerprint(), None));
    b.confirm_join().await.unwrap();
    assert_eq!((b.phase(), b.join_to_confirm()), (Phase::Open, None));
    b.restart();

    assert_eq!(names(&b), ["One, again from B", "Two, from A"]);
    let conflicts = b.conflicts().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!((name_of(&conflicts[0].mine), name_of(&conflicts[0].theirs)), ("Two, from B", "Two, from A"));
    let (mine, theirs) = (&conflicts[0].mine.envelope.version_id, &conflicts[0].theirs.envelope.version_id);
    b.resolve_conflict(&two, mine, theirs, true).unwrap();
    b.sync().await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["One, again from B", "Two, from B"]);
    assert_eq!(a.history(&one).unwrap().len(), 3, "both edits");
    assert_eq!(a.document_file(&file.envelope.id, 0).await.unwrap(), b"scan");
    assert_eq!((a.sync_status().problem, b.sync_status().problem, b.sync_status().waiting), (None, None, 0));
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_moves_to_another_account() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let (other, _, account) = sign_up(&server, "Other", None).await;
    let b = join(&server, &a, "B").await;
    b.offline(true);
    b.create(condition("Private")).unwrap();
    b.offline(false);
    // Not while it is a member with access.
    assert!(matches!(b.begin_join().await, Err(ClientError::NotAllowed(_))));
    a.revoke(&b.id()).await.unwrap();
    ended(b.sync().await);

    let code = b.begin_join().await.unwrap();
    approve(&other, &code, &[]).await;
    match b.wait_for_approval().await {
        Err(ClientError::NotAllowed(m)) => assert!(m.contains("another account"), "{m}"),
        r => panic!("{r:?}"),
    }
    assert!(b.unlock_with_recovery(&account.recovery_words).await.is_err());
    assert_eq!((names(&b), b.join_to_confirm(), b.phase()), (vec!["Private".into()], None, Phase::AccessEnded));
    other.sync().await.unwrap();
    assert!(names(&other).is_empty());
    rejoin(&b, &a).await;
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Private"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_connects_again() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    agent.offline(true);
    agent.propose_all(vec![condition("Idea")]).unwrap();
    agent.offline(false);
    a.revoke(&agent.id()).await.unwrap();
    ended(agent.sync().await);
    let again = async || {
        let code = agent.begin_connect().await.unwrap();
        approve(&a, &code, &GENERAL).await;
        agent.wait_for_approval().await.unwrap();
        assert_eq!(agent.state(), State::Unconfirmed);
        assert_eq!((agent.join_to_confirm(), agent.fingerprint()), (None, None), "the user must read the words elsewhere");
    };
    again().await;
    let wrong = "abandon abandon abandon abandon abandon abandon";
    assert!(matches!(agent.confirm_connection(wrong).await, Err(ClientError::Pairing(_))));
    assert_eq!((agent.state(), agent.sync_status().waiting), (State::Ready, 1), "nothing was erased");
    again().await;
    agent.confirm_connection(&a.fingerprint().unwrap()).await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(a.proposals().unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_way_out_when_the_server_changed_its_log() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let mut b = join(&server, &a, "B").await;
    a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    let common = Rogue::new(&server, &a).await.log().await;
    // B is shown entries that the server takes back later: its own and one from A.
    b.sync().await.unwrap();
    let lost = b.create(condition("Sent and lost")).unwrap();
    let (of_a, of_b) = (Rogue::new(&server, &a).await, Rogue::new(&server, &b).await);
    let from_a = of_a.seal(&of_a.record(condition("From A"), None, RecordState::Confirmed), head_of(&common));
    let mut items: Vec<_> = common.iter().map(|e| e.item.clone()).collect();
    items.push(LogItem::Version { sealed: from_a });
    items.push(LogItem::Version { sealed: of_b.seal(&lost, head_of(&common)) });
    serve_log(&b.proxy, chained(items));
    assert_eq!(b.sync().await.unwrap().waiting, 0);
    assert_eq!(b.proxy.sent_to("POST /versions").len(), 0);
    assert_eq!(names(&b), ["From A", "One", "Sent and lost"]);
    b.proxy.honest();

    b.offline(true);
    b.create(condition("Not sent")).unwrap();
    b.offline(false);
    for _ in 0..2 {
        assert!(matches!(b.sync().await, Err(ClientError::Integrity(_))));
        assert_eq!(b.phase(), Phase::LogChanged);
        assert_eq!(names(&b).len(), 4);
        b.restart();
    }
    rejoin(&b, &a).await;
    assert_eq!(b.phase(), Phase::Open);
    a.sync().await.unwrap();
    // Everything this device knew is there again, and its old place in the account is gone.
    assert_eq!(names(&a), ["From A", "Not sent", "One", "Sent and lost"]);
    assert_eq!(names(&b), names(&a));
    assert_eq!(b.get(&lost.envelope.id).unwrap().unwrap().envelope.recorded_at, lost.envelope.recorded_at);
    let devices: Vec<_> = a.principals().unwrap().into_iter().filter(|p| p.name == "B").collect();
    assert_eq!(devices.len(), 1);
    assert_eq!(b.sync_status().problem, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_log_cut_short_while_a_device_joins_again() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    a.sync().await.unwrap();
    a.revoke(&b.id()).await.unwrap();
    // B has seen more than the account key ever signed.
    let c = join(&server, &a, "C").await;
    c.create(condition("Seen by C")).unwrap();
    c.sync().await.unwrap();
    assert_tampering(
        {
            for route in ["GET /account", "POST /auth/key"] {
                c.proxy.change_answer(route, 401, json!({ "code": "principal_revoked", "message": "" }));
            }
            ended(c.sync().await);
            c.proxy.honest();
            let code = c.begin_join().await.unwrap();
            approve(&a, &code, &[]).await;
            c.wait_for_approval().await.unwrap();
            serve_log(&c.proxy, vec![]);
            c.confirm_join().await
        },
        "lost records",
    );
    assert_eq!(c.phase(), Phase::LogChanged);
    c.proxy.honest();
    c.sync().await.unwrap();
    assert_eq!((names(&c), c.phase()), (vec!["Seen by C".into()], Phase::Open));
}

#[tokio::test(flavor = "multi_thread")]
async fn looking_back_and_undoing() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let stolen = join(&server, &a, "Stolen").await;
    let kept = a.create(condition("Good")).unwrap();
    let gone = a.create(condition("Deleted")).unwrap();
    a.sync().await.unwrap();
    stolen.sync().await.unwrap();
    let (id, good) = (kept.envelope.id.as_str(), kept.envelope.version_id.as_str());
    let bad = stolen.update(id, good, condition("Bad")).unwrap();
    let worse = stolen.update(id, &bad.envelope.version_id, condition("Worse")).unwrap();
    stolen.sync().await.unwrap();
    stolen.delete_forever(&gone.envelope.id).await.unwrap();
    let thief = stolen.id();
    a.revoke(&thief).await.unwrap();
    a.sync().await.unwrap();

    assert_eq!(a.removed_devices().unwrap().into_iter().map(|p| p.id).collect::<Vec<_>>(), std::slice::from_ref(&thief));
    let changes = a.changes_by(&thief, 0).unwrap();
    assert_eq!(changes.len(), 3);
    assert!(changes.iter().all(|c| c.at.is_some()));
    assert!(changes.iter().any(|c| c.record == gone.envelope.id && c.change == ReviewChange::Deleted));
    assert!(changes.iter().any(|c| c.change == ReviewChange::Wrote { version: worse.clone(), before: Some(bad.clone()), current: true }));
    assert!(changes.iter().any(|c| c.change == ReviewChange::Wrote { version: bad.clone(), before: Some(kept.clone()), current: false }));
    assert_eq!(a.changes_by(&thief, i64::MAX).unwrap(), []);
    assert_eq!(a.changes_by(&a.id(), 0).unwrap().len(), 1, "only its own");

    let newest = worse.envelope.version_id.as_str();
    assert!(matches!(a.restore_version(id, good, &bad.envelope.version_id), Err(ClientError::Conflict)));
    assert!(matches!(a.restore_version(id, "nothing", newest), Err(ClientError::NotFound)));
    assert!(matches!(a.restore_version(&gone.envelope.id, good, newest), Err(ClientError::NotFound)));
    let restored = a.restore_version(id, good, newest).unwrap();
    assert_eq!((name_of(&restored), restored.envelope.version), ("Good", 4));
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Good"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn records_that_point_to_a_deleted_one_reach_new_devices() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let reason = a.create(condition("Reason")).unwrap();
    let course = a.create(course(Some(&reason.envelope.id))).unwrap();
    a.sync().await.unwrap();
    a.delete_forever(&reason.envelope.id).await.unwrap();
    let b = join(&server, &a, "B").await;
    assert_eq!(b.get(&course.envelope.id).unwrap(), Some(course));
    assert_eq!(b.sync_status().problem, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn asking_for_the_words() {
    const DAY: i64 = 86_400_000;
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "A", None).await;
    let start = a.principals().unwrap()[0].issued_at;
    assert!(!a.words_check_due(start + 7 * DAY - 1).unwrap() && a.words_check_due(start + 8 * DAY).unwrap());
    a.snooze_words_check(start + 8 * DAY).unwrap();
    assert!(!a.words_check_due(start + 14 * DAY).unwrap() && a.words_check_due(start + 15 * DAY).unwrap());

    let (_, _, stranger) = sign_up(&server, "Stranger", None).await;
    assert!(!a.check_words(&stranger.recovery_words).unwrap());
    assert!(matches!(a.check_words("abandon ability able about"), Err(ClientError::Input(_))));
    assert!(a.words_check_due(start + 15 * DAY).unwrap(), "a wrong answer settles nothing");
    assert!(a.check_words(&format!("  {} ", account.recovery_words.to_uppercase())).unwrap());
    assert!(!a.words_check_due(start + 180 * DAY).unwrap() && a.words_check_due(start + 190 * DAY).unwrap());
    // Nothing about the words is stored.
    let database = String::from_utf8_lossy(&a.database()).into_owned();
    let word = account.recovery_words.split(' ').next().unwrap();
    assert!(!database.contains(&account.recovery_words) && !word.is_empty());
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    assert!(!agent.words_check_due(i64::MAX).unwrap() && agent.check_words(&account.recovery_words).is_err());
}
