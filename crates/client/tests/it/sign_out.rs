//! "Sign out everywhere else". A thief may hold a phone and the old account key, and the server may help.
use crate::stolen::{account_key, next_state, serve_account};
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto as crypto;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use serde_json::{Value, json};
use std::time::Duration;

const SEND: &str = "POST /account/sign-out-others";

fn ended<T: std::fmt::Debug>(result: Result<T>) {
    assert!(matches!(result, Err(ClientError::SignedOut)), "{result:?}");
}
fn head_of(log: &[LogEntry]) -> Seen {
    let last = log.last().unwrap();
    (0, String::new(), last.seq, last.hash.clone())
}

/// A user with two phones, an agent, and a thief who has done all they can before the user acts.
struct Theft {
    server: TestServer,
    a: Device,
    stolen: Device,
    key: crypto::AccountKey,
    old: AccountState,
}
async fn theft() -> Theft {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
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
    Theft { server, a, stolen, key, old }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_lost_on_this_phone() {
    let Theft { server, a, stolen, key, old } = theft().await;
    let before = a.fingerprint();
    let spare = add_passkey(&server, &a, Prf::AtCreation).await.unwrap();
    a.offline(true);
    let waiting = a.create(condition("Not sent")).unwrap();
    let file = attach(&a, "Scan", b"scan");
    a.offline(false);

    sign_out_others(&a).await;
    assert_eq!(a.phase(), Phase::Open);
    assert_ne!(a.fingerprint(), before);
    assert!(a.agents().unwrap().iter().all(|p| p.ended));

    // Everything old can be read, and what was not sent is.
    assert_eq!(names(&a), ["Not sent", "One", "Secret"]);
    assert_eq!(a.proposals().unwrap().len(), 1);
    assert_eq!(a.sync_status(), SyncStatus { last_synced: a.sync_status().last_synced, ..Default::default() });
    let now = a.get(&waiting.envelope.id).unwrap().unwrap();
    assert_eq!((now.body, now.envelope.recorded_at), (waiting.body, waiting.envelope.recorded_at));

    ended(stolen.sync().await);
    assert_eq!(stolen.phase(), Phase::AccessEnded);
    // The other passkey is gone, and this one opens everything on a new phone.
    assert!(sign_in_with(&Device::new(&server).await, &spare).await.is_err());
    serve_account(&a.proxy, next_state(&key, &old, vec![], vec![]));
    assert_tampering(a.sync().await, "another account");
    a.proxy.honest();
    a.sync().await.unwrap();
    let fresh = join(&server, &a).await;
    assert_eq!(names(&fresh), ["Not sent", "One", "Secret"]);
    assert_eq!(fresh.document_file(&file.envelope.id, 0).await.unwrap(), b"scan");
    assert_eq!(fresh.sync_status().problem, None);
    // The same session can do more, such as adding a passkey.
    add_passkey(&server, &a, Prf::AtSignIn).await.unwrap();
}

/// The thief lies about the log, signs keys that nobody can open, and lets in an agent. A new phone still ends it.
#[tokio::test(flavor = "multi_thread")]
async fn from_a_new_phone_whatever_the_thief_did() {
    let Theft { server, a, stolen, key, .. } = theft().await;
    let thief = Rogue::new(&server, &stolen).await;
    let (_, _, _, hash) = seen_nothing();
    let lie = thief.record(condition("False"), None, RecordState::Confirmed);
    assert_eq!(thief.push(&thief.seal(&lie, (u64::MAX, String::new(), u64::MAX, hash))).await["status"], "accepted");
    let spy = connect(&server, &stolen, "Spy", &GENERAL).await;
    let thief = Rogue::new(&server, &stolen).await;
    let mut manifest: Manifest = serde_json::from_str(&thief.state.manifest.manifest).unwrap();
    manifest.epoch += 1;
    manifest.previous = Some(crypto::manifest_hash(&thief.state.manifest));
    let mut wrapped = Vec::new();
    for (collection, ids) in &mut manifest.keys {
        let (listed, sent) = (crypto::CollectionKey::generate(), crypto::CollectionKey::generate());
        ids.push(Some(listed.key_id()));
        let purpose = format!("collection:{collection}:{}", ids.len());
        wrapped.push(key.wrap_collection_key(&thief.account, &purpose, &sent.to_bytes()).unwrap());
        for cert in thief.state.certs.iter().map(|c| serde_json::from_str::<PrincipalCert>(&c.cert).unwrap()).filter(|c| c.kind == PrincipalKind::Device || c.grants.iter().any(|g| g.collection == *collection)) {
            wrapped.push(key.wrap_key(&thief.account, &cert.principal, &cert.kem_public, &purpose, &sent.to_bytes()).unwrap());
        }
    }
    let update = AccountUpdate { certs: vec![], revocations: vec![], wrapped_keys: wrapped, manifest: key.sign_manifest_v1(&manifest) };
    let answer = thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
    assert_eq!(answer["account"], json!(thief.account), "the server cannot see this: {answer}");

    let fresh = phone_of(&server, &a).await;
    assert!(matches!(sign_in(&fresh).await, Err(ClientError::OthersMustSignOut(_))));
    assert_eq!(fresh.check_sign_out_everywhere_else().await.unwrap(), []);
    fresh.sign_out_everywhere_else().await.unwrap();
    fresh.sync().await.unwrap();
    assert_eq!(names(&fresh), ["One", "Secret"]);
    for thief in [&stolen, &spy] {
        ended(thief.sync().await);
    }

    // The user's own old phone comes back.
    ended(a.sync().await);
    a.create(condition("Written meanwhile")).unwrap();
    sign_in(&a).await.unwrap();
    a.sync().await.unwrap();
    fresh.sync().await.unwrap();
    assert_eq!(names(&fresh), ["One", "Secret", "Written meanwhile"]);
    assert_eq!(names(&a), names(&fresh));
}

#[tokio::test(flavor = "multi_thread")]
async fn too_many_phones() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    let b = phone_of(&server, &a).await;
    b.proxy.refuse("POST /account/update", 409, json!({ "code": "too_many_installations", "message": "x" }), 1);
    match sign_in(&b).await {
        Err(ClientError::OthersMustSignOut(m)) => assert!(m.contains("too many"), "{m}"),
        r => panic!("{r:?}"),
    }
    assert_eq!(b.state(), State::NoAccount);
    // The sign-in counts. Nobody has to use the passkey twice.
    assert_eq!(b.check_sign_out_everywhere_else().await.unwrap(), []);
    b.sign_out_everywhere_else().await.unwrap();
    assert_eq!((b.state(), names(&b)), (State::Ready, vec!["One".to_owned()]));
    ended(a.sync().await);
}

