//! Daily values from a phone's health store.
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_server::test_support::TestServer;

const VIA: StreamVia = StreamVia::HealthConnect;
const STORE: &str = "Health Connect";

fn day(day: &str, value: ImportedValue) -> ImportedDay {
    ImportedDay { day: day.into(), time_zone: "Asia/Bangkok".into(), source: STORE.into(), value }
}
fn steps(on: &str, total: &str) -> ImportedDay {
    day(on, ImportedValue::Steps { total: total.into() })
}
fn weight(on: &str, kg: &str) -> ImportedDay {
    day(on, ImportedValue::Weight { kilograms: kg.into(), time: "07:05".into() })
}
fn pulse(on: &str, source: &str, average: &str) -> ImportedDay {
    let value = ImportedValue::RestingHeartRate { average: average.into(), minimum: "50".into(), maximum: "70".into() };
    ImportedDay { source: source.into(), ..day(on, value) }
}
fn begin(d: &Client) {
    let source = |metric| ImportSource { metric, source: STORE.into() };
    d.begin_import(VIA, &[source(ImportMetric::Steps), source(ImportMetric::Weight)]).unwrap();
}
fn outcome(added: u32, changed: u32, unchanged: u32, kept: u32) -> ImportOutcome {
    ImportOutcome { added, changed, unchanged, kept }
}
/// Day and total of every summary that is a fact.
fn totals(d: &Client) -> Vec<(String, String)> {
    let one = |r: Record| match r.body {
        Body::DailySummary { value } => (value.day, value.total.map(|q| q.value).unwrap_or_default()),
        _ => unreachable!(),
    };
    let mut out: Vec<_> = d.list(RecordKind::DailySummary).unwrap().into_iter().map(one).collect();
    out.sort();
    out
}
fn only(d: &Client, kind: RecordKind) -> Record {
    let mut all = d.list(kind).unwrap();
    assert_eq!(all.len(), 1);
    all.remove(0)
}
fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_repeated_import_writes_only_what_changed() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    assert!(matches!(a.import_days(VIA, &[steps("2026-03-01", "100")]), Err(ClientError::NotAllowed(_))), "not turned on");
    begin(&a);
    assert!(a.importer().unwrap().unwrap().is_this_device);

    let sleep = day("2026-03-01", ImportedValue::Sleep { minutes: "431".into() });
    let days = [steps("2026-03-01", "100"), steps("2026-03-02", "200"), weight("2026-03-01", "71.5"), sleep, pulse("2026-03-01", "Watch", "58")];
    assert_eq!(a.import_days(VIA, &days).unwrap(), outcome(5, 0, 0, 0));
    assert_eq!(a.import_days(VIA, &days).unwrap(), outcome(0, 0, 5, 0));
    // The watch synced late, and the phone has travelled since.
    let late = ImportedDay { time_zone: "Europe/Paris".into(), ..steps("2026-03-02", "250") };
    assert_eq!(a.import_days(VIA, &[late, weight("2026-03-01", "71.4")]).unwrap(), outcome(0, 2, 0, 0));

    let summaries = a.list(RecordKind::DailySummary).unwrap();
    let second = summaries.iter().find(|r| matches!(&r.body, Body::DailySummary { value } if value.day == "2026-03-02")).unwrap();
    assert_eq!(second.envelope.version, 2);
    let Body::DailySummary { value } = &second.body else { unreachable!() };
    assert_eq!((value.time_zone.as_str(), value.coverage), ("Asia/Bangkok", None));
    assert_eq!(only(&a, RecordKind::Measurement).envelope.version, 2);
    // Another app for the pulse counts from the next new day.
    assert_eq!(a.import_days(VIA, &[pulse("2026-03-01", "Ring", "61"), pulse("2026-03-02", "Ring", "61")]).unwrap(), outcome(1, 0, 0, 1));

    // Everything stands up to the checks of another device.
    a.sync().await.unwrap();
    let b = join(&server, &a).await;
    assert!(b.problems().unwrap().is_empty());
    assert_eq!(b.list(RecordKind::DailySummary).unwrap().len(), 5);
    assert_eq!(b.importer().unwrap().unwrap().id, a.id());
}

