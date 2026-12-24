//! Review 5. To run: copy to crates/client/tests/it/review5.rs and add `mod review5;` to main.rs.
//! Every test passes while the bug is there.
use crate::stolen::account_key;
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
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

const TABLES: [&str; 12] = ["accounts", "passkeys", "principals", "retired_principals", "sessions", "wrapped_keys", "account_keys", "account_key_copies", "records", "log", "blobs", "usage"];
async fn sql(server: &TestServer, text: String) {
    sqlx::raw_sql(sqlx::AssertSqlSafe(text)).execute(server.database()).await.unwrap();
}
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
async fn delete_as(thief: &Rogue, record: &str) -> Value {
    let tombstone = crypto::sign_tombstone(&thief.account, "general", record, &thief.principal, &thief.secret);
    thief.call("POST", "/tombstones", Some(serde_json::to_value(&tombstone).unwrap())).await
}
fn late(d: &Device) -> Vec<String> {
    d.late_entries().unwrap().iter().map(|l| name_of(&l.entry).to_owned()).collect()
}

// ---- files that stay ----

/// The thief alone. A document of the user gets a version that names junk files, and then its old content again.
/// Nothing looks different, but every sign-out keeps the junk, because some version names it.
#[tokio::test(flavor = "multi_thread")]
async fn a1_junk_named_in_an_old_version_stays_for_good() {
    let server = TestServer::start_with(|c| c.account_storage_bytes = 2_000_000).await;
    let a = sign_up(&server).await;
    let scan = attach(&a, "Scan", b"scan");
    a.sync().await.unwrap();
    let stolen = join(&server, &a).await;
    let thief = Rogue::new(&server, &stolen).await;
    let ids: Vec<String> = (0..200).map(|_| id()).collect();
    let content = |body: Document| Draft { collection: Collection::General, source: scan.envelope.source.clone(), documents: vec![], note: None, body: Body::Document { value: body } };
    let Body::Document { value } = scan.body.clone() else { panic!() };
    let mut full = value.clone();
    full.files.extend(ids.iter().map(|i| FileRef { blob_id: i.clone(), ..value.files[0].clone() }));
    let second = thief.record(content(full), Some(&scan), RecordState::Confirmed);
    let third = thief.record(content(value), Some(&second), RecordState::Confirmed);
    for r in [&second, &third] {
        assert_eq!(thief.push(&thief.seal(r, seen_nothing())).await["status"], "accepted");
    }
    let mut left = ids.iter();
    for size in [400_000, 40_000, 4_000, 400, 40, 1] {
        for i in left.by_ref() {
            // It belongs to no document of the user, so deleting the document does not erase it either.
            let path = format!("/blobs/{i}?collection=general&record={}&key_version=1", id());
            if thief.call("PUT", &path, Some(json!("x".repeat(size)))).await != Value::Null {
                break;
            }
        }
    }
    let junk = on_server(&server, &stolen).await.len() - 1;
    sign_out_others(&a).await;
    a.create(condition("After")).unwrap();
    for _ in 0..2 {
        println!("{:?}", a.sync().await);
        assert_eq!(a.sync_status().waiting, 1);
        sign_out_others(&a).await;
    }
    assert_eq!(on_server(&server, &a).await.len(), junk + 1);
    let Body::Document { value } = a.get(&scan.envelope.id).unwrap().unwrap().body else { panic!() };
    assert_eq!((value.files.len(), a.list(RecordKind::Document).unwrap().len()), (1, 1), "the user sees one document with one file");
    assert_eq!(names_on_new_phone(&server, &a).await, Vec::<String>::new());
    println!("offered: {:?}", a.older_files().await);
    a.delete_older_files(&scan.envelope.id).await.unwrap();
    println!("then {} live, {:?}, new phone {:?}", on_server(&server, &a).await.len(), a.sync_status(), names_on_new_phone(&server, &a).await);
    // Not even deleting the document gives the room back at once.
    a.delete_forever(&scan.envelope.id).await.unwrap();
    println!("after deleting: {} of {junk} junk files, {:?}", on_server(&server, &a).await.len(), a.sync_status());
    assert_eq!(on_server(&server, &a).await.len(), junk);
    sign_out_others(&a).await;
    println!("after one more sign-out: {}", on_server(&server, &a).await.len());
}

// ---- a restored server ----

