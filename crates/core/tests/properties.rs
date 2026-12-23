//! `fact` and `pending` against their definitions, for any history.
mod common;
use anamnesis_core::{model::*, rules::*};
use common::*;
use proptest::prelude::*;

fn history() -> impl Strategy<Value = Vec<(Record, AuthorKind)>> {
    let state = prop_oneof![Just(RecordState::Proposed), Just(RecordState::Confirmed), Just(RecordState::Rejected), Just(RecordState::EnteredInError)];
    let author = prop_oneof![Just(AuthorKind::Device), Just(AuthorKind::Agent)];
    proptest::collection::vec((state, author), 0..12).prop_map(|items| {
        let mut s = Store::default();
        let base = s.draft(symptom("x"));
        items.into_iter().enumerate().map(|(i, (state, author))| {
            let mut r = base.clone();
            r.envelope.state = state;
            r.envelope.version = i as u32 + 1;
            (r, author)
        }).collect()
    })
}
fn version(r: Option<&Record>) -> Option<u32> {
    r.map(|r| r.envelope.version)
}

proptest! {
    #[test]
    fn a_fact_was_confirmed_on_a_device_and_nothing_later_overrides_it(h in history()) {
        match fact(&h) {
            Some(f) => {
                let i = f.envelope.version as usize - 1;
                prop_assert_eq!((h[i].0.envelope.state, h[i].1), (RecordState::Confirmed, AuthorKind::Device));
                for (r, author) in &h[i + 1..] {
                    prop_assert!(*author == AuthorKind::Agent || matches!(r.envelope.state, RecordState::Proposed | RecordState::Rejected));
                }
            }
            None => {
                let last = h.iter().rev().find(|(r, a)| *a == AuthorKind::Device && matches!(r.envelope.state, RecordState::Confirmed | RecordState::EnteredInError));
                prop_assert!(last.is_none_or(|(r, _)| r.envelope.state == RecordState::EnteredInError));
            }
        }
    }

    #[test]
    fn an_agent_can_never_change_a_fact(mut h in history(), more in history()) {
        let before = version(fact(&h));
        h.extend(more.into_iter().map(|(r, _)| (r, AuthorKind::Agent)));
        prop_assert_eq!(version(fact(&h)), before);
    }

    #[test]
    fn proposals_and_rejections_never_change_a_fact(mut h in history(), rejected: bool) {
        let before = version(fact(&h));
        if let Some((mut r, _)) = h.last().cloned() {
            r.envelope.state = if rejected { RecordState::Rejected } else { RecordState::Proposed };
            h.push((r, AuthorKind::Device));
            prop_assert_eq!(version(fact(&h)), before);
            prop_assert_eq!(pending(&h).is_some(), !rejected);
        }
    }

    #[test]
    fn pending_is_only_ever_the_newest(h in history()) {
        if let Some(p) = pending(&h) {
            prop_assert_eq!(p.envelope.version as usize, h.len());
        }
        let waiting = h.last().is_some_and(|(r, a)| *a == AuthorKind::Agent || r.envelope.state == RecordState::Proposed);
        prop_assert_eq!(pending(&h).is_some(), waiting);
    }

    #[test]
    fn a_device_decision_settles_everything(mut h in history(), confirm: bool) {
        if let Some((mut r, _)) = h.last().cloned() {
            r.envelope.version += 1;
            r.envelope.state = if confirm { RecordState::Confirmed } else { RecordState::EnteredInError };
            let v = r.envelope.version;
            h.push((r, AuthorKind::Device));
            prop_assert_eq!(version(fact(&h)), confirm.then_some(v));
            prop_assert!(pending(&h).is_none());
        }
    }

    #[test]
    fn dates_and_ids_never_panic(text in "\\PC{0,20}", day in "[0-9T:-]{0,16}") {
        let mut s = Store::default();
        for t in [&text, &day] {
            for precision in [Precision::Minute, Precision::Day, Precision::Month, Precision::Season, Precision::Year, Precision::Unknown] {
                let when = FuzzyDate { start: Some(t.clone()), end: Some(t.clone()), precision, time_zone: Some(t.clone()) };
                let mut r = s.draft(entry(t, when, None));
                r.envelope.id = t.clone();
                prop_assert!(validate(&r, None, AuthorKind::Device, &s).is_err());
            }
            doses_for_day(t, t, 0, &s);
            symptom_stats(t, t, t, &s);
            course_view(t, t, &s);
        }
    }

    /// Whatever the hourly interval, each dose falls on exactly one day, clock changes included.
    #[test]
    fn hourly_doses_are_never_lost_or_doubled(every in 1u32..60, hour in 0u32..24) {
        let mut s = Store::default();
        let c = s.course("A");
        s.add(dosed(&c, RegimenChange::Start, on(&format!("2026-03-06T{hour:02}:00")), "1", sched(ScheduleKind::IntervalHours { every })));
        let zone = "America/New_York";
        let all: Vec<_> = (6..=12).flat_map(|d| doses_for_day(&format!("2026-03-{d:02}"), zone, 0, &s)).map(|d| d.planned_for).collect();
        let start = at(&format!("2026-03-06T{hour:02}:00"), zone);
        let end = at("2026-03-13T00:00", zone);
        let want: Vec<_> = (0..).map(|n| start + n * i64::from(every) * 3_600_000).take_while(|t| *t < end).collect();
        prop_assert_eq!(all, want);
    }
}