#[tokio::test(flavor = "multi_thread")]
async fn what_the_user_did_stays() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    begin(&a);
    let days = [steps("2026-03-01", "1"), weight("2026-03-01", "70"), weight("2026-03-02", "80")];
    a.import_days(VIA, &days).unwrap();
    a.sync().await.unwrap();

    let s = only(&a, RecordKind::DailySummary).envelope;
    a.mark_error(&s.id, &s.version_id).unwrap();
    let mut weights = a.list(RecordKind::Measurement).unwrap();
    let (edited, deleted) = (weights.remove(0), weights.remove(0));
    // Corrected, and moved to another day without its code.
    let Body::Measurement { mut value } = edited.body else { unreachable!() };
    value.kind.codes.clear();
    value.happened_at.start = Some("2026-02-27T08:00".into());
    a.update(&edited.envelope.id, &edited.envelope.version_id, draft(Body::Measurement { value })).unwrap();
    a.delete_forever(&deleted.envelope.id).await.unwrap();

    let again = [steps("2026-03-01", "2"), weight("2026-03-01", "71"), weight("2026-03-02", "81")];
    assert_eq!(a.import_days(VIA, &again).unwrap(), outcome(0, 0, 0, 3));
    assert!(totals(&a).is_empty());
    assert_eq!(a.list(RecordKind::Measurement).unwrap().len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn refuses_unfinished_and_repeated_days() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    begin(&a);
    let refused = |days: &[ImportedDay]| assert!(matches!(a.import_days(VIA, days), Err(ClientError::Input(_))));
    refused(&[steps("2999-01-01", "1")]);
    refused(&[steps("2026-02-30", "1")]);
    refused(&[steps("2026-03-01", "1"), steps("2026-03-01", "2")]);
    assert!(matches!(a.import_days(StreamVia::File, &[]), Err(ClientError::Input(_))));
    // All or none.
    assert!(matches!(a.import_days(VIA, &[steps("2026-03-01", "1"), steps("2026-03-02", "many")]), Err(ClientError::Rules(_))));
    assert!(totals(&a).is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_phone_takes_over() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    begin(&a);
    a.import_days(VIA, &[steps("2026-03-01", "100"), weight("2026-03-01", "70")]).unwrap();
    a.sync().await.unwrap();
    let b = join(&server, &a).await;
    assert_eq!(b.importer().unwrap(), Some(Importer { id: a.id(), is_this_device: false }));
    begin(&b);
    assert!(b.importer().unwrap().unwrap().is_this_device);
    // It goes on with the same records.
    assert_eq!(b.import_days(VIA, &[steps("2026-03-01", "110"), weight("2026-03-01", "70")]).unwrap(), outcome(0, 1, 1, 0));
    b.sync().await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(a.importer().unwrap(), Some(Importer { id: b.id(), is_this_device: false }));
    assert!(matches!(a.import_days(VIA, &[]), Err(ClientError::NotAllowed(_))));
    assert_eq!(totals(&a), pairs(&[("2026-03-01", "110")]));
    // Once it loses access, nobody imports. Not even itself, when it comes back with another ID.
    b.sign_out(false).await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(a.importer().unwrap(), None);
    begin(&a);
    a.sync().await.unwrap();
    let c = join(&server, &a).await;
    sign_out_others(&c).await;
    assert!(a.sync().await.is_err());
    sign_in(&a).await.unwrap();
    a.sync().await.unwrap();
    assert_eq!((a.importer().unwrap(), c.importer().unwrap()), (None, None));
    // The days are still the same ones.
    begin(&a);
    assert_eq!(a.import_days(VIA, &[steps("2026-03-01", "110")]).unwrap(), outcome(0, 0, 1, 0));
}

/// Whoever uploads first, both devices end with one record for each day.
#[tokio::test(flavor = "multi_thread")]
async fn doubles_made_offline_settle() {
    for old_uploads_first in [true, false] {
        let server = TestServer::start().await;
        let a = sign_up(&server).await;
        begin(&a);
        a.sync().await.unwrap();
        let b = join(&server, &a).await;
        begin(&b);
        a.import_days(VIA, &[steps("2026-03-01", "100"), steps("2026-03-02", "5"), weight("2026-03-01", "70")]).unwrap();
        b.import_days(VIA, &[steps("2026-03-01", "111"), weight("2026-03-01", "71")]).unwrap();
        if old_uploads_first {
            a.sync().await.unwrap();
        }
        for _ in 0..2 {
            b.sync().await.unwrap();
            a.sync().await.unwrap();
        }
        b.sync().await.unwrap();
        for d in [&a, &b] {
            assert_eq!(totals(d), pairs(&[("2026-03-01", "111"), ("2026-03-02", "5")]));
            let Body::Measurement { value } = only(d, RecordKind::Measurement).body else { unreachable!() };
            assert_eq!(value.value.value, "71");
            // The list keeps what was settled (see `problems`), but nothing is left to warn about.
            let status = d.sync_status();
            assert_eq!((status.problem, status.conflicts, status.waiting), (None, 0, 0));
            assert!(d.problems().unwrap().iter().all(|p| p.message.starts_with("rule 15")), "{:?}", d.problems());
        }
        // The withdrawn double does not hide the day from later imports.
        assert_eq!(b.import_days(VIA, &[steps("2026-03-01", "112")]).unwrap(), outcome(0, 1, 0, 0));
    }
}


#[tokio::test(flavor = "multi_thread")]
async fn a_trip_changes_no_stored_day() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    begin(&a);
    let there = |d: ImportedDay| ImportedDay { time_zone: "Etc/GMT-2".into(), ..d };
    a.import_days(VIA, &[steps("2026-03-01", "100"), weight("2026-03-01", "71.5")]).unwrap();
    assert_eq!(a.import_days(VIA, &[there(steps("2026-03-01", "100")), there(weight("2026-03-01", "71.5"))]).unwrap(), outcome(0, 0, 2, 0));
    // A real correction still counts, and keeps the place where it was measured.
    assert_eq!(a.import_days(VIA, &[there(weight("2026-03-01", "71.9"))]).unwrap(), outcome(0, 1, 0, 0));
    let Body::Measurement { value } = only(&a, RecordKind::Measurement).body else { panic!() };
    assert_eq!((value.value.value.as_str(), value.happened_at.time_zone.as_deref()), ("71.9", Some("Asia/Bangkok")));
}
