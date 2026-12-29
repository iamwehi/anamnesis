//! Proofs for the third security review. Each test PASSES while the finding is present.
//! Put this file at crates/client/tests/it/proofs.rs and add `mod proofs;` to main.rs.
use crate::stolen::account_key;
use crate::support::*;
use anamnesis_ai::{
    Ai, AiError, InputFile,
    model::{ChatRequest, Model, Page},
};
use anamnesis_client::{chat::*, *};
use anamnesis_core::model::*;
use anamnesis_crypto as crypto;
use anamnesis_protocol::*;
use anamnesis_server::test_support::{SoftPasskey, TestServer};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};

const VIA: StreamVia = StreamVia::HealthConnect;
const STORE: &str = "Health Connect";
const DAY: &str = "2026-12-24";

// ---- helpers ----

type Script = Box<dyn Fn(usize, &ChatRequest) -> String + Send + Sync>;
struct Fake {
    script: Script,
    sent: Mutex<Vec<String>>,
}
#[async_trait::async_trait]
impl Model for Fake {
    async fn read_pdf(&self, _: &InputFile) -> anamnesis_ai::Result<Vec<Page>> {
        Err(AiError::Incomplete)
    }
    async fn chat(&self, request: ChatRequest) -> anamnesis_ai::Result<String> {
        let n = {
            let mut sent = self.sent.lock().unwrap();
            sent.push(format!("{}\n{}", request.system, request.user));
            sent.len() - 1
        };
        Ok((self.script)(n, &request))
    }
}
fn fake(script: impl Fn(usize, &ChatRequest) -> String + Send + Sync + 'static) -> (Ai, Arc<Fake>) {
    let model = Arc::new(Fake { script: Box::new(script), sent: Mutex::default() });
    (Ai::with_model(model.clone()), model)
}
fn reply(next: &str, lookups: Vec<Value>, statements: Vec<Value>) -> String {
    json!({ "next": next, "lookups": lookups, "asks_for_medical_judgement": false, "may_be_an_emergency": false, "questions_for_clinician": [], "statements": statements }).to_string()
}
fn search(text: &str, types: &[&str]) -> Value {
    json!({ "tool": "search_records", "text": text, "types": types, "from": null, "to": null, "record": null, "page": null })
}
fn alias(user: &str, needle: &str) -> String {
    let line = user.lines().rev().find(|l| l.starts_with('{') && l.contains(needle)).unwrap_or_else(|| panic!("{needle} was not sent: {user}"));
    serde_json::from_str::<Value>(line).unwrap()["id"].as_str().unwrap().into()
}
async fn ask(chats: &Chats, ai: &Ai, chat: &str, text: &str) -> ChatTurn {
    chats.add_message(chat, text).unwrap();
    chats.answer(ai, chat, &DAY.into(), None).await.unwrap()
}
fn on(day: &str) -> FuzzyDate {
    FuzzyDate { start: Some(day.into()), end: None, precision: Precision::Day, time_zone: None }
}
fn hidden(d: Draft) -> Draft {
    Draft { collection: Collection::Sensitive, ..d }
}
fn symptom(name: &str) -> Draft {
    draft(Body::Symptom { value: Symptom { name: term(name), began: None, ended: None, body_site: None, pattern: None, suspected_causes: vec![], check_in: None } })
}
fn steps(day: &str, total: &str) -> ImportedDay {
    ImportedDay { day: day.into(), time_zone: "Asia/Bangkok".into(), source: STORE.into(), value: ImportedValue::Steps { total: total.into() } }
}
fn totals(d: &Client) -> Vec<String> {
    let one = |r: Record| match r.body {
        Body::DailySummary { value } => value.total.unwrap().value,
        _ => unreachable!(),
    };
    d.list(RecordKind::DailySummary).unwrap().into_iter().map(one).collect()
}
fn begin(d: &Client) {
    d.begin_import(VIA, &[ImportSource { metric: ImportMetric::Steps, source: STORE.into() }]).unwrap();
}

// ---- stolen device ----