// ---- the hold ----

#[tokio::test(flavor = "multi_thread")]
async fn a_thief_cannot_get_in_the_way() {
    let Theft { server, a, stolen, .. } = theft().await;
    sign_in(&a).await.unwrap();
    let (arrived, go) = a.proxy.hold(SEND);
    let client = a.client.clone();
    let work = tokio::spawn(async move { client.sign_out_everywhere_else().await });
    arrived.notified().await;
    // Everything was read, and nothing gets in between any more.
    stolen.create(condition("Late")).unwrap();
    assert!(matches!(stolen.sync().await, Err(ClientError::Offline)));
    assert_eq!(stolen.phase(), Phase::Open);
    go.notify_one();
    work.await.unwrap().unwrap();
    assert_eq!(a.proxy.sent_to(SEND).len(), 1);
    ended(stolen.sync().await);
    assert_eq!(names_on_new_phone(&server, &a).await, ["One", "Secret"]);
}

/// Without an answer the user goes on elsewhere: a later sign-in takes the hold over.
#[tokio::test(flavor = "multi_thread")]
async fn a_later_sign_in_takes_over() {
    let Theft { server, a, .. } = theft().await;
    sign_in(&a).await.unwrap();
    let (arrived, go) = a.proxy.hold(SEND);
    let client = a.client.clone();
    let work = tokio::spawn(async move { client.sign_out_everywhere_else().await });
    arrived.notified().await;
    let fresh = phone_of(&server, &a).await;
    // It may not get in during the hold, but its passkey counts.
    assert!(sign_in(&fresh).await.is_err());
    assert_eq!(fresh.check_sign_out_everywhere_else().await.unwrap(), []);
    fresh.sign_out_everywhere_else().await.unwrap();
    go.notify_one();
    assert!(matches!(work.await.unwrap(), Err(ClientError::PasskeyNeeded | ClientError::Offline)));
    assert_eq!(names(&a), ["One", "Secret"]);
    sign_in(&a).await.unwrap();
    a.sync().await.unwrap();
    assert_eq!((a.fingerprint(), a.phase()), (fresh.fingerprint(), Phase::Open));
}

