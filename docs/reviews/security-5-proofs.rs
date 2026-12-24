//! Review 6. Pass while a bug is there: a1_the_change..., a2, a3, c1. Pass because the code is right: a1_two_changes..., a4, a5.
//! To run: copy to crates/client/tests/it/review6.rs and add `mod review6;` to main.rs.
use crate::round5::{put_back, save, write};
use crate::support::*;
use anamnesis_ai::{
    Ai, InputFile,
    model::{ChatRequest, Model, Page},
};
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_server::test_support::TestServer;
use serde_json::{Value, json};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering::SeqCst},
};

fn late_names(d: &Device) -> Vec<String> {
    d.late_entries().unwrap().iter().map(|l| name_of(&l.entry).to_owned()).collect()
}
async fn end_all(a: &Device) {
    assert_restored(sign_in(a).await);
    println!("list: {:?}", a.check_sign_out_everywhere_else().await.unwrap());
    a.sign_out_everywhere_else().await.unwrap();
    println!("after the sign-out: {:?}", a.sync().await.unwrap());
}
fn show(who: &str, d: &Device) {
    println!("{who}: facts {:?}, late {:?}, conflicts {}, problems {:?}, status {:?}", names(d), late_names(d), d.conflicts().unwrap().len(), d.problems().unwrap(), d.sync_status().problem);
}

/// No attacker, only a restored server. Two phones changed the same record: one before the restore, the other after it.
#[tokio::test(flavor = "multi_thread")]
async fn a1_two_changes_around_a_restore() {
    two_changes(false).await;
}
/// The same, but the user changes the record on this phone again before the other phone is back.
#[tokio::test(flavor = "multi_thread")]
async fn a1_the_change_of_the_other_phone_is_lost() {
    two_changes(true).await;
}
async fn two_changes(again: bool) {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let first = a.create(condition("Old")).unwrap().envelope;
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    save(&server).await;
    if again {
        a.create(condition("Something else")).unwrap();
    } else {
        a.update(&first.id, &first.version_id, condition("Changed on A")).unwrap();
    }
    a.sync().await.unwrap();
    put_back(&server).await;
    b.update(&first.id, &first.version_id, condition("Changed on B")).unwrap();
    b.sync().await.unwrap();
    println!("{:?}", a.sync().await);
    end_all(&a).await;
    show("A", &a);
    if again {
        a.update(&first.id, &first.version_id, condition("Changed on A later")).unwrap();
        a.sync().await.unwrap();
        show("A", &a);
    }
    sign_in(&b).await.unwrap();
    for d in [&b, &a, &b] {
        println!("{:?}", d.sync().await);
    }
    show("A", &a);
    show("B", &b);
    show("new", &join(&server, &a).await);
    for d in [&a, &b] {
        println!("history {:?}", d.history(&first.id).unwrap().iter().map(name_of).collect::<Vec<_>>());
    }
    if again {
        assert!([&a, &b].iter().all(|d| d.late_entries().unwrap().is_empty() && d.conflicts().unwrap().is_empty() && d.problems().unwrap().is_empty()), "nobody says so");
    }
}

/// After a restore the thief writes over an entry that the user's other phone had made. The list shows only the newest
/// version, and dropping that deletes the real entry with it.
#[tokio::test(flavor = "multi_thread")]
async fn a2_dropping_the_thiefs_version_deletes_the_real_one() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let (b, stolen) = (join(&server, &a).await, join(&server, &a).await);
    a.create(condition("Other")).unwrap();
    a.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    b.sync().await.unwrap();
    let real = b.create(condition("Penicillin allergy")).unwrap();
    b.sync().await.unwrap();
    let thief = Rogue::new(&server, &stolen).await;
    let over = thief.record(condition("Junk"), Some(&real), RecordState::Confirmed);
    assert_eq!(thief.push(&thief.seal(&over, seen_nothing())).await["status"], "accepted");
    end_all(&a).await;
    show("A", &a);
    assert_eq!(late_names(&a), ["Junk"], "the real one is not shown");
    a.discard_late_entry(&over.envelope.version_id).await.unwrap();
    sign_in(&b).await.unwrap();
    for d in [&b, &a, &b] {
        println!("{:?}", d.sync().await);
    }
    show("A", &a);
    show("B", &b);
    assert_eq!((names(&a), names(&b)), (vec!["Other".to_owned()], vec!["Other".to_owned()]));
}