/// The thief adds a key version that every device can open, but whose account copy is junk. The user goes
/// on writing. Replacing the keys then throws the key away, although this very device holds it.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_replacement_loses_what_this_device_can_read() {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "A", None).await;
    let stolen = join(&server, &a, "Stolen").await;
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();

    let key = account_key(&stolen);
    let thief = Rogue::new(&server, &stolen).await;
    let mut manifest: Manifest = serde_json::from_str(&thief.state.manifest.manifest).unwrap();
    manifest.epoch += 1;
    manifest.previous = Some(crypto::manifest_hash(&thief.state.manifest));
    let mut wrapped = Vec::new();
    for (collection, ids) in &mut manifest.keys {
        let (good, junk) = (crypto::CollectionKey::generate(), crypto::CollectionKey::generate());
        ids.push(good.key_id());
        let purpose = format!("collection:{collection}:{}", ids.len());
        wrapped.push(key.wrap_collection_key(&thief.account, &purpose, &junk.to_bytes()).unwrap());
        for cert in thief.state.certs.iter().map(|c| serde_json::from_str::<PrincipalCert>(&c.cert).unwrap()).filter(|c| c.kind == PrincipalKind::Device) {
            wrapped.push(key.wrap_key(&thief.account, &cert.principal, &cert.kem_public, &purpose, &good.to_bytes()).unwrap());
        }
    }
    let update = AccountUpdate { certs: vec![], revocations: vec![], wrapped_keys: wrapped, prf_wraps: vec![], manifest: key.sign_manifest_v1(&manifest) };
    let answer = thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
    assert_eq!(answer["account"], json!(thief.account), "{answer}");

    // Nothing looks wrong to the user, for as long as the thief likes.
    a.sync().await.unwrap();
    a.create(condition("After")).unwrap();
    let status = a.sync().await.unwrap();
    assert_eq!((status.problem, status.waiting), (None, 0));
    assert_eq!(sealed_of(thief.log().await.last().unwrap()).key_version, 2);
    assert_eq!(names(&a), ["After", "Before"]);

    a.begin_key_replacement(&account.recovery_words).await.unwrap();
    assert_eq!(names(&a), ["After", "Before"], "still readable here");
    a.finish_key_replacement().await.unwrap();
    a.sync().await.unwrap();
    println!("A after: {:?} status {:?} problems {:?}", names(&a), a.sync_status(), a.problems().unwrap());
    assert_eq!(names(&a), ["Before"], "lost for good, on the server and here");
}

/// The thief deletes the files on the server. That leaves no trace, and replacing the keys then deletes
/// the only copy that is left: the one on this phone.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_replacement_deletes_the_last_copy_of_a_file() {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "A", None).await;
    let stolen = join(&server, &a, "Stolen").await;
    let scan = a.attach_document("Scan", "letter", Collection::General, vec![FileData { name: "x".into(), media_type: "image/png".into(), data: b"the only scan".to_vec() }]).unwrap();
    a.sync().await.unwrap();
    stolen.sync().await.unwrap();
    let Body::Document { value } = &scan.body else { unreachable!() };
    let thief = Rogue::new(&server, &stolen).await;
    assert_eq!(thief.call("DELETE", &format!("/blobs/{}?collection=general", value.files[0].blob_id), None).await, Value::Null);

    a.sync().await.unwrap();
    assert_eq!(a.document_file(&scan.envelope.id, 0).await.unwrap(), b"the only scan", "still here");
    let thief_id = stolen.id();
    a.begin_key_replacement(&account.recovery_words).await.unwrap();
    assert_eq!(a.document_file(&scan.envelope.id, 0).await.unwrap(), b"the only scan", "still here");
    a.finish_key_replacement().await.unwrap();
    let status = a.sync().await.unwrap();
    let file = a.document_file(&scan.envelope.id, 0).await;
    println!("file after: {file:?}, status {status:?}");
    assert!(matches!(file, Err(ClientError::NotFound)));
    assert_eq!(status.problem, None);
    println!("review: {:?} {:?}", a.changes_by(&thief_id, 0).unwrap(), a.removed_devices().unwrap());
    assert!(a.changes_by(&thief_id, 0).unwrap().is_empty(), "the review shows nothing");
}

