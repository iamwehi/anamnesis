//! Round 4: the findings of the second security review, each as the attack that found it.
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
use anamnesis_server::test_support::TestServer;
use serde_json::{Value, json};
use std::time::Duration;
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
/// The same content again.
fn same(r: &Record) -> Draft {
    Draft { collection: r.envelope.collection, source: r.envelope.source.clone(), documents: vec![], note: None, body: r.body.clone() }
}
fn begin(d: &Client) {
    d.begin_import(VIA, &[ImportSource { metric: ImportMetric::Steps, source: STORE.into() }]).unwrap();
}

/// The thief adds a new version of every key. Every device gets the right one, but the account copy, which
/// the passkey opens, is another.
async fn false_copies(server: &TestServer, stolen: &Device) {
    let key = account_key(stolen);
    let thief = Rogue::new(server, stolen).await;
    let mut manifest: Manifest = serde_json::from_str(&thief.state.manifest.manifest).unwrap();
    manifest.epoch += 1;
    manifest.previous = Some(crypto::manifest_hash(&thief.state.manifest));
    let mut wrapped = Vec::new();
    for (collection, ids) in &mut manifest.keys {
        let (good, junk) = (crypto::CollectionKey::generate(), crypto::CollectionKey::generate());
        ids.push(Some(good.key_id()));
        let purpose = format!("collection:{collection}:{}", ids.len());
        wrapped.push(key.wrap_collection_key(&thief.account, &purpose, &junk.to_bytes()).unwrap());
        for cert in thief.state.certs.iter().map(|c| serde_json::from_str::<PrincipalCert>(&c.cert).unwrap()).filter(|c| c.kind == PrincipalKind::Device || c.grants.iter().any(|g| g.collection == *collection)) {
            wrapped.push(key.wrap_key(&thief.account, &cert.principal, &cert.kem_public, &purpose, &good.to_bytes()).unwrap());
        }
    }
    let update = AccountUpdate { certs: vec![], revocations: vec![], wrapped_keys: wrapped, manifest: key.sign_manifest_v1(&manifest) };
    let answer = thief.call("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;
    assert_eq!(answer["account"], json!(thief.account), "{answer}");
}

// ---- stolen device ----

/// The thief adds a key version that every device can open, but whose account copy is junk. The user goes
/// on writing. Only the devices still hold the key.
#[tokio::test(flavor = "multi_thread")]
async fn signing_others_out_keeps_what_this_device_can_read() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    a.create(condition("Before")).unwrap();
    a.sync().await.unwrap();

    no_repair(&a);
    false_copies(&server, &stolen).await;
    let thief = Rogue::new(&server, &stolen).await;

    // This device can tell, and says so.
    assert!(a.sync().await.unwrap().problem.unwrap().contains("could not open 3"));
    a.create(condition("After")).unwrap();
    assert_eq!(a.sync().await.unwrap().waiting, 0);
    assert_eq!(sealed_of(thief.log().await.last().unwrap()).key_version, 2);
    // A new phone gets in only by signing the others out. Nothing was signed for it.
    let c = phone_of(&server, &a).await;
    assert!(matches!(sign_in(&c).await, Err(ClientError::OthersMustSignOut(_))));
    assert_eq!(c.state(), State::NoAccount);

    sign_out_others(&a).await;
    assert_eq!(names(&a), ["After", "Before"]);
    assert_eq!((a.sync_status().problem, a.problems().unwrap()), (None, vec![]));
    // On the server too, so that the user's next device has it.
    assert_eq!(names_on_new_phone(&server, &a).await, ["After", "Before"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_withdrawn_day_can_be_imported_again() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    begin(&a);
    a.import_days(VIA, &[steps("2026-03-01", "9000")]).unwrap();
    // The stolen device writes before it has seen that day.
    begin(&stolen);
    stolen.import_days(VIA, &[steps("2026-03-01", "3")]).unwrap();
    for d in [&a, &stolen, &a, &a] {
        d.sync().await.unwrap();
    }
    assert_eq!(totals(&a), ["3"]);
    sign_out_others(&a).await;
    // The user deletes what the thief wrote. The next import then brings the day back.
    let bad = a.list(RecordKind::DailySummary).unwrap().remove(0).envelope.id;
    a.delete_forever(&bad).await.unwrap();
    assert!(totals(&a).is_empty());
    begin(&a);
    let again = a.import_days(VIA, &[steps("2026-03-01", "9000")]).unwrap();
    assert_eq!((again.added, again.kept, totals(&a)), (1, 0, vec!["9000".to_owned()]));
    a.sync().await.unwrap();
    assert_eq!(totals(&join(&server, &a).await.client), ["9000"]);
}

/// Only a phone withdraws a day. An agent that claims it cannot bring back what the user removed.
#[tokio::test(flavor = "multi_thread")]
async fn an_agent_that_claims_to_have_withdrawn_a_day() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    begin(&a);
    let day = steps("2026-03-01", "9000");
    a.import_days(VIA, std::slice::from_ref(&day)).unwrap();
    let mine = a.list(RecordKind::DailySummary).unwrap().remove(0);
    a.mark_error(&mine.envelope.id, &mine.envelope.version_id).unwrap();
    a.sync().await.unwrap();
    agent.sync().await.unwrap();
    let removed = a.history(&mine.envelope.id).unwrap().into_iter().max_by_key(|r| r.envelope.version).unwrap();
    let rogue = Rogue::new(&server, &agent).await;
    let claim = rogue.record(same(&removed), Some(&removed), RecordState::Proposed);
    let sealed = rogue.seal_made(rogue.header(&claim), &claim, seen_nothing(), Some("withdrawn"));
    assert_eq!(rogue.push(&sealed).await["status"], "accepted");
    a.sync().await.unwrap();
    assert!(a.history(&mine.envelope.id).unwrap().iter().any(|r| r.envelope.version_id == claim.envelope.version_id), "it did arrive");
    let again = a.import_days(VIA, &[day]).unwrap();
    assert_eq!((again.added, again.kept, totals(&a)), (0, 1, vec![]));
}

/// The user corrects a day while another phone takes over. That is no double to clear away.
#[tokio::test(flavor = "multi_thread")]
async fn a_day_that_the_user_corrected_is_not_withdrawn() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    begin(&a);
    a.sync().await.unwrap();
    let b = join(&server, &a).await;
    begin(&b);
    a.import_days(VIA, &[steps("2026-03-01", "100")]).unwrap();
    let day = a.list(RecordKind::DailySummary).unwrap().remove(0);
    let Body::DailySummary { mut value } = day.body.clone() else { unreachable!() };
    value.total.as_mut().unwrap().value = "120".into();
    let corrected = Draft { collection: day.envelope.collection, source: day.envelope.source.clone(), documents: vec![], note: None, body: Body::DailySummary { value } };
    a.update(&day.envelope.id, &day.envelope.version_id, corrected).unwrap();
    b.import_days(VIA, &[steps("2026-03-01", "3")]).unwrap();
    for _ in 0..2 {
        b.sync().await.unwrap();
        a.sync().await.unwrap();
    }
    assert!(totals(&a).contains(&"120".to_owned()), "{:?}", totals(&a));
}

