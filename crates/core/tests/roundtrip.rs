//! Every kind of record survives JSON unchanged.
mod common;
use anamnesis_core::model::*;
use common::*;
use std::collections::HashSet;

fn full_date() -> FuzzyDate {
    FuzzyDate { start: Some("2026-03-02T21:00".into()), end: Some("2026-03-02T22:00".into()), precision: Precision::Minute, time_zone: Some("Europe/Paris".into()) }
}
fn every_schedule() -> Vec<Schedule> {
    let t = || strings(&["08:00"]);
    vec![
        Schedule { kind: ScheduleKind::Once { time: Some("08:00".into()) }, end: None },
        Schedule { kind: ScheduleKind::Daily { times: vec![], meals: vec![Meal::Bedtime] }, end: Some(ScheduleEnd::On { date: "2026-04-01".into() }) },
        Schedule { kind: ScheduleKind::IntervalHours { every: 8 }, end: Some(ScheduleEnd::AfterDays { days: 3 }) },
        Schedule { kind: ScheduleKind::IntervalDays { every: 2, times: t() }, end: Some(ScheduleEnd::AfterDoses { doses: 5 }) },
        Schedule { kind: ScheduleKind::Weekly { days: vec![Weekday::Monday], times: t() }, end: None },
        Schedule { kind: ScheduleKind::Cycle { days_on: 21, days_off: 7, times: t() }, end: None },
        Schedule { kind: ScheduleKind::Steps { steps: vec![DoseStep { dose: qty("0.50", "mg"), days: 7 }], times: t() }, end: None },
        Schedule { kind: ScheduleKind::AsNeeded { condition: "pain".into(), minimum_gap_hours: Some(4), daily_maximum: Some(qty("4", "g")) }, end: None },
    ]
}

