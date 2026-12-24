//! The findings of the third security review, and attacks on their fixes. See docs/round-5.md.
use crate::stolen::{account_key, next_state, serve_account};
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto as crypto;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst},
    },
    time::Duration,
};

const TABLES: [&str; 12] = ["accounts", "passkeys", "principals", "retired_principals", "sessions", "wrapped_keys", "account_keys", "account_key_copies", "records", "log", "blobs", "usage"];
pub async fn sql(server: &TestServer, text: String) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(text)).execute(server.database()).await.unwrap();
}
/// A backup of the whole server, or what a hostile one keeps.
pub async fn save(server: &TestServer) {
    let mut all = String::from("DROP SCHEMA IF EXISTS saved CASCADE; CREATE SCHEMA saved;");
    for t in TABLES {
        all += &format!("CREATE TABLE saved.{t} AS TABLE public.{t};");
    }
    sql(server, all).await;
}
pub async fn put_back(server: &TestServer) {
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
pub async fn set_manifest(server: &TestServer, m: &SignedManifest) {
    sql(server, format!("UPDATE public.accounts SET manifest = '{}', manifest_signature = '{}'", m.manifest, m.signature)).await;
}
/// As in review2.rs: a new version of every key, which every device can open, with a junk account copy.
pub async fn false_copies(server: &TestServer, stolen: &Device) {
    let key = account_key(stolen);
    let thief = Rogue::new(server, stolen).await;
    let mut manifest: Manifest = serde_json::from_str(&thief.state.manifest.manifest).unwrap();
    manifest.epoch += 1;
    manifest.previous = Some(crypto::manifest_hash(&thief.state.manifest));
    let gone: Vec<_> = thief.state.revocations.iter().map(|r| serde_json::from_str::<Revocation>(&r.revocation).unwrap().principal).collect();
    let mut wrapped = Vec::new();
    for (collection, ids) in &mut manifest.keys {
        let (good, junk) = (crypto::CollectionKey::generate(), crypto::CollectionKey::generate());
        ids.push(Some(good.key_id()));
        let purpose = format!("collection:{collection}:{}", ids.len());
        wrapped.push(key.wrap_collection_key(&thief.account, &purpose, &junk.to_bytes()).unwrap());
        for cert in thief.state.certs.iter().map(|c| serde_json::from_str::<PrincipalCert>(&c.cert).unwrap()).filter(|c| !gone.contains(&c.principal)) {
            wrapped.push(key.wrap_key(&thief.account, &cert.principal, &cert.kem_public, &purpose, &good.to_bytes()).unwrap());
        }
    }
    let update = AccountUpdate { certs: vec![], revocations: vec![], wrapped_keys: wrapped, manifest: key.sign_manifest_v1(&manifest) };
    let answer = thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
    assert_eq!(answer["account"], json!(thief.account), "{answer}");
}

pub async fn put_file(thief: &Rogue, id: &str, record: &str, content: &str) -> Value {
    thief.call("PUT", &format!("/blobs/{id}?collection=general&record={record}&key_version=1"), Some(json!(content))).await
}
pub async fn delete_file(thief: &Rogue, id: &str) {
    assert_eq!(thief.call("DELETE", &format!("/blobs/{id}?collection=general"), None).await, Value::Null);
}
pub async fn write(who: &Rogue, name: &str) -> Record {
    let record = who.record(condition(name), None, RecordState::Confirmed);
    assert_eq!(who.push(&who.seal(&record, seen_nothing())).await["status"], "accepted");
    record
}
const NONE: [&str; 0] = [];

// ---- which key counts (findings 1 and 9) ----

#[tokio::test(flavor = "multi_thread")]
async fn an_added_passkey_does_not_lead_back() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let key = account_key(&stolen);
    let real = Rogue::new(&server, &stolen).await.state;
    sign_in(&a).await.unwrap();
    set_manifest(&server, &renumbered(&key, &real, 1_000_000).manifest).await;
    let second = add_passkey(&server, &a, Prf::AtCreation).await.unwrap();
    save(&server).await;
    set_manifest(&server, &real.manifest).await;
    sign_out_others(&a).await;
    // A passkey added after a sign-out is as new as that one.
    let third = add_passkey(&server, &a, Prf::AtCreation).await.unwrap();
    a.create(condition("Written after the sign-out")).unwrap();
    a.sync().await.unwrap();
    let safe = a.fingerprint();
    let b = phone_of(&server, &a).await;
    sign_in_with(&b, &third).await.unwrap();
    assert_eq!(b.fingerprint(), safe);

    put_back(&server).await;
    assert!(a.sync().await.is_err());
    let passkey = a.passkey.clone().unwrap();
    for passkey in [&passkey, &second] {
        assert_restored(sign_in_with(&a, passkey).await);
        assert_restored(add_passkey(&server, &a, Prf::AtCreation).await.map(|_| ()));
        assert_eq!(a.fingerprint(), safe);
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_forged_number_shuts_nobody_out() {
    for (signed_out, number) in [(false, 1_000_000), (true, 1_000_000), (false, crypto::MAX_COUNTER), (true, crypto::MAX_COUNTER)] {
        let server = TestServer::start().await;
        let a = sign_up(&server).await;
        let (b, stolen) = (join(&server, &a).await, join(&server, &a).await);
        let real = Rogue::new(&server, &b).await.state;
        serve_account(&b.proxy, renumbered(&account_key(&stolen), &real, number));
        b.sync().await.unwrap();
        b.proxy.honest();
        b.create(condition("Only on B")).unwrap();
        if signed_out {
            sign_out_others(&a).await;
        }
        assert!(b.sync().await.is_err());
        assert_eq!(b.phase(), if signed_out { Phase::AccessEnded } else { Phase::LogChanged });
        if signed_out {
            sign_in(&b).await.unwrap();
        } else {
            assert_restored(sign_in(&b).await);
            b.sign_out_everywhere_else().await.unwrap();
            sign_in(&a).await.unwrap();
        }
        assert_eq!(b.phase(), Phase::Open);
        assert_eq!(b.sync().await.unwrap().waiting, 0);
        a.sync().await.unwrap();
        assert_eq!(names(&a), ["Only on B"]);
        b.end_agent_access(&connect(&server, &b, "Agent", &GENERAL).await.id()).await.unwrap();
    }
}

// ---- signing everyone else out (findings 2, 3 and 4) ----

/// The thief acts between any two requests, from the first one after the passkey on.
#[tokio::test(flavor = "multi_thread")]
async fn nothing_changes_under_the_users_hands() {
    let server = Arc::new(TestServer::start().await);
    let a = sign_up(&server).await;
    let scan = attach(&a, "Scan", b"scan");
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();
    let stolen = join(&server, &a).await;
    let mut thief = Rogue::new(&server, &stolen).await;
    thief.keys.clear();
    write(&thief, "Junk").await;
    let (thief, key, blob) = (Arc::new(thief), account_key(&stolen), blob_of(&scan));
    let got_in = Arc::new(AtomicUsize::new(0));
    let (acts, file) = (got_in.clone(), blob.clone());
    sign_in(&a).await.unwrap();
    a.proxy.before_each(move |_| {
        let (thief, key, blob, acts) = (thief.clone(), key.clone(), file.clone(), acts.clone());
        async move {
            let junk = thief.seal(&thief.record(condition("Junk"), None, RecordState::Confirmed), seen_nothing());
            if thief.push(&junk).await["status"] == "accepted" {
                acts.fetch_add(1, SeqCst);
            }
            thief.call("DELETE", &format!("/blobs/{blob}?collection=general"), None).await;
            put_file(&thief, &id(), &id(), "junk").await;
            let next = next_state(&key, &thief.state, vec![], vec![]);
            let update = AccountUpdate { certs: vec![], revocations: vec![], wrapped_keys: vec![], manifest: next.manifest };
            thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
        }
    });
    let list = a.check_sign_out_everywhere_else().await.unwrap();
    assert_eq!(list.len(), 2, "what was there before the hold");
    assert_eq!(got_in.load(SeqCst), 1, "only before the hold");
    assert_eq!(a.check_sign_out_everywhere_else().await.unwrap(), list);
    a.sign_out_everywhere_else().await.unwrap();
    assert_eq!(a.proxy.sent_to("POST /account/sign-out-others").len(), 1);
    a.proxy.honest();
    a.sync().await.unwrap();
    assert!(stolen.sync().await.is_err());
    // The file that the thief deleted is back, and the junk is not.
    assert_eq!(on_server(&server, &a).await, [blob]);

    // What nobody can read is offered once, and can be deleted.
    let left = a.unreadable_records().unwrap();
    assert!(left.iter().all(|u| u.at.is_some() && u.versions == 1));
    assert_eq!(left, list);
    for u in left {
        a.delete_forever(&u.record).await.unwrap();
    }
    assert_eq!(a.unreadable_records().unwrap(), []);
    sign_out_others(&a).await;
    let fresh = join(&server, &a).await;
    assert_eq!((names(&fresh), fresh.sync_status().problem), (vec!["Before".to_owned()], None));
    assert_eq!(fresh.document_file(&scan.envelope.id, 0).await.unwrap(), b"scan");
}

/// 100 kept files, and 5 s for each request.
#[tokio::test(flavor = "multi_thread")]
async fn kept_files_cost_no_time() {
    let server = Arc::new(TestServer::start().await);
    let a = sign_up(&server).await;
    let scan = attach(&a, "Scan", b"scan");
    a.sync().await.unwrap();
    let stolen = join(&server, &a).await;
    let thief = Rogue::new(&server, &stolen).await;
    for id in (0..100).map(|_| id()) {
        assert_eq!(put_file(&thief, &id, &id, "x").await, Value::Null);
        delete_file(&thief, &id).await;
    }
    delete_file(&thief, &blob_of(&scan)).await;
    sign_in(&a).await.unwrap();
    let slow = server.clone();
    a.proxy.before_each(move |_| {
        slow.advance_clock(Duration::from_secs(5));
        async {}
    });
    a.sign_out_everywhere_else().await.unwrap();
    a.proxy.honest();
    assert_eq!(on_server(&server, &a).await, [blob_of(&scan)]);
}

/// Its keys look damaged, so it can get in only by signing the others out.
async fn enter_damaged(phone: &Device) {
    phone.proxy.lie(|route, value| {
        if route == "GET /account" {
            value["wrapped_keys"] = json!([]);
        }
    });
    assert!(matches!(sign_in(phone).await, Err(ClientError::OthersMustSignOut(_))));
    phone.proxy.honest();
}
/// Pages of a long log that take 4 minutes each. The session is much older than 5 minutes at the end.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_log_is_read_once() {
    let server = Arc::new(TestServer::start().await);
    let a = sign_up(&server).await;
    let mut big = condition("Long");
    big.note = Some("x".repeat(900_000));
    for _ in 0..20 {
        a.create(big.clone()).unwrap();
    }
    a.sync().await.unwrap();
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    agent.propose_all(vec![condition("Idea")]).unwrap();
    agent.sync().await.unwrap();
    let member = join(&server, &a).await;
    let (new, other) = (phone_of(&server, &a).await, phone_of(&server, &a).await);
    for phone in [&new, &other] {
        enter_damaged(phone).await;
    }
    // A lost connection after two pages. The user comes back in another session, and it goes on from there.
    let pages = || other.proxy.sent_to("GET /versions").len();
    other.proxy.fail_after("GET /versions", 2);
    assert!(matches!(other.check_sign_out_everywhere_else().await, Err(ClientError::Offline)));
    other.proxy.honest();
    server.advance_clock(Duration::from_secs(10 * 60));
    // What it has read of this agent still counts.
    a.end_agent_access(&agent.id()).await.unwrap();
    let from = pages();
    enter_damaged(&other).await;
    other.check_sign_out_everywhere_else().await.unwrap();
    let rest = pages() - from;
    other.cancel_sign_out_everywhere_else().await.unwrap();
    let mut all = 0;
    for (phone, is_new) in [(&member, false), (&new, true)] {
        sign_in(phone).await.ok();
        let from = phone.proxy.sent_to("GET /versions").len();
        let slow = server.clone();
        phone.proxy.before_each(move |route| {
            if route == "GET /versions" {
                slow.advance_clock(Duration::from_secs(4 * 60));
            }
            async {}
        });
        assert_eq!(phone.check_sign_out_everywhere_else().await.unwrap(), []);
        let pages = phone.proxy.sent_to("GET /versions").len() - from;
        assert!(if is_new { pages >= 3 } else { pages == 1 }, "{pages} pages");
        all = pages;
        phone.cancel_sign_out_everywhere_else().await.unwrap();
        phone.proxy.honest();
    }
    assert!(rest < all, "{rest} of {all}");
    // Checked, and then once more for the change itself: only the end is asked for.
    let before = new.proxy.sent_to("GET /versions").len();
    new.proxy.fail_after("POST /account/sign-out-others", 0);
    assert!(matches!(new.sign_out_everywhere_else().await, Err(ClientError::Offline)));
    new.proxy.honest();
    assert_eq!(new.proxy.sent_to("GET /versions").len(), before + 5, "it tried 5 times, each time with one page");
    new.sign_out_everywhere_else().await.unwrap();
    assert_eq!(names(&new).len(), 20);
}

/// The connection fails at every single request. Nothing starts again from the beginning, and nothing is lost.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_connection_is_no_new_start() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    attach(&a, "Scan", b"scan");
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();
    let stolen = join(&server, &a).await;
    let mut thief = Rogue::new(&server, &stolen).await;
    thief.keys.clear();
    write(&thief, "Junk").await;
    sign_in(&a).await.unwrap();
    for sign_out in [false, true] {
        let mut requests = 0;
        loop {
            a.proxy.fail_after("", requests);
            let done = if sign_out { a.sign_out_everywhere_else().await } else { a.check_sign_out_everywhere_else().await.map(|_| ()) };
            a.proxy.honest();
            match done {
                Err(ClientError::Offline) => requests += 1,
                r => break r.unwrap(),
            }
        }
        assert!(requests >= 5, "{requests}");
    }
    a.sync().await.unwrap();
    assert!(stolen.sync().await.is_err());
    assert_eq!(names_on_new_phone(&server, &a).await, ["Before"]);
}