// ---- losing nothing ----

/// It is done on a new phone, which cannot open the key. The user is told first, and the phone that could read
/// it brings everything back.
#[tokio::test(flavor = "multi_thread")]
async fn what_only_one_device_can_read_comes_back_with_it() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    let first = a.create(condition("First")).unwrap().envelope;
    let other = a.create(condition("Other")).unwrap().envelope;
    a.sync().await.unwrap();
    no_repair(&a);
    false_copies(&server, &stolen).await;
    a.sync().await.unwrap();
    agent.sync().await.unwrap();
    a.create(condition("After")).unwrap();
    let hidden = a.update(&first.id, &first.version_id, condition("First, hidden")).unwrap().envelope;
    a.update(&first.id, &hidden.version_id, condition("First, hidden again")).unwrap();
    a.update(&other.id, &other.version_id, condition("Other, hidden")).unwrap();
    a.sync().await.unwrap();
    agent.propose_all(vec![condition("Idea")]).unwrap();
    agent.sync().await.unwrap();
    a.sync().await.unwrap();

    let fresh = phone_of(&server, &a).await;
    assert!(matches!(sign_in(&fresh).await, Err(ClientError::OthersMustSignOut(_))));
    match fresh.sign_out_everywhere_else().await {
        Err(ClientError::NotAllowed(m)) => assert!(m.contains("look at the list first"), "{m}"),
        r => panic!("{r:?}"),
    }
    let list = fresh.check_sign_out_everywhere_else().await.unwrap();
    let mut shown: Vec<_> = list.iter().map(|u| (u.versions, u.collection, u.at.is_some())).collect();
    shown.sort_by_key(|u| u.0);
    let general = Collection::General;
    assert_eq!(shown, [(1, general, true), (1, general, true), (1, general, true), (2, general, true)]);
    // One more since the user looked: they look again.
    fresh.cancel_sign_out_everywhere_else().await.unwrap();
    a.create(condition("Later")).unwrap();
    a.sync().await.unwrap();
    assert!(matches!(fresh.sign_out_everywhere_else().await, Err(ClientError::NotAllowed(_))));
    assert_eq!(fresh.state(), State::NoAccount);
    assert_eq!(fresh.check_sign_out_everywhere_else().await.unwrap().len(), 5);
    fresh.sign_out_everywhere_else().await.unwrap();
    assert_eq!((fresh.state(), names(&fresh)), (State::Ready, vec!["First".to_owned(), "Other".to_owned()]));
    // Something newer on top of one of them.
    let base = fresh.get(&other.id).unwrap().unwrap().envelope;
    fresh.update(&other.id, &base.version_id, condition("Other, newest")).unwrap();
    fresh.sync().await.unwrap();

    assert!(a.sync().await.is_err());
    assert_eq!(a.phase(), Phase::AccessEnded);
    sign_in(&a).await.unwrap();
    a.sync().await.unwrap();
    fresh.sync().await.unwrap();
    for d in [&a, &fresh] {
        assert_eq!(d.problems().unwrap().iter().filter(|p| !p.message.contains("cannot be decrypted")).collect::<Vec<_>>(), Vec::<&Problem>::new());
        assert_eq!(names(d), ["After", "First, hidden again", "Later", "Other, newest"]);
        assert_eq!(name_of(&d.proposals().unwrap().remove(0).proposed), "Idea");
        let status = d.sync_status();
        assert_eq!((status.waiting, status.conflicts), (0, 0));
    }
    // What was overtaken stays readable where it was.
    let old: Vec<_> = a.history(&other.id).unwrap().iter().map(|r| name_of(r).to_owned()).collect();
    assert_eq!(old, ["Other", "Other, hidden", "Other, newest"]);
    assert_eq!(a.sync_status().problem, None);
    // Doing all of it again changes nothing.
    let before = a.history(&first.id).unwrap().len();
    sign_in(&fresh).await.unwrap();
    // The old versions are still in the log, and still nobody can read them.
    assert_eq!(fresh.check_sign_out_everywhere_else().await.unwrap().len(), 5);
    fresh.sign_out_everywhere_else().await.unwrap();
    assert!(a.sync().await.is_err());
    sign_in(&a).await.unwrap();
    a.sync().await.unwrap();
    assert_eq!((names(&a).len(), a.history(&first.id).unwrap().len(), a.sync_status().waiting), (4, before, 0));
}

