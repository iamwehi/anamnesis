//! What a stolen device can do to the others: it holds the account key and its own keys, and the
//! server may help it.
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto as crypto;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;

pub fn account_key(of: &Device) -> crypto::AccountKey {
    crypto::AccountKey::from_bytes(of.secure.get("account_key").unwrap().unwrap().try_into().unwrap())
}
/// The next account state, signed as the thief can sign it.
pub fn next_state(key: &crypto::AccountKey, state: &AccountState, certs: Vec<SignedCert>, revocations: Vec<SignedRevocation>) -> AccountState {
    let mut next = state.clone();
    next.certs.extend(certs);
    next.revocations.extend(revocations);
    let mut manifest: Manifest = serde_json::from_str(&state.manifest.manifest).unwrap();
    manifest.epoch += 1;
    manifest.previous = Some(crypto::manifest_hash(&state.manifest));
    manifest.certs = crypto::cert_hashes(&next.certs);
    manifest.revocations = crypto::revocation_hashes(&next.revocations);
    next.manifest = key.sign_manifest_v1(&manifest);
    next
}
pub fn serve_account(proxy: &Proxy, state: AccountState) {
    proxy.lie(move |route, value| {
        if route == "GET /account" {
            *value = serde_json::to_value(&state).unwrap();
        }
    });
}

