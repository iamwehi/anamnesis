mod common;
use AuthorKind::{Agent, Device};
use RegimenChange::*;
use anamnesis_core::{model::*, rules::*};
use common::*;

// --- History ---

#[test]
fn rule_1_versions_form_a_chain() {
    let mut s = Store::default();
    let id = s.add(symptom("x"));
    let good = s.next_version(&id);
    let old = s.logs[0][0].0.clone();
    assert_eq!(good.envelope.first_recorded_at, old.envelope.recorded_at);
    let check = |f: &dyn Fn(&mut Record)| {
        let mut r = good.clone();
        f(&mut r);
        validate(&r, Some(&old), Device, &s)
    };
    assert_eq!(check(&|_| ()), Ok(()));
    refused(check(&|r| r.envelope.version = 3), 1, "version");
    refused(check(&|r| r.envelope.version = 1), 1, "version");
    refused(check(&|r| r.envelope.id = uuid(99)), 1, "id");
    refused(check(&|r| r.envelope.version_id = old.envelope.version_id.clone()), 1, "version_id");
    refused(check(&|r| r.body = document()), 1, "body");
    refused(check(&|r| r.envelope.first_recorded_at += 1), 1, "first_recorded_at");
    // Only the first version ties the two times together.
    assert_eq!(check(&|r| r.envelope.recorded_at += 1000), Ok(()));

    let mut first = s.draft(symptom("y"));
    first.envelope.version = 2;
    refused(validate(&first, None, Device, &s), 1, "version");
    first.envelope.version = 1;
    first.envelope.previous = Some(uuid(5));
    refused(validate(&first, None, Device, &s), 1, "previous");
    first.envelope.previous = None;
    first.envelope.first_recorded_at -= 1;
    refused(validate(&first, None, Device, &s), 1, "first_recorded_at");
}

#[test]
fn rule_2_only_an_existing_record_can_be_a_mistake() {
    let mut s = Store::default();
    let mut r = s.draft(symptom("x"));
    r.envelope.state = RecordState::EnteredInError;
    refused(validate(&r, None, Device, &s), 2, "state");
    let id = s.add(symptom("x"));
    s.mark_error(&id);
    assert!(s.get(&id).is_none());
    assert_eq!(s.logs.last().unwrap().len(), 2, "the history stays");
}

#[test]
fn rule_3_stale_base_is_a_conflict() {
    let mut s = Store::default();
    let id = s.add(symptom("x"));
    let (first, stale) = (s.next_version(&id), s.next_version(&id));
    s.write(first, Device).unwrap();
    refused(s.write(stale, Device), 3, "previous");
    // Pretending that an existing record is new is the same mistake.
    let mut again = s.draft(symptom("x"));
    again.envelope.id = id;
    refused(validate(&again, None, Device, &s), 3, "previous");
}

#[test]
fn a_broken_proposal_can_always_be_rejected() {
    let mut s = Store::default();
    let mut bad = s.draft(plain(&uuid(77), Increase, on("not a date")));
    bad.envelope.state = RecordState::Proposed;
    let mut no = bad.clone();
    no.envelope.state = RecordState::Rejected;
    no.envelope.version = 2;
    no.envelope.previous = Some(bad.envelope.version_id.clone());
    no.envelope.version_id = uuid(78);
    assert_eq!(validate(&no, Some(&bad), Device, &s), Ok(()));
    no.envelope.state = RecordState::Confirmed;
    assert!(validate(&no, Some(&bad), Device, &s).is_err());
}

// --- Medicines ---

#[test]
fn rule_5_a_dose_has_a_unit_and_is_never_a_guess() {
    let mut s = Store::default();
    let c = s.course("A");
    let with = |dose: Option<Quantity>| Body::Regimen { value: Regimen { dose, ..regimen(&c, Start, on("2026-03-11")) } };
    for (value, unit, field) in [("20", "", "dose.unit"), ("20", " ", "dose.unit"), ("20", "1", "dose.unit"), ("", "mg", "dose.value"), ("?", "mg", "dose.value"), ("20-40", "mg", "dose.value"), ("~20", "mg", "dose.value"), ("0", "mg", "dose"), ("-5", "mg", "dose")] {
        refused(s.try_add(with(Some(qty(value, unit)))), 5, field);
        // Proposals get no leeway here.
        let mut r = s.draft(with(Some(qty(value, unit))));
        r.envelope.state = RecordState::Proposed;
        refused(validate(&r, None, Agent, &s), 5, field);
    }
    refused(s.try_add(with(Some(Quantity { comparator: Some(Comparator::Less), ..qty("20", "mg") }))), 5, "dose");
    // Unreadable: left empty, which is fine even when confirmed.
    s.add(with(None));
}

