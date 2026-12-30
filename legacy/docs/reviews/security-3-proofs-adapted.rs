//! Review 4. To run: copy to crates/client/tests/it/review4.rs, add `mod review4;` to main.rs, and add to the
//! client's dev-dependencies: sqlx = { version = "0.9", default-features = false, features = ["postgres", "runtime-tokio"] }
//! Every test passes while the bug is there.
use crate::stolen::{account_key, serve_account};
use crate::support::*;
use anamnesis_ai::{
    Ai, InputFile,
    model::{ChatRequest, Model, Page},
};
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto as crypto;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};

const TABLES: [&str; 12] = ["accounts", "passkeys", "principals", "retired_principals", "sessions", "wrapped_keys", "account_keys", "account_key_copies", "records", "log", "blobs", "usage"];
async fn sql(server: &TestServer, text: String) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(text)).execute(server.database()).await.unwrap();
}
/// A backup of the whole server, or what a hostile one keeps.
async fn save(server: &TestServer) {
    let mut all = String::from("DROP SCHEMA IF EXISTS saved CASCADE; CREATE SCHEMA saved;");
    for t in TABLES {
        all += &format!("CREATE TABLE saved.{t} AS TABLE public.{t};");
    }
    sql(server, all).await;
}
async fn put_back(server: &TestServer) {
    let mut all = String::from("DELETE FROM public.accounts;");
    for t in TABLES {
        all += &format!("INSERT INTO public.{t} OVERRIDING SYSTEM VALUE SELECT * FROM saved.{t};");
    }
    sql(server, all).await;
}
/// The same account state with another number, signed with the key that the thief has.
fn renumbered(key: &crypto::AccountKey, state: &AccountState, epoch: u64) -> AccountState {
    let mut manifest: Manifest = serde_json::from_str(&state.manifest.manifest).unwrap();
    manifest.epoch = epoch;
    manifest.previous = Some(crypto::manifest_hash(&state.manifest));
    AccountState { manifest: key.sign_manifest_v1(&manifest), ..state.clone() }
}
async fn set_manifest(server: &TestServer, m: &SignedManifest) {
    sql(server, format!("UPDATE public.accounts SET manifest = '{}', manifest_signature = '{}'", m.manifest, m.signature)).await;
}
/// As in review2.rs: a new version of every key, which every device can open, with a junk account copy.
async fn false_copies(server: &TestServer, stolen: &Device) {
    let key = account_key(stolen);
    let thief = Rogue::new(server, stolen).await;
    let mut manifest: Manifest = serde_json::from_str(&thief.state.manifest.manifest).unwrap();
    manifest.epoch += 1;
    manifest.previous = Some(crypto::manifest_hash(&thief.state.manifest));
    let mut wrapped = Vec::new();
    for (collection, ids) in &mut manifest.keys {
        let (good, junk) = (crypto::CollectionKey::generate(), crypto::CollectionKey::generate());
        ids.push(good.key_id());
        let purpose = format!("collection:{collection}:{}", ids.len());
        wrapped.push(key.wrap_collection_key(&thief.account, &purpose, &junk.to_bytes()).unwrap());
        for cert in thief.state.certs.iter().map(|c| serde_json::from_str::<PrincipalCert>(&c.cert).unwrap()) {
            wrapped.push(key.wrap_key(&thief.account, &cert.principal, &cert.kem_public, &purpose, &good.to_bytes()).unwrap());
        }
    }
    let update = AccountUpdate { certs: vec![], revocations: vec![], wrapped_keys: wrapped, manifest: key.sign_manifest_v1(&manifest) };
    let answer = thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
    assert_eq!(answer["account"], json!(thief.account), "{answer}");
}

// ---- the epoch in a passkey's wrap ----