/// The user goes back: the others go on at once. Also without a hold, and after the session has ended.
#[tokio::test(flavor = "multi_thread")]
async fn the_user_goes_back() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    sign_in(&a).await.unwrap();
    a.cancel_sign_out_everywhere_else().await.unwrap();
    a.check_sign_out_everywhere_else().await.unwrap();
    b.create(condition("B")).unwrap();
    assert!(matches!(b.sync().await, Err(ClientError::Offline)));
    a.cancel_sign_out_everywhere_else().await.unwrap();
    assert_eq!(b.sync().await.unwrap().waiting, 0);
    // It can start again.
    a.sign_out_everywhere_else().await.unwrap();
    server.advance_clock(Duration::from_secs(6 * 60));
    a.cancel_sign_out_everywhere_else().await.unwrap();
    assert!(matches!(a.check_sign_out_everywhere_else().await, Err(ClientError::PasskeyNeeded)));
    a.cancel_sign_out_everywhere_else().await.unwrap();
}

/// Both phones of the user at the same moment.
#[tokio::test(flavor = "multi_thread")]
async fn two_phones_sign_each_other_out() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    for (phone, name) in [(&a, "A"), (&b, "B")] {
        attach(phone, name, name.as_bytes());
        phone.create(condition(name)).unwrap();
        phone.sync().await.unwrap();
        phone.create(condition(&format!("{name} later"))).unwrap();
    }
    for _ in 0..3 {
        for phone in [&a, &b] {
            sign_in(phone).await.unwrap();
        }
        let (x, y) = tokio::join!(a.sign_out_everywhere_else(), b.sign_out_everywhere_else());
        assert!(x.is_ok() || y.is_ok(), "{x:?} {y:?}");
    }
    for _ in 0..2 {
        for phone in [&a, &b] {
            sign_in(phone).await.unwrap();
            assert_eq!(phone.sync().await.unwrap().waiting, 0);
        }
    }
    let fresh = join(&server, &a).await;
    a.sync().await.unwrap();
    for phone in [&a, &b, &fresh] {
        assert_eq!(names(phone), ["A", "A later", "B", "B later"]);
        assert_eq!(phone.sync_status().problem, None);
        let documents = phone.list(RecordKind::Document).unwrap();
        assert_eq!(documents.len(), 2);
        for d in documents {
            assert_eq!(phone.document_file(&d.envelope.id, 0).await.unwrap().len(), 1);
        }
    }
}