/// A thief's device becomes the importer and writes one false day. The user's phone then marks its own
/// true day as a mistake, in its own name, so the review of the thief's changes cannot bring it back.
#[tokio::test(flavor = "multi_thread")]
async fn a_stolen_device_makes_the_phone_withdraw_its_own_days() {
    let server = TestServer::start().await;
    let (a, _, account) = sign_up(&server, "Phone", None).await;
    let stolen = join(&server, &a, "Stolen").await;
    begin(&a);
    a.import_days(VIA, &[steps("2026-03-01", "9000")]).unwrap();
    // The stolen device writes before it has seen that day.
    begin(&stolen);
    stolen.import_days(VIA, &[steps("2026-03-01", "3")]).unwrap();
    a.sync().await.unwrap();
    stolen.sync().await.unwrap();
    a.sync().await.unwrap();
    a.sync().await.unwrap();
    println!("before {:?}", totals(&a));
    assert_eq!(totals(&a), ["3"]);

    let id = stolen.id();
    a.begin_key_replacement(&account.recovery_words).await.unwrap();
    a.finish_key_replacement().await.unwrap();
    a.sync().await.unwrap();
    // The review: everything that the stolen device wrote.
    for item in a.changes_by(&id, 0).unwrap() {
        println!("review {item:?}");
        let ReviewChange::Wrote { version, before, .. } = item.change else { panic!() };
        assert!(!serde_json::to_string(&version).unwrap().contains("9000"));
        assert_eq!(before.filter(|b| b.body.kind() == RecordKind::DailySummary), None, "nothing to restore");
        if version.body.kind() == RecordKind::DailySummary {
            a.delete_forever(&item.record).await.unwrap();
        }
    }
    assert!(totals(&a).is_empty(), "the true day stays hidden");
    begin(&a);
    let again = a.import_days(VIA, &[steps("2026-03-01", "9000")]).unwrap();
    println!("import again: {again:?} {:?}", totals(&a));
    assert_eq!((again.added, again.kept), (0, 1), "and is not imported again");
}

// ---- moving ----

/// Honest devices only. Two devices write about one medicine while offline, and the phone refuses the second
/// change under rule 7, as a problem to look at. The move leaves it out and does not say so.
#[tokio::test(flavor = "multi_thread")]
async fn a_move_leaves_records_out_without_a_word() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let b = join(&server, &a, "B").await;
    let medicine = a.create(course(None)).unwrap().envelope.id;
    a.create(start(&medicine)).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    let change = |change, day: &str, dose: bool, note: &str| {
        let mut d = start(&medicine);
        let Body::Regimen { value } = &mut d.body else { unreachable!() };
        (value.change, value.effective_from) = (change, on(day));
        if !dose {
            (value.dose, value.schedule) = (None, None);
        }
        d.note = Some(note.into());
        d
    };
    b.create(change(RegimenChange::Increase, "2026-03-10", true, "The hospital raised it")).unwrap();
    a.create(change(RegimenChange::Stop, "2026-03-05", false, "")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    a.sync().await.unwrap();
    println!("problems {:?} status {:?}", a.problems().unwrap(), a.sync_status());
    assert_eq!((a.problems().unwrap().len(), b.problems().unwrap().len()), (1, 1));

    let request = a.begin_move().await.unwrap();
    let (key, credential) = SoftPasskey::register(&start_of(&request), &server.url);
    a.finish_move_sign_up(&request.ceremony, &Passkey { key, prf: None }.answer(credential)).await.unwrap();
    let (new, result) = a.run_move(|_| ()).await.unwrap();
    println!("move: {result:?}, problems in the new account {:?}", new.problems().unwrap());
    assert!(result.missing_files.is_empty() && new.problems().unwrap().is_empty() && new.sync_status().problem.is_none());
    assert_eq!(new.list(RecordKind::Regimen).unwrap().len(), 2, "what the other device wrote is in no list");
}

/// A proposal of an agent is shown as the user's own device's after a move.
#[tokio::test(flavor = "multi_thread")]
async fn a_move_hides_that_an_agent_made_a_proposal() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    agent.propose_all(vec![condition("Idea")]).unwrap();
    agent.sync().await.unwrap();
    a.sync().await.unwrap();
    let request = a.begin_move().await.unwrap();
    let (key, credential) = SoftPasskey::register(&start_of(&request), &server.url);
    a.finish_move_sign_up(&request.ceremony, &Passkey { key, prf: None }.answer(credential)).await.unwrap();
    let before = a.proposals().unwrap().remove(0);
    let (new, _) = a.run_move(|_| ()).await.unwrap();
    let after = new.proposals().unwrap().remove(0);
    println!("before {} {}, after {} {}", before.author_name, before.author_is_agent, after.author_name, after.author_is_agent);
    assert_eq!((before.author_name.as_str(), before.author_is_agent), ("Agent", true));
    assert_eq!((after.author_name.as_str(), after.author_is_agent), ("A", false));
}