/// Another phone signed this one out and lost what only this one can read. When this one does the same, that is
/// no loss.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_sign_out_knows_what_this_device_has_read() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    no_repair(&a);
    false_copies(&server, &stolen).await;
    a.sync().await.unwrap();
    a.create(condition("After")).unwrap();
    a.sync().await.unwrap();
    let fresh = phone_of(&server, &a).await;
    assert!(sign_in(&fresh).await.is_err());
    assert_eq!(fresh.check_sign_out_everywhere_else().await.unwrap().len(), 1);
    fresh.sign_out_everywhere_else().await.unwrap();

    // Signed in, but the log was not read yet.
    assert!(a.sync().await.is_err());
    sign_out_others(&a).await;
    assert_eq!(names(&a), ["After"]);
    assert_eq!(names_on_new_phone(&server, &a).await, ["After"]);
}

/// Junk that a phone wrote after its access ended never counted, so nobody has to look at it.
#[tokio::test(flavor = "multi_thread")]
async fn what_never_counted_is_no_loss() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let mut thief = Rogue::new(&server, &stolen).await;
    // Nobody has the key of what it writes.
    thief.keys.clear();
    let junk = LogItem::Version { sealed: thief.seal(&thief.record(condition("Junk"), None, RecordState::Confirmed), seen_nothing()) };
    sign_in(&a).await.unwrap();
    serve_log(&a.proxy, chained(vec![junk]));
    assert_eq!(a.check_sign_out_everywhere_else().await.unwrap().len(), 1, "while it had access");
    a.cancel_sign_out_everywhere_else().await.unwrap();
    stolen.sign_out(false).await.unwrap();
    assert_eq!(a.check_sign_out_everywhere_else().await.unwrap(), []);
}