// ---- nothing lost, nothing stuck (findings 5, 6 and 7) ----

#[tokio::test(flavor = "multi_thread")]
async fn junk_files_give_the_room_back() {
    let server = TestServer::start_with(|c| c.account_storage_bytes = 2_000_000).await;
    let a = sign_up(&server).await;
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();
    let stolen = join(&server, &a).await;
    let mut thief = Rogue::new(&server, &stolen).await;
    thief.keys.clear();
    let hidden = write(&thief, "Junk").await.envelope.id;
    // Deleted ones fill the room for kept files, then live ones the quota. Some name a record that nobody can read.
    for _ in 0..4 {
        let blob = id();
        assert_eq!(put_file(&thief, &blob, &id(), &"x".repeat(490_000)).await, Value::Null);
        delete_file(&thief, &blob).await;
    }
    for size in [400_000, 40_000, 4_000, 400, 40, 1] {
        loop {
            let record = if size == 4_000 { hidden.clone() } else { id() };
            if put_file(&thief, &id(), &record, &"x".repeat(size)).await != Value::Null {
                break;
            }
        }
    }
    sign_in(&a).await.unwrap();
    assert_eq!(a.check_sign_out_everywhere_else().await.unwrap().len(), 1);
    a.sign_out_everywhere_else().await.unwrap();
    // Only what the user can delete is left, and deleting it is never refused.
    assert!(!on_server(&server, &a).await.is_empty());
    a.delete_forever(&hidden).await.unwrap();
    assert_eq!(on_server(&server, &a).await, NONE);
    let scan = attach(&a, "Big", &vec![7; 1_500_000]);
    assert_eq!((a.sync().await.unwrap().waiting, a.sync_status().problem), (0, None));
    a.delete_forever(&scan.envelope.id).await.unwrap();
    assert_eq!(names_on_new_phone(&server, &a).await, ["Before"]);
}

