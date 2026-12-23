//! One test or more for each security rule in docs/contracts.md. The attacker controls the server,
//! and sometimes also an agent. Numbers are the rules'.
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto::{self as crypto, AccountKey, CollectionKey, PrincipalSecret};
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde_json::{Value, json};

fn state_of(value: &Value) -> AccountState {
    serde_json::from_value(value.clone()).unwrap()
}
/// Changes every account state that this client is given.
fn lie_about_account(proxy: &Proxy, change: impl Fn(&mut AccountState) + Send + 'static) {
    proxy.lie(move |route, value| {
        if route.ends_with("/account") || route.ends_with("/account/update") {
            let mut state = state_of(value);
            change(&mut state);
            *value = serde_json::to_value(state).unwrap();
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_1_keys_without_the_accounts_signature() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let rogue = Rogue::new(&server, &b).await;
    a.revoke(&agent.id()).await.unwrap();

    // The server gives B a new key that the server knows. B would encrypt to it.
    let (evil, known) = (AccountKey::generate(), CollectionKey::generate());
    let (account, id, kem) = (rogue.account.clone(), b.id(), rogue.secret.kem_public());
    let own = PrincipalSecret::from_bytes(rogue.secret.to_bytes());
    lie_about_account(&b.proxy, move |state| {
        for w in state.wrapped_keys.iter_mut().filter(|w| w.principal == id && w.purpose == "collection:general:2") {
            *w = evil.wrap_key(&account, &id, &kem, &w.purpose, &known.to_bytes()).unwrap();
        }
    });
    b.create(condition("Secret")).unwrap();
    assert_tampering(b.sync().await, "held back");
    // Nor one that B "sealed itself" (rule 2): only the recovery copy may be like that.
    let id = b.id();
    let account = rogue.account.clone();
    lie_about_account(&b.proxy, move |state| {
        for w in state.wrapped_keys.iter_mut().filter(|w| w.principal == id && w.purpose == "collection:general:2") {
            *w = own.self_wrap_key(&account, &id, &w.purpose, &[7; 32]).unwrap();
        }
    });
    assert_tampering(b.sync().await, "held back");
    assert!(b.proxy.sent_to("POST /versions").is_empty());

    b.proxy.honest();
    b.sync().await.unwrap();
    assert_eq!(b.sync_status().problem, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_2_recovery_into_another_account() {
    let server = TestServer::start().await;
    let (_a, _, account) = sign_up(&server, "A", None).await;
    let c = Device::new(&server, "C").await;
    lie_about_account(&c.proxy, |state| state.account_sign_public = AccountKey::generate().sign_public());
    assert_tampering(c.unlock_with_recovery(&account.recovery_words).await, "another account");
    assert_eq!(c.state(), State::NoAccount);
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_3_an_old_or_incomplete_account() {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    b.sync().await.unwrap();
    let old = Rogue::new(&server, &b).await.state;
    a.revoke(&agent.id()).await.unwrap();
    b.sync().await.unwrap();

    // The state from before the revocation: the agent would have access again.
    let before = old.clone();
    lie_about_account(&b.proxy, move |state| *state = before.clone());
    assert_tampering(b.sync().await, "does not follow");
    let before = old;
    lie_about_account(&b.proxy, move |state| {
        // The newest signature with the older lists.
        let manifest = state.manifest.clone();
        *state = AccountState { manifest, ..before.clone() };
    });
    assert_tampering(b.sync().await, "not the signed one");
    lie_about_account(&b.proxy, |state| state.revocations.clear());
    assert_tampering(b.sync().await, "not the signed one");
    lie_about_account(&b.proxy, |state| {
        state.certs.pop();
    });
    assert_tampering(b.sync().await, "not the signed one");
    // The same for a device that knows nothing yet.
    let c = Device::new(&server, "C").await;
    lie_about_account(&c.proxy, |state| state.revocations.clear());
    assert_tampering(c.unlock_with_recovery(&account.recovery_words).await, "not the signed one");

    // Nothing is signed on top of a state that failed.
    lie_about_account(&a.proxy, |state| state.revocations.clear());
    let updates = a.proxy.sent_to("POST /account/update").len();
    assert_tampering(a.revoke(&b.id()).await, "not the signed one");
    assert_eq!(a.proxy.sent_to("POST /account/update").len(), updates);

    b.proxy.honest();
    b.sync().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_3_an_old_or_changed_log() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    for name in ["One", "Two", "Three"] {
        a.create(condition(name)).unwrap();
    }
    a.sync().await.unwrap();
    let rogue = Rogue::new(&server, &a).await;
    let log = rogue.log().await;
    let items: Vec<LogItem> = log.iter().map(|e| e.item.clone()).collect();

    // Rolled back, to nothing and to an earlier point.
    for end in [0, 2] {
        serve_log(&a.proxy, log[..end].to_vec());
        assert_tampering(a.sync().await, "lost records");
    }
    // One version left out, with numbers and hashes that fit again.
    serve_log(&a.proxy, chained(items[1..].to_vec()));
    assert_tampering(a.sync().await, "lost records");
    a.proxy.honest();
    a.sync().await.unwrap();

    // For a device that has seen nothing, the signed account state says how long the log is.
    let b = Device::new(&server, "B").await;
    let code = b.begin_join().await.unwrap();
    approve(&a, &code, &[]).await;
    b.wait_for_approval().await.unwrap();
    serve_log(&b.proxy, chained(items[..2].to_vec()));
    assert_tampering(b.confirm_join().await, "older than");
    serve_log(&b.proxy, chained(items[1..].to_vec()));
    assert_tampering(b.sync().await, "older than");
    // A gap, and a hash that does not fit.
    serve_log(&b.proxy, vec![log[0].clone(), log[2].clone()]);
    assert_tampering(b.sync().await, "chain is broken");
    let mut broken = log.clone();
    broken[1].hash = EMPTY.into();
    serve_log(&b.proxy, broken);
    assert_tampering(b.sync().await, "chain is broken");
    // Changed content.
    let mut changed = items.clone();
    if let LogItem::Version { sealed } = &mut changed[1] {
        sealed.version_id = id();
    }
    serve_log(&b.proxy, chained(changed));
    assert_tampering(b.sync().await, "bad signature");
    assert!(names(&b).is_empty(), "a page with a bad entry is dropped as a whole");
    b.proxy.honest();
    b.sync().await.unwrap();
    assert_eq!(names(&b), ["One", "Three", "Two"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_4_joining_the_attackers_account() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    for kind in [PrincipalKind::Device, PrincipalKind::Agent] {
        let joiner = Device::new(&server, "Joiner").await;
        let begin = || async {
            if kind == PrincipalKind::Agent { joiner.begin_connect().await } else { joiner.begin_join().await }.unwrap();
            let sent = joiner.proxy.sent_to("POST /pairings").pop().unwrap();
            serde_json::from_str::<PairingRequest>(&sent[sent.find('{').unwrap()..]).unwrap()
        };
        let answer = |approval: PairingApproval| {
            joiner.proxy.lie(move |route, value| {
                if route.starts_with("GET /pairings/") {
                    *value = serde_json::to_value(PairingStatus::Approved { approval: approval.clone() }).unwrap();
                }
            });
        };
        let evil = Impostor::new();
        // Certificates for other keys, another kind, and the reserved name (rule 15).
        let request = begin().await;
        let other = PrincipalSecret::generate();
        answer(evil.approve(&PairingRequest { sign_public: other.sign_public(), ..request.clone() }, &id()));
        assert_tampering(joiner.wait_for_approval().await, "other keys");
        let swapped = if kind == PrincipalKind::Agent { PrincipalKind::Device } else { PrincipalKind::Agent };
        answer(evil.approve(&PairingRequest { kind: swapped, ..request.clone() }, &id()));
        assert_tampering(joiner.wait_for_approval().await, "other keys");
        let kem = PairingRequest { kem_public: other.kem_public(), ..request.clone() };
        answer(PairingApproval { wrapped_keys: evil.approve(&request, &id()).wrapped_keys, ..evil.approve(&kem, &id()) });
        assert_tampering(joiner.wait_for_approval().await, "other keys");
        // Parts of different approvals.
        let (one, two, stranger) = (evil.approve(&request, &id()), evil.approve(&request, &id()), Impostor::new().approve(&request, &id()));
        let mut moved: Manifest = serde_json::from_str(&one.manifest.manifest).unwrap();
        moved.account = id();
        answer(PairingApproval { manifest: evil.key.sign_manifest_v1(&moved), ..one.clone() });
        assert_tampering(joiner.wait_for_approval().await, "does not fit the account");
        // Of the same account, but without this certificate.
        moved.account = serde_json::from_str::<Manifest>(&one.manifest.manifest).unwrap().account;
        moved.certs = vec![EMPTY.into()];
        answer(PairingApproval { manifest: evil.key.sign_manifest_v1(&moved), ..one.clone() });
        assert_tampering(joiner.wait_for_approval().await, "does not fit the account");
        answer(PairingApproval { manifest: two.manifest.clone(), ..one.clone() });
        assert_tampering(joiner.wait_for_approval().await, "does not fit the account");
        answer(PairingApproval { manifest: stranger.manifest, ..one.clone() });
        assert_tampering(joiner.wait_for_approval().await, "state is not signed");
        answer(PairingApproval { cert: stranger.cert, ..one.clone() });
        assert_tampering(joiner.wait_for_approval().await, "certificate is not signed");
        answer(PairingApproval { wrapped_keys: vec![], ..one.clone() });
        assert_tampering(joiner.wait_for_approval().await, "held back");
        if kind == PrincipalKind::Device {
            let keys = |keep: &dyn Fn(&WrappedKey) -> bool| one.wrapped_keys.iter().filter(|w| keep(w)).cloned().collect::<Vec<_>>();
            answer(PairingApproval { wrapped_keys: keys(&|w| w.purpose != "account"), ..one.clone() });
            assert_tampering(joiner.wait_for_approval().await, "account key is missing");
            let mut wrapped_keys = one.wrapped_keys.clone();
            let cert: PrincipalCert = serde_json::from_str(&one.cert.cert).unwrap();
            wrapped_keys[0] = evil.key.wrap_key(&cert.account, &cert.principal, &cert.kem_public, "account", &AccountKey::generate().to_bytes()).unwrap();
            answer(PairingApproval { wrapped_keys, ..one.clone() });
            assert_tampering(joiner.wait_for_approval().await, "account key is another one");
        }
        answer(evil.approve(&request, crypto::ACCOUNT_PRINCIPAL));
        assert_tampering(joiner.wait_for_approval().await, "does not fit the account");
        assert_eq!(joiner.state(), State::NoAccount);

        // A whole account of the attacker's fits together. Only the words tell.
        answer(evil.approve(&request, &id()));
        joiner.wait_for_approval().await.unwrap();
        assert_eq!(joiner.state(), State::Unconfirmed);
        assert!(matches!(joiner.create(condition("Secret")), Err(ClientError::NotAllowed(_))));
        assert!(matches!(joiner.propose_all(vec![condition("Secret")]), Err(ClientError::NotAllowed(_))));
        assert!(matches!(joiner.sync().await, Err(ClientError::NotAllowed(_))));
        let words = a.fingerprint().unwrap();
        if kind == PrincipalKind::Device {
            assert_ne!(joiner.fingerprint(), Some(words));
            continue;
        }
        assert_eq!(joiner.fingerprint(), None);
        assert!(matches!(joiner.confirm_join().await, Err(ClientError::NotAllowed(_))));
        // A slip is not a mismatch.
        for slip in ["", "one two", &words.replacen(char::is_alphabetic, "zq", 1)] {
            assert!(matches!(joiner.confirm_connection(slip).await, Err(ClientError::Input(_))), "{slip}");
        }
        assert_eq!(joiner.state(), State::Unconfirmed);
        assert!(matches!(joiner.confirm_connection(&words).await, Err(ClientError::Pairing(_))));
        assert_eq!(joiner.state(), State::NoAccount);
        assert_eq!(joiner.secure.get("principal").unwrap(), None);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_5_and_11_other_keys_behind_the_same_code() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let agent = Device::new(&server, "Helper").await;
    let code = agent.begin_connect().await.unwrap();
    // The first characters still match.
    let evil = PrincipalSecret::generate();
    let (sign, kem) = (evil.sign_public(), evil.kem_public());
    a.proxy.lie(move |route, value| {
        if route == "GET /pairings" {
            value[0]["request"]["sign_public"] = json!(sign);
            value[0]["request"]["kem_public"] = json!(kem);
        }
    });
    assert!(matches!(a.preview_pairing(&code).await, Err(ClientError::NotAllowed(_))));
    // An agent's keys shown as a device's would get every key.
    a.proxy.lie(|route, value| {
        if route == "GET /pairings" {
            value[0]["request"]["kind"] = json!("device");
        }
    });
    assert!(matches!(a.preview_pairing(&code).await, Err(ClientError::NotAllowed(_))));

    a.proxy.honest();
    let preview = a.preview_pairing(&code).await.unwrap();
    assert!(matches!(a.approve_pairing(&id(), &GENERAL, None).await, Err(ClientError::NotAllowed(_))), "never previewed");
    let looked = a.proxy.sent_to("GET /pairings").len();
    a.approve_pairing(&preview.pairing, &GENERAL, None).await.unwrap();
    assert_eq!(a.proxy.sent_to("GET /pairings").len(), looked, "the keys were fetched again");
    let sent = a.proxy.sent_to(&format!("POST /pairings/{}/approve", preview.pairing)).pop().unwrap();
    let approval: PairingApproval = serde_json::from_str(&sent[sent.find('{').unwrap()..]).unwrap();
    assert!(approval.wrapped_keys.iter().all(|w| w.purpose == "collection:general:1"), "an agent gets only what was granted");
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_6_and_7_an_agent_that_lies() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let fact = a.create(condition("Asthma")).unwrap();
    let hidden = a.create(sensitive("Depression")).unwrap();
    a.sync().await.unwrap();
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let rogue = Rogue::new(&server, &agent).await;
    let whole = Rogue::new(&server, &a).await;

    // The agent says that the user confirmed it. It stays a proposal.
    let claim = rogue.record(condition("Healed"), Some(&fact), RecordState::Confirmed);
    let sealed = rogue.seal(&claim, seen_nothing());
    assert_eq!(rogue.push(&sealed).await["status"], "accepted");
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Asthma", "Depression"]);
    assert_eq!(a.proposals().unwrap().len(), 1);
    reject(&a, &fact.envelope.id);
    a.sync().await.unwrap();

    // On top of another record's version, or in another collection than the record: the server let
    // through what it must refuse.
    let log = whole.log().await;
    let with = |sealed: SealedVersion| chained(log.iter().map(|e| e.item.clone()).chain([LogItem::Version { sealed }]).collect());
    let mut moved = rogue.record(condition("Moved"), Some(&hidden), RecordState::Proposed);
    let (_, result) = feed(&server, &a, with(rogue.seal(&moved, seen_nothing()))).await;
    assert_tampering(result, "does not fit together");
    moved.envelope.id = id();
    let (_, result) = feed(&server, &a, with(rogue.seal(&moved, seen_nothing()))).await;
    assert_tampering(result, "does not fit together");
    // Signed by nobody in the account, or in another account.
    let good = rogue.record(condition("Planted"), None, RecordState::Proposed);
    let key = &rogue.keys["collection:general:1"];
    let forged = crypto::seal_version(rogue.header(&good), key, &PrincipalSecret::generate(), b"{}").unwrap();
    let (_, result) = feed(&server, &a, with(forged)).await;
    assert_tampering(result, "bad signature");
    let elsewhere = crypto::VersionHeader { account: id(), ..rogue.header(&good) };
    let (_, result) = feed(&server, &a, with(rogue.seal_as(elsewhere, &good, seen_nothing()))).await;
    assert_tampering(result, "from another account");
}

/// A fresh device that a lying server feeds this log.
async fn feed(server: &TestServer, by: &Device, log: Vec<LogEntry>) -> (Device, Result<()>) {
    let device = Device::new(server, "Victim").await;
    let code = device.begin_join().await.unwrap();
    approve(by, &code, &[]).await;
    device.wait_for_approval().await.unwrap();
    serve_log(&device.proxy, log);
    let result = device.confirm_join().await;
    (device, result)
}

/// Each version is right in all ways but one, so that only one check can find it. `Page::judge`.
#[tokio::test(flavor = "multi_thread")]
async fn rules_6_and_7_what_makes_a_version_count() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let fact = a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();
    let agent = Device::new(&server, "Helper").await;
    let code = agent.begin_connect().await.unwrap();
    let pairing = a.preview_pairing(&code).await.unwrap().pairing;
    // Long enough for the test; the log below says when each version came.
    let now = i64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis()).unwrap();
    let end = now + 3_600_000;
    a.approve_pairing(&pairing, &GENERAL, Some(end)).await.unwrap();
    agent.wait_for_approval().await.unwrap();
    agent.confirm_connection(&a.fingerprint().unwrap()).await.unwrap();
    let reader = connect(&server, &a, "Reader", &[AgentGrant { collection: Collection::General, can_propose: false }]).await;
    let mut rogue = Rogue::new(&server, &agent).await;
    let read_only = Rogue::new(&server, &reader).await;
    let whole = Rogue::new(&server, &a).await;
    // Even with a key that it was never given: the grant decides, not the key.
    rogue.keys.insert("collection:sensitive:1".into(), whole.keys["collection:sensitive:1"].clone());
    let log = whole.log().await;
    let last = |sealed: SealedVersion, at: i64| {
        let mut all = chained(log.iter().map(|e| e.item.clone()).chain([LogItem::Version { sealed }]).collect());
        all.last_mut().unwrap().uploaded_at = at;
        all
    };

    let new = || rogue.record(condition("Planted"), None, RecordState::Proposed);
    let next = || rogue.record(condition("Planted"), Some(&fact), RecordState::Proposed);
    // The content says something else than the signed header.
    let differs = |record: Record, change: &dyn Fn(&mut Envelope)| {
        let mut content = record.clone();
        change(&mut content.envelope);
        rogue.seal_as(rogue.header(&record), &content, seen_nothing())
    };
    let header = "does not match its signed header";
    let other_key = crypto::VersionHeader { key_version: 2, ..rogue.header(&new()) };
    let garbage = crypto::seal_version(rogue.header(&new()), &rogue.keys["collection:general:1"], &rogue.secret, b"{}").unwrap();
    let wrong_key = crypto::seal_version(rogue.header(&new()), &CollectionKey::generate(), &rogue.secret, b"{}").unwrap();
    let outside = rogue.record(sensitive("Planted"), None, RecordState::Proposed);
    let device = whole.record(condition(" "), None, RecordState::Confirmed);
    let cases = [
        ("fine", rogue.seal(&new(), seen_nothing()), end, ""),
        ("too late", rogue.seal(&new(), seen_nothing()), end + 1, "after its author's access ended"),
        ("collection not granted", rogue.seal(&outside, seen_nothing()), now, "may not write in this collection"),
        ("reading only", read_only.seal(&read_only.record(condition("Planted"), None, RecordState::Proposed), seen_nothing()), now, "may not write in this collection"),
        ("id", differs(new(), &|e| e.id = id()), now, header),
        ("collection", differs(new(), &|e| e.collection = Collection::Sensitive), now, header),
        ("version", differs(next(), &|e| e.version = 7), now, header),
        ("previous", differs(next(), &|e| e.previous = Some(id())), now, header),
        ("version_id", differs(new(), &|e| e.version_id = id()), now, header),
        ("recorded_by", differs(new(), &|e| e.recorded_by = whole.principal.clone()), now, header),
        ("unknown key", rogue.seal_as(other_key, &new(), seen_nothing()), now, "key has not arrived"),
        ("another key", wrong_key, now, "cannot be decrypted"),
        ("no record inside", garbage, now, "content cannot be read"),
        ("breaks a rule", whole.seal(&device, seen_nothing()), now, "must not be empty"),
    ];
    for (name, sealed, at, why) in cases {
        let (victim, result) = feed(&server, &a, last(sealed, at)).await;
        result.unwrap();
        let problems: Vec<_> = victim.problems().unwrap().into_iter().map(|p| p.message).collect();
        let proposals = victim.proposals().unwrap().len();
        if why.is_empty() {
            assert_eq!((proposals, problems.len()), (1, 0), "{name}: {problems:?}");
        } else {
            assert!(problems.len() == 1 && problems[0].contains(why), "{name}: {problems:?}");
            assert_eq!(proposals, 0, "{name}");
            assert!(victim.sync_status().problem.is_some(), "{name}");
            assert_eq!(names(&victim), ["Asthma"], "{name}");
        }
    }

    // After its access was taken away.
    a.revoke(&agent.id()).await.unwrap();
    let late = rogue.seal(&new(), seen_nothing());
    let (victim, result) = feed(&server, &a, last(late.clone(), now)).await;
    result.unwrap();
    assert!(victim.problems().unwrap()[0].message.contains("after its author's access was revoked"));
    assert!(victim.proposals().unwrap().is_empty());
    // Slipped in before the revocation, the log is not the one that the revocation signed.
    let early = chained([LogItem::Version { sealed: late }].into_iter().chain(log.iter().map(|e| e.item.clone())).collect());
    let (_, result) = feed(&server, &a, early).await;
    assert_tampering(result, "not the one that the account signed");
}

/// Account states that only someone with the account key could sign, such as a device with a bug, and
/// ones that anybody could make up. `verify_state` and `Keyring::check`.
#[tokio::test(flavor = "multi_thread")]
async fn rule_3_what_makes_an_account_state_count() {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "A", None).await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    a.revoke(&agent.id()).await.unwrap();
    let real = Rogue::new(&server, &a).await.state;
    let key = || AccountKey::from_bytes(a.secure.get("account_key").unwrap().unwrap().try_into().unwrap());
    let cert = |signer: &AccountKey, change: &dyn Fn(&mut PrincipalCert)| {
        let keys = PrincipalSecret::generate();
        let mut cert = PrincipalCert {
            account: real.account.clone(),
            principal: id(),
            kind: PrincipalKind::Device,
            name: "Extra".into(),
            sign_public: keys.sign_public(),
            kem_public: keys.kem_public(),
            grants: vec![],
            issued_at: 0,
            expires_at: None,
        };
        change(&mut cert);
        signer.sign_cert(&cert)
    };
    let revocation = |signer: &AccountKey, change: &dyn Fn(&mut Revocation)| {
        let mut r = Revocation { account: real.account.clone(), principal: agent_of(&real), revoked_at: 0, log_seq: 0, log_hash: EMPTY.into() };
        change(&mut r);
        signer.sign_revocation(&r)
    };
    // Signs the changed lists, so that nothing but the change itself is wrong.
    let signed = |change: &dyn Fn(&mut AccountState), list: &dyn Fn(&mut Manifest)| {
        let mut state = real.clone();
        change(&mut state);
        let mut manifest: Manifest = serde_json::from_str(&state.manifest.manifest).unwrap();
        manifest.certs = crypto::cert_hashes(&state.certs);
        manifest.revocations = crypto::revocation_hashes(&state.revocations);
        list(&mut manifest);
        state.manifest = key().sign_manifest_v1(&manifest);
        state
    };
    let only = |change: &dyn Fn(&mut AccountState)| {
        let mut state = real.clone();
        change(&mut state);
        state
    };
    let evil = AccountKey::generate();
    let as_is: &dyn Fn(&mut Manifest) = &|_| {};
    let lists = "not the signed one";
    let cases = [
        ("fine", signed(&|_| {}, as_is), ""),
        ("state of another account", only(&|s| s.account = id()), "another account"),
        ("other account key", only(&|s| s.account_sign_public = evil.sign_public()), "another account"),
        ("manifest not signed", only(&|s| s.manifest.signature = EMPTY.repeat(2)), "not signed by the account"),
        ("manifest of another account", signed(&|_| {}, &|m| m.account = id()), lists),
        ("cert left out", only(&|s| _ = s.certs.pop()), lists),
        ("cert added", only(&|s| s.certs.push(cert(&key(), &|_| {}))), lists),
        ("revocation left out", only(&|s| s.revocations.clear()), lists),
        ("revocation added", only(&|s| s.revocations.push(revocation(&key(), &|_| {}))), lists),
        // As many as in the signed list, and each signed, but not the same ones.
        ("cert swapped", only(&|s| {
            let i = s.certs.iter().position(|c| c.cert.contains(&agent_of(s))).unwrap();
            s.certs[i] = cert(&key(), &|c| c.principal = agent_of(&real));
        }), lists),
        ("revocation swapped", only(&|s| s.revocations = vec![revocation(&key(), &|r| r.log_seq = 1)]), lists),
        ("same cert twice", signed(&|s| s.certs.push(s.certs[0].clone()), &|m| m.certs = crypto::cert_hashes(&real.certs)), lists),
        ("same revocation twice", signed(&|s| s.revocations.push(s.revocations[0].clone()), &|m| m.revocations = crypto::revocation_hashes(&real.revocations)), lists),
        ("cert twice", signed(&|s| s.certs.push(cert(&key(), &|c| c.principal = agent_of(&real))), as_is), "certificate does not fit"),
        ("cert not signed", signed(&|s| s.certs.push(cert(&evil, &|_| {})), as_is), "certificate is not signed"),
        ("cert of another account", signed(&|s| s.certs.push(cert(&key(), &|c| c.account = id())), as_is), "certificate does not fit"),
        ("reserved name", signed(&|s| s.certs.push(cert(&key(), &|c| c.principal = "account".into())), as_is), "certificate does not fit"),
        ("revocation not signed", signed(&|s| s.revocations = vec![revocation(&evil, &|_| {})], as_is), "revocation is not signed"),
        ("revocation in another account", signed(&|s| s.revocations = vec![revocation(&key(), &|r| r.account = id())], as_is), "revocation does not fit"),
        ("second recovery key", signed(&|s| s.certs.push(cert(&key(), &|c| c.kind = PrincipalKind::Recovery)), as_is), "exactly one recovery key"),
        ("no recovery key", signed(&|s| s.revocations.push(revocation(&key(), &|r| r.principal = recovery_of(&real))), as_is), "exactly one recovery key"),
        ("recovery key replaced", signed(&|s| {
            s.revocations.push(revocation(&key(), &|r| r.principal = recovery_of(&real)));
            s.certs.push(cert(&key(), &|c| c.kind = PrincipalKind::Recovery));
        }, as_is), "recovery key was replaced"),
        ("revocation of nobody", signed(&|s| s.revocations = vec![revocation(&key(), &|r| r.principal = id())], as_is), "revocation does not fit"),
        ("key replaced", signed(&|_| {}, &|m| m.keys.get_mut("general").unwrap()[1] = CollectionKey::generate().key_id()), "key was replaced"),
        ("key held back", signed(&|_| {}, &|m| m.keys.get_mut("general").unwrap().push(CollectionKey::generate().key_id())), "key was held back"),
        ("key not listed", signed(&|_| {}, &|m| _ = m.keys.get_mut("general").unwrap().pop()), "not in the account's signed list"),
    ];
    for (name, state, why) in cases {
        let device = Device::new(&server, "New").await;
        // Not the answer to the update: this is about what the device signs on top of.
        device.proxy.lie(move |route, value| {
            if route == "GET /account" {
                *value = serde_json::to_value(&state).unwrap();
            }
        });
        let result = device.unlock_with_recovery(&account.recovery_words).await;
        let signed = device.proxy.sent_to("POST /account/update").len();
        if why.is_empty() {
            result.unwrap();
        } else {
            match result {
                Err(ClientError::Integrity(m)) if m.contains(why) => {}
                r => panic!("{name}: {r:?}"),
            }
            assert_eq!(signed, 0, "{name}: it signed on top of this state");
        }
    }
}
fn agent_of(state: &AccountState) -> String {
    principal_of(state, PrincipalKind::Agent)
}
fn recovery_of(state: &AccountState) -> String {
    principal_of(state, PrincipalKind::Recovery)
}
fn principal_of(state: &AccountState, kind: PrincipalKind) -> String {
    let certs = state.certs.iter().map(|c| serde_json::from_str::<PrincipalCert>(&c.cert).unwrap());
    certs.into_iter().find(|c| c.kind == kind).unwrap().principal
}

#[tokio::test(flavor = "multi_thread")]
async fn rules_7_and_8_records_that_disappear() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let fact = a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();
    let rogue = Rogue::new(&server, &agent).await;
    let log = Rogue::new(&server, &a).await.log().await;

    // Purged, and nobody asked for it.
    let purged = LogItem::Purged { purged: crypto::purge_version(sealed_of(&log[0])).unwrap() };
    serve_log(&b.proxy, chained(vec![purged.clone()]));
    assert_tampering(b.sync().await, "no device deleted");
    // An agent asked for it, or a device for another record. (Each on a new device: B keeps what it learned.)
    let (account, record) = (rogue.account.as_str(), fact.envelope.id.as_str());
    let by_agent = crypto::sign_tombstone(account, "general", record, &rogue.principal, &rogue.secret);
    let device = Rogue::new(&server, &a).await;
    let for_other = crypto::sign_tombstone(account, "general", &id(), &device.principal, &device.secret);
    let real = crypto::sign_tombstone(account, "general", record, &device.principal, &device.secret);
    for (tombstone, why) in [(by_agent, "not signed by a device"), (for_other, "no device deleted"), (real, "")] {
        let c = Device::new(&server, "C").await;
        let code = c.begin_join().await.unwrap();
        approve(&a, &code, &[]).await;
        c.wait_for_approval().await.unwrap();
        serve_log(&c.proxy, chained(vec![purged.clone(), LogItem::Deleted { tombstone }]));
        let result = c.confirm_join().await;
        if why.is_empty() { result.unwrap() } else { assert_tampering(result, why) }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_9_two_devices_shown_different_things() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let c = join(&server, &a, "C").await;
    b.sync().await.unwrap();
    a.create(condition("One")).unwrap();
    a.create(condition("Two")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    b.create(condition("Three")).unwrap();
    b.sync().await.unwrap();
    let items: Vec<_> = Rogue::new(&server, &a).await.log().await.into_iter().map(|e| e.item).collect();
    let old = Rogue::new(&server, &b).await.state;
    // C is not shown "One", with numbers and hashes that fit. But B had seen it before "Three".
    serve_log(&c.proxy, chained(vec![items[1].clone(), items[2].clone()]));
    c.sync().await.unwrap();
    assert_eq!(names(&c), ["Two"], "what B wrote does not count");
    assert!(c.sync_status().problem.unwrap().contains("“B”"));
    // C now holds a log that the server cannot continue honestly.
    c.proxy.honest();
    assert_tampering(c.sync().await, "changed its log");

    // The server hides a newer account state from B, but not what A wrote under it.
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    a.create(condition("Four")).unwrap();
    a.sync().await.unwrap();
    lie_about_account(&b.proxy, move |state| *state = old.clone());
    b.sync().await.unwrap();
    assert_eq!(names(&b), ["One", "Three", "Two"]);
    assert!(b.problems().unwrap()[0].message.contains("newer account state"));
    assert!(b.sync_status().problem.unwrap().contains("“A”"));
    assert!(b.proxy.sent_to("GET /account").len() > 2, "it asks again before it complains");
    b.proxy.honest();
    b.sync().await.unwrap();
    assert_eq!(names(&b), ["Four", "One", "Three", "Two"]);
    assert_eq!(b.sync_status().problem, None, "the claim was true");

    // The claims of an agent about what it saw count for nothing.
    let rogue = Rogue::new(&server, &agent).await;
    let record = rogue.record(condition("Five"), None, RecordState::Proposed);
    assert_eq!(rogue.push(&rogue.seal(&record, (99, "nonsense".into(), 99, "nonsense".into()))).await["status"], "accepted");
    b.sync().await.unwrap();
    assert_eq!(b.proposals().unwrap().len(), 1);

    // A device's claims do count: another account state with a known number, or a log that nobody saw.
    for case in 0..6 {
        let device = Rogue::new(&server, &a).await;
        let log = device.log().await;
        let (seq, hash) = log.last().map(|e| (e.seq, e.hash.clone())).unwrap();
        let manifest: Manifest = serde_json::from_str(&device.state.manifest.manifest).unwrap();
        let (epoch, state) = (manifest.epoch, crypto::manifest_hash(&device.state.manifest));
        let (seen, why) = match case {
            0 => ((epoch, "another".to_owned(), seq, hash), "different account state"),
            1 => ((epoch, state, seq - 1, hash), "different log"),
            2 => ((epoch, state, seq + 1, hash), "different log"),
            3 => ((epoch, state, u64::MAX, hash), "different log"),
            4 => ((u64::MAX, state, seq, hash), "newer account state"),
            _ => ((epoch, state, seq, hash), ""),
        };
        let sealed = device.seal(&device.record(condition("Six"), None, RecordState::Confirmed), seen);
        let (victim, result) = feed(&server, &a, chained(log.iter().map(|e| e.item.clone()).chain([LogItem::Version { sealed }]).collect())).await;
        result.unwrap();
        let problems: Vec<_> = victim.problems().unwrap().into_iter().map(|p| p.message).collect();
        assert_eq!(names(&victim).contains(&"Six".to_owned()), why.is_empty(), "{case}");
        if why.is_empty() { assert!(problems.is_empty(), "{problems:?}") } else { assert!(problems.len() == 1 && problems[0].contains(why), "{case}: {problems:?}") }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_10_another_file() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let file = FileData { name: "x".into(), media_type: "image/png".into(), data: b"the real one".to_vec() };
    let document = a.attach_document("Letter", "letter", Collection::General, vec![file]).unwrap();
    a.sync().await.unwrap();
    let b = join(&server, &a, "B").await;
    let Body::Document { value } = &document.body else { panic!() };
    let rogue = Rogue::new(&server, &agent).await;
    // Sealed correctly under the right name, by an agent that holds the key.
    let fake = crypto::seal_blob(&rogue.account, &value.files[0].blob_id, &rogue.keys["collection:general:1"], b"another one").unwrap();
    for bytes in [fake, b"noise".to_vec()] {
        b.proxy.lie(move |route, value| {
            if route.starts_with("GET /blobs/") {
                *value = json!(BASE64_URL_SAFE_NO_PAD.encode(&bytes));
            }
        });
        assert_tampering(b.document_file(&document.envelope.id, 0).await, "not the one that was attached");
    }
    b.proxy.honest();
    assert_eq!(b.document_file(&document.envelope.id, 0).await.unwrap(), b"the real one");
    b.offline(true);
    assert_eq!(b.document_file(&document.envelope.id, 0).await.unwrap(), b"the real one");
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_12_keys_held_back_at_the_recovery() {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "A", None).await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    a.revoke(&agent.id()).await.unwrap();
    for purpose in ["collection:general:1", "collection:general:2", "collection:sensitive:1"] {
        let c = Device::new(&server, "C").await;
        lie_about_account(&c.proxy, move |state| state.wrapped_keys.retain(|w| w.principal != "account" || w.purpose != purpose));
        assert_tampering(c.unlock_with_recovery(&account.recovery_words).await, "held back");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_13_a_broken_version_does_not_block_the_record() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let fact = a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let rogue = Rogue::new(&server, &agent).await;
    let id = fact.envelope.id.as_str();

    // The header is fine, so the server takes it. The content is not what the header says.
    let good = rogue.record(condition("Broken"), Some(&fact), RecordState::Proposed);
    let e = &good.envelope;
    let header = crypto::VersionHeader {
        account: rogue.account.clone(),
        collection: "general".into(),
        record: e.id.clone(),
        version: e.version,
        version_id: e.version_id.clone(),
        previous: e.previous.clone(),
        key_version: 1,
        author: rogue.principal.clone(),
    };
    let other = rogue.record(condition("Broken"), None, RecordState::Proposed);
    assert_eq!(rogue.push(&rogue.seal_as(header, &other, seen_nothing())).await["status"], "accepted");
    let status = a.sync().await.unwrap();
    assert!(status.problem.is_some());
    assert_eq!((names(&a), a.problems().unwrap().len()), (vec!["Asthma".to_owned()], 1));

    // The user writes on: based on the last good version, on top of the broken one.
    let next = a.update(id, &fact.envelope.version_id, condition("Asthma, mild")).unwrap();
    assert_eq!((next.envelope.version, next.envelope.previous.as_deref()), (3, Some(e.version_id.as_str())));
    let status = a.sync().await.unwrap();
    assert_eq!((status.waiting, status.problem), (0, None));
    assert_eq!(a.problems().unwrap().len(), 1, "it stays visible");
    b.sync().await.unwrap();
    assert_eq!(names(&b), ["Asthma, mild"]);

    // A device with a bug breaks a core rule: kept, shown and not used.
    let device = Rogue::new(&server, &b).await;
    let sealed = device.seal(&device.record(condition(" "), Some(&next), RecordState::Confirmed), seen_nothing());
    assert_eq!(device.push(&sealed).await["status"], "accepted");
    a.sync().await.unwrap();
    assert_eq!((names(&a), a.problems().unwrap().len()), (vec!["Asthma, mild".to_owned()], 2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_answers_nonsense() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    a.create(condition("Asthma")).unwrap();
    // It claims to have stored the version. The version must stay in the queue.
    a.proxy.lie(|route, value| {
        if route == "POST /versions" {
            value["results"][0]["outcome"] = json!({ "status": "accepted", "seq": 7 });
        } else if route == "GET /versions" {
            *value = json!({ "entries": [], "has_more": false });
        }
    });
    assert_eq!(a.sync().await.unwrap().waiting, 1);
    // A log without an end.
    a.proxy.lie(|route, value| {
        if route == "GET /versions" {
            *value = json!({ "entries": [], "has_more": true });
        }
    });
    assert_tampering(a.sync().await, "does not end");
    a.proxy.lie(|_, value| *value = json!("nonsense"));
    assert!(a.sync().await.is_err());
    a.proxy.honest();
    assert_eq!(a.sync().await.unwrap().waiting, 0);
    assert_eq!(names(&a), ["Asthma"]);
}

/// Each log is wrong in one way only, so that only one check can find it. `Page::take`, `finish`, `pull`.
#[tokio::test(flavor = "multi_thread")]
async fn rules_3_7_and_8_what_makes_a_log_count() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let lost = join(&server, &a, "Lost").await;
    let fact = a.create(condition("One")).unwrap();
    a.create(condition("Two")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    let device = Rogue::new(&server, &a).await;
    let revoked = Rogue::new(&server, &lost).await;
    let log = device.log().await;
    let items: Vec<LogItem> = log.iter().map(|e| e.item.clone()).collect();
    let with = |more: Vec<LogItem>| chained(items.iter().cloned().chain(more).collect());
    let sealed = |r: &Record| LogItem::Version { sealed: device.seal(r, seen_nothing()) };
    let next = |name: &str| device.record(condition(name), Some(&fact), RecordState::Confirmed);

    // For B, which has seen both entries.
    let mut gap = with(vec![sealed(&next("x"))]);
    gap[2].seq = 4;
    let mut number = next("x");
    number.envelope.version = 3;
    let mut previous = next("x");
    previous.envelope.previous = Some(id());
    let tombstone = |by: &Rogue, collection: &str| crypto::sign_tombstone(&device.account, collection, &fact.envelope.id, &by.principal, &by.secret);
    let mut unsigned = tombstone(&device, "general");
    unsigned.signature = tombstone(&device, "sensitive").signature;
    let changed = chained(vec![items[0].clone(), sealed(&device.record(condition("x"), None, RecordState::Confirmed))]);
    let cases = [
        ("known entry changed", changed, "changed its log"),
        ("a number left out", gap, "chain is broken"),
        ("only the version number", with(vec![sealed(&number)]), "does not fit together"),
        ("only the previous version", with(vec![sealed(&previous)]), "does not fit together"),
        ("deletion not signed", with(vec![LogItem::Deleted { tombstone: unsigned }]), "not signed by a device"),
        ("deletion in another collection", with(vec![LogItem::Deleted { tombstone: tombstone(&device, "sensitive") }]), "wrong collection"),
    ];
    for (name, log, why) in cases {
        serve_log(&b.proxy, log);
        match b.sync().await {
            Err(ClientError::Integrity(m)) if m.contains(why) => {}
            r => panic!("{name}: {r:?}"),
        }
        assert_eq!(names(&b), ["One", "Two"], "{name}");
    }

    // For devices that have seen nothing.
    let purged = |i: usize| crypto::purge_version(sealed_of(&log[i])).unwrap();
    let mut bad = purged(0);
    bad.signature = purged(1).signature;
    let deleted = |by: &Rogue| LogItem::Deleted { tombstone: tombstone(by, "general") };
    let (_, result) = feed(&server, &a, chained(vec![LogItem::Purged { purged: bad }, items[1].clone(), deleted(&device)])).await;
    assert_tampering(result, "deleted version has a bad signature");
    let purged = LogItem::Purged { purged: purged(0) };
    let back = LogItem::Version { sealed: device.seal(&device.record(condition("x"), Some(&fact), RecordState::Confirmed), seen_nothing()) };
    let (_, result) = feed(&server, &a, chained(vec![purged.clone(), items[1].clone(), deleted(&device), back])).await;
    assert_tampering(result, "came back");
    // A device whose access was taken away deletes nothing.
    a.revoke(&lost.id()).await.unwrap();
    let (_, result) = feed(&server, &a, chained(vec![purged, items[1].clone(), deleted(&revoked)])).await;
    assert_tampering(result, "no device deleted");
    let (kept, result) = feed(&server, &a, with(vec![deleted(&revoked)])).await;
    result.unwrap();
    assert_eq!(names(&kept), ["One", "Two"]);

    // A false log that comes in pages, on the way to the signed position, leaves nothing behind.
    let c = Device::new(&server, "C").await;
    let code = c.begin_join().await.unwrap();
    approve(&a, &code, &[]).await;
    c.wait_for_approval().await.unwrap();
    serve_pages(&c.proxy, chained(vec![items[1].clone(), items[0].clone()]), 100);
    assert_tampering(c.confirm_join().await, "not the one that the account signed");
    serve_pages(&c.proxy, chained(vec![items[1].clone(), items[0].clone()]), 1);
    assert!(matches!(c.sync().await, Err(ClientError::Offline)));
    c.proxy.honest();
    c.sync().await.unwrap();
    assert_eq!(names(&c), ["One", "Two"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn rule_9_a_devices_claim_checked_by_an_agent() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    let device = Rogue::new(&server, &a).await;
    let record = device.record(condition("One"), None, RecordState::Confirmed);
    // An agent does not know every position, but none can be from the future.
    let future = device.record(condition("Zero"), None, RecordState::Confirmed);
    let items = [device.seal(&future, (0, String::new(), 1, EMPTY.into())), device.seal(&record, seen_nothing())];
    serve_log(&agent.proxy, chained(items.map(|sealed| LogItem::Version { sealed }).into()));
    agent.sync().await.unwrap();
    assert_eq!(names(&agent), ["One"]);
    assert!(agent.problems().unwrap()[0].message.contains("different log"));
    let problem = agent.sync_status().problem.unwrap();
    assert!(problem.contains("a device") && !problem.contains("“A”"), "{problem}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_devices_own_version_comes_back_changed() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    a.sync().await.unwrap();
    let mine = a.create(condition("Mine")).unwrap();
    // Only a copy of the device's own key can do this, for example from a stolen backup.
    let copy = Rogue::new(&server, &a).await;
    let mut other = mine.clone();
    other.body = condition("Not mine").body;
    serve_log(&a.proxy, chained(vec![LogItem::Version { sealed: copy.seal(&other, seen_nothing()) }]));
    assert_tampering(a.sync().await, "came back changed");
    a.proxy.honest();
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Mine"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_false_key_next_to_the_real_one_changes_nothing() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    a.revoke(&agent.id()).await.unwrap();
    a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    // In front of each key that came with the revocation, one that B cannot open.
    b.proxy.lie(|route, value| {
        if route == "GET /account" {
            let keys = value["wrapped_keys"].as_array_mut().unwrap();
            let mut false_keys = keys.clone();
            for key in &mut false_keys {
                key["sealed"] = json!("AAAA");
            }
            false_keys.append(keys);
            *keys = false_keys;
        }
    });
    b.sync().await.unwrap();
    b.proxy.honest();
    b.sync().await.unwrap();
    assert_eq!(names(&b), ["One"]);
}