/// Thief and server. While a passkey is added, the server shows a state that the thief signed with a high
/// number. That passkey's wrap of the OLD key then beats every later key.
#[tokio::test(flavor = "multi_thread")]
async fn a1_an_added_passkey_leads_back_to_the_thiefs_key() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();
    stolen.sync().await.unwrap();
    let thiefs = a.fingerprint();
    let key = account_key(&stolen);
    let real = Rogue::new(&server, &stolen).await.state;
    sign_in(&a).await.unwrap();
    // Control: a passkey that was added without the forged number.
    let honest = add_passkey(&server, &a, Prf::AtCreation).await.unwrap();
    // Only for this one request. No list or name changes, so nothing is shown to the user.
    set_manifest(&server, &renumbered(&key, &real, 1_000_000).manifest).await;
    let second = add_passkey(&server, &a, Prf::AtCreation).await.unwrap();
    save(&server).await;
    set_manifest(&server, &real.manifest).await;

    // The theft is noticed, and the user does what the app says.
    sign_out_others(&a).await;
    a.create(condition("Written after the sign-out")).unwrap();
    assert_eq!(a.sync().await.unwrap().problem, None);
    assert!(stolen.sync().await.is_err());
    let safe = a.fingerprint();
    assert_ne!(safe, thiefs);

    // Later the server goes back to what it kept. The first passkey is refused, as it should be. The second is not.
    put_back(&server).await;
    assert!(a.sync().await.is_err());
    assert!(matches!(sign_in(&a).await, Err(ClientError::ServerRestored)));
    assert!(matches!(sign_in_with(&a, &honest).await, Err(ClientError::ServerRestored)));
    assert_eq!(sign_in_with(&a, &second).await.unwrap(), State::Ready);
    assert_eq!(a.fingerprint(), thiefs, "this phone is back on the key that the thief has");
    if a.sync().await.is_err() {
        println!("phase after the first try: {:?}", a.phase());
        sign_in_with(&a, &second).await.unwrap();
        a.sync().await.unwrap();
    }
    stolen.sync().await.unwrap();
    assert_eq!(names(&stolen), ["Before", "Written after the sign-out"]);
}

/// Thief and server. One forged number shown once to another phone of the user, and it refuses the new key
/// from then on, also from an honest server.
#[tokio::test(flavor = "multi_thread")]
async fn a2_one_forged_number_shuts_a_phone_out_for_good() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let (b, stolen) = (join(&server, &a).await, join(&server, &a).await);
    let real = Rogue::new(&server, &b).await.state;
    serve_account(&b.proxy, renumbered(&account_key(&stolen), &real, 1_000_000));
    b.sync().await.unwrap();
    b.proxy.honest();
    b.create(condition("Only on B")).unwrap();
    sign_out_others(&a).await;
    assert!(b.sync().await.is_err());
    for _ in 0..2 {
        assert_tampering(sign_in(&b).await, "old account key");
        assert_tampering(b.check_sign_out_everywhere_else().await, "old account key");
    }
    assert!(b.sign_out(false).await.is_err(), "the only way out erases what was not sent");
}

// ---- the owner cannot sign the thief out ----

/// The thief alone. Each time the user has looked at the list, one more unreadable record is there.
#[tokio::test(flavor = "multi_thread")]
async fn b1_junk_keeps_the_owner_from_signing_the_thief_out() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let mut thief = Rogue::new(&server, &stolen).await;
    thief.keys.clear();
    let junk = async || {
        let one = thief.record(condition("Junk"), None, RecordState::Confirmed);
        assert_eq!(thief.push(&thief.seal(&one, seen_nothing())).await["status"], "accepted");
    };
    junk().await;
    for round in 1..=5 {
        sign_in(&a).await.unwrap();
        assert_eq!(a.check_sign_out_everywhere_else().await.unwrap().len(), round);
        junk().await;
        match a.sign_out_everywhere_else().await {
            Err(ClientError::NotAllowed(m)) => assert!(m.contains("look at the list first"), "{m}"),
            r => panic!("{r:?}"),
        }
    }
    assert!(a.proxy.sent_to("POST /account/hold").is_empty(), "it never came to the hold");
    stolen.sync().await.unwrap();
}