/// Two phones could read it, but no new phone can open the thief's key.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_under_a_lost_key_comes_back() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let (b, stolen) = (join(&server, &a).await, join(&server, &a).await);
    let early = attach(&a, "Early", b"early");
    a.sync().await.unwrap();
    for phone in [&a, &b] {
        no_repair(phone);
    }
    false_copies(&server, &stolen).await;
    a.sync().await.unwrap();
    let scan = attach(&a, "Scan", b"scan");
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    b.document_file(&scan.envelope.id, 0).await.unwrap();

    let fresh = phone_of(&server, &a).await;
    assert!(matches!(sign_in(&fresh).await, Err(ClientError::OthersMustSignOut(_))));
    let lost = fresh.check_sign_out_everywhere_else().await.unwrap();
    assert_eq!((lost.len(), &lost[0].record, lost[0].versions), (1, &scan.envelope.id, 1));
    fresh.sign_out_everywhere_else().await.unwrap();
    // The other one stays, because the user may delete its record.
    assert_eq!(on_server(&server, &fresh).await.len(), 2);
    for phone in [&a, &b] {
        phone.proxy.honest();
        assert!(phone.sync().await.is_err());
        sign_in(phone).await.unwrap();
        // For this phone nothing is lost: it still has the content.
        assert_eq!(phone.check_sign_out_everywhere_else().await.unwrap(), []);
        phone.cancel_sign_out_everywhere_else().await.unwrap();
    }
    // The new phone has no use for it, also when it signs the others out again.
    assert_eq!(fresh.check_sign_out_everywhere_else().await.unwrap().len(), 1);
    fresh.cancel_sign_out_everywhere_else().await.unwrap();
    // Both at once give it back under its own name.
    let (x, y) = tokio::join!(a.sync(), b.sync());
    println!("{x:?} {y:?}");
    for phone in [&a, &b, &a, &b, &fresh] {
        let status = phone.sync().await.unwrap();
        assert_eq!((status.waiting, status.conflicts, status.problem), (0, 0, None));
    }
    let next = join(&server, &a).await;
    for phone in [&fresh, &next, &a, &b] {
        for (document, content) in [(&early, &b"early"[..]), (&scan, b"scan")] {
            assert_eq!(phone.document_file(&document.envelope.id, 0).await.unwrap(), content);
        }
    }
    a.sign_out(false).await.unwrap();
}