#[test]
fn rule_5_applies_to_taper_steps_and_daily_maximum() {
    let mut s = Store::default();
    let c = s.course("A");
    let steps = vec![DoseStep { dose: qty("20", "mg"), days: 7 }, DoseStep { dose: qty("10", ""), days: 7 }];
    let mut r = Regimen { schedule: sched(ScheduleKind::Steps { steps, times: vec![] }), ..regimen(&c, Start, on("2026-03-11")) };
    refused(s.try_add(Body::Regimen { value: r.clone() }), 5, "schedule.steps.unit");
    r.schedule = sched(ScheduleKind::AsNeeded { condition: "pain".into(), minimum_gap_hours: Some(4), daily_maximum: Some(qty("many", "mg")) });
    refused(s.try_add(Body::Regimen { value: r.clone() }), 5, "schedule.daily_maximum.value");
    // Two different doses for the same taper would leave one of them wrong.
    r.schedule = sched(ScheduleKind::Steps { steps: vec![DoseStep { dose: qty("20", "mg"), days: 7 }], times: vec![] });
    r.dose = Some(qty("40", "mg"));
    refused(s.try_add(Body::Regimen { value: r }), 0, "dose");
}

#[test]
fn rule_6_once_means_one_intake() {
    let mut s = Store::default();
    let (c, p) = (s.course("A"), s.product("Box", "A"));
    let once = |end| Some(Schedule { kind: ScheduleKind::Once { time: None }, end });
    refused(s.try_add(dosed(&c, Start, on("2026-03-15"), "20", once(Some(ScheduleEnd::AfterDoses { doses: 2 })))), 6, "schedule");
    let r = s.add(dosed(&c, Start, on("2026-03-15"), "20", once(None)));
    let first = s.add(Body::Intake { value: intake(&p, Some(&c), Some(&r), None, IntakeStatus::Taken) });
    let second = Body::Intake { value: intake(&p, Some(&c), Some(&r), Some(NOW), IntakeStatus::Taken) };
    refused(s.try_add(second.clone()), 6, "regimen");
    // Correcting the one that exists is fine, and removing it makes room.
    let edit = s.next_version(&first);
    s.write(edit, Device).unwrap();
    s.mark_error(&first);
    s.add(second);
}

#[test]
fn rule_7_first_is_start_and_nothing_follows_stop() {
    let mut s = Store::default();
    let c = s.course("A");
    refused(s.try_add(plain(&c, Increase, on("2026-03-11"))), 7, "change");
    s.add(plain(&c, Start, on("2026-03-11")));
    refused(s.try_add(plain(&c, Start, on("2026-04-11"))), 7, "change");
    refused(s.try_add(plain(&c, Decrease, on("2026-03-10"))), 7, "effective_from");
    refused(s.try_add(plain(&c, Decrease, on("2025"))), 7, "effective_from");
    s.add(plain(&c, Decrease, on("2026-04-01")));
    refused(s.try_add(plain(&c, Stop, on("2026-03-20"))), 7, "effective_from");
    s.add(plain(&c, Stop, on("2026-05-01")));
    refused(s.try_add(plain(&c, Stop, on("2026-06-01"))), 7, "change");
    refused(s.try_add(plain(&c, Resume, on("2026-06-01"))), 7, "change");
    refused(s.try_add(plain(&c, Increase, on("2026-06-01"))), 7, "change");
    // Same day or no date: it cannot be proved late, but a resume needs a pause to follow.
    refused(s.try_add(plain(&c, Resume, on("2026-05-01"))), 7, "change");
    refused(s.try_add(plain(&c, Resume, unknown())), 7, "change");
    // Recorded late, about the time before the stop.
    s.add(plain(&c, Increase, on("2026-04-15")));
}