fn every_body() -> Vec<Body> {
    let (id, d, t) = (uuid(1), Some(full_date()), coded("слово \"x\"", "atc", "A10BA02"));
    let device = DeviceInfo { maker: "M".into(), model: "1".into(), body_position: Some("wrist".into()) };
    let q = Quantity { comparator: Some(Comparator::LessOrEqual), ..qty("0.50", "mg/L") };
    let mut out = vec![
        Body::Product { value: Product { brand: Some(t.clone()), ingredients: vec![Ingredient { name: t.clone(), strength: Some(q.clone()) }], form: ProductForm::Tablet, country: Some("SG".into()), category: ProductCategory::OverTheCounter } },
        Body::Course { value: Course { ingredients: vec![t.clone()], reasons: vec![id.clone()], started_by: Some(id.clone()), goal: Some("g".into()) } },
        Body::Intake { value: Intake { amount: Some(q.clone()), reason: Some(IntakeReason::Symptom { id: id.clone() }), effect: Some(IntakeEffect::NoChange), ..intake(&id, Some(&id), Some(&id), Some(NOW), IntakeStatus::PartlyTaken) } },
        Body::Provider { value: Provider { name: "n".into(), kind: ProviderKind::Lab, specialty: Some(t.clone()), part_of: Some(id.clone()), contact: Some("c".into()), languages: strings(&["ru"]) } },
        Body::Appointment { value: Appointment { provider: Some(id.clone()), kind: AppointmentKind::FollowUp, planned_for: d.clone(), status: AppointmentStatus::ToBook, reasons: vec![id.clone()], preparation: strings(&["fast"]), questions: vec![Question { question: "q".into(), answer: Some("a".into()) }], visit: Some(id.clone()), replaces: Some(id.clone()) } },
        Body::Visit { value: Visit { happened_at: full_date(), provider: Some(id.clone()), mode: VisitMode::HospitalStay, ended_at: d.clone(), reasons: vec![id.clone()], summary: Some(t.clone()), diagnoses: vec![id.clone()] } },
        Body::Recommendation { value: Recommendation { given_by: Some(id.clone()), given_in: Some(id.clone()), kind: RecommendationKind::ReturnIf, text: t.clone(), reasons: vec![id.clone()], due: d.clone(), repeats: Some(every_schedule().remove(1)), status: RecommendationStatus::Replaced, status_reason: Some("r".into()), acted_on_by: vec![id.clone()], conflicts_with: vec![id.clone()] } },
        Body::Allergy { value: Allergy { reaction: Some(t.clone()), severity: Severity::LifeThreatening, first_seen: d.clone(), kind: ReactionKind::SideEffect, ..allergy("x") } },
        Body::Condition { value: Condition { began: d.clone(), ended: d.clone(), body_site: Some(t.clone()), diagnosed_in: Some(id.clone()), ..condition("x", ConditionStatus::RuledOut) } },
        Body::Symptom { value: Symptom { name: t.clone(), began: d.clone(), ended: d.clone(), body_site: Some(t.clone()), pattern: Some("p".into()), suspected_causes: vec![id.clone()], check_in: Some(every_schedule().remove(0)) } },
        Body::SymptomEntry { value: SymptomEntry { symptom: id.clone(), happened_at: full_date(), severity: Some(7), count: Some(3), triggers: vec![t.clone()], related: vec![id.clone()] } },
        Body::Measurement { value: Measurement { kind: t.clone(), value: q.clone(), happened_at: full_date(), device: Some(device.clone()), context: Some("c".into()) } },
        Body::Vaccination { value: Vaccination { vaccine: t.clone(), targets: vec![t.clone()], dose_number: Some(2), lot: Some("L1".into()), given_at: full_date(), given_by: Some(id.clone()), country: Some("VN".into()) } },
        Body::Procedure { value: Procedure { name: t.clone(), happened_at: full_date(), provider: Some(id.clone()), body_site: Some(t.clone()), outcome: Some("o".into()), complications: Some("c".into()) } },
        Body::Imaging { value: Imaging { kind: t.clone(), body_site: Some(t.clone()), happened_at: full_date(), report: Some(t.clone()), conclusion: Some(t.clone()) } },
        Body::Implant { value: Implant { name: t.clone(), model: Some("m".into()), serial: Some("s".into()), placed_at: d.clone(), removed_at: d.clone(), body_site: Some(t.clone()) } },
        Body::FamilyHistory { value: FamilyHistory { relation: "mother".into(), condition: t.clone(), age_at_onset: Some(50), status: Known::Present } },
        Body::Habit { value: Habit { kind: t.clone(), amount: Some("a".into()), from: d.clone(), until: d.clone() } },
        section(RecordKind::FamilyHistory, Known::Declined, NOW),
        Body::Document { value: Document { kind: "letter".into(), title: Some("t".into()), issued_at: d.clone(), issuer: Some(id.clone()), language: Some("th".into()), files: vec![FileRef { blob_id: id.clone(), sha256: "ab".repeat(32), media_type: "application/pdf".into(), size: 9 }], pages: Some(2), expires_at: d, text: Some("line\nline".into()) } },
        Body::Stream { value: Stream { metric: "steps".into(), device: device.clone(), via: StreamVia::HealthConnect, priority: -1, keep_raw_for_days: Some(90) } },
        Body::DailySummary { value: DailySummary { metric: "steps".into(), day: "2026-03-02".into(), time_zone: "Asia/Bangkok".into(), minimum: Some(q.clone()), maximum: Some(q.clone()), average: Some(q.clone()), total: Some(q.clone()), coverage: Some(100), streams: vec![id.clone()], method: "m v1".into() } },
        Body::Session { value: Session { kind: SessionKind::Sleep, began: NOW, ended: NOW + 2, segments: vec![SessionSegment { label: "deep".into(), began: NOW, ended: NOW + 1 }], stream: id.clone() } },
        Body::DeviceAlert { value: DeviceAlert { kind: "k".into(), happened_at: full_date(), device, text: "t".into() } },
    ];
    for s in every_schedule() {
        out.push(Body::Regimen { value: Regimen {
            product: Some(id.clone()), dose: Some(q.clone()), route: Some(t.clone()), schedule: Some(s), instructions: Some(t.clone()), reason: Some("r".into()),
            because_of: vec![id.clone()], decided_by: Decider::Provider { id: id.clone() }, decided_in: Some(id.clone()), ..regimen(&id, RegimenChange::SwitchProduct, full_date())
        } });
    }
    for value in [ResultValue::Number { quantity: q }, ResultValue::Coded { code: t.codes[0].clone() }, ResultValue::Text { text: "x".into() }, ResultValue::Positive, ResultValue::Negative] {
        out.push(Body::LabResult { value: LabResult { test: t.clone(), value, reference_range: Some("< 5".into()), flag: Some(ResultFlag::CriticalHigh), taken_at: Some(full_date()), reported_at: Some(unknown()), lab: Some(id.clone()), method: Some("m".into()), panel: Some(id.clone()), visit: Some(id.clone()) } });
    }
    out
}

#[test]
fn every_kind_survives_json() {
    let mut s = Store::default();
    let mut seen = HashSet::new();
    for body in every_body() {
        seen.insert(body.kind());
        let mut r = s.draft(body);
        r.envelope.previous = Some(uuid(3));
        r.envelope.source = Source { kind: SourceKind::AiScan, person: Some(uuid(4)), confidence: Some(0.25) };
        r.envelope.documents = vec![uuid(5)];
        r.envelope.note = Some("n".into());
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(serde_json::from_str::<Record>(&json).unwrap(), r, "{json}");
        // The kind's own name is the tag, so stored records stay readable.
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["body"]["type"], serde_json::to_value(r.body.kind()).unwrap());
    }
    // Fails when a kind is added to the model without a sample here. An unknown name makes serde list them all.
    let error = serde_json::from_str::<RecordKind>("\"\"").unwrap_err().to_string();
    let kinds = error.split("expected one of").nth(1).unwrap().matches(',').count() + 1;
    assert_eq!(seen.len(), kinds, "{error}");
}