/// The record can be read, but its file cannot. The user hears of it before it is too late, and a phone that has the file
/// gives it back, also for a proposal that waits.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_file_is_in_the_list() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let details = Document { kind: "letter".into(), title: Some("Read by the AI".into()), issued_at: None, issuer: None, language: None, files: vec![], pages: None, expires_at: None, text: None };
    let files = vec![FileData { name: "x".into(), media_type: "image/png".into(), data: b"scan".to_vec() }];
    let (scan, _) = a.store_scan(files, ScanDraft { collection: Collection::General, details, records: vec![] }).unwrap();
    // The record arrives, the file waits.
    a.proxy.refuse(&format!("PUT /blobs/{}", blob_of(&scan)), 507, json!({ "code": "storage_full", "message": "" }), 1);
    a.sync().await.unwrap();
    no_repair(&a);
    false_copies(&server, &stolen).await;
    assert_eq!(a.sync().await.unwrap().waiting, 0);

    let fresh = phone_of(&server, &a).await;
    assert!(matches!(sign_in(&fresh).await, Err(ClientError::OthersMustSignOut(_))));
    // While the user looks at the list, nobody else can write.
    assert!(matches!(fresh.sign_out_everywhere_else().await, Err(ClientError::NotAllowed(_))));
    a.create(condition("Waits")).unwrap();
    assert!(matches!(a.sync().await, Err(ClientError::Offline)));
    let expected = UnreadableRecord { record: scan.envelope.id.clone(), collection: Collection::General, at: None, versions: 0 };
    assert_eq!(fresh.check_sign_out_everywhere_else().await.unwrap(), std::slice::from_ref(&expected));
    fresh.cancel_sign_out_everywhere_else().await.unwrap();
    // The phone that has it is not told the same.
    sign_in(&a).await.unwrap();
    assert_eq!(a.check_sign_out_everywhere_else().await.unwrap(), []);
    a.cancel_sign_out_everywhere_else().await.unwrap();

    assert!(matches!(sign_in(&fresh).await, Err(ClientError::OthersMustSignOut(_))));
    fresh.sign_out_everywhere_else().await.unwrap();
    assert_eq!(fresh.unreadable_records().unwrap(), []);
    assert_eq!(on_server(&server, &fresh).await, NONE);
    a.proxy.honest();
    sign_in(&a).await.unwrap();
    assert_eq!(a.sync().await.unwrap().waiting, 0);
    for phone in [&a, &join(&server, &a).await] {
        let now = phone.get(&scan.envelope.id).unwrap().unwrap();
        assert_eq!(blob_of(&now), blob_of(&scan), "the file keeps its name");
        let waits = phone.proposals().unwrap();
        assert_eq!((waits.len(), blob_of(&waits[0].proposed)), (1, blob_of(&now)));
        assert_eq!(phone.document_file(&scan.envelope.id, 0).await.unwrap(), b"scan");
    }
    assert_eq!(on_server(&server, &a).await.len(), 1);
}