// ---- import ----

/// The user accepts an agent's correction of an imported day. The next import writes over it.
#[tokio::test(flavor = "multi_thread")]
async fn an_import_overwrites_an_accepted_correction() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "Phone", None).await;
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    begin(&a);
    let days = [steps("2026-03-01", "90000")];
    a.import_days(VIA, &days).unwrap();
    a.sync().await.unwrap();
    agent.sync().await.unwrap();
    let old = agent.list(RecordKind::DailySummary).unwrap().remove(0);
    let Body::DailySummary { mut value } = old.body.clone() else { unreachable!() };
    value.total.as_mut().unwrap().value = "9000".into();
    let correction = Draft { collection: old.envelope.collection, source: old.envelope.source.clone(), documents: vec![], note: Some("One zero too many".into()), body: Body::DailySummary { value } };
    agent.propose_edit(&old.envelope.id, &old.envelope.version_id, correction).unwrap();
    agent.sync().await.unwrap();
    a.sync().await.unwrap();
    let waiting = a.proposals().unwrap().remove(0).proposed;
    a.accept(reviewed(&waiting)).unwrap();
    assert_eq!(totals(&a), ["9000"]);
    let outcome = a.import_days(VIA, &days).unwrap();
    println!("{outcome:?}");
    assert_eq!(totals(&a), ["90000"], "what the user accepted is gone from view");
}

// ---- chat ----

/// Two general intakes; the reason of one is a sensitive symptom. The model must not learn that there is
/// one. It searches for the word "symptom", which stands in the part that is taken out before sending.
#[tokio::test(flavor = "multi_thread")]
async fn a_search_tells_which_records_have_a_hidden_link() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let secret = a.create(hidden(symptom("Secret urge"))).unwrap().envelope.id;
    let clinic = Provider { name: "Secret clinic".into(), kind: ProviderKind::Clinic, specialty: None, part_of: None, contact: None, languages: vec![] };
    let clinic = a.create(hidden(draft(Body::Provider { value: clinic }))).unwrap().envelope.id;
    let product = Product { brand: Some(term("Advil")), ingredients: vec![], form: ProductForm::Tablet, country: None, category: ProductCategory::Unknown };
    let product = a.create(draft(Body::Product { value: product })).unwrap().envelope.id;
    let intake = |day: &str, reason| {
        let value = Intake { product: product.clone(), course: None, regimen: None, planned_for: None, happened_at: on(day), status: IntakeStatus::Taken, amount: None, reason, effect: None };
        draft(Body::Intake { value })
    };
    a.create(intake("2026-05-01", None)).unwrap();
    a.create(intake("2026-05-02", Some(IntakeReason::Symptom { id: secret }))).unwrap();
    let medicine = a.create(course(None)).unwrap().envelope.id;
    a.create(start(&medicine)).unwrap();
    let other = a.create(course(None)).unwrap().envelope.id;
    let mut decided = start(&other);
    let Body::Regimen { value } = &mut decided.body else { unreachable!() };
    value.effective_from = on("2026-03-02");
    value.decided_by = Decider::Provider { id: clinic };
    a.create(decided).unwrap();

    for (word, kind, linked, plain) in [("symptom", "intake", "2026-05-02", "2026-05-01"), ("provider", "regimen", "2026-03-02", "2026-03-01")] {
        let chats = Chats::new(a.client.clone());
        let chat = chats.start().unwrap();
        let (ai, model) = fake(move |n, _| if n == 0 { reply("look_up", vec![search(word, &[kind])], vec![]) } else { reply("answer", vec![], vec![]) });
        let turn = ask(&chats, &ai, &chat, "Hello").await;
        let ChatTurn::Answer(m) = turn else { panic!("the user was asked: {turn:?}") };
        let sent = model.sent.lock().unwrap().last().unwrap().clone();
        let found: Vec<_> = sent.lines().filter(|l| l.starts_with('{') && l.contains("2026-0")).collect();
        println!("{word}: withheld {} found {found:?}", m.withheld);
        assert!(found.iter().any(|l| l.contains(linked)) && !found.iter().any(|l| l.contains(plain)), "exactly the one with the hidden link");
    }
}