/// The thief alone. Files are brought back one by one before the hold. 1/100 of the real numbers: 100 kept
/// files instead of 10,000, and 5 s instead of 50 ms for each request.
#[tokio::test(flavor = "multi_thread")]
async fn b2_kept_files_use_up_the_passkey_session() {
    let server = Arc::new(TestServer::start().await);
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let thief = Rogue::new(&server, &stolen).await;
    let ids: Vec<_> = (0..100).map(|_| id()).collect();
    for id in &ids {
        assert_eq!(thief.call("PUT", &format!("/blobs/{id}?collection=general&key_version=1"), Some(json!("x"))).await, Value::Null);
    }
    let (slow, proxy) = (server.clone(), a.proxy.clone());
    let clock = tokio::spawn(async move {
        let mut seen = 0;
        loop {
            let now = proxy.sent_to("POST /blobs/").len();
            slow.advance_clock(Duration::from_secs(5) * u32::try_from(now - seen).unwrap());
            seen = now;
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    });
    for round in 0..2 {
        let thief = Rogue::new(&server, &stolen).await;
        for id in &ids {
            thief.call("DELETE", &format!("/blobs/{id}?collection=general"), None).await;
        }
        sign_in(&a).await.unwrap();
        assert_eq!(a.check_sign_out_everywhere_else().await.unwrap(), []);
        let result = a.sign_out_everywhere_else().await;
        println!("round {round}: {result:?} after {} requests", a.proxy.sent_to("POST /blobs/").len());
        assert!(matches!(result, Err(ClientError::PasskeyNeeded)));
        // Whoever is in keeps the session alive.
        stolen.sync().await.unwrap();
    }
    assert!(a.proxy.sent_to("POST /account/hold").is_empty());
    clock.abort();
}

/// The thief alone. The whole log is read once before the hold and once during it. 1/100 of the real numbers:
/// a quota of 50 MB instead of 5 GB, and 80 kB/s instead of 8 MB/s (64 Mbit/s).
#[tokio::test(flavor = "multi_thread")]
async fn b3_a_long_log_uses_up_the_passkey_session() {
    let server = Arc::new(TestServer::start_with(|c| c.account_storage_bytes /= 100).await);
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let thief = Rogue::new(&server, &stolen).await;
    // Ordinary readable records, so no list is involved.
    let mut big = condition("Long");
    big.note = Some("x".repeat(900_000));
    let mut count = 0;
    while thief.push(&thief.seal(&thief.record(big.clone(), None, RecordState::Confirmed), seen_nothing())).await["status"] == "accepted" {
        count += 1;
    }
    println!("{count} records of 0.9 MB until the quota was full");
    let slow = server.clone();
    a.proxy.lie(move |route, value| {
        if route == "GET /versions" {
            slow.advance_clock(Duration::from_secs(value.to_string().len() as u64 / 80_000));
        }
    });
    for _ in 0..2 {
        sign_in(&a).await.unwrap();
        let result = a.sign_out_everywhere_else().await;
        println!("{result:?}");
        assert!(matches!(result, Err(ClientError::PasskeyNeeded)));
    }
    assert!(a.proxy.sent_to("POST /account/sign-out-others").is_empty());
}

// ---- data loss ----

/// The thief alone. Files that belong to no document fill the quota. They outlive the sign-out, and nothing in
/// the app shows or deletes them, so nothing new is ever stored again.
#[tokio::test(flavor = "multi_thread")]
async fn c1_junk_files_fill_the_account_for_good() {
    let server = TestServer::start_with(|c| c.account_storage_bytes = 2_000_000).await;
    let a = sign_up(&server).await;
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();
    let stolen = join(&server, &a).await;
    let thief = Rogue::new(&server, &stolen).await;
    for size in [400_000, 40_000, 4_000, 400, 40, 1] {
        while thief.call("PUT", &format!("/blobs/{}?collection=general&key_version=1", id()), Some(json!("x".repeat(size)))).await == Value::Null {}
    }
    let junk = on_server(&server, &stolen).await.len();
    sign_out_others(&a).await;
    a.create(condition("After")).unwrap();
    for _ in 0..2 {
        let status = a.sync().await.unwrap();
        assert_eq!(status.waiting, 1, "{status:?}");
    }
    sign_out_others(&a).await;
    println!("{:?}, {junk} junk files", a.sync_status());
    assert_eq!((a.sync_status().waiting, on_server(&server, &a).await.len()), (1, junk));
    assert_eq!(names_on_new_phone(&server, &a).await, ["Before"]);
}

/// The thief alone. The record comes back with the phone that could read it, but its file does not: the server has
/// one of that name, which nobody can open. No phone says so, and signing out erases the last copy.
#[tokio::test(flavor = "multi_thread")]
async fn c2_a_file_under_a_lost_key_is_not_uploaded_again() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    false_copies(&server, &stolen).await;
    a.sync().await.unwrap();
    let scan = attach(&a, "Scan", b"scan");
    a.sync().await.unwrap();
    // As the app says to a new phone.
    let fresh = phone_of(&server, &a).await;
    println!("new phone {:?}", sign_in(&fresh).await);
    println!("list {}", fresh.check_sign_out_everywhere_else().await.unwrap().len());
    fresh.sign_out_everywhere_else().await.unwrap();
    assert!(a.sync().await.is_err());
    sign_in(&a).await.unwrap();
    a.sync().await.unwrap();
    fresh.sync().await.unwrap();
    assert!(fresh.get(&scan.envelope.id).unwrap().is_some(), "the document is back");
    println!("{:?}", fresh.document_file(&scan.envelope.id, 0).await);
    assert!(matches!(fresh.document_file(&scan.envelope.id, 0).await, Err(ClientError::Integrity(_))));
    for d in [&a, &fresh] {
        assert_eq!((d.sync_status().problem, d.sync_status().waiting), (None, 0), "nobody says so");
    }
    // The only copy goes without a question.
    assert_eq!(a.document_file(&scan.envelope.id, 0).await.unwrap(), b"scan");
    a.sign_out(false).await.unwrap();
    assert!(join(&server, &a).await.document_file(&scan.envelope.id, 0).await.is_err());
}