/// A file whose document had not arrived when the user signed the others out, and one that a thief deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_without_its_document_comes_back() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let scan = attach(&b, "Scan", b"scan");
    b.proxy.fail_after("POST /versions", 0);
    assert!(b.sync().await.is_err());
    b.proxy.honest();
    assert_eq!(on_server(&server, &a).await, [blob_of(&scan)]);
    sign_out_others(&a).await;
    assert_eq!(on_server(&server, &a).await, NONE);
    sign_in(&b).await.unwrap();
    assert_eq!(b.sync().await.unwrap().waiting, 0);
    assert_eq!(on_server(&server, &a).await, [blob_of(&scan)], "the same file, not a second one");
    let fresh = join(&server, &a).await;
    assert_eq!(fresh.document_file(&scan.envelope.id, 0).await.unwrap(), b"scan");

    // A phone that never had the content finds a deleted file and brings it back.
    delete_file(&Rogue::new(&server, &fresh).await, &blob_of(&scan)).await;
    let d = join(&server, &a).await;
    assert_eq!(d.sync_status().problem, None);
    assert_eq!(on_server(&server, &a).await, [blob_of(&scan)]);
    // It asks for the file to stay, although it does not have the content.
    sign_out_others(&d).await;
    assert!(d.proxy.sent_to("POST /account/sign-out-others")[0].contains(&blob_of(&scan)));
}