/// Two devices summed up the same day offline, and the first upload counts. The other one stays a problem,
/// also when its device joins again and still has it as its own.
#[tokio::test(flavor = "multi_thread")]
async fn joining_again_does_not_bring_back_what_breaks_a_rule() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let day = |total: &str| {
        let total = Some(Quantity { value: total.into(), unit: "steps".into(), comparator: None });
        let value = DailySummary { metric: "steps".into(), day: "2026-03-01".into(), time_zone: "Asia/Bangkok".into(), minimum: None, maximum: None, average: None, total, coverage: None, streams: vec![], method: "sum v1".into() };
        draft(Body::DailySummary { value })
    };
    a.create(day("120")).unwrap();
    b.create(day("100")).unwrap();
    b.sync().await.unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    assert_eq!((totals(&a), totals(&b)), (vec!["120".to_owned()], vec!["100".to_owned()]));
    sign_out_others(&b).await;
    assert!(a.sync().await.is_err());
    sign_in(&a).await.unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    for d in [&a, &b] {
        assert_eq!((totals(d), d.problems().unwrap().len()), (vec!["100".to_owned()], 1));
    }
}

/// The key came after this device's last sync, and another one has used it since.
#[tokio::test(flavor = "multi_thread")]
async fn a_key_that_this_device_has_not_fetched_yet() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let b = join(&server, &a).await;
    a.sync().await.unwrap();
    false_copies(&server, &stolen).await;
    b.sync().await.unwrap();
    b.create(condition("From B")).unwrap();
    b.sync().await.unwrap();
    sign_out_others(&a).await;
    assert_eq!(names(&a), ["From B"]);
}

/// The server holds the account copies back. A device in the account does not need them; a new one says
/// what it cannot read.
#[tokio::test(flavor = "multi_thread")]
async fn account_copies_that_the_server_holds_back() {
    for member in [true, false] {
        let server = TestServer::start().await;
        let a = sign_up(&server).await;
        a.create(condition("One")).unwrap();
        a.sync().await.unwrap();
        let fresh = phone_of(&server, &a).await;
        if member {
            // Not seen by A yet, but A has the key.
            let b = join(&server, &a).await;
            b.create(condition("Two")).unwrap();
            b.sync().await.unwrap();
        }
        let d = if member { &a } else { &fresh };
        // Also those that are sealed to this device.
        let mine = if member { a.id() } else { String::new() };
        d.proxy.lie(move |route, value| {
            if route == "GET /account" {
                value["wrapped_keys"].as_array_mut().unwrap().retain(|w| w["principal"] != crypto::ACCOUNT_PRINCIPAL && w["principal"] != mine.as_str());
            }
        });
        if member {
            sign_out_others(d).await;
            d.proxy.honest();
            assert_eq!((names(d), d.sync().await.unwrap().problem), (vec!["One".to_owned(), "Two".to_owned()], None));
        } else {
            assert!(sign_in(d).await.is_err());
            assert!(d.sign_out_everywhere_else().await.is_err());
            assert_eq!(d.check_sign_out_everywhere_else().await.unwrap().len(), 1);
            assert!(d.proxy.sent_to("POST /account/sign-out-others").is_empty());
            // With an honest answer nothing is lost, whatever was seen before.
            d.proxy.honest();
            assert!(d.check_sign_out_everywhere_else().await.unwrap().is_empty());
            d.sign_out_everywhere_else().await.unwrap();
            assert_eq!(names(d), ["One"]);
        }
    }
}