#[test]
fn rule_7_allows_vague_dates_that_could_be_in_order() {
    let mut s = Store::default();
    let c = s.course("A");
    s.add(plain(&c, Start, on("2026-03-20")));
    s.add(plain(&c, Increase, on("2026-03"))); // may be the 25th
    s.add(plain(&c, Decrease, on("2026")));
    s.add(plain(&c, Reschedule, unknown()));
    s.add(plain(&c, Stop, on("2026")));
    let order: Vec<_> = course_view(&c, "2027-06-01", &s).unwrap().history.into_iter().map(|r| match r.body {
        Body::Regimen { value } => value.change,
        _ => unreachable!(),
    }).collect();
    assert_eq!((order[0], order[4]), (Start, Stop));
}

#[test]
fn rule_7_start_may_be_recorded_last_or_replaced_after_a_mistake() {
    let mut s = Store::default();
    let c = s.course("A");
    let first = s.add(plain(&c, Start, on("2026-03-11")));
    s.add(plain(&c, Increase, on("2026-04-11")));
    s.mark_error(&first);
    refused(s.try_add(plain(&c, Start, on("2026-05-01"))), 7, "effective_from");
    s.add(plain(&c, Start, on("2026-03-12")));
}

#[test]
fn rule_8_another_ingredient_is_another_course() {
    let mut s = Store::default();
    let c = s.add(Body::Course { value: Course { ingredients: vec![coded("Metformin", "atc", "A10BA02")], reasons: vec![], started_by: None, goal: None } });
    s.add(plain(&c, Start, on("2026-03-11")));
    let switch = |p: Option<Id>, change| Body::Regimen { value: Regimen { product: p, ..regimen(&c, change, on("2026-04-01")) } };
    refused(s.try_add(switch(None, SwitchProduct)), 8, "product");
    let other = s.product("Other", "Gliclazide");
    refused(s.try_add(switch(Some(other.clone()), SwitchProduct)), 8, "product");
    refused(s.try_add(switch(Some(other), Reschedule)), 8, "product");
    let both = s.add(product("Combo", &[term("metformin"), term("Gliclazide")]));
    refused(s.try_add(switch(Some(both), SwitchProduct)), 8, "product");
    let nameless = s.add(product("Mystery", &[]));
    refused(s.try_add(switch(Some(nameless), SwitchProduct)), 8, "product");
    // A shared group of medicines is not a shared ingredient.
    let mut other = Store::default();
    let biguanide = other.add(Body::Course { value: Course { ingredients: vec![coded("Metformin", "atc", "A10BA")], reasons: vec![], started_by: None, goal: None } });
    let group = other.add(product("Group", &[coded("Buformin", "atc", "A10BA")]));
    refused(other.try_add(Body::Regimen { value: Regimen { product: Some(group), ..regimen(&biguanide, Start, on("2026-04-01")) } }), 8, "product");
    let same_name = s.product("Same", " metFORMIN ");
    s.add(switch(Some(same_name), SwitchProduct));
    let same_code = s.add(product("Glucophage", &[coded("Метформин", "atc", "A10BA02")]));
    s.add(switch(Some(same_code), SwitchProduct));
}