#[tokio::test(flavor = "multi_thread")]
async fn false_claims_stop_nobody() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "Stolen").await;
    let one = a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    let thief = Rogue::new(&server, &b).await;
    let (_, _, _, no_hash) = seen_nothing();
    let claims = [(0, String::new(), 0, "false".to_owned()), (0, String::new(), u64::MAX, no_hash.clone()), (u64::MAX, String::new(), 0, no_hash)];
    let mut false_ones = Vec::new();
    for (i, seen) in claims.into_iter().enumerate() {
        // The first is an edit of a good record.
        let record = thief.record(condition("False"), (i == 0).then_some(&one), RecordState::Confirmed);
        assert_eq!(thief.push(&thief.seal(&record, seen)).await["status"], "accepted");
        false_ones.push(record);
    }

    // Twice: the first sync stores them, the second must not mind them.
    for _ in 0..2 {
        a.sync().await.unwrap();
        assert_eq!(names(&a), ["One"]);
        assert_eq!(a.problems().unwrap().len(), 3);
        assert!(a.sync_status().problem.unwrap().contains("“Stolen”"));
    }
    // Work goes on, also on the record with the false edit, and for new devices.
    let two = a.update(&one.envelope.id, &one.envelope.version_id, condition("Two"));
    match two {
        Err(ClientError::Conflict) => panic!("a refused edit counts as the current version"),
        r => _ = r.unwrap(),
    };
    assert_eq!(a.sync().await.unwrap().waiting, 0);
    let c = join(&server, &a, "C").await;
    c.sync().await.unwrap();
    assert_eq!(names(&c), ["Two"]);
    assert!(c.sync_status().problem.unwrap().contains("“Stolen”"));

    // The thief deletes the traces. The warning stays until the device is removed.
    for record in &false_ones[1..] {
        let tombstone = crypto::sign_tombstone(&thief.account, "general", &record.envelope.id, &thief.principal, &thief.secret);
        thief.call("POST", "/tombstones", Some(serde_json::to_value(tombstone).unwrap())).await;
    }
    a.sync().await.unwrap();
    assert_eq!(a.problems().unwrap().len(), 1);
    assert!(a.sync_status().problem.unwrap().contains("“Stolen”"));
    a.revoke(&b.id()).await.unwrap();
    assert!(!a.sync_status().problem.unwrap_or_default().contains("“Stolen”"));
    assert!(b.sync().await.is_err());
    c.sync().await.unwrap();
    assert_eq!(names(&c), ["Two"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_recovery_key_stays() {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "Stolen").await;
    a.sync().await.unwrap();
    match a.replace_recovery_key().await {
        Err(ClientError::NotAllowed(m)) => assert!(m.contains("cannot be changed"), "{m}"),
        r => panic!("{:?}", r.map(|_| ())),
    }

    // The thief makes a recovery key of their own, and the server helps.
    let thief = Rogue::new(&server, &b).await;
    let key = account_key(&b);
    let keys = crypto::PrincipalSecret::generate();
    let certs: Vec<PrincipalCert> = thief.state.certs.iter().map(|c| serde_json::from_str(&c.cert).unwrap()).collect();
    let old = certs.into_iter().find(|c| c.kind == PrincipalKind::Recovery).unwrap();
    let new = PrincipalCert { principal: id(), sign_public: keys.sign_public(), kem_public: keys.kem_public(), ..old.clone() };
    let end = Revocation { account: thief.account.clone(), principal: old.principal.clone(), revoked_at: 0, log_seq: 0, log_hash: EMPTY.into() };
    let (new, end) = (key.sign_cert(&new), key.sign_revocation(&end));
    let before = a.proxy.sent_to("POST /account/update").len();
    for (certs, revocations, why) in [
        (vec![new.clone()], vec![], "exactly one"),
        (vec![], vec![end.clone()], "exactly one"),
        (vec![new], vec![end], "was replaced"),
    ] {
        serve_account(&a.proxy, next_state(&key, &thief.state, certs, revocations));
        assert_tampering(a.sync().await, why);
        assert_tampering(a.revoke(&b.id()).await, why);
    }
    assert_eq!(a.proxy.sent_to("POST /account/update").len(), before, "nothing is signed on top of it");
    a.proxy.honest();
    a.revoke(&b.id()).await.unwrap();
    let c = Device::new(&server, "C").await;
    c.unlock_with_recovery(&account.recovery_words).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revocation_that_comes_too_late_is_made_again() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "Stolen").await;
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    // B writes while A's revocation is on its way.
    let before = a.proxy.sent_to("POST /account/update").len();
    let (arrived, go) = a.proxy.hold("POST /account/update");
    let client = a.client.clone();
    let stolen = b.id();
    let revoking = tokio::spawn(async move { client.revoke(&stolen).await });
    arrived.notified().await;
    b.create(condition("Last")).unwrap();
    b.sync().await.unwrap();
    go.notify_one();
    revoking.await.unwrap().unwrap();
    assert_eq!(a.proxy.sent_to("POST /account/update").len(), before + 2);
    // Dated after everything B wrote, so nobody refuses it.
    let c = join(&server, &a, "C").await;
    c.sync().await.unwrap();
    assert_eq!(names(&c), ["Last"]);
    assert!(c.problems().unwrap().is_empty() && a.problems().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revocation_dated_too_early_is_shown() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let thief = join(&server, &a, "Stolen").await;
    b.create(condition("Good")).unwrap();
    b.sync().await.unwrap();
    a.sync().await.unwrap();
    // The thief removes B, as if B had never been allowed to write anything.
    let rogue = Rogue::new(&server, &thief).await;
    let key = account_key(&thief);
    let end = Revocation { account: rogue.account.clone(), principal: b.id(), revoked_at: 0, log_seq: 0, log_hash: EMPTY.into() };
    let state = next_state(&key, &rogue.state, vec![], vec![key.sign_revocation(&end)]);

    // A trusted the record before, keeps it, and says so.
    serve_account(&a.proxy, state.clone());
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Good"]);
    assert!(a.problems().unwrap()[0].message.contains("dated before it"));
    assert!(a.sync_status().problem.is_some());

    // A device that never saw it cannot tell it from one written after the revocation.
    let c = Device::new(&server, "C").await;
    let code = c.begin_join().await.unwrap();
    approve(&b, &code, &[]).await;
    c.wait_for_approval().await.unwrap();
    let rogue = Rogue::new(&server, &thief).await;
    serve_account(&c.proxy, next_state(&key, &rogue.state, vec![], vec![key.sign_revocation(&end)]));
    c.confirm_join().await.unwrap();
    assert!(names(&c).is_empty());
    assert!(c.problems().unwrap()[0].message.contains("or the revocation was dated too early"));
    assert!(c.sync_status().problem.is_some());
}

#[tokio::test(flavor = "multi_thread")]
async fn removing_a_passkey_from_the_thiefs_hands() {
    let server = TestServer::start().await;
    let (a, first, _) = sign_up(&server, "A", None).await;
    let request = a.begin_add_passkey().await.unwrap();
    let (second, answer) = new_passkey(&server, &request, Some([9; 32]));
    assert!(a.finish_add_passkey(&request.ceremony, &answer).await.unwrap());
    let thief = Device::new(&server, "Thief").await;
    sign_in(&thief, &first).await.unwrap();

    let all = a.passkeys().await.unwrap();
    assert_eq!(all.iter().map(|p| p.unlocks).collect::<Vec<_>>(), [false, true], "the first gave no PRF result");
    assert!(all[0].last_used_at.is_some() && all[1].last_used_at.is_none());
    a.remove_passkey(&all[0].id).await.unwrap();
    assert_eq!(a.passkeys().await.unwrap(), all[1..]);
    assert!(matches!(a.remove_passkey(&all[0].id).await, Err(ClientError::NotFound)));
    assert!(thief.delete_account().await.is_err(), "its session is over");
    assert!(sign_in(&thief, &first).await.is_err());
    let b = Device::new(&server, "B").await;
    assert_eq!(sign_in(&b, &second).await.unwrap(), State::Ready);

    // An evil server's list leads nowhere else, and shows no hidden characters.
    a.proxy.lie(|route, value| {
        if route == "GET /passkeys" {
            value[0]["id"] = "../account".into();
            value[0]["name"] = "A\u{202e}B\n".into();
        }
    });
    let false_one = a.passkeys().await.unwrap().remove(0);
    assert_eq!(false_one.name, "AB");
    let before = a.proxy.sent_to("DELETE").len();
    assert!(matches!(a.remove_passkey(&false_one.id).await, Err(ClientError::Integrity(_))));
    assert_eq!(a.proxy.sent_to("DELETE").len(), before);

    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    assert!(matches!(agent.passkeys().await, Err(ClientError::NotAllowed(_))));
    assert!(matches!(agent.remove_passkey("abc").await, Err(ClientError::NotAllowed(_))));
}