/// The session ends in the middle, or the request is refused. Nothing has changed, and nobody waits for a hold.
#[tokio::test(flavor = "multi_thread")]
async fn stopped_in_the_middle() {
    let Theft { server, a, stolen, .. } = theft().await;
    let before = a.fingerprint();
    sign_in(&a).await.unwrap();
    a.proxy.refuse(SEND, 400, json!({ "code": "bad_sign_out", "message": "x" }), 1);
    assert!(a.sign_out_everywhere_else().await.is_err());
    assert_eq!(a.fingerprint(), before);
    stolen.sync().await.unwrap();

    let (arrived, go) = a.proxy.hold(SEND);
    let client = a.client.clone();
    let work = tokio::spawn(async move { client.sign_out_everywhere_else().await });
    arrived.notified().await;
    server.advance_clock(Duration::from_secs(301));
    go.notify_one();
    assert!(matches!(work.await.unwrap(), Err(ClientError::PasskeyNeeded)));
    assert_eq!((a.fingerprint(), a.phase()), (before.clone(), Phase::Open));
    stolen.sync().await.unwrap();
    a.sync().await.unwrap();
    // The user signs in again and goes on.
    sign_out_others(&a).await;
    assert_ne!(a.fingerprint(), before);
    // The server says that the account has changed: it is read again, and the next request is another one.
    sign_in(&a).await.unwrap();
    a.proxy.refuse(SEND, 409, json!({ "code": "stale_epoch", "message": "x" }), 1);
    let sent = a.proxy.sent_to(SEND).len();
    a.sign_out_everywhere_else().await.unwrap();
    let bodies = a.proxy.sent_to(SEND);
    assert_eq!(bodies.len(), sent + 2);
    assert_ne!(bodies[sent], bodies[sent + 1]);
}

// ---- lost answers and lies ----