#[test]
fn regimen_input() {
    let mut s = Store::default();
    let c = s.course("A");
    let start = |schedule| Body::Regimen { value: Regimen { schedule, ..regimen(&c, Start, on("2026-03-11")) } };
    let bad = [
        ScheduleKind::Daily { times: strings(&["8:00"]), meals: vec![] },
        ScheduleKind::Daily { times: strings(&["24:00"]), meals: vec![] },
        ScheduleKind::Daily { times: strings(&["08:00", "08:00"]), meals: vec![] },
        ScheduleKind::Daily { times: strings(&["08:00"]), meals: vec![Meal::Breakfast] },
        ScheduleKind::Once { time: Some("noon".into()) },
        ScheduleKind::IntervalHours { every: 0 },
        ScheduleKind::IntervalDays { every: 0, times: vec![] },
        ScheduleKind::Weekly { days: vec![], times: vec![] },
        ScheduleKind::Cycle { days_on: 0, days_off: 7, times: vec![] },
        ScheduleKind::Cycle { days_on: 21, days_off: 0, times: vec![] },
        ScheduleKind::Steps { steps: vec![], times: vec![] },
    ];
    for kind in bad {
        refused(s.try_add(start(sched(kind))), 0, "schedule");
    }
    for end in [ScheduleEnd::On { date: "2026-02-30".into() }, ScheduleEnd::On { date: "2026-03-10".into() }, ScheduleEnd::AfterDays { days: 0 }, ScheduleEnd::AfterDoses { doses: 0 }] {
        let kind = ScheduleKind::IntervalHours { every: 8 };
        refused(s.try_add(start(Some(Schedule { kind, end: Some(end) }))), 0, "schedule");
    }
    let r = s.add(start(None));
    refused(s.try_add(dosed(&c, Stop, on("2026-04-11"), "20", None)), 0, "change");
    refused(s.try_add(plain(&c, Decrease, FuzzyDate { end: Some("2026-05-01".into()), ..on("2026-04-01") })), 0, "effective_from");
    let other = s.course("B");
    let mut moved = s.next_version(&r);
    moved.body = plain(&other, Start, on("2026-03-11"));
    refused(s.write(moved, Device), 0, "course");
}

#[test]
fn intake_input() {
    let mut s = Store::default();
    let (c, d, p) = (s.course("A"), s.course("B"), s.product("Box", "A"));
    let r = s.add(dosed(&c, Start, on("2026-03-11"), "20", daily(&["08:00"])));
    let mut try_ = |i: Intake| s.try_add(Body::Intake { value: i });
    refused(try_(intake(&p, None, Some(&r), None, IntakeStatus::Taken)), 0, "course");
    refused(try_(intake(&p, Some(&d), Some(&r), None, IntakeStatus::Taken)), 0, "regimen");
    refused(try_(Intake { amount: Some(qty("20", "mg")), ..intake(&p, None, None, None, IntakeStatus::Skipped) }), 0, "amount");
    try_(intake(&p, Some(&c), Some(&r), Some(NOW), IntakeStatus::Taken)).unwrap();
    refused(try_(intake(&p, Some(&c), Some(&r), Some(NOW), IntakeStatus::Skipped)), 0, "planned_for");
    try_(intake(&p, Some(&c), Some(&r), Some(NOW + 1), IntakeStatus::Taken)).unwrap();
    try_(intake(&p, None, None, None, IntakeStatus::Taken)).unwrap();
}

// --- Trust ---

#[test]
fn rule_10_agents_and_scans_only_propose() {
    let mut s = Store::default();
    let mut r = s.draft(symptom("x"));
    for state in [RecordState::Confirmed, RecordState::Rejected, RecordState::EnteredInError] {
        r.envelope.state = state;
        refused(validate(&r, None, Agent, &s), 10, "state");
    }
    r.envelope.state = RecordState::Proposed;
    assert_eq!(validate(&r, None, Agent, &s), Ok(()));

    let doc = s.add(document());
    r.envelope.source.kind = SourceKind::AiScan;
    r.envelope.documents = vec![doc];
    r.envelope.state = RecordState::Confirmed;
    refused(validate(&r, None, Device, &s), 10, "state");

    let id = s.add(symptom("y"));
    let mut moved = s.next_version(&id);
    moved.envelope.state = RecordState::Proposed;
    moved.envelope.collection = Collection::Sensitive;
    refused(validate(&moved, Some(&s.logs[1][0].0), Agent, &s), 10, "collection");
}