/// The thief alone. This phone alone holds the good key and knows it, and an ordinary sign-out erases it unasked.
#[tokio::test(flavor = "multi_thread")]
async fn c3_an_ordinary_sign_out_erases_the_only_good_key() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();
    let stolen = join(&server, &a).await;
    false_copies(&server, &stolen).await;
    a.create(condition("After")).unwrap();
    let status = a.sync().await.unwrap();
    println!("{status:?}");
    assert_eq!(status.waiting, 0);
    a.sign_out(false).await.unwrap();
    let fresh = phone_of(&server, &a).await;
    println!("new phone {:?}", sign_in(&fresh).await);
    println!("list {}", fresh.check_sign_out_everywhere_else().await.unwrap().len());
    fresh.sign_out_everywhere_else().await.unwrap();
    assert_eq!(names(&fresh), ["Before"]);
}

// ---- a restored server ----

/// The open point: what else the return to an older state under the same key does.
#[tokio::test(flavor = "multi_thread")]
async fn d1_a_restored_server_gives_an_ended_agent_what_came_after() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    let sold = join(&server, &a).await;
    let gone = a.create(condition("Deleted for good")).unwrap().envelope.id;
    a.sync().await.unwrap();
    save(&server).await;

    a.end_agent_access(&agent.id()).await.unwrap();
    sold.sign_out(false).await.unwrap();
    a.sync().await.unwrap();
    a.delete_forever(&gone).await.unwrap();
    a.create(condition("Written after the end")).unwrap();
    a.sync().await.unwrap();
    assert!(agent.sync().await.is_err());
    assert_eq!(names(&a), ["Written after the end"]);

    put_back(&server).await;
    assert!(a.sync().await.is_err());
    println!("phase: {:?}", a.phase());
    sign_in(&a).await.unwrap();
    let status = a.sync().await.unwrap();
    println!("status: {status:?}, agents: {:?}", a.agents().unwrap());
    assert_eq!(status.problem, None, "nothing tells the user");
    assert!(!a.agents().unwrap()[0].ended);
    // It had learned that its access was over. The agent's program only has to ask again.
    println!("agent: {:?}", agent.sync().await);
    println!("agent sees {:?}, the phone {:?}", names(&agent), names(&a));
    assert!(names(&agent).contains(&"Written after the end".to_owned()));
    assert!(names(&a).contains(&"Deleted for good".to_owned()));
}

// ---- scanning ----

struct Fake(&'static str, Value, AtomicUsize);
#[async_trait::async_trait]
impl Model for Fake {
    async fn read_pdf(&self, _: &InputFile) -> anamnesis_ai::Result<Vec<Page>> {
        unreachable!()
    }
    async fn chat(&self, _: ChatRequest) -> anamnesis_ai::Result<String> {
        Ok(if self.2.fetch_add(1, SeqCst) == 0 { self.0.into() } else { self.1.to_string() })
    }
}
/// The fix of finding 8 takes words about someone else as words about the patient.
#[tokio::test(flavor = "multi_thread")]
async fn e1_a_scan_still_rules_out_a_disease_that_is_treated() {
    let answer = json!({ "kind": "letter", "visit_was_hospital_stay": false, "organisation_kind": "unknown", "medicines": [], "allergies": [], "results": [], "vaccinations": [], "procedures": [], "recommendations": [],
        "has_unreadable_parts": false, "conditions": [{ "name": "Epilepsy", "state": "ruled_out", "body_site": null }] });
    for page in ["Epilepsy, on levetiracetam 500 mg twice daily.\nFamily history: no epilepsy in parents or siblings.", "Seizure clinic. Epilepsy since 1998, on valproate. Without epilepsy and with normal EEG: brother."] {
        let ai = Ai::with_model(Arc::new(Fake(page, answer.clone(), AtomicUsize::new(0))));
        let png = InputFile { name: "x.png".into(), media_type: "image/png".into(), data: b"\x89PNG....".to_vec() };
        let found = ai.scan(&[png]).await.unwrap();
        println!("{:?} {:?}", found.drafts, found.unreadable);
        let Body::Condition { value } = &found.drafts[0].body else { panic!() };
        assert_eq!((value.status, &found.drafts[0].note), (ConditionStatus::RuledOut, &None));
    }
}