/// The largest list: 50,000 live files that documents name, and 10,000 deleted ones.
#[tokio::test(flavor = "multi_thread")]
async fn the_largest_list_of_files() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let mut ids = Vec::new();
    for n in 0..60 {
        let first = attach(&a, &format!("Scan {n}"), b"scan");
        let Body::Document { value } = first.body else { panic!() };
        let mut all = value.clone();
        all.files = (0..1000).map(|_| FileRef { blob_id: id(), ..value.files[0].clone() }).collect();
        ids.extend(all.files.iter().map(|f| f.blob_id.clone()));
        a.update(&first.envelope.id, &first.envelope.version_id, Draft { collection: Collection::General, source: first.envelope.source, documents: vec![], note: None, body: Body::Document { value: all } }).unwrap();
    }
    a.sync().await.unwrap();
    let account = Rogue::new(&server, &a).await.account;
    let list = ids.iter().map(|n| format!("'{n}'")).collect::<Vec<_>>().join(",");
    sql(&server, format!("INSERT INTO blobs (account, id, collection, size, sha256, object_key, record, key_version, erase_at)
        SELECT '{account}', id, 'general', 1, ''::bytea, id, id, 1, CASE WHEN n > 50000 THEN 9000000000000000 END FROM unnest(ARRAY[{list}]) WITH ORDINALITY AS t (id, n)")).await;
    let start = std::time::Instant::now();
    sign_out_others(&a).await;
    println!("{:?}", start.elapsed());
    let (live,): (i64,) = sqlx::query_as("SELECT count(*) FROM blobs WHERE erase_at IS NULL").fetch_one(server.database()).await.unwrap();
    assert_eq!(live, 60_060);
}

#[tokio::test(flavor = "multi_thread")]
async fn damaged_copies_are_repaired() {
    let server = Arc::new(TestServer::start().await);
    let a = sign_up(&server).await;
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();
    let stolen = Arc::new(join(&server, &a).await);
    false_copies(&server, &stolen).await;
    a.create(condition("After")).unwrap();
    let status = a.sync().await.unwrap();
    assert_eq!((status.waiting, status.problem), (0, None));
    assert_eq!(names_on_new_phone(&server, &a).await, ["After", "Before"]);

    // Again, and the thief does it between the last look and the end of the access.
    let (s, t, once) = (server.clone(), stolen.clone(), Arc::new(AtomicBool::new(false)));
    a.proxy.before_each(move |route| {
        let (s, t, once) = (s.clone(), t.clone(), once.clone());
        async move {
            if route == "POST /account/update" && !once.swap(true, SeqCst) {
                false_copies(&s, &t).await;
            }
        }
    });
    a.sign_out(false).await.unwrap();
    a.proxy.honest();
    assert_eq!(names_on_new_phone(&server, &a).await, ["After", "Before"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_only_good_key_is_not_erased_unasked() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    false_copies(&server, &stolen).await;
    a.create(condition("After")).unwrap();
    no_repair(&a);
    let status = a.sync().await.unwrap();
    assert_eq!(status.waiting, 0);
    assert!(status.problem.unwrap().contains("a new phone could not open 3"));
    match a.sign_out(false).await {
        Err(ClientError::NotAllowed(m)) => assert!(m.contains("a new phone could not open"), "{m}"),
        r => panic!("{r:?}"),
    }
    assert_eq!(names(&a), ["After"]);
    a.sign_out(true).await.unwrap();
}

// ---- a restored server (finding 8) ----

/// The same, stopped at every request.
#[tokio::test(flavor = "multi_thread")]
async fn back_to_an_old_key_without_a_connection() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    save(&server).await;
    sign_out_others(&a).await;
    a.create(condition("Secret")).unwrap();
    a.sync().await.unwrap();
    put_back(&server).await;
    b.create(condition("By B")).unwrap();
    b.sync().await.unwrap();
    assert_restored(sign_in(&a).await);
    let mut requests = 0;
    loop {
        a.proxy.fail_after("", requests);
        let done = a.sign_out_everywhere_else().await;
        a.proxy.honest();
        if !matches!(done, Err(ClientError::Offline)) {
            break done.unwrap();
        }
        requests += 1;
    }
    assert!(requests >= 6, "{requests}");
    a.sync().await.unwrap();
    sign_in(&b).await.unwrap();
    b.sync().await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["By B", "Secret"]);
}

/// The thief adds the certificate of this phone to the restored state, so that the server knows it again. Everything that
/// it had learned must be there too, or it asks for the passkey.
#[tokio::test(flavor = "multi_thread")]
async fn a_forged_certificate_does_not_hide_a_restore() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    let stolen = join(&server, &a).await;
    let old = Rogue::new(&server, &stolen).await.state;
    a.end_agent_access(&agent.id()).await.unwrap();
    let real = Rogue::new(&server, &stolen).await.state;
    let key = account_key(&stolen);
    let keys = |state: &AccountState| serde_json::from_str::<Manifest>(&state.manifest.manifest).unwrap().keys;
    let mut forged = AccountState { wrapped_keys: real.wrapped_keys.clone(), ..old.clone() };
    let mut manifest: Manifest = serde_json::from_str(&forged.manifest.manifest).unwrap();
    // Later than anything that this phone knows, by more than one step.
    (manifest.epoch, manifest.keys) = (50, keys(&real));
    forged.manifest = key.sign_manifest_v1(&manifest);
    serve_account(&a.proxy, forged);
    for _ in 0..2 {
        assert_tampering(a.sync().await, "does not follow");
        assert_eq!(a.phase(), Phase::LogChanged);
    }
}