/// A phone that was signed out by itself (so the account key stayed the same), or a thief of its keys. After a restore
/// it knows under which ID a deleted record will come back, and takes that ID first.
async fn taken_first(erase_that_too: bool) {
    use hkdf::Hkdf;
    use sha2::Sha256;
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let sold = join(&server, &a).await;
    let old = a.create(condition("Penicillin allergy")).unwrap().envelope.id;
    a.create(condition("Other")).unwrap();
    a.sync().await.unwrap();
    save(&server).await;
    let (thief, key) = (Rogue::new(&server, &sold).await, account_key(&sold));
    sold.sign_out(false).await.unwrap();
    a.sync().await.unwrap();
    put_back(&server).await;
    let mut bytes = [0; 32];
    Hkdf::<Sha256>::new(None, &key.to_bytes()[..]).expand(format!("anamnesis/client/v1/next-id/{old}").as_bytes(), &mut bytes).unwrap();
    let mut short = [0; 16];
    short.copy_from_slice(&bytes[..16]);
    let next = uuid::Builder::from_random_bytes(short).into_uuid().to_string();
    let mut false_one = thief.record(condition("Nothing"), None, RecordState::Confirmed);
    false_one.envelope.id = next.clone();
    assert_eq!(thief.push(&thief.seal(&false_one, seen_nothing())).await["status"], "accepted");
    if erase_that_too {
        assert!(delete_as(&thief, &next).await["seq"].is_number());
    }
    assert!(delete_as(&thief, &old).await["seq"].is_number());

    assert!(a.sync().await.is_err());
    assert_eq!(names(&a), ["Other", "Penicillin allergy"]);
    assert_restored(sign_in(&a).await);
    a.sign_out_everywhere_else().await.unwrap();
    for _ in 0..3 {
        println!("{:?}", a.sync().await);
    }
    println!("erased: {erase_that_too}, facts {:?}, proposals {:?}, problems {:?}", names(&a), late(&a), a.problems().unwrap());
    let fresh = join(&server, &a).await;
    println!("new phone: facts {:?}, proposals {:?}", names(&fresh), late(&fresh));
    assert_eq!(names(&fresh), ["Other"]);
    if !erase_that_too {
        assert_eq!(names(&a), ["Other"], "gone from the phone that had it, too");
    }
}
#[tokio::test(flavor = "multi_thread")]
async fn b1_the_new_id_of_a_record_is_taken_first() {
    taken_first(false).await;
}
#[tokio::test(flavor = "multi_thread")]
async fn b2_the_new_id_of_a_record_is_used_up_first() {
    taken_first(true).await;
}

/// The server alone. It shows the old state, and answers the search for the last common position with nothing.
/// Everything that an earlier phone of the user wrote is cut off, and what it marked as wrong is a fact again.
#[tokio::test(flavor = "multi_thread")]
async fn b3_a_false_common_position_takes_facts_away() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let earlier = join(&server, &a).await;
    let wrong = a.create(condition("Entered by mistake")).unwrap().envelope;
    a.sync().await.unwrap();
    earlier.create(condition("Written on the old phone")).unwrap();
    earlier.sync().await.unwrap();
    earlier.mark_error(&wrong.id, &wrong.version_id).unwrap();
    earlier.sync().await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Written on the old phone"]);
    save(&server).await;
    earlier.sign_out(false).await.unwrap();
    a.sync().await.unwrap();
    put_back(&server).await;
    assert!(a.sync().await.is_err());
    a.proxy.lie(|route, value| {
        if route == "GET /versions" {
            value["entries"] = json!([]);
            value["has_more"] = json!(false);
        }
    });
    assert_restored(sign_in(&a).await);
    println!("with an empty log: {:?}", a.sign_out_everywhere_else().await);
    println!("{:?}", a.phase());
    a.proxy.honest();
    if a.sync().await.is_err() {
        println!("{:?}", sign_in(&a).await);
        a.sign_out_everywhere_else().await.unwrap();
    }
    a.proxy.honest();
    println!("{:?}", a.sync().await);
    let fresh = join(&server, &a).await;
    for phone in [&a, &fresh] {
        println!("facts {:?}, proposals {:?}", names(phone), late(phone));
        assert_eq!(names(phone), ["Entered by mistake"]);
        assert_eq!(late(phone), ["Written on the old phone"]);
    }
}