#[test]
fn rule_11_a_scan_keeps_its_document_and_words() {
    let mut s = Store::default();
    let (doc, c) = (s.add(document()), s.course("A"));
    let words = Regimen { instructions: Some(term("1 таб. утром")), ..regimen(&c, Start, on("2026-03-11")) };
    let mut p = s.draft(Body::Regimen { value: words });
    p.envelope.state = RecordState::Proposed;
    p.envelope.source.kind = SourceKind::AiScan;
    refused(validate(&p, None, Device, &s), 11, "documents");
    p.envelope.documents = vec![doc.clone()];
    let id = s.write(p, Device).unwrap();

    let mut accept = s.next_version(&id);
    accept.envelope.state = RecordState::Confirmed;
    let mut r = accept.clone();
    r.envelope.source.kind = SourceKind::Myself;
    refused(s.write(r, Device), 11, "source");
    let mut r = accept.clone();
    r.envelope.documents.clear();
    refused(s.write(r, Device), 11, "documents");
    let mut r = accept.clone();
    r.body = plain(&c, Start, on("2026-03-11"));
    refused(s.write(r, Device), 11, "body");
    s.write(accept, Device).unwrap();

    // Still true for later edits.
    let mut later = s.next_version(&id);
    later.envelope.source.kind = SourceKind::Myself;
    later.envelope.documents.clear();
    refused(s.write(later.clone(), Device), 11, "documents");
    later.envelope.documents = vec![doc];
    s.write(later, Device).unwrap();
}