/// Until the log was read again, nothing of it is dropped, and the user is told where the records are.
#[tokio::test(flavor = "multi_thread")]
async fn the_records_wait_for_the_first_sync() {
    let server = TestServer::start().await;
    let mut a = sign_up(&server).await;
    let b = join(&server, &a).await;
    a.create(condition("One")).unwrap();
    a.sync().await.unwrap();
    sign_in(&a).await.unwrap();
    let (arrived, go) = a.proxy.hold("POST /account/sign-out-others");
    let client = a.client.clone();
    let work = tokio::spawn(async move { client.sign_out_everywhere_else().await });
    arrived.notified().await;
    a.proxy.fail_after("GET /versions", 0);
    go.notify_one();
    work.await.unwrap().unwrap();
    a.restart();
    let status = a.sync_status();
    assert!(status.problem.unwrap().contains("come back") && status.waiting == 1);
    a.proxy.honest();
    // No new account takes the place of the records on the other phone.
    assert!(b.sync().await.is_err());
    assert!(matches!(b.begin_sign_up().await, Err(ClientError::NotAllowed(_))));
    assert!(matches!(b.finish_sign_up("x", "{}").await, Err(ClientError::NotAllowed(_))));
    a.sync().await.unwrap();
    assert_eq!((names(&a), a.sync_status().problem, a.sync_status().waiting), (vec!["One".to_owned()], None, 0));
}

// ---- files ----

#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_a_thief_deleted() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let (scan, gone) = (attach(&b, "Scan", b"scan"), attach(&b, "Gone", b"gone"));
    b.sync().await.unwrap();
    a.sync().await.unwrap();
    // Deleted for good is something else.
    a.delete_forever(&gone.envelope.id).await.unwrap();
    // It leaves no trace in the log.
    let thief = Rogue::new(&server, &a).await;
    assert_eq!(thief.call("DELETE", &format!("/blobs/{}?collection=general", blob_of(&scan)), None).await, Value::Null);
    assert!(on_server(&server, &a).await.is_empty());
    // The server keeps a copy for a while. Any phone that misses it brings it back, also one that never had it.
    let c = join(&server, &a).await;
    assert_eq!((c.sync_status().problem, c.sync_status().waiting), (None, 0));
    assert_eq!(on_server(&server, &c).await, [blob_of(&scan)]);
    assert_eq!(c.document_file(&scan.envelope.id, 0).await.unwrap(), b"scan");
    // After that time only a phone that has it can. The others say so.
    thief.call("DELETE", &format!("/blobs/{}?collection=general", blob_of(&scan)), None).await;
    server.advance_clock(Duration::from_secs(31 * 86_400));
    server.clean_up().await;
    let d = join(&server, &a).await;
    assert!(d.sync_status().problem.unwrap().starts_with("1 document file(s) are missing"));
    sign_out_others(&d).await;
    assert!(d.sync_status().problem.unwrap().starts_with("1 document file(s) are missing"));
    assert!(b.sync().await.is_err());
    sign_in(&b).await.unwrap();
    assert_eq!(b.sync().await.unwrap().problem, None);
    assert_eq!(on_server(&server, &d).await, [blob_of(&scan)]);
    // It sees that at its next sync.
    assert_eq!(d.sync().await.unwrap().problem, None);
}