/// What a thief wrote after the restore looks exactly like a scan of the user's own.
#[tokio::test(flavor = "multi_thread")]
async fn b4_a_late_entry_does_not_say_what_it_is() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    let thief = Rogue::new(&server, &stolen).await;
    let late = thief.record(condition("From the thief"), None, RecordState::Confirmed);
    assert_eq!(thief.push(&thief.seal(&late, seen_nothing())).await["status"], "accepted");
    assert_restored(sign_in(&a).await);
    a.sign_out_everywhere_else().await.unwrap();
    a.sync().await.unwrap();
    let p = a.late_entries().unwrap().remove(0);
    println!("{p:?}");
    assert_eq!((name_of(&p.entry), p.agent_name, p.entry.envelope.source.kind), ("From the thief", None, SourceKind::Myself));
    assert_eq!((p.entry.envelope.recorded_by, p.entry.envelope.note), (a.id(), None), "this phone counts as its author");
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
/// "No asthma since the inhaler" says that a treatment works.
#[tokio::test(flavor = "multi_thread")]
async fn c1_a_controlled_disease_is_ruled_out() {
    let mut wrong = 0;
    for (name, page) in [("Asthma", "On salbutamol. No asthma since starting the inhaler."), ("Asthma", "Uses salbutamol daily. No asthma at night."), ("Migraine", "Propranolol 40 mg daily. No migraine since March."), ("Epilepsy", "No epilepsy in 2019. Seizures since 2021, on valproate."), ("Epilepsy", "Epilepsy was ruled out in 2010 but diagnosed in 2015."), ("Epilepsy", "No epilepsy at birth; developed at age 5.")] {
        let answer = json!({ "kind": "letter", "visit_was_hospital_stay": false, "organisation_kind": "unknown", "medicines": [], "allergies": [], "results": [], "vaccinations": [], "procedures": [], "recommendations": [],
            "has_unreadable_parts": false, "conditions": [{ "name": name, "state": "ruled_out", "body_site": null }] });
        let ai = Ai::with_model(Arc::new(Fake(page, answer, AtomicUsize::new(0))));
        let png = InputFile { name: "x.png".into(), media_type: "image/png".into(), data: b"\x89PNG....".to_vec() };
        let found = ai.scan(&[png]).await.unwrap();
        println!("{page}: {:?} {:?}", found.drafts.iter().map(|d| (&d.body, &d.note)).collect::<Vec<_>>(), found.unreadable);
        if let Some(Body::Condition { value }) = found.drafts.first().map(|d| &d.body) {
            wrong += usize::from(value.status == ConditionStatus::RuledOut && found.drafts[0].note.is_none());
        }
    }
    assert!(wrong >= 4, "{wrong}");
}

// ---- the key that everybody can compute ----

/// The thief alone, with an honest server. It uses the stand-in for a lost version 3 as version 2, and then loses
/// version 3. The list of the new state would name one key twice, so "Sign out everywhere else" never works again.
#[tokio::test(flavor = "multi_thread")]
async fn d1_a_predictable_stand_in_blocks_the_sign_out() {
    use sha2::{Digest, Sha256};
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();
    let key = account_key(&stolen);
    let stand_in: [u8; 32] = Sha256::digest("anamnesis/client/v1/lost/general/3").into();
    // Version 3 is listed with the ID of one key, and handed out as another.
    for (version, listed, given) in [(2, stand_in, stand_in), (3, [7; 32], [8; 32])] {
        let thief = Rogue::new(&server, &stolen).await;
        let mut manifest: Manifest = serde_json::from_str(&thief.state.manifest.manifest).unwrap();
        (manifest.epoch, manifest.previous) = (manifest.epoch + 1, Some(crypto::manifest_hash(&thief.state.manifest)));
        manifest.keys.get_mut("general").unwrap().push(Some(crypto::CollectionKey::from_bytes(listed).key_id()));
        let purpose = format!("collection:general:{version}");
        let certs = thief.state.certs.iter().map(|c| serde_json::from_str::<PrincipalCert>(&c.cert).unwrap());
        let mut wrapped_keys: Vec<_> = certs.map(|c| key.wrap_key(&thief.account, &c.principal, &c.kem_public, &purpose, &given).unwrap()).collect();
        wrapped_keys.push(key.wrap_collection_key(&thief.account, &purpose, &given).unwrap());
        let update = AccountUpdate { certs: vec![], revocations: vec![], wrapped_keys, manifest: key.sign_manifest_v1(&manifest) };
        let answer = thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
        assert_eq!(answer["account"], json!(thief.account), "{answer}");
        println!("after version {version}: {:?}", a.sync().await);
    }
    for _ in 0..3 {
        println!("sign in {:?}", sign_in(&a).await);
        println!("check {:?}", a.check_sign_out_everywhere_else().await);
        let done = a.sign_out_everywhere_else().await;
        println!("sign out {done:?}");
        assert!(done.is_err());
        a.proxy.honest();
    }
    let thief = Rogue::new(&server, &stolen).await;
    assert_eq!(thief.state.certs.len(), 2, "the thief is still in");
    // A new phone, and signing the stolen phone out by itself, do not help either.
    let fresh = phone_of(&server, &a).await;
    println!("new phone {:?}", sign_in(&fresh).await);
    println!("check {:?}", fresh.check_sign_out_everywhere_else().await.map(|l| l.len()));
    let done = fresh.sign_out_everywhere_else().await;
    println!("sign out {done:?}");
    assert!(done.is_err());
}

