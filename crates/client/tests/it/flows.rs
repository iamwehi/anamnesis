//! What users do, on several devices.
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_server::test_support::TestServer;
use std::time::Duration;

const PRF: [u8; 32] = [42; 32];

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_an_agent_and_a_recovery() {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "Phone", None).await;
    assert_eq!(account.recovery_words.split(' ').count(), 24);
    assert_eq!(Some(&account.fingerprint), a.fingerprint().as_ref());
    a.create(condition("Asthma")).unwrap();
    a.create(sensitive("Depression")).unwrap();
    a.sync().await.unwrap();

    let b = join(&server, &a, "Tablet").await;
    assert_eq!(names(&b), ["Asthma", "Depression"]);

    let agent = connect(&server, &b, "Helper", &GENERAL).await;
    assert_eq!(names(&agent), ["Asthma"], "an agent sees only what it was granted");
    assert_eq!(agent.fingerprint(), None, "an agent must not repeat the words by itself");

    let c = Device::new(&server, "New phone").await;
    c.unlock_with_recovery(&account.recovery_words).await.unwrap();
    assert_eq!(c.state(), State::Ready);
    c.sync().await.unwrap();
    assert_eq!(names(&c), ["Asthma", "Depression"]);
    assert_eq!(c.fingerprint(), a.fingerprint());

    a.sync().await.unwrap();
    let list: Vec<_> = a.principals().unwrap().into_iter().map(|p| (p.name, p.is_agent, p.is_this_device)).collect();
    let expected = [("Phone", false, true), ("Tablet", false, false), ("Helper", true, false), ("New phone", false, false)];
    assert_eq!(list, expected.map(|(n, x, y)| (n.to_owned(), x, y)));
}