// ---- the daily limit ----

#[tokio::test(flavor = "multi_thread")]
async fn a_full_day_waits_for_the_next() {
    let server = TestServer::start_with(|c| c.limits.log_entries_per_day = 5).await;
    let a = sign_up(&server).await;
    let all: Vec<_> = (0..8).map(|n| a.create(condition(&format!("{n}"))).unwrap().envelope.id).collect();
    for _ in 0..2 {
        let status = a.sync().await.unwrap();
        assert_eq!(status.waiting, 3);
        assert!(status.problem.unwrap().contains("tomorrow"));
    }
    assert_eq!(a.problems().unwrap().len(), 0);
    assert!(matches!(a.sign_out(false).await, Err(ClientError::NotAllowed(_))));
    // Deleting is always possible.
    a.delete_forever(&all[0]).await.unwrap();
    server.advance_clock(Duration::from_secs(24 * 3600));
    let status = a.sync().await.unwrap();
    assert_eq!((status.waiting, status.problem), (0, None));
}

// ---- more attacks ----

/// Lost keys stay lost over several changes, and each one has its place.
#[tokio::test(flavor = "multi_thread")]
async fn keys_lost_twice() {
    let server = TestServer::start().await;
    let mut a = sign_up(&server).await;
    for n in 0..2 {
        let stolen = join(&server, &a).await;
        no_repair(&a);
        false_copies(&server, &stolen).await;
        a.sync().await.unwrap();
        attach(&a, &format!("Scan {n}"), b"scan");
        a.sync().await.unwrap();
        let fresh = phone_of(&server, &a).await;
        assert!(matches!(sign_in(&fresh).await, Err(ClientError::OthersMustSignOut(_))));
        assert_eq!(fresh.check_sign_out_everywhere_else().await.unwrap().len(), n + 1);
        fresh.sign_out_everywhere_else().await.unwrap();
        assert_eq!(fresh.unreadable_records().unwrap().len(), n + 1);
        a = fresh;
    }
    assert_eq!(join(&server, &a).await.sync_status().waiting, 0);
}

/// The thief ends the access of an honest phone, dated before everything it wrote. The phone that signs the others out had
/// read those records before, so they stay facts there and come back for everyone.
#[tokio::test(flavor = "multi_thread")]
async fn a_backdated_end_takes_no_facts() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let (b, stolen) = (join(&server, &a).await, join(&server, &a).await);
    b.create(condition("Good")).unwrap();
    b.sync().await.unwrap();
    a.sync().await.unwrap();
    let thief = Rogue::new(&server, &stolen).await;
    let key = account_key(&stolen);
    let end = Revocation { account: thief.account.clone(), principal: b.id(), revoked_at: 0, log_seq: 0, log_hash: EMPTY.into() };
    let state = next_state(&key, &thief.state, vec![], vec![key.sign_revocation(&end)]);
    // The server helps.
    set_manifest(&server, &state.manifest).await;
    let signed = state.revocations.last().unwrap();
    let columns = format!("revoked_at = 0, revocation = '{}', revocation_signature = '{}'", signed.revocation, signed.signature);
    sql(&server, format!("UPDATE public.principals SET {columns} WHERE id = '{}'", b.id())).await;
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Good"]);
    sign_out_others(&a).await;
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Good"]);
    assert_eq!(names_on_new_phone(&server, &a).await, ["Good"]);
}

/// A phone looked at the list and went away without a word. Another one signed it out. What it had read is of no more use.
#[tokio::test(flavor = "multi_thread")]
async fn a_log_of_another_session_is_not_used() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    sign_in(&a).await.unwrap();
    a.check_sign_out_everywhere_else().await.unwrap();
    sign_out_others(&b).await;
    assert!(a.sync().await.is_err());
    sign_in(&a).await.unwrap();
    a.check_sign_out_everywhere_else().await.unwrap();
    a.sign_out_everywhere_else().await.unwrap();
    assert_eq!(names(&a), ["One"]);
}