/// An answer that repeats an approved sensitive one is stored as if it were made from general records only.
/// It is sent again after the approval ended, and stays when the sensitive record is deleted for good.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_answer_carries_sensitive_words_past_the_approval() {
    let server = TestServer::start().await;
    let (a, ..) = sign_up(&server, "A", None).await;
    let secret = a.create(sensitive("Secretitis")).unwrap().envelope.id;
    a.create(condition("Gout")).unwrap();
    let chats = Chats::new(a.client.clone());
    let chat = chats.start().unwrap();
    let find = |word: &'static str, text: &'static str| {
        fake(move |_, r| {
            if !r.user.contains("# Lookup") {
                return reply("look_up", vec![search(word, &[])], vec![]);
            }
            reply("answer", vec![], vec![json!({ "text": text, "records": [alias(&r.user, word)] })])
        })
    };
    let (ai, _) = find("Secretitis", "Secretitis is recorded.");
    let ChatTurn::NeedsApproval(r) = ask(&chats, &ai, &chat, "What do I have?").await else { panic!() };
    let versions: Vec<_> = r.items.iter().map(|i| i.version_id.clone()).collect();
    chats.decide(&r.id, &versions, ApprovalScope::ThisChat).unwrap();
    let ChatTurn::Answer(first) = chats.answer(&ai, &chat, &DAY.into(), None).await.unwrap() else { panic!() };
    assert!(first.used_sensitive);
    let (ai, _) = find("Gout", "You have Gout, besides Secretitis.");
    let ChatTurn::Answer(second) = ask(&chats, &ai, &chat, "And what else?").await else { panic!() };
    println!("second: {second:?}");
    assert_eq!((second.text.as_str(), second.used_sensitive), ("You have Gout, besides Secretitis.", false));

    // The approval ends.
    chats.pass_time(std::time::Duration::from_secs(3_600));
    let (ai, model) = fake(|_, _| reply("answer", vec![], vec![]));
    ask(&chats, &ai, &chat, "Hello").await;
    let sent = model.sent.lock().unwrap().join("\n");
    assert!(sent.contains("Secretitis"), "{sent}");
    // The record is deleted for good.
    a.delete_forever(&secret).await.unwrap();
    let left: Vec<_> = chats.messages(&chat).unwrap().into_iter().map(|m| m.text).collect();
    println!("left {left:?}");
    assert!(!left.contains(&"Secretitis is recorded.".to_owned()) && left.contains(&"You have Gout, besides Secretitis.".to_owned()));
}

// ---- scanning ----

/// Names and numbers are checked against the page, but the state of a condition is taken from the model as it
/// is: an active disease becomes "ruled out" with no note for the user.
#[tokio::test(flavor = "multi_thread")]
async fn a_scan_turns_an_active_disease_into_a_ruled_out_one() {
    let (ai, _) = fake(|n, _| {
        if n == 0 {
            return "Discharge letter\nDiagnosis: Epilepsy, active, poorly controlled.".into();
        }
        json!({ "kind": "letter", "visit_was_hospital_stay": false, "organisation_kind": "unknown", "medicines": [], "allergies": [], "results": [], "vaccinations": [], "procedures": [], "recommendations": [],
            "has_unreadable_parts": false, "conditions": [{ "name": "Epilepsy", "state": "ruled_out", "body_site": null }] })
        .to_string()
    });
    let png = InputFile { name: "x.png".into(), media_type: "image/png".into(), data: b"\x89PNG....".to_vec() };
    let found = ai.scan(&[png]).await.unwrap();
    println!("{:?} {:?}", found.drafts, found.unreadable);
    assert_eq!((found.drafts.len(), &found.drafts[0].note, found.unreadable.len()), (1, &None, 0));
    let Body::Condition { value } = &found.drafts[0].body else { panic!() };
    assert_eq!(value.status, ConditionStatus::RuledOut);
}