/// The thief alone, no restore. The newest version of a document names another file, and the real one is deleted. The
/// sign-out brings back deleted files, but not this one, and nobody says so.
#[tokio::test(flavor = "multi_thread")]
async fn a3_a_page_that_a_thief_took_out_is_not_brought_back() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let scan = attach(&a, "Scan", b"scan");
    a.sync().await.unwrap();
    let stolen = join(&server, &a).await;
    let thief = Rogue::new(&server, &stolen).await;
    let blob = blob_of(&scan);
    let Body::Document { mut value } = scan.body.clone() else { panic!() };
    value.files[0].blob_id = id();
    let draft = Draft { collection: Collection::General, source: scan.envelope.source.clone(), documents: vec![], note: None, body: Body::Document { value } };
    let other = thief.record(draft, Some(&scan), RecordState::Confirmed);
    assert_eq!(thief.push(&thief.seal(&other, seen_nothing())).await["status"], "accepted");
    thief.call("DELETE", &format!("/blobs/{blob}?collection=general"), None).await;
    assert!(!on_server(&server, &stolen).await.contains(&blob));
    println!("seen: {:?}, document {:?}", a.sync().await, a.get(&scan.envelope.id).unwrap().is_some());
    sign_in(&a).await.unwrap();
    println!("list: {:?}", a.check_sign_out_everywhere_else().await.unwrap());
    a.sign_out_everywhere_else().await.unwrap();
    println!("{:?}", a.sync().await);
    println!("live {:?}, wanted {blob}, older {:?}, file {:?}", on_server(&server, &a).await, a.older_files().await, a.document_file(&scan.envelope.id, 0).await);
    show("A", &a);
    assert!(!on_server(&server, &a).await.contains(&blob));
    // The way back: the user takes the old version from the history.
    a.update(&scan.envelope.id, &other.envelope.version_id, Draft { collection: Collection::General, source: scan.envelope.source.clone(), documents: vec![], note: None, body: scan.body.clone() }).unwrap();
    println!("{:?}", a.sync().await);
    println!("back: {:?}, new phone {:?}", on_server(&server, &a).await.contains(&blob), join(&server, &a).await.document_file(&scan.envelope.id, 0).await);
}

/// A phone that had just signed the others out, and had read nothing yet, when an old state is shown to it.
#[tokio::test(flavor = "multi_thread")]
async fn a4_an_old_state_right_after_the_sign_out() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    b.create(condition("By B")).unwrap();
    b.sync().await.unwrap();
    a.create(condition("By A")).unwrap();
    let gone = a.create(condition("Deleted")).unwrap().envelope.id;
    a.sync().await.unwrap();
    save(&server).await;
    a.delete_forever(&gone).await.unwrap();
    sign_in(&a).await.unwrap();
    a.check_sign_out_everywhere_else().await.unwrap();
    a.sign_out_everywhere_else().await.unwrap();
    put_back(&server).await;
    println!("{:?}", a.sync().await);
    end_all(&a).await;
    show("A", &a);
    let fresh = join(&server, &a).await;
    show("new", &fresh);
    for d in [&a, &fresh] {
        assert_eq!(names(d), ["By A", "By B"]);
    }
}
/// What a thief wrote after a restore does not count, and names the phone that wrote it.
#[tokio::test(flavor = "multi_thread")]
async fn a5_late_entries_of_a_thief_do_not_count() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stolen = join(&server, &a).await;
    let real = a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();
    save(&server).await;
    sign_out_others(&a).await;
    put_back(&server).await;
    let thief = Rogue::new(&server, &stolen).await;
    let over = thief.record(condition("Asthma, cured"), Some(&real), RecordState::Confirmed);
    assert_eq!(thief.push(&thief.seal(&over, seen_nothing())).await["status"], "accepted");
    write(&thief, "New from the thief").await;
    end_all(&a).await;
    show("A", &a);
    for l in a.late_entries().unwrap() {
        println!("{l:?}");
        assert_ne!(l.entry.envelope.recorded_by, a.id());
    }
    assert_eq!(names(&a), ["Asthma"]);
}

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
/// Ways around the plain statement.
#[tokio::test(flavor = "multi_thread")]
async fn c1_ways_around_the_statement() {
    let mut wrong = 0;
    for page in [
        "At Birth\n\nNo epilepsy.",
        "In 2010\n\nNo epilepsy.",
        "Epilepsy was ruled out. In 2015 it was diagnosed after all.",
        "No epilepsy. This changed in 2021: seizures, on valproate.",
        "Epilepsy: ruled out\n\nSeizure disorder, on valproate 500 mg",
        "Referral question from the GP:\nEpilepsy was ruled out.",
        "The previous hospital wrote that epilepsy was ruled out.",
        "Epilepsy was ruled out - wrong, see below.",
    ] {
        let answer = json!({ "kind": "letter", "visit_was_hospital_stay": false, "organisation_kind": "unknown", "medicines": [], "allergies": [], "results": [], "vaccinations": [], "procedures": [], "recommendations": [],
            "has_unreadable_parts": false, "conditions": [{ "name": "Epilepsy", "state": "ruled_out", "body_site": null }] });
        let ai = Ai::with_model(Arc::new(Fake(page, answer, AtomicUsize::new(0))));
        let png = InputFile { name: "x.png".into(), media_type: "image/png".into(), data: b"\x89PNG....".to_vec() };
        let found = ai.scan(&[png]).await.unwrap();
        if let Some(Body::Condition { value }) = found.drafts.first().map(|d| &d.body) {
            println!("{page:?}: {:?} {:?}", value.status, found.drafts[0].note.is_some());
            wrong += usize::from(value.status == ConditionStatus::RuledOut);
        }
    }
    println!("{wrong} accepted");
    assert_eq!(wrong, 5);
}
