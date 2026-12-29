//! The worked example of the spec, written record by record through `validate`, then read back.
mod common;
use anamnesis_core::{model::*, rules::*};
use common::*;

struct Example { s: Store, c1: Id, r1: Id, r2: Id, s1: Id, i1: Id }

fn example() -> Example {
    let mut s = Store::default();
    let doctor = s.add(Body::Provider { value: Provider { name: "Dr Example".into(), kind: ProviderKind::Clinician, specialty: None, part_of: None, contact: None, languages: vec![] } });
    let decided = |id: &Id| Decider::Provider { id: id.clone() };

    // 1. One-time intake: no course
    let tablet = s.product("Medicine B", "medicine_b");
    let i1 = s.add(Body::Intake { value: Intake {
        happened_at: on("2026-03-02T21:00"), amount: Some(qty("1", "tablet")), reason: Some(IntakeReason::Text { term: term("headache") }), effect: Some(IntakeEffect::Helped),
        ..intake(&tablet, None, None, None, IntakeStatus::Taken)
    } });

    // 2. A visit starts a course
    let visit = |mode, day: &str| Body::Visit { value: Visit { happened_at: on(day), provider: Some(doctor.clone()), mode, ended_at: None, reasons: vec![], summary: None, diagnoses: vec![] } };
    let v1 = s.add(visit(VisitMode::InPerson, "2026-03-10"));
    let x = s.add(Body::Condition { value: condition("Condition X", ConditionStatus::Active) });
    let c1 = s.add(Body::Course { value: Course { ingredients: vec![term("Medicine A")], reasons: vec![x], started_by: Some(doctor.clone()), goal: None } });
    let r1 = s.add(Body::Regimen { value: Regimen {
        dose: Some(qty("20", "mg")), schedule: daily(&["08:00"]), decided_by: decided(&doctor), decided_in: Some(v1),
        ..regimen(&c1, RegimenChange::Start, on("2026-03-11"))
    } });

    // 3. A side effect leads to a lower dose; r1 stays as it was
    let s1 = s.add(Body::Symptom { value: Symptom { name: term("dizziness"), began: Some(on("2026-03-14")), ended: None, body_site: None, pattern: None, suspected_causes: vec![c1.clone()], check_in: None } });
    let v2 = s.add(visit(VisitMode::Phone, "2026-03-20"));
    let r2 = s.add(Body::Regimen { value: Regimen {
        dose: Some(qty("10", "mg")), schedule: daily(&["08:00"]), because_of: vec![s1.clone()], decided_by: decided(&doctor), decided_in: Some(v2.clone()),
        ..regimen(&c1, RegimenChange::Decrease, on("2026-03-21"))
    } });

    // 4. Advice becomes a planned appointment. They point at each other, so the advice gets a second version.
    let advice = Recommendation {
        given_by: Some(doctor), given_in: Some(v2), kind: RecommendationKind::Test, text: term("Repeat the blood test in three months"), reasons: vec![],
        due: Some(on("2026-06")), repeats: None, status: RecommendationStatus::Open, status_reason: None, acted_on_by: vec![], conflicts_with: vec![],
    };
    let rec1 = s.add(Body::Recommendation { value: advice.clone() });
    let a1 = s.add(Body::Appointment { value: Appointment {
        provider: None, kind: AppointmentKind::Test, planned_for: Some(on("2026-06")), status: AppointmentStatus::ToBook, reasons: vec![rec1.clone()],
        preparation: vec![], questions: vec![], visit: None, replaces: None,
    } });
    let mut planned = s.next_version(&rec1);
    planned.body = Body::Recommendation { value: Recommendation { status: RecommendationStatus::Planned, acted_on_by: vec![a1], ..advice } };
    s.write(planned, AuthorKind::Device).unwrap();
    Example { s, c1, r1, r2, s1, i1 }
}

#[test]
fn why_was_my_dose_lowered() {
    let e = example();
    let c = course_view(&e.c1, "2026-03-25", &e.s).unwrap();
    assert_eq!(c.status, CourseStatus::Active);
    assert_eq!(c.history.iter().map(|r| &r.envelope.id).collect::<Vec<_>>(), [&e.r1, &e.r2]);
    let Body::Regimen { value } = c.current.unwrap().body else { panic!() };
    assert_eq!((value.change, value.dose, value.because_of), (RegimenChange::Decrease, Some(qty("10", "mg")), vec![e.s1]));
    // The day before, the first regimen was in force, unchanged.
    let before = course_view(&e.c1, "2026-03-20", &e.s).unwrap().current.unwrap();
    assert_eq!((before.envelope.id, before.envelope.version), (e.r1, 1));
}

#[test]
fn what_did_i_take_in_march() {
    let e = example();
    let dose = |day: &str| doses_for_day(day, "Asia/Singapore", NOW * 2, &e.s).into_iter().map(|d| (d.name, d.dose.unwrap().value, d.state)).collect::<Vec<_>>();
    assert_eq!(dose("2026-03-20"), [("Medicine A".into(), "20".into(), DoseState::NotLogged)]);
    assert_eq!(dose("2026-03-21"), [("Medicine A".into(), "10".into(), DoseState::NotLogged)]);
    assert!(dose("2026-03-02").is_empty(), "a one-time intake was never planned");
    assert!(e.s.get(&e.i1).is_some());
}

#[test]
fn which_advice_is_still_open() {
    let e = example();
    let text = clinician_summary("2026-03-25", &e.s);
    for want in [
        "## Allergies and bad reactions\n\nUnknown: never asked.",
        "**Medicine A**; active; 10 mg, daily at 08:00; for Condition X; started 2026-03-11; dose lowered 2026-03-21 (because of dizziness)",
        "Repeat the blood test in three months; planned; due 2026-06; from Dr Example",
        "test; to book; 2026-06",
        "**dizziness**; began 2026-03-14; person suspects Medicine A",
    ] {
        assert!(text.contains(want), "{want}\n---\n{text}");
    }
}