#[test]
fn rule_12_values_stay_as_written() {
    let mut s = Store::default();
    let id = s.add(Body::Measurement { value: Measurement { kind: term("weight"), value: qty("70.50", "kg"), happened_at: on("2026-03-15"), device: None, context: None } });
    let json = serde_json::to_string(&s.get(&id)).unwrap();
    assert!(json.contains(r#""70.50""#));
}

#[test]
fn rule_13_none_known_cannot_contradict_records() {
    let mut s = Store::default();
    s.add(section(RecordKind::Allergy, Known::NoneKnown, NOW));
    s.add(Body::Allergy { value: allergy("Penicillin") });
    refused(s.try_add(section(RecordKind::Allergy, Known::NoneKnown, NOW)), 13, "known");
}

// --- Links ---

#[test]
fn links_must_exist_and_have_the_right_kind() {
    let mut s = Store::default();
    let sym = s.add(symptom("x"));
    let mut c = Course { ingredients: vec![term("A")], reasons: vec![sym.clone()], started_by: Some(sym.clone()), goal: None };
    refused(s.try_add(Body::Course { value: c.clone() }), 0, "started_by");
    c.started_by = Some("nonsense".into());
    refused(s.try_add(Body::Course { value: c.clone() }), 0, "started_by");
    c.started_by = Some(uuid(900));
    refused(s.try_add(Body::Course { value: c.clone() }), 0, "started_by");
    // A proposal may wait for another one, but still not name the wrong kind.
    let mut r = s.draft(Body::Course { value: c.clone() });
    r.envelope.state = RecordState::Proposed;
    assert_eq!(validate(&r, None, Agent, &s), Ok(()));
    assert_eq!(missing_references(&r, &s), vec![uuid(900)]);
    c.started_by = Some(sym);
    r.body = Body::Course { value: c };
    refused(validate(&r, None, Agent, &s), 0, "started_by");
}

#[test]
fn a_record_cannot_point_to_itself() {
    let mut s = Store::default();
    let mut r = s.draft(document());
    r.envelope.documents = vec![r.envelope.id.clone()];
    refused(validate(&r, None, Device, &s), 0, "documents");
}

#[test]
fn an_old_link_survives_its_target_being_a_mistake() {
    let mut s = Store::default();
    let (sym, c) = (s.add(symptom("x")), s.course("A"));
    let r = s.add(Body::Regimen { value: Regimen { because_of: vec![sym.clone()], ..regimen(&c, Start, on("2026-03-11")) } });
    s.mark_error(&sym);
    let mut edit = s.next_version(&r);
    edit.envelope.note = Some("typo fixed".into());
    s.write(edit, Device).unwrap();
}

// --- Plain input ---

#[test]
fn envelope_input() {
    let mut s = Store::default();
    let good = s.draft(symptom("x"));
    let check = |f: &dyn Fn(&mut Envelope)| {
        let mut r = good.clone();
        f(&mut r.envelope);
        validate(&r, None, Device, &s)
    };
    for bad in ["", "1", "0000000A-0000-4000-8000-000000000000", "00000000-0000-1000-8000-000000000000", "00000000-0000-4000-c000-000000000000", "00000000000040008000000000000000"] {
        refused(check(&|e| e.id = bad.into()), 0, "id");
        refused(check(&|e| e.recorded_by = bad.into()), 0, "recorded_by");
    }
    for bad in [-0.1, 1.1, f64::NAN] {
        refused(check(&|e| e.source.confidence = Some(bad)), 0, "source.confidence");
    }
    refused(check(&|e| e.recorded_at = i64::MAX), 0, "recorded_at");
}

#[test]
fn value_ranges() {
    let mut s = Store::default();
    let sym = s.add(symptom("x"));
    refused(s.try_add(entry(&sym, on("2026-03-15"), Some(11))), 0, "severity");
    refused(s.try_add(entry(&sym, on("2026-13"), Some(1))), 0, "happened_at");
    s.add(entry(&sym, on("2026-03-15"), Some(10)));
    refused(s.try_add(Body::Allergy { value: allergy("  ") }), 0, "substance");
    let backwards = Condition { began: Some(on("2026-03")), ended: Some(on("2025")), ..condition("x", ConditionStatus::Resolved) };
    refused(s.try_add(Body::Condition { value: backwards }), 0, "ended");
    let overlap = Condition { began: Some(on("2026-03")), ended: Some(on("2026")), ..condition("x", ConditionStatus::Resolved) };
    s.add(Body::Condition { value: overlap });
    let lab = |value| Body::LabResult { value: LabResult { test: term("CRP"), value, reference_range: None, flag: None, taken_at: None, reported_at: None, lab: None, method: None, panel: None, visit: None } };
    refused(s.try_add(lab(ResultValue::Number { quantity: qty("0,5", "mg/L") })), 0, "value.value");
    refused(s.try_add(lab(ResultValue::Coded { code: Code { system: "made-up".into(), code: "1".into(), label: String::new() } })), 0, "value.system");
    s.add(lab(ResultValue::Number { quantity: Quantity { comparator: Some(Comparator::Less), ..qty("0.5", "mg/L") } }));
}

#[test]
fn a_number_without_a_unit_is_one() {
    let mut s = Store::default();
    let inr = |unit: &str| Body::Measurement { value: Measurement { kind: term("INR"), value: qty("2.5", unit), happened_at: on("2026-03-15"), device: None, context: None } };
    refused(s.try_add(inr("")), 0, "value.unit");
    s.add(inr("1"));
}

#[test]
fn files_are_named_safely() {
    let mut s = Store::default();
    let good = FileRef { blob_id: uuid(9), sha256: "ab".repeat(32), media_type: "application/pdf".into(), size: 1 };
    let mut try_ = |f: &dyn Fn(&mut FileRef)| {
        let (mut file, Body::Document { value }) = (good.clone(), document()) else { unreachable!() };
        f(&mut file);
        s.try_add(Body::Document { value: Document { files: vec![file], ..value } })
    };
    for bad in ["../account", "", "%2e%2e/account", "?x", "00000009-0000-4000-8000-00000000000A", "00000009-0000-1000-8000-000000000000", "{00000009-0000-4000-8000-000000000000}", "00000009000040008000000000000000"] {
        refused(try_(&|f| f.blob_id = bad.into()), 0, "files.blob_id");
    }
    for bad in [String::new(), "ab".repeat(31), "AB".repeat(32), "zz".repeat(32)] {
        refused(try_(&|f| f.sha256 = bad.clone()), 0, "files.sha256");
    }
    for bad in [0, 64 * 1024 * 1024 + 1, u64::MAX] {
        refused(try_(&|f| f.size = bad), 0, "files.size");
    }
    try_(&|f| f.size = 64 * 1024 * 1024).unwrap();
}

#[test]
fn rule_20_zero_means_absent() {
    let mut s = Store::default();
    let sym = s.add(symptom("cough"));
    let e = SymptomEntry { symptom: sym, happened_at: on("2026-03-15"), severity: Some(0), count: Some(3), triggers: vec![], related: vec![] };
    refused(s.try_add(Body::SymptomEntry { value: e }), 20, "severity");
}

#[test]
fn rules_15_and_16_daily_summaries() {
    let mut s = Store::default();
    let device = DeviceInfo { maker: "M".into(), model: "1".into(), body_position: None };
    let stream = |metric: &str| Body::Stream { value: Stream { metric: metric.into(), device: device.clone(), via: StreamVia::File, priority: 1, keep_raw_for_days: None } };
    let (steps, heart) = (s.add(stream("steps")), s.add(stream("heart_rate")));
    let good = DailySummary { metric: "steps".into(), day: "2026-03-15".into(), time_zone: "Asia/Singapore".into(), minimum: None, maximum: None, average: None, total: Some(qty("9000", "steps")), coverage: Some(80), streams: vec![steps.clone()], method: "sum v1".into() };
    let mut try_ = |f: &dyn Fn(&mut DailySummary)| {
        let mut v = good.clone();
        f(&mut v);
        s.try_add(Body::DailySummary { value: v })
    };
    refused(try_(&|v| v.coverage = Some(101)), 0, "coverage");
    refused(try_(&|v| v.coverage = Some(0)), 16, "coverage");
    refused(try_(&|v| v.time_zone = "Nowhere".into()), 0, "time_zone");
    refused(try_(&|v| v.streams = vec![heart.clone()]), 0, "streams");
    refused(try_(&|v| v.streams = vec![steps.clone(), steps.clone()]), 0, "streams");
    refused(try_(&|v| { v.metric = "heart_rate".into(); v.streams = vec![heart.clone()] }), 0, "total");
    refused(try_(&|v| { v.minimum = Some(qty("10", "x")); v.maximum = Some(qty("9", "x")) }), 0, "average");
    try_(&|_| ()).unwrap();
    refused(try_(&|v| v.total = Some(qty("100", "steps"))), 15, "day");
}

#[test]
fn rule_15_overlaps_are_not_added() {
    let span = |stream: u32, priority, began, ended| StreamSpan { stream: uuid(stream), priority, began, ended };
    let got = resolve_overlaps(&[span(1, 1, 0, 100), span(2, 5, 40, 60), span(3, 5, 200, 300)]);
    assert_eq!(got, vec![span(1, 1, 0, 40), span(2, 5, 40, 60), span(1, 1, 60, 100), span(3, 5, 200, 300)]);
    // The order given does not matter, even with equal priorities.
    let (a, b) = (span(1, 1, 0, 10), span(2, 1, 5, 15));
    assert_eq!(resolve_overlaps(&[a.clone(), b.clone()]), resolve_overlaps(&[b, a]));
}

#[test]
fn messages_never_repeat_the_record() {
    let mut s = Store::default();
    let secret = "SECRETVALUE";
    let mut r = s.draft(Body::Measurement { value: Measurement { kind: term(" "), value: qty(secret, ""), happened_at: on(secret), device: None, context: None } });
    r.envelope.id = secret.into();
    let v = validate(&r, None, Device, &s).unwrap_err();
    assert!(v.len() >= 4 && !format!("{v:?}").contains(secret), "{v:?}");
}

#[test]
fn a_day_is_over_at_its_own_midnight() {
    // 2026-03-01 17:00 UTC is midnight in Bangkok.
    let midnight = 1_772_384_400_000;
    let over = |ends, now| anamnesis_core::rules::day_is_over(&"2026-03-01".into(), "Asia/Bangkok", ends, now);
    assert_eq!((over(None, midnight - 1), over(None, midnight)), (Some(false), Some(true)));
    let six = midnight - 6 * 3_600_000;
    assert_eq!((over(Some("18:00"), six - 1), over(Some("18:00"), six)), (Some(false), Some(true)));
    assert_eq!(over(Some("25:00"), midnight), None);
    assert_eq!(anamnesis_core::rules::day_is_over(&"2026-02-30".into(), "Asia/Bangkok", None, midnight), None);
}

#[test]
fn unknown_coverage_is_not_low() {
    let summary = |coverage| DailySummary { metric: "steps".into(), day: "2026-03-01".into(), time_zone: "UTC".into(), minimum: None, maximum: None, average: None, total: None, coverage, streams: vec![], method: "x v1".into() };
    let low = |c| anamnesis_core::rules::has_low_coverage(&summary(c));
    assert_eq!((low(None), low(Some(49)), low(Some(50))), (false, true, false));
}