/// The server has lost a file without a trace.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_file_is_uploaded_again() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let scan = attach(&a, "Scan", b"scan");
    a.sync().await.unwrap();
    // A list without an end stops it, and nothing has changed.
    a.proxy.lie(|route, value| {
        if route == "GET /blobs/deleted" {
            value["has_more"] = json!(true);
        }
    });
    sign_in(&a).await.unwrap();
    assert_tampering(a.sign_out_everywhere_else().await, "does not end");
    // The third list is the one of the sync that follows.
    let mut times = 0;
    a.proxy.lie(move |route, value| {
        if route == "GET /blobs" {
            times += 1;
            if times == 3 {
                value["blobs"] = json!([]);
            }
        }
    });
    let sent = a.proxy.sent_to("PUT /blobs").len();
    sign_out_others(&a).await;
    // It is there after all, which is fine too.
    assert_eq!(a.proxy.sent_to("PUT /blobs").len(), sent + 1);
    assert!(a.proxy.sent_to("PUT /blobs")[0].contains(&format!("record={}", scan.envelope.id)));
    assert_eq!((a.sync_status().problem, a.sync_status().waiting), (None, 0));

    // The server says that the document was deleted. Without a signed deletion, the file stays here.
    let second = attach(&a, "Second", b"second");
    a.proxy.refuse(&format!("PUT /blobs/{}", blob_of(&second)), 409, json!({ "code": "record_deleted", "message": "x" }), 1);
    assert_eq!(a.sync().await.unwrap().problem, None);
    assert_eq!(on_server(&server, &a).await.len(), 1);
    a.sync().await.unwrap();
    assert_eq!(on_server(&server, &a).await.len(), 2);
}

/// A document may name the file of another one. Deleting the other one does not take it away.
#[tokio::test(flavor = "multi_thread")]
async fn a_shared_file_outlives_its_first_document() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let scan = attach(&a, "Scan", b"scan");
    a.sync().await.unwrap();
    let agent = connect(&server, &a, "Agent", &GENERAL).await;
    agent.sync().await.unwrap();
    // The list of files is not for agents, so they do not ask for it.
    assert_eq!((agent.proxy.sent_to("GET /blobs?").len(), agent.sync_status().problem), (0, None));
    let copy = agent.propose_all(vec![draft(scan.body.clone())]).unwrap().remove(0).envelope.id;
    agent.sync().await.unwrap();
    a.sync().await.unwrap();
    let waiting = a.proposals().unwrap().remove(0).proposed;
    a.accept(reviewed(&waiting)).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    // This device has never opened it.
    b.delete_forever(&scan.envelope.id).await.unwrap();
    assert_eq!(on_server(&server, &b).await, [blob_of(&scan)]);
    a.sync().await.unwrap();
    let c = join(&server, &a).await;
    for d in [&a, &b, &c] {
        assert_eq!(d.document_file(&copy, 0).await.unwrap(), b"scan");
    }
    // The last one takes it along.
    b.delete_forever(&copy).await.unwrap();
    a.sync().await.unwrap();
    assert!(on_server(&server, &b).await.is_empty());
}

// ---- a server with too much to do ----

