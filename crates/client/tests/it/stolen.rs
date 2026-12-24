//! What a stolen device can do to the others: it holds the account key and its own keys, and the
//! server may help it.
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto as crypto;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;

pub fn account_key(of: &Device) -> crypto::AccountKey {
    crypto::AccountKey::from_bytes(of.newest_secret("account_key").try_into().unwrap())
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
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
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
        assert!(a.sync_status().problem.unwrap().contains("one of the user's phones"));
    }
    // Work goes on, also on the record with the false edit, and for new devices.
    let two = a.update(&one.envelope.id, &one.envelope.version_id, condition("Two"));
    match two {
        Err(ClientError::Conflict) => panic!("a refused edit counts as the current version"),
        r => _ = r.unwrap(),
    };
    assert_eq!(a.sync().await.unwrap().waiting, 0);
    let c = join(&server, &a).await;
    c.sync().await.unwrap();
    assert_eq!(names(&c), ["Two"]);
    assert!(c.sync_status().problem.unwrap().contains("one of the user's phones"));

    // The thief deletes the traces. The warning stays until the device is removed.
    for record in &false_ones[1..] {
        let tombstone = crypto::sign_tombstone(&thief.account, "general", &record.envelope.id, &thief.principal, &thief.secret);
        thief.call("POST", "/tombstones", Some(serde_json::to_value(tombstone).unwrap())).await;
    }
    a.sync().await.unwrap();
    assert_eq!(a.problems().unwrap().len(), 1);
    assert!(a.sync_status().problem.unwrap().contains("one of the user's phones"));
    sign_out_others(&a).await;
    assert!(!a.sync_status().problem.unwrap_or_default().contains("one of the user's phones"));
    assert!(b.sync().await.is_err());
    assert!(c.sync().await.is_err());
    sign_in(&c).await.unwrap();
    c.sync().await.unwrap();
    assert_eq!((names(&c), c.sync_status().problem), (vec!["Two".to_owned()], a.sync_status().problem));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revocation_that_comes_too_late_is_made_again() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    a.sync().await.unwrap();
    // The agent writes while A's revocation is on its way.
    let before = a.proxy.sent_to("POST /account/update").len();
    let (arrived, go) = a.proxy.hold("POST /account/update");
    let client = a.client.clone();
    let ended = agent.id();
    let revoking = tokio::spawn(async move { client.end_agent_access(&ended).await });
    arrived.notified().await;
    agent.propose_all(vec![condition("Last")]).unwrap();
    agent.sync().await.unwrap();
    go.notify_one();
    revoking.await.unwrap().unwrap();
    assert_eq!(a.proxy.sent_to("POST /account/update").len(), before + 2);
    // Dated after everything it wrote, so nobody refuses it.
    let c = join(&server, &a).await;
    c.sync().await.unwrap();
    assert_eq!(c.proposals().unwrap().len(), 1);
    assert!(c.problems().unwrap().is_empty() && a.problems().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revocation_dated_too_early_is_shown() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let thief = join(&server, &a).await;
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
    let c = phone_of(&server, &a).await;
    sign_in(&c).await.unwrap();
    let rogue = Rogue::new(&server, &thief).await;
    serve_account(&c.proxy, next_state(&key, &rogue.state, vec![], vec![key.sign_revocation(&end)]));
    c.sync().await.unwrap();
    assert!(names(&c).is_empty());
    assert!(c.problems().unwrap()[0].message.contains("or the revocation was dated too early"));
    // So the user decides.
    assert_eq!(name_of(&c.late_entries().unwrap()[0].entry), "Good");
}