// ---- checks that hold: these pass because the code is right ----

/// A phone of the user went on after the restore. Its document becomes a proposal, and the file must still be there.
#[tokio::test(flavor = "multi_thread")]
async fn e1_the_file_of_a_late_document_stays() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    let scan = attach(&b, "Scan", b"scan");
    b.sync().await.unwrap();
    assert_restored(sign_in(&a).await);
    println!("{:?}", a.check_sign_out_everywhere_else().await);
    a.sign_out_everywhere_else().await.unwrap();
    println!("{:?}", a.sync().await);
    let p = a.late_entries().unwrap().remove(0).entry;
    a.keep_late_entry(&p.envelope.version_id).unwrap();
    a.sync().await.unwrap();
    assert_eq!(p.envelope.id, scan.envelope.id);
    let fresh = join(&server, &a).await;
    println!("{:?}", fresh.document_file(&p.envelope.id, 0).await);
    assert_eq!(fresh.document_file(&p.envelope.id, 0).await.unwrap(), b"scan");
}
/// For question 8: without the check of the state in `offer_cut_off`, a late "entered in error" comes back as a proposal.
#[tokio::test(flavor = "multi_thread")]
async fn e2_a_late_mark_is_no_proposal() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let wrong = a.create(condition("Wrong")).unwrap().envelope;
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    b.mark_error(&wrong.id, &wrong.version_id).unwrap();
    b.sync().await.unwrap();
    assert_restored(sign_in(&a).await);
    a.sign_out_everywhere_else().await.unwrap();
    println!("{:?}", a.sync().await);
    println!("facts {:?}, proposals {:?}, problems {:?}", names(&a), late(&a), a.problems().unwrap());
    assert_eq!(late(&a), Vec::<String>::new());
}
/// For question 8: the last late change is offered. This passes without `newest` too: the check of the rules refuses the
/// earlier version then, because its number is taken.
#[tokio::test(flavor = "multi_thread")]
async fn e3_the_last_late_change_is_offered() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    let second = b.create(condition("Second")).unwrap().envelope;
    b.update(&second.id, &second.version_id, condition("Third")).unwrap();
    b.sync().await.unwrap();
    assert_restored(sign_in(&a).await);
    a.sign_out_everywhere_else().await.unwrap();
    a.sync().await.unwrap();
    println!("facts {:?}, proposals {:?}", names(&a), late(&a));
    assert_eq!((names(&a), late(&a)), (Vec::<String>::new(), vec!["Third".to_owned()]));
}
/// For question 8: without `judged.problem` in `offer_cut_off`, a late version that breaks a rule is offered to the user.
#[tokio::test(flavor = "multi_thread")]
async fn e4_a_late_version_against_the_rules_is_not_offered() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let first = a.create(condition("Old")).unwrap();
    a.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    let thief = Rogue::new(&server, &stolen).await;
    let scan = Body::Document { value: serde_json::from_value(json!({ "title": "Changed", "kind": "letter", "files": [] })).unwrap() };
    let late = thief.record(Draft { body: scan, ..condition("") }, Some(&first), RecordState::Confirmed);
    assert_eq!(thief.push(&thief.seal(&late, seen_nothing())).await["status"], "accepted");
    assert_restored(sign_in(&a).await);
    a.sign_out_everywhere_else().await.unwrap();
    a.sync().await.unwrap();
    println!("facts {:?}, proposals {}", names(&a), a.late_entries().unwrap().len());
    assert_eq!((names(&a), a.late_entries().unwrap().len()), (vec!["Old".to_owned()], 0));
}