#[tokio::test(flavor = "multi_thread")]
async fn never_lost_halfway() {
    // The request is lost, or only its answer; and the app may be killed then.
    for (sent, killed) in [(false, false), (false, true), (true, false), (true, true)] {
        let Theft { server, mut a, stolen, .. } = theft().await;
        a.create(condition("Mine")).unwrap();
        sign_in(&a).await.unwrap();
        let (arrived, go) = a.proxy.hold(SEND);
        let client = a.client.clone();
        let work = tokio::spawn(async move { client.sign_out_everywhere_else().await });
        arrived.notified().await;
        if sent {
            a.proxy.lose_answer(SEND);
            // It then asks whether that was done. That gets no answer either.
            let (asked, _never) = a.proxy.hold("GET /account");
            go.notify_one();
            asked.notified().await;
        }
        work.abort();
        let _ = work.await;
        if killed {
            a.restart_bare();
        }
        // Nothing here has changed yet.
        assert_eq!((names(&a), a.sync_status().waiting), (["Mine", "One", "Secret"].map(String::from).into(), 1), "{sent} {killed}");
        if sent {
            // Done. The passkey finds the new key.
            ended(a.sync().await);
            ended(stolen.sync().await);
            sign_in(&a).await.unwrap();
        } else {
            sign_out_others(&a).await;
        }
        a.sync().await.unwrap();
        ended(stolen.sync().await);
        assert_eq!(names(&a), ["Mine", "One", "Secret"]);
        assert_eq!(names_on_new_phone(&server, &a).await, ["Mine", "One", "Secret"]);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_that_is_lost_is_asked_for() {
    let Theft { a, stolen, server, .. } = theft().await;
    sign_in(&a).await.unwrap();
    a.proxy.lose_answer(SEND);
    a.sign_out_everywhere_else().await.unwrap();
    assert_eq!(a.proxy.sent_to(SEND).len(), 1);
    ended(stolen.sync().await);
    // The request itself is lost: it is made again.
    let c = phone_of(&server, &a).await;
    sign_in(&c).await.unwrap();
    c.proxy.refuse(SEND, 502, json!({}), 1);
    c.sign_out_everywhere_else().await.unwrap();
    assert_eq!(c.proxy.sent_to(SEND).len(), 2);
    ended(a.sync().await);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_lies_about_the_result() {
    // It carries the request out and says that it was refused.
    for status in [400, 409, 500] {
        let Theft { server: _server, a, stolen, .. } = theft().await;
        a.create(condition("Mine")).unwrap();
        sign_in(&a).await.unwrap();
        a.proxy.change_answer(SEND, status, json!({ "code": "x", "message": "x" }));
        assert!(a.sign_out_everywhere_else().await.is_err(), "{status}");
        a.proxy.honest();
        assert_eq!(names(&a), ["Mine", "One", "Secret"]);
        ended(stolen.sync().await);
        ended(a.sync().await);
        sign_in(&a).await.unwrap();
        a.sync().await.unwrap();
        assert_eq!((names(&a), a.sync_status().waiting), (["Mine", "One", "Secret"].map(String::from).into(), 0));
    }
    // It does nothing and says that it was done: with the old state, or with the right one but for one thing.
    let Theft { server: _server, a, stolen, old, .. } = theft().await;
    a.create(condition("Mine")).unwrap();
    let before = a.fingerprint();
    sign_in(&a).await.unwrap();
    a.proxy.refuse(SEND, 200, serde_json::to_value(&old).unwrap(), 1);
    assert_tampering(a.sign_out_everywhere_else().await, "another account");
    assert_eq!((a.fingerprint(), a.sync_status().waiting), (before.clone(), 1));
    stolen.sync().await.unwrap();
    a.proxy.lie(|route, value| {
        if route == SEND {
            value["revocations"] = json!([]);
        }
    });
    assert_tampering(a.sign_out_everywhere_else().await, "not the signed one");
    assert_eq!((a.fingerprint(), a.sync_status().waiting), (before, 1), "the old keys stay until the new ones are proven");
    a.proxy.honest();
    sign_in(&a).await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Mine", "One", "Secret"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn not_on_top_of_a_false_account_or_log() {
    let Theft { server: _server, a, stolen, key, old } = theft().await;
    // Two entries that this phone has not checked yet.
    stolen.create(condition("Three")).unwrap();
    stolen.create(condition("Four")).unwrap();
    stolen.sync().await.unwrap();
    sign_in(&a).await.unwrap();
    let serve = |mut state: AccountState| {
        a.proxy.lie(move |route, value| {
            if route == "GET /account" {
                state.prf_wrap = serde_json::from_value(value["prf_wrap"].clone()).unwrap();
                *value = serde_json::to_value(&state).unwrap();
            }
        });
    };
    // An account state from before the last one this phone saw.
    let mut older = next_state(&key, &old, vec![], vec![]);
    let mut manifest: Manifest = serde_json::from_str(&older.manifest.manifest).unwrap();
    (manifest.epoch, manifest.previous) = (1, None);
    older.manifest = key.sign_manifest_v1(&manifest);
    serve(older);
    assert_tampering(a.sign_out_everywhere_else().await, "does not follow");
    // One without the agent, which nobody signed.
    let mut fewer = old.clone();
    fewer.certs.pop();
    serve(fewer);
    assert_tampering(a.sign_out_everywhere_else().await, "not the signed one");
    a.proxy.honest();

    // A log that ends early, one with a changed entry, and one that is empty.
    let cut = |f: fn(&mut Vec<Value>)| {
        a.proxy.lie(move |route, value| {
            if route == "GET /versions" {
                f(value["entries"].as_array_mut().unwrap());
            }
        });
    };
    cut(|entries| entries.clear());
    assert_tampering(a.sign_out_everywhere_else().await, "lost records");
    cut(|entries| {
        let (seq, hash) = (entries[1]["seq"].clone(), entries[1]["hash"].clone());
        entries[1] = entries[0].clone();
        (entries[1]["seq"], entries[1]["hash"]) = (seq, hash);
    });
    assert_tampering(a.sign_out_everywhere_else().await, "hash chain");
    // The right entries under other numbers: an access would seem to end later than it does.
    cut(|entries| entries.iter_mut().skip(1).for_each(|e| e["seq"] = json!(e["seq"].as_u64().unwrap() + 1)));
    assert_tampering(a.sign_out_everywhere_else().await, "hash chain");
    // The last one that this phone knows is another one.
    cut(|entries| entries[0]["hash"] = json!(EMPTY));
    assert_tampering(a.sign_out_everywhere_else().await, "changed its log");
    a.proxy.lie(|route, value| {
        if route == "GET /versions" {
            value["entries"].as_array_mut().unwrap().truncate(1);
            value["has_more"] = json!(true);
        }
    });
    assert_tampering(a.sign_out_everywhere_else().await, "does not end");
    a.proxy.honest();
    assert_eq!(a.proxy.sent_to(SEND).len(), 0, "nothing was signed on top of it");
    a.sync().await.unwrap();
    assert_eq!(a.phase(), Phase::Open);
}

#[tokio::test(flavor = "multi_thread")]
async fn not_on_top_of_a_forged_log() {
    let Theft { server, a, stolen, .. } = theft().await;
    // The account key signs a position in the log, and one more entry follows.
    connect(&server, &a, "C", &GENERAL).await;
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
    let nobody = crypto::seal_version(crypto::VersionHeader { author: id(), ..thief.header(&thief.record(condition("x"), None, RecordState::Confirmed)) }, &thief.keys["collection:general:1"], &thief.secret, b"{}").unwrap();
    let with = |sealed: SealedVersion| chained([items(3), vec![LogItem::Version { sealed }]].concat());
    let mut swapped = items(4);
    swapped.swap(0, 1);

    let fresh = phone_of(&server, &a).await;
    sign_in(&fresh).await.unwrap();
    // It belongs to the account now, but has not read the log.
    for (log, why) in [
        (chained(items(2)), "older than"),
        (chained(swapped), "not the one that the account signed"),
        (with(false_one), "bad signature"),
        (with(nobody), "unknown device"),
    ] {
        serve_log(&fresh.proxy, log);
        assert_tampering(fresh.sign_out_everywhere_else().await, why);
    }
    assert_eq!(fresh.proxy.sent_to(SEND).len(), 0);
    // Only a phone that saw the true entry can tell this one.
    sign_in(&a).await.unwrap();
    serve_log(&a.proxy, with(other));
    assert_tampering(a.sign_out_everywhere_else().await, "changed its log");
    assert_eq!(a.proxy.sent_to(SEND).len(), 0);
}

// ---- the user's other phones ----

#[tokio::test(flavor = "multi_thread")]
async fn unsent_changes_move_over() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let mut b = join(&server, &a).await;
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
    let file = attach(&b, "Scan", b"scan");
    b.offline(false);
    a.update(&two, &two_v, condition("Two, from A")).unwrap();
    a.delete_forever(&gone).await.unwrap();
    sign_out_others(&a).await;
    ended(b.sync().await);
    b.restart();
    assert_eq!(b.phase(), Phase::AccessEnded);
    assert_eq!((names(&b).len(), b.sync_status().waiting), (3, 6), "it keeps everything");
    // A sign-in that fails changes nothing.
    b.proxy.fail_after("POST /account/update", 0);
    assert!(sign_in(&b).await.is_err());
    assert_eq!((names(&b).len(), b.phase(), b.sync_status().waiting), (3, Phase::AccessEnded, 6));
    b.proxy.honest();
    let id = b.id();
    assert_eq!(sign_in(&b).await.unwrap(), State::Ready);
    assert_ne!(b.id(), id);
    // The app is killed before the first sync.
    b.restart();
    assert_eq!(b.phase(), Phase::Open);
    b.sync().await.unwrap();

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
async fn what_did_arrive_is_not_written_twice() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let one = b.create(condition("One")).unwrap();
    // The server took it, but this device never heard of that.
    b.proxy.lose_answer("POST /versions");
    assert!(b.sync().await.is_err());
    b.offline(true);
    b.update(&one.envelope.id, &one.envelope.version_id, condition("Two")).unwrap();
    b.offline(false);
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["One"]);
    sign_out_others(&a).await;
    ended(b.sync().await);
    sign_in(&b).await.unwrap();
    b.sync().await.unwrap();
    a.sync().await.unwrap();
    assert_eq!((names(&a), a.history(&one.envelope.id).unwrap().len()), (vec!["Two".into()], 2));
    assert!(b.conflicts().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_connects_again() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    let one = a.create(condition("One")).unwrap().envelope.id;
    a.create(condition("Two")).unwrap();
    a.sync().await.unwrap();
    agent.sync().await.unwrap();
    assert_eq!(names(&agent), ["One", "Two"]);
    agent.offline(true);
    agent.propose_all(vec![condition("Idea")]).unwrap();
    agent.offline(false);
    sign_out_others(&a).await;
    ended(agent.sync().await);
    let again = async |by: &Device| {
        let code = agent.begin_connect().await.unwrap();
        approve(by, &code, &GENERAL).await;
        agent.wait_for_approval().await
    };
    // Its records never go to another person's account.
    let stranger = sign_up(&server).await;
    match again(&stranger).await {
        Err(ClientError::NotAllowed(m)) => assert!(m.contains("another account"), "{m}"),
        r => panic!("{r:?}"),
    }
    again(&a).await.unwrap();
    assert_eq!((agent.state(), agent.fingerprint()), (State::Unconfirmed, None), "the user must read the words elsewhere");
    let wrong = "abandon abandon abandon abandon abandon abandon";
    assert!(matches!(agent.confirm_connection(wrong).await, Err(ClientError::Pairing(_))));
    assert_eq!((agent.state(), agent.sync_status().waiting), (State::Ready, 1), "nothing was erased");
    again(&a).await.unwrap();
    // A record of the user that the server holds back is not the agent's to write again. It cannot tell that one
    // is missing, because it sees only a part of the log anyway.
    let mut log = Rogue::new(&server, &a).await.log().await;
    log.remove(0);
    serve_log(&agent.proxy, log);
    agent.confirm_connection(&a.fingerprint().unwrap()).await.unwrap();
    agent.sync().await.unwrap();
    assert_eq!(names(&agent), ["Two"]);
    assert!(!agent.proxy.sent_to("POST /versions").iter().any(|r| r.contains(&one)));
    a.sync().await.unwrap();
    assert_eq!(a.proposals().unwrap().iter().map(|p| name_of(&p.proposed)).collect::<Vec<_>>(), ["Idea"]);
}

// ---- a server that changed its log ----

#[tokio::test(flavor = "multi_thread")]
async fn a_way_out_when_the_server_changed_its_log() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let mut b = join(&server, &a).await;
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
    // This one points to nothing, so B only lists it as a problem.
    let odd = of_a.record(crate::support::course(Some(&id())), None, RecordState::Confirmed);
    items.push(LogItem::Version { sealed: of_a.seal(&odd, head_of(&common)) });
    serve_log(&b.proxy, chained(items));
    assert_eq!(b.sync().await.unwrap().waiting, 0);
    assert_eq!(b.proxy.sent_to("POST /versions").len(), 0);
    assert_eq!(names(&b), ["From A", "One", "Sent and lost"]);
    assert_eq!(b.problems().unwrap().len(), 1);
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
    assert_restored(sign_in(&b).await);
    b.sign_out_everywhere_else().await.unwrap();
    b.sync().await.unwrap();
    assert_eq!(b.phase(), Phase::Open);
    assert!(a.sync().await.is_err());
    sign_in(&a).await.unwrap();
    a.sync().await.unwrap();
    // Everything this device knew is there again, and nothing that it had refused.
    assert_eq!((a.problems().unwrap().len(), b.problems().unwrap().len()), (0, 0));
    assert_eq!(names(&a), ["From A", "Not sent", "One", "Sent and lost"]);
    assert_eq!(names(&b), names(&a));
    assert_eq!(b.get(&lost.envelope.id).unwrap().unwrap().envelope.recorded_at, lost.envelope.recorded_at);
    assert_eq!(b.sync_status().problem, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_log_cut_short_while_a_phone_signs_in_again() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let c = join(&server, &a).await;
    // C has seen more than the account key ever signed.
    c.create(condition("Seen by C")).unwrap();
    c.sync().await.unwrap();
    for route in ["GET /account", "POST /auth/key"] {
        c.proxy.change_answer(route, 401, json!({ "code": "principal_revoked", "message": "" }));
    }
    ended(c.sync().await);
    c.proxy.honest();
    sign_in(&c).await.unwrap();
    serve_log(&c.proxy, vec![]);
    assert_tampering(c.sync().await, "lost records");
    assert_eq!(c.phase(), Phase::LogChanged);
    c.proxy.honest();
    c.sync().await.unwrap();
    assert_eq!((names(&c), c.phase()), (vec!["Seen by C".into()], Phase::Open));
}

#[tokio::test(flavor = "multi_thread")]
async fn records_that_point_to_a_deleted_one_reach_new_devices() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let reason = a.create(condition("Reason")).unwrap();
    let course = a.create(course(Some(&reason.envelope.id))).unwrap();
    a.sync().await.unwrap();
    a.delete_forever(&reason.envelope.id).await.unwrap();
    let b = join(&server, &a).await;
    assert_eq!(b.get(&course.envelope.id).unwrap(), Some(course));
    assert_eq!(b.sync_status().problem, None);
    // One that never existed is another matter.
    let rogue = Rogue::new(&server, &b).await;
    let odd = rogue.record(crate::support::course(Some(&id())), None, RecordState::Confirmed);
    assert_eq!(rogue.push(&rogue.seal(&odd, seen_nothing())).await["status"], "accepted");
    a.sync().await.unwrap();
    assert_eq!(a.problems().unwrap().len(), 1);
}