#[tokio::test(flavor = "multi_thread")]
async fn a_busy_server_is_no_refusal() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    a.create(condition("One")).unwrap();
    for (status, code) in [(503, "busy"), (409, "account_busy")] {
        a.proxy.answer(status, json!({ "code": code, "message": "x" }));
        let before = a.proxy.sent.lock().unwrap().len();
        assert!(matches!(a.sync().await, Err(ClientError::Offline)));
        assert_eq!(a.proxy.sent.lock().unwrap().len(), before + 5, "it gives up after a while");
        assert_eq!((a.phase(), a.sync_status().problem), (Phase::Open, None));
        // It is over while the client still tries.
        let client = a.client.clone();
        let sync = tokio::spawn(async move { client.sync().await });
        tokio::time::sleep(std::time::Duration::from_millis(400)).await;
        a.proxy.honest();
        assert_eq!(sync.await.unwrap().unwrap().waiting, 0);
    }

    // A sign-in uses up its challenge, so each try has a new one.
    a.proxy.change_answer("POST /auth/key", 503, json!({ "code": "busy", "message": "x" }));
    a.secure.remove("session").unwrap();
    assert!(matches!(a.sync().await, Err(ClientError::Offline)));
    let tries = a.proxy.sent_to("POST /auth/key");
    let tries = &tries[tries.len() - 3..];
    assert!(tries[0] != tries[1] && tries[1] != tries[2]);
    a.proxy.honest();

    // Protected requests wait too, and are sent again as they were.
    sign_in(&a).await.unwrap();
    a.proxy.refuse("POST /account/sign-out-others", 503, json!({ "code": "busy", "message": "x" }), 2);
    a.sign_out_everywhere_else().await.unwrap();
    let bodies = a.proxy.sent_to("POST /account/sign-out-others");
    assert!(bodies.len() == 3 && bodies.iter().all(|b| b == &bodies[0]));
    assert_eq!(names(&a), ["One"]);
}

// ---- import ----

/// The user accepts an agent's correction of an imported day. The next import leaves it alone.
#[tokio::test(flavor = "multi_thread")]
async fn an_import_and_the_correction_of_an_agent() {
    an_import_leaves_an_accepted_correction(true).await;
    an_import_leaves_an_accepted_correction(false).await;
}
async fn an_import_leaves_an_accepted_correction(waits: bool) {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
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
    // While it waits, it stops no import: the day is what the phone says, until the user decides.
    if waits {
        assert_eq!(a.import_days(VIA, &days).unwrap().unchanged, 1);
        assert_eq!(a.proposals().unwrap().len(), 1);
        assert_eq!(a.import_days(VIA, &[steps("2026-03-01", "90001")]).unwrap().changed, 1);
        assert_eq!((totals(&a), a.proposals().unwrap().len()), (vec!["90001".to_owned()], 0));
        assert!(matches!(a.accept(reviewed(&waiting)), Err(ClientError::NotFound | ClientError::Conflict)));
        return;
    }
    a.accept(reviewed(&waiting)).unwrap();
    assert_eq!(totals(&a), ["9000"]);
    let outcome = a.import_days(VIA, &days).unwrap();
    assert_eq!((outcome.kept, totals(&a)), (1, vec!["9000".to_owned()]));
}

// ---- chat ----

/// Two general intakes; the reason of one is a sensitive symptom. The model must not learn that there is
/// one, also not by searching for the word "symptom", which stands in the part that is taken out.
#[tokio::test(flavor = "multi_thread")]
async fn a_search_does_not_tell_which_records_have_a_hidden_link() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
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
        assert!(!m.withheld && !found.iter().any(|l| l.contains(linked) || l.contains(plain)), "{word}: {found:?}");
    }
}

/// An answer may repeat an approved sensitive one, so it counts as made from the same records.
#[tokio::test(flavor = "multi_thread")]
async fn a_second_answer_is_as_sensitive_as_the_first() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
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
    assert_eq!((second.text.as_str(), second.used_sensitive), ("You have Gout, besides Secretitis.", true));

    // The approval ends.
    chats.pass_time(std::time::Duration::from_secs(3_600));
    let (ai, model) = fake(|_, _| reply("answer", vec![], vec![]));
    ask(&chats, &ai, &chat, "Hello").await;
    let sent = model.sent.lock().unwrap().join("\n");
    assert!(!sent.contains("Secretitis"), "{sent}");
    // The record is deleted for good.
    a.delete_forever(&secret).await.unwrap();
    let left: Vec<_> = chats.messages(&chat).unwrap().into_iter().map(|m| m.text).collect();
    assert!(!left.join(" ").contains("Secretitis"), "{left:?}");
}