#[tokio::test(flavor = "multi_thread")]
async fn offline_edits_conflict_and_the_user_picks() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let first = a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();
    let b = join(&server, &a, "B").await;
    let id = first.envelope.id.as_str();

    a.offline(true);
    b.offline(true);
    a.update(id, &first.envelope.version_id, condition("Asthma, from A")).unwrap();
    let b1 = b.update(id, &first.envelope.version_id, condition("Asthma, from B")).unwrap();
    // A second edit on top belongs to the same conflict.
    let b2 = b.update(id, &b1.envelope.version_id, condition("Asthma, again from B")).unwrap();
    b.create(condition("Eczema")).unwrap();
    assert!(matches!(a.sync().await, Err(ClientError::Offline)));
    assert_eq!(a.sync_status().waiting, 1);

    a.offline(false);
    b.offline(false);
    a.sync().await.unwrap();
    let status = b.sync().await.unwrap();
    assert_eq!((status.conflicts, status.waiting), (1, 0));
    // The server's version is current, nothing is lost, and nothing was merged.
    assert_eq!(names(&b), ["Asthma, from A", "Eczema"]);
    let conflicts = b.conflicts().unwrap();
    assert_eq!(conflicts.len(), 1);
    assert_eq!((name_of(&conflicts[0].mine), name_of(&conflicts[0].theirs)), ("Asthma, again from B", "Asthma, from A"));

    let (mine, theirs) = (&conflicts[0].mine.envelope.version_id, &conflicts[0].theirs.envelope.version_id);
    assert_eq!(mine, &b2.envelope.version_id);
    // Neither side may be one that the user did not see.
    for (mine, theirs) in [("something else", theirs.as_str()), (mine, "something else"), (&b1.envelope.version_id, theirs), (theirs, mine)] {
        assert!(matches!(b.resolve_conflict(id, mine, theirs, true), Err(ClientError::Conflict)));
        assert!(matches!(b.resolve_conflict(id, mine, theirs, false), Err(ClientError::Conflict)));
    }
    // A newer "theirs" arrives while the user looks at the older one.
    let newer = a.update(id, theirs, condition("Asthma, later from A")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    assert!(matches!(b.resolve_conflict(id, mine, theirs, true), Err(ClientError::Conflict)));
    assert_eq!(b.conflicts().unwrap()[0].theirs, newer);
    b.resolve_conflict(id, mine, &newer.envelope.version_id, true).unwrap();
    assert_eq!(b.sync().await.unwrap().conflicts, 0);
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Asthma, again from B", "Eczema"]);
    assert_eq!(a.history(id).unwrap().len(), 4);

    // Keeping theirs writes nothing.
    let now = a.get(id).unwrap().unwrap().envelope.version_id;
    a.update(id, &now, condition("one")).unwrap();
    b.update(id, &now, condition("two")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    let both = b.conflicts().unwrap().remove(0);
    b.resolve_conflict(id, &both.mine.envelope.version_id, &both.theirs.envelope.version_id, false).unwrap();
    assert_eq!(b.sync().await.unwrap(), SyncStatus { last_synced: b.sync_status().last_synced, ..Default::default() });
    assert_eq!(b.history(id).unwrap().len(), 5);
    assert!(matches!(b.update(id, &now, condition("late")), Err(ClientError::Conflict)), "rule 3: based on an old version");
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_only_propose() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let fact = a.create(condition("Asthma")).unwrap();
    let id = fact.envelope.id.as_str();
    a.sync().await.unwrap();
    let agent = connect(&server, &a, "Helper", &GENERAL).await;

    // What an agent may not do.
    assert!(matches!(agent.create(condition("Gout")), Err(ClientError::NotAllowed(_))));
    assert!(matches!(agent.update(id, &fact.envelope.version_id, condition("Gout")), Err(ClientError::NotAllowed(_))));
    assert!(matches!(agent.propose_all(vec![sensitive("Gout")]), Err(ClientError::NotAllowed(_))));
    assert!(matches!(agent.mark_error(id, &fact.envelope.version_id), Err(ClientError::NotAllowed(_))));
    assert!(matches!(agent.delete_forever(id).await, Err(ClientError::NotAllowed(_))));
    assert!(matches!(agent.session_token().await, Err(ClientError::NotAllowed(_))));

    let made = agent.propose_all(vec![condition("Gout"), condition("Flu")]).unwrap();
    agent.propose_edit(id, &fact.envelope.version_id, condition("Severe asthma")).unwrap();
    assert!(matches!(agent.accept(reviewed(&made[0])), Err(ClientError::NotAllowed(_))));
    agent.sync().await.unwrap();
    a.sync().await.unwrap();

    assert_eq!(names(&a), ["Asthma"], "a proposal is not a fact");
    let waiting = a.proposals().unwrap();
    assert_eq!(waiting.iter().map(|p| name_of(&p.proposed)).collect::<Vec<_>>(), ["Gout", "Flu", "Severe asthma"]);
    assert!(waiting.iter().all(|p| p.author_is_agent && p.author_name == "Helper"));
    assert_eq!(waiting[2].current.as_ref().map(name_of), Some("Asthma"));

    let edited = condition("Gout, left foot").body;
    a.accept(Reviewed { edited: Some(edited), ..reviewed(&made[0]) }).unwrap();
    a.reject(&made[1].envelope.id, &made[1].envelope.version_id).unwrap();
    a.accept(reviewed(&waiting[2].proposed)).unwrap();
    a.sync().await.unwrap();
    agent.sync().await.unwrap();
    for device in [&a, &agent] {
        assert_eq!(names(device), ["Gout, left foot", "Severe asthma"]);
        assert!(device.proposals().unwrap().is_empty());
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn proposals_that_need_each_other() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let made = agent.propose_all(vec![course(None), start("@0")]).unwrap();
    assert!(agent.propose_all(vec![start("@0")]).is_err(), "nothing earlier to refer to");
    agent.sync().await.unwrap();
    a.sync().await.unwrap();
    let ids: Vec<_> = made.iter().map(|r| r.envelope.id.clone()).collect();

    assert_eq!(a.missing_references(&ids[1]).unwrap(), [ids[0].clone()]);
    match a.accept(reviewed(&made[1])) {
        Err(ClientError::NotAllowed(m)) => assert!(m.contains(&ids[0]) && m.contains("course"), "{m}"),
        r => panic!("{r:?}"),
    }
    assert!(a.accept_all(&[reviewed(&made[1])]).is_err());
    assert!(a.accept_all(&[reviewed(&made[0]), Reviewed { id: id(), ..reviewed(&made[1]) }]).is_err());
    assert_eq!(a.proposals().unwrap().len(), 2, "all or nothing");

    let reversed: Vec<_> = made.iter().rev().map(reviewed).collect();
    let accepted = a.accept_all(&reversed).unwrap();
    assert_eq!(accepted.iter().map(|r| r.envelope.id.clone()).collect::<Vec<_>>(), ids);
    assert!(a.proposals().unwrap().is_empty());
    a.sync().await.unwrap();
    assert_eq!(a.sync_status().problem, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn drafts_are_all_or_nothing() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let made = a.create_all(vec![condition("Pain"), course(Some("@0")), start("@1")]).unwrap();
    let Body::Course { value } = &made[1].body else { panic!() };
    assert_eq!(value.reasons, [made[0].envelope.id.clone()]);

    let waiting = a.sync_status().waiting;
    assert!(matches!(a.create_all(vec![condition("Good"), condition(" ")]), Err(ClientError::Rules(_))));
    assert!(matches!(a.create_all(vec![condition("Good"), start(&id())]), Err(ClientError::Rules(_))));
    assert!(matches!(a.create_all(vec![start("@0")]), Err(ClientError::Input(_))));
    assert_eq!((names(&a), a.sync_status().waiting), (vec!["Pain".to_owned()], waiting));
}

#[tokio::test(flavor = "multi_thread")]
async fn revoking_replaces_the_keys() {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    a.create(condition("Old")).unwrap();
    a.sync().await.unwrap();
    agent.sync().await.unwrap();

    // B wrote this before the keys changed and has not uploaded it (security rule 14).
    b.create(condition("Written before")).unwrap();
    a.revoke(&agent.id()).await.unwrap();
    let ended: Vec<_> = a.principals().unwrap().into_iter().map(|p| (p.name, p.ended)).collect();
    assert_eq!(ended, [("A", false), ("B", false), ("Helper", true)].map(|(n, e)| (n.to_owned(), e)));
    a.create(condition("New")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    a.sync().await.unwrap();
    for device in [&a, &b] {
        assert_eq!(names(device), ["New", "Old", "Written before"]);
        assert_eq!((device.sync_status().waiting, device.sync_status().problem), (0, None));
    }
    assert!(matches!(agent.sync().await, Err(ClientError::SignedOut)));

    // Everything written since is under the new key.
    let rogue = Rogue::new(&server, &a).await;
    let versions: Vec<_> = rogue.log().await.iter().map(|e| sealed_of(e).key_version).collect();
    assert_eq!(versions, [1, 2, 2]);
    // Only what the agent could read was replaced.
    let manifest: anamnesis_protocol::Manifest = serde_json::from_str(&rogue.state.manifest.manifest).unwrap();
    assert_eq!([manifest.keys["general"].len(), manifest.keys["sensitive"].len()], [2, 1]);
    assert!(!rogue.state.wrapped_keys.iter().any(|w| w.purpose == "collection:general:2" && w.principal == agent_id(&agent)));

    a.revoke(&b.id()).await.unwrap();
    assert!(matches!(a.revoke(&a.id()).await, Err(ClientError::NotAllowed(_))));
    let c = Device::new(&server, "C").await;
    c.unlock_with_recovery(&account.recovery_words).await.unwrap();
    c.sync().await.unwrap();
    assert_eq!(names(&c), ["New", "Old", "Written before"]);
}
fn agent_id(agent: &Device) -> String {
    agent.id()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_passkey_with_prf_opens_the_account_on_a_fresh_device() {
    let server = TestServer::start().await;
    let (a, passkey, account) = sign_up(&server, "A", Some(PRF)).await;
    a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();

    let b = Device::new(&server, "B").await;
    assert_eq!(sign_in(&b, &passkey).await.unwrap(), State::Ready);
    b.sync().await.unwrap();
    assert_eq!(names(&b), ["Asthma"]);

    // After every key was replaced, a third device still gets them all.
    a.revoke(&b.id()).await.unwrap();
    a.create(condition("After the rotation")).unwrap();
    a.sync().await.unwrap();
    let c = Device::new(&server, "C").await;
    assert_eq!(sign_in(&c, &passkey).await.unwrap(), State::Ready);
    c.create(condition("From C")).unwrap();
    c.sync().await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(names(&c), ["After the rotation", "Asthma", "From C"]);
    assert_eq!(names(&a), names(&c));

    // Another PRF output does not open it, and the recovery key does.
    let wrong = Passkey { key: passkey.key, prf: Some([1; 32]) };
    let d = Device::new(&server, "D").await;
    assert_eq!(sign_in(&d, &wrong).await.unwrap(), State::SignedInLocked);
    assert!(matches!(d.list(RecordKind::Condition), Err(ClientError::SignedOut)));
    d.unlock_with_recovery(&account.recovery_words).await.unwrap();
    assert_eq!(d.state(), State::Ready);

    // Nothing that opens the account was ever sent.
    use base64::Engine;
    let encoded = base64::prelude::BASE64_URL_SAFE_NO_PAD.encode(PRF);
    for device in [&a, &b, &c, &d] {
        for request in device.proxy.sent.lock().unwrap().iter() {
            for secret in [encoded.as_str(), "Asthma", "rotation", &account.recovery_words] {
                assert!(!request.contains(secret), "{} was sent", secret);
            }
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_passkey_without_prf_learns_it_at_the_recovery() {
    let server = TestServer::start().await;
    let (_a, mut passkey, account) = sign_up(&server, "A", None).await;
    passkey.prf = Some(PRF);
    let b = Device::new(&server, "B").await;
    assert_eq!(sign_in(&b, &passkey).await.unwrap(), State::SignedInLocked);
    assert!(matches!(b.unlock_with_recovery("not the words").await, Err(ClientError::Input(_))));
    b.unlock_with_recovery(&account.recovery_words).await.unwrap();
    // The next device needs no words.
    let c = Device::new(&server, "C").await;
    assert_eq!(sign_in(&c, &passkey).await.unwrap(), State::Ready);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_is_lost_or_doubled_in_a_crash() {
    let server = TestServer::start().await;
    let (mut a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    // Written, never sent.
    let one = a.create(condition("One")).unwrap();
    a.restart();
    assert_eq!((names(&a), a.sync_status().waiting), (vec!["One".to_owned()], 1));
    // Sent and stored, but the answer never came, and then a crash.
    a.proxy.lose_answer("POST /versions");
    assert!(matches!(a.sync().await, Err(ClientError::Offline)));
    a.restart();
    assert_eq!(a.sync_status().waiting, 1);
    // An edit made before the next sync builds on the version that did arrive.
    a.update(&one.envelope.id, &one.envelope.version_id, condition("One, edited")).unwrap();
    let status = a.sync().await.unwrap();
    assert_eq!((status.waiting, status.conflicts, status.problem), (0, 0, None));
    b.sync().await.unwrap();
    assert_eq!(names(&b), ["One, edited"]);
    assert_eq!(b.history(&one.envelope.id).unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_answer_lost_at_sign_up() {
    let server = TestServer::start().await;
    let device = Device::new(&server, "A").await;
    device.proxy.lose_answer("PUT /account");
    let request = device.begin_sign_up().await.unwrap();
    let start = anamnesis_protocol::PasskeyStart { ceremony: request.ceremony.clone(), options: serde_json::from_str(&request.options_json).unwrap() };
    let (_, credential) = anamnesis_server::test_support::SoftPasskey::register(&start, &server.url);
    device.finish_sign_up(&request.ceremony, &credential.to_string()).await.unwrap();
    device.create(condition("Asthma")).unwrap();
    device.sync().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn two_devices_change_the_account_at_once() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let one = connect(&server, &a, "One", &GENERAL).await;
    let two = connect(&server, &a, "Two", &GENERAL).await;
    // A's change waits on the way while B's gets through.
    let (reached, open) = a.proxy.hold("POST /account/update");
    let (client, gone) = (a.client.clone(), one.id());
    let revoke = tokio::spawn(async move { client.revoke(&gone).await });
    reached.notified().await;
    b.revoke(&two.id()).await.unwrap();
    open.notify_one();
    revoke.await.unwrap().unwrap();

    a.create(condition("After both")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    assert_eq!(names(&b), ["After both"]);
    assert_eq!(b.principals().unwrap().iter().filter(|p| p.ended).count(), 2);
    // Security rule 3: nothing from the refused try was sent again.
    let sent = a.proxy.sent_to("POST /account/update");
    assert_eq!(sent.len(), 2);
    let sealed = |request: &str| -> Vec<String> {
        let update: anamnesis_protocol::AccountUpdate = serde_json::from_str(&request[request.find('{').unwrap()..]).unwrap();
        assert!(!update.wrapped_keys.is_empty());
        update.wrapped_keys.into_iter().map(|w| w.sealed).collect()
    };
    let first = sealed(&sent[0]);
    assert!(sealed(&sent[1]).iter().all(|w| !first.contains(w)));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_key_replaced_during_an_upload() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    b.create(condition("On the way")).unwrap();
    let (reached, open) = b.proxy.hold("POST /versions");
    let client = b.client.clone();
    let sync = tokio::spawn(async move { client.sync().await });
    reached.notified().await;
    a.revoke(&agent.id()).await.unwrap();
    open.notify_one();
    let status = sync.await.unwrap().unwrap();
    assert_eq!((status.waiting, status.problem), (0, None));
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["On the way"]);
    assert_eq!(b.proxy.sent_to("POST /versions").len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_for_ever() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let file = FileData { name: "scan.png".into(), media_type: "image/png".into(), data: b"a picture".to_vec() };
    let document = a.attach_document("Letter", "letter", Collection::General, vec![file]).unwrap();
    let kept = a.create(condition("Kept")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    agent.sync().await.unwrap();
    let id = document.envelope.id.as_str();
    assert_eq!(b.document_file(id, 0).await.unwrap(), b"a picture");
    assert!(matches!(b.document_file(id, 1).await, Err(ClientError::NotFound)));
    let blobs = || std::fs::read_dir(server.blob_dir()).into_iter().flatten().count();
    assert!(blobs() > 0);

    // B has an edit waiting. The deletion wins.
    b.mark_error(id, &document.envelope.version_id).unwrap();
    a.delete_forever(id).await.unwrap();
    assert!(a.history(id).unwrap().is_empty());
    for device in [&b, &agent] {
        let status = device.sync().await.unwrap();
        assert_eq!((status.waiting, status.problem), (0, None));
        assert!(device.get(id).unwrap().is_none() && device.history(id).unwrap().is_empty());
        assert!(matches!(device.document_file(id, 0).await, Err(ClientError::NotFound)));
        assert_eq!(names(device), ["Kept"]);
    }
    // A device that comes later sees a log with holes and accepts them.
    let c = join(&server, &a, "C").await;
    assert_eq!(names(&c), ["Kept"]);
    assert_eq!(c.sync_status().problem, None);

    // Never uploaded: works without a network.
    let local = a.create(condition("Local")).unwrap();
    a.offline(true);
    a.delete_forever(&local.envelope.id).await.unwrap();
    assert!(matches!(a.delete_forever(&kept.envelope.id).await, Err(ClientError::Offline)));
    assert_eq!(names(&a), ["Kept"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scan_is_a_proposal() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let file = || FileData { name: "scan.pdf".into(), media_type: "application/pdf".into(), data: b"%PDF".to_vec() };
    let details = |title: &str| Document {
        kind: "letter".into(),
        title: Some(title.into()),
        issued_at: None,
        issuer: None,
        language: Some("en".into()),
        files: vec![],
        pages: Some(1),
        expires_at: None,
        text: Some("Take ibuprofen".into()),
    };
    let records = vec![(course(None).body, None), (start("@0").body, Some("check the dose".into()))];
    let scan = ScanDraft { collection: Collection::General, details: details("Letter from the clinic"), records };
    let (document, proposals) = a.store_scan(vec![file()], scan).unwrap();
    let id = document.envelope.id.clone();
    assert_eq!(proposals.len(), 3);
    assert!(a.list(RecordKind::Course).unwrap().is_empty());
    assert_eq!(a.list(RecordKind::Document).unwrap(), [document]);
    assert!(proposals[1..].iter().all(|p| p.envelope.source.kind == SourceKind::AiScan && p.envelope.documents == [id.clone()]));

    let all: Vec<_> = proposals.iter().map(reviewed).collect();
    a.accept_all(&all).unwrap();
    a.sync().await.unwrap();
    let b = join(&server, &a, "B").await;
    assert_eq!(b.sync_status().problem, None);
    let course = &b.list(RecordKind::Course).unwrap()[0];
    assert_eq!((course.envelope.source.kind, &course.envelope.documents), (SourceKind::AiScan, &vec![id.clone()]));
    assert_eq!(b.search("CLINIC letter").unwrap().len(), 1);
    assert_eq!(b.document_file(&id, 0).await.unwrap(), b"%PDF");

    // A record that breaks a rule leaves nothing behind, not even the file.
    let waiting = a.sync_status().waiting;
    let bad = ScanDraft { collection: Collection::General, details: details("Another"), records: vec![(condition(" ").body, None)] };
    assert!(matches!(a.store_scan(vec![file()], bad), Err(ClientError::Rules(_))));
    assert_eq!((a.list(RecordKind::Document).unwrap().len(), a.sync_status().waiting), (1, waiting));
}

#[tokio::test(flavor = "multi_thread")]
async fn the_database_is_encrypted_and_its_key_is_never_replaced() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    a.create(condition("Asthma")).unwrap();
    let bytes = a.database();
    assert!(bytes.len() > 4096 && !bytes.starts_with(b"SQLite format 3"));
    for text in ["Asthma", "Condition", "CREATE TABLE", "general"] {
        assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()), "{text} is readable on disk");
    }
    let key = a.secure.get("db_key").unwrap().unwrap();
    a.secure.remove("db_key").unwrap();
    assert!(matches!(a.try_open(), Err(ClientError::Unreadable(_))));
    assert_eq!(a.secure.get("db_key").unwrap(), None);
    a.secure.set("db_key", &[1; 32]).unwrap();
    assert!(matches!(a.try_open(), Err(ClientError::Unreadable(_))));
    a.secure.set("db_key", &key).unwrap();
    assert_eq!(names(&a.try_open().unwrap()), ["Asthma"]);

    a.disconnect().await.unwrap();
    assert_eq!(a.state(), State::NoAccount);
    assert!(a.database().is_empty());
    for name in ["principal", "account_key", "session", "join", "db_key"] {
        assert_eq!(a.secure.get(name).unwrap(), None, "{name} was left behind");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_the_account() {
    let server = TestServer::start().await;
    let (a, passkey, account) = sign_up(&server, "A", Some(PRF)).await;
    let b = join(&server, &a, "B").await;
    a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    let date = a.delete_account().await.unwrap();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    let days = (date as f64 - now as f64) / 86_400_000.0;
    assert!((6.9..7.1).contains(&days), "{days}");
    assert_eq!(a.delete_account().await.unwrap(), date, "asking again does not move it");
    // Both keep their records and know the date, also after a restart. Nobody else gets in.
    let sync = b.sync().await;
    assert!(matches!(&sync, Err(ClientError::NotAllowed(m)) if m.contains("being deleted")), "{sync:?}");
    let mut b = b;
    b.restart();
    for device in [&a, &b] {
        assert_eq!((device.phase(), device.state()), (Phase::Closing { erase_at: date }, State::Ready));
        assert_eq!(names(device), ["Asthma"]);
    }
    let c = Device::new(&server, "C").await;
    assert!(sign_in(&c, &passkey).await.is_err());
    assert_eq!(c.phase(), Phase::Closing { erase_at: date });
    assert!(matches!(c.unlock_with_recovery(&account.recovery_words).await, Err(ClientError::NotAllowed(_))));

    // Only the right words cancel it.
    let (_other, _, stranger) = sign_up(&server, "Other", None).await;
    assert!(matches!(b.cancel_deletion("no words").await, Err(ClientError::Input(_))));
    assert!(matches!(b.cancel_deletion(&stranger.recovery_words).await, Err(ClientError::NotAllowed(_))));
    c.cancel_deletion(&account.recovery_words).await.unwrap();
    assert_eq!(b.phase(), Phase::Closing { erase_at: date }, "B has not heard");
    b.sync().await.unwrap();
    assert_eq!(b.phase(), Phase::Open);

    // The second time nobody cancels it.
    b.delete_account().await.unwrap();
    server.advance_clock(Duration::from_secs(7 * 86_400 + 60));
    server.clean_up().await;
    assert!(matches!(a.sync().await, Err(ClientError::SignedOut)));
    assert_eq!((a.phase(), names(&a)), (Phase::AccessEnded, vec!["Asthma".to_owned()]));
    assert!(c.unlock_with_recovery(&account.recovery_words).await.is_err());
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_the_account_at_once() {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "A", None).await;
    let (other, _, stranger) = sign_up(&server, "Other", None).await;
    assert!(matches!(a.delete_account_now(&stranger.recovery_words).await, Err(ClientError::NotAllowed(_))));
    other.sync().await.unwrap();
    a.delete_account().await.unwrap();
    a.delete_account_now(&account.recovery_words).await.unwrap();
    assert_eq!((a.state(), a.phase()), (State::NoAccount, Phase::Open));
    assert!(Device::new(&server, "B").await.unlock_with_recovery(&account.recovery_words).await.is_err());
}

/// Counts notifications since the last call.
fn count_changes(client: &Client) -> impl Fn() -> usize {
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering::SeqCst}};
    let count = Arc::new(AtomicUsize::new(0));
    let c = count.clone();
    client.set_on_change(move || {
        c.fetch_add(1, SeqCst);
    });
    move || count.swap(0, SeqCst)
}

#[tokio::test(flavor = "multi_thread")]
async fn only_real_changes_are_announced() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let one = a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    let changes = count_changes(&b);
    let quiet = async |when: &str| {
        for _ in 0..3 {
            let _ = b.sync().await;
        }
        assert_eq!(changes(), 0, "{when}");
    };
    let before = b.sync_status().last_synced;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    quiet("nothing happened").await;
    assert!(b.sync_status().last_synced > before);

    // A record, a proposal, and a new member.
    a.create(condition("Two")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    assert_eq!(changes(), 1);
    agent.propose_all(vec![condition("Three")]).unwrap();
    agent.sync().await.unwrap();
    b.sync().await.unwrap();
    assert_eq!(changes(), 1);
    a.revoke(&agent.id()).await.unwrap();
    b.sync().await.unwrap();
    assert_eq!(changes(), 1);
    quiet("after changes").await;

    // A conflict: once for the edit here, once for the conflict.
    let id = one.envelope.id.as_str();
    a.update(id, &one.envelope.version_id, condition("x")).unwrap();
    a.sync().await.unwrap();
    b.update(id, &one.envelope.version_id, condition("y")).unwrap();
    assert_eq!(changes(), 1);
    b.sync().await.unwrap();
    assert_eq!(changes(), 1);
    quiet("with an open conflict").await;

    // A failure is announced once, and so is its end.
    b.offline(true);
    quiet("offline").await;
    b.offline(false);
    a.create(condition("Four")).unwrap();
    a.sync().await.unwrap();
    serve_log(&b.proxy, vec![]);
    assert!(b.sync().await.is_err());
    assert_eq!(changes(), 1);
    quiet("the same failure").await;
    b.proxy.honest();
    b.sync().await.unwrap();
    assert_eq!(changes(), 1);

    // An upload that the server keeps refusing.
    b.proxy.lie(|route, value| {
        if route == "POST /versions" {
            value["results"][0]["outcome"] = serde_json::json!({ "status": "refused", "reason": "storage_full" });
        } else if route == "GET /versions" {
            // The real server took it. Hide that.
            value["entries"].as_array_mut().unwrap().truncate(1);
        }
    });
    b.create(condition("Five")).unwrap();
    b.sync().await.unwrap();
    assert!(b.sync_status().problem.is_some());
    changes();
    quiet("refused again").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_a_join() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = Device::new(&server, "B").await;
    let code = b.begin_join().await.unwrap();
    // While it waits between two questions, and while a question is on the way.
    for on_the_way in [false, true] {
        let code = if on_the_way { b.begin_join().await.unwrap() } else { code.clone() };
        let pairing = a.preview_pairing(&code).await.unwrap().pairing;
        let (reached, _open) = if on_the_way { b.proxy.hold(&format!("GET /pairings/{pairing}")) } else { Default::default() };
        let client = b.client.clone();
        let wait = tokio::spawn(async move { client.wait_for_approval().await });
        if on_the_way {
            reached.notified().await;
        } else {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        }
        b.cancel_join().unwrap();
        let result = tokio::time::timeout(std::time::Duration::from_millis(500), wait).await.expect("it returns at once").unwrap();
        assert!(matches!(result, Err(ClientError::Pairing(m)) if m == "was cancelled"));
        assert_eq!((b.pending_join().unwrap(), b.secure.get("join").unwrap(), b.state()), (None, None, State::NoAccount));
    }
    b.cancel_join().unwrap();
    assert!(matches!(b.wait_for_approval().await, Err(ClientError::Pairing(_))));

    // Approved but not confirmed: gone too. Confirmed: it is no longer a join.
    let code = b.begin_join().await.unwrap();
    approve(&a, &code, &[]).await;
    b.wait_for_approval().await.unwrap();
    b.cancel_join().unwrap();
    assert_eq!((b.state(), b.fingerprint()), (State::NoAccount, None));
    let c = join(&server, &a, "C").await;
    c.cancel_join().unwrap();
    assert_eq!(c.state(), State::Ready);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_restart_while_waiting_for_approval() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let mut b = Device::new(&server, "B").await;
    assert_eq!(b.pending_join().unwrap(), None);
    let code = b.begin_join().await.unwrap();
    b.restart_bare();
    assert_eq!(b.pending_join().unwrap(), Some(code.clone()));
    approve(&a, &code, &[]).await;
    b.restart_bare();
    b.wait_for_approval().await.unwrap();
    assert_eq!(b.pending_join().unwrap(), None);
    b.restart_bare();
    assert_eq!(b.state(), State::Unconfirmed);
    b.confirm_join().await.unwrap();
    assert_eq!(b.status().unwrap().me.unwrap().name, "B");
}

#[tokio::test(flavor = "multi_thread")]
async fn pairing_that_does_not_end_in_approval() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let mut agent = Device::new(&server, "Helper").await;
    let code = agent.begin_connect().await.unwrap();
    // The wait survives a restart.
    agent.restart();
    let preview = a.preview_pairing(&code.to_lowercase().replace('-', " ")).await.unwrap();
    assert_eq!((preview.is_agent, preview.name.as_str(), &preview.code), (true, "Helper", &code));
    let twice = [GENERAL[0].clone(), GENERAL[0].clone()];
    for (grants, until) in [(&[][..], None), (&twice[..], None), (&GENERAL[..], Some(1))] {
        assert!(matches!(a.approve_pairing(&preview.pairing, grants, until).await, Err(ClientError::Input(_))));
    }
    a.decline_pairing(&preview.pairing).await.unwrap();
    assert!(matches!(agent.wait_for_approval().await, Err(ClientError::Pairing(_))));
    assert_eq!(agent.state(), State::NoAccount);
    assert!(matches!(a.preview_pairing("ABC").await, Err(ClientError::Input(_))));
}

#[tokio::test(flavor = "multi_thread")]
async fn adding_a_passkey() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();
    // With a PRF result at once, with one that is lost on the way, and without one.
    for (prf, lost, unlocks) in [(Some(PRF), false, true), (Some([9; 32]), true, false), (None, false, false)] {
        let request = a.begin_add_passkey().await.unwrap();
        let (mut passkey, answer) = new_passkey(&server, &request, prf);
        if lost {
            a.proxy.lose_answer("POST /account/update");
        }
        assert_eq!(a.finish_add_passkey(&request.ceremony, &answer).await.unwrap(), unlocks);
        let state = if unlocks || lost { State::Ready } else { State::SignedInLocked };
        let b = Device::new(&server, "B").await;
        assert_eq!(sign_in(&b, &passkey).await.unwrap(), state);
        if state == State::SignedInLocked {
            // Signing in with it on this device teaches it.
            passkey.prf = Some([5; 32]);
            assert_eq!(sign_in(&a, &passkey).await.unwrap(), State::Ready);
            let c = Device::new(&server, "C").await;
            assert_eq!(sign_in(&c, &passkey).await.unwrap(), State::Ready);
            c.sync().await.unwrap();
            assert_eq!(names(&c), ["Asthma"]);
        }
        assert!(matches!(a.finish_add_passkey(&request.ceremony, &answer).await, Err(ClientError::NotAllowed(_))), "used up");
    }
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    assert!(matches!(agent.begin_add_passkey().await, Err(ClientError::NotAllowed(_))));
    assert!(matches!(Device::new(&server, "New").await.begin_add_passkey().await, Err(ClientError::SignedOut)));
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_the_account_with_only_a_passkey() {
    let server = TestServer::start().await;
    let (a, passkey, _) = sign_up(&server, "A", None).await;
    // The phone is gone, and so are the words.
    let b = Device::new(&server, "B").await;
    assert!(matches!(b.delete_account().await, Err(ClientError::SignedOut)));
    assert_eq!(sign_in(&b, &passkey).await.unwrap(), State::SignedInLocked);
    server.advance_clock(Duration::from_secs(301));
    match b.delete_account().await {
        Err(ClientError::NotAllowed(m)) => assert!(m.contains("sign in with your passkey again"), "{m}"),
        r => panic!("{r:?}"),
    }
    assert_eq!(b.state(), State::SignedInLocked, "nothing was erased");
    a.sync().await.unwrap();
    sign_in(&b, &passkey).await.unwrap();
    let erase_at = b.delete_account().await.unwrap();
    assert!(a.sync().await.is_err());
    assert_eq!((a.phase(), b.phase()), (Phase::Closing { erase_at }, Phase::Closing { erase_at }));
    assert!(sign_in(&b, &passkey).await.is_err());
}
