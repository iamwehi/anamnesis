//! Structure of the International Patient Summary. Set `IPS_OUT` to a folder to also write the samples
//! there, for the official validator:
//! `java -jar validator_cli.jar <file> -version 4.0.1 -ig hl7.fhir.uv.ips#2.0.1`
mod common;
use anamnesis_core::{model::*, rules::*};
use common::*;
use serde_json::Value;
use std::collections::HashSet;

fn export(name: &str, s: &Store, patient: IpsPatient) -> (Value, String) {
    let text = export_ips_for(at("2026-03-25T12:00", "UTC"), &patient, s);
    if let Some(dir) = std::env::var_os("IPS_OUT") {
        std::fs::write(std::path::Path::new(&dir).join(format!("{name}.json")), &text).unwrap();
    }
    let v: Value = serde_json::from_str(&text).unwrap();
    // True of every document.
    let entries = v["entry"].as_array().unwrap();
    let urls: HashSet<_> = entries.iter().map(|e| e["fullUrl"].as_str().unwrap()).collect();
    assert_eq!(urls.len(), entries.len(), "each resource appears once");
    assert_eq!(entries[0]["resource"]["resourceType"], "Composition");
    let mut references = vec![];
    find_references(&v, &mut references);
    for r in references {
        assert!(urls.contains(r.as_str()), "{r} is not in the bundle");
    }
    for e in entries {
        assert_eq!(e["fullUrl"], format!("urn:uuid:{}", e["resource"]["id"].as_str().unwrap()));
    }
    for (code, _) in REQUIRED {
        let s = section(&v, code).expect("required section");
        assert!(s["entry"].is_array() != s["emptyReason"].is_object(), "one of entry and emptyReason");
        assert!(s["text"]["div"].as_str().unwrap().contains("xhtml"));
    }
    (v, text)
}
const REQUIRED: [(&str, RecordKind); 3] = [("48765-2", RecordKind::Allergy), ("10160-0", RecordKind::Course), ("11450-4", RecordKind::Condition)];

fn find_references(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::Object(m) => {
            out.extend(m.get("reference").and_then(Value::as_str).map(String::from));
            m.values().for_each(|v| find_references(v, out));
        }
        Value::Array(a) => a.iter().for_each(|v| find_references(v, out)),
        _ => {}
    }
}
fn section<'a>(v: &'a Value, loinc: &str) -> Option<&'a Value> {
    v["entry"][0]["resource"]["section"].as_array().unwrap().iter().find(|s| s["code"]["coding"][0]["code"] == loinc)
}
fn resources<'a>(v: &'a Value, kind: &str) -> Vec<&'a Value> {
    v["entry"].as_array().unwrap().iter().map(|e| &e["resource"]).filter(|r| r["resourceType"] == kind).collect()
}
fn answered(known: Known) -> Store {
    let mut s = Store::default();
    for (_, kind) in REQUIRED {
        s.add(common::section(kind, known, NOW));
    }
    s
}

#[test]
fn empty_sections_say_why() {
    for (name, store, reason) in [("never-asked", Store::default(), "notasked"), ("declined", answered(Known::Declined), "withheld"), ("present", answered(Known::Present), "unavailable")] {
        let (v, text) = export(name, &store, IpsPatient::default());
        for (code, _) in REQUIRED {
            let s = section(&v, code).unwrap();
            assert_eq!(s["emptyReason"]["coding"][0]["code"], reason, "{name}");
            assert_eq!(s["emptyReason"]["coding"][0]["system"], "http://terminology.hl7.org/CodeSystem/list-empty-reason");
        }
        assert!(!text.to_lowercase().contains("no known"), "{name}");
        assert_eq!(v["entry"][0]["resource"]["section"].as_array().unwrap().len(), 3);
        let patient = resources(&v, "Patient")[0];
        assert_eq!(patient["_birthDate"]["extension"][0]["valueCode"], "unknown");
    }
}

#[test]
fn none_known_is_an_explicit_statement() {
    let (v, text) = export("none-known", &answered(Known::NoneKnown), IpsPatient::default());
    let code = |kind: &str, at: &str| resources(&v, kind)[0][at]["coding"][0]["code"].clone();
    assert_eq!(code("AllergyIntolerance", "code"), "716186003");
    assert_eq!(code("MedicationStatement", "medicationCodeableConcept"), "787481004");
    assert_eq!(code("Condition", "code"), "160245001");
    assert!(!text.contains("emptyReason") && !text.contains("absent-unknown-uv-ips"));
}

fn full() -> Store {
    let mut s = Store::default();
    let provider = |name: &str, kind| Body::Provider { value: Provider { name: name.into(), kind, specialty: None, part_of: None, contact: None, languages: vec![] } };
    let (doctor, lab) = (s.add(provider("Dr <Example> & Co", ProviderKind::Clinician)), s.add(provider("City Lab", ProviderKind::Lab)));
    s.add(Body::Allergy { value: Allergy { reaction: Some(term("hives")), severity: Severity::LifeThreatening, first_seen: Some(season("2019-03")), ..allergy("Penicillin <b>") } });
    s.add(Body::Allergy { value: Allergy { kind: ReactionKind::SideEffect, severity: Severity::Mild, status: ActiveStatus::Unknown, first_seen: Some(unknown()), ..allergy("Medicine A") } });
    s.add(Body::Allergy { value: Allergy { certainty: Certainty::Refuted, first_seen: Some(on("2010")), ..allergy("Latex") } });

    s.add(Body::Allergy { value: Allergy { certainty: Certainty::Unknown, ..allergy("Dust") } });

    let visit = s.add(Body::Visit { value: Visit { happened_at: on("2026-03-10"), provider: Some(doctor.clone()), mode: VisitMode::InPerson, ended_at: None, reasons: vec![], summary: None, diagnoses: vec![] } });
    s.add(Body::Condition { value: Condition { began: Some(on("2020-05")), diagnosed_in: Some(visit), body_site: Some(term("knee")), ..condition("Arthritis", ConditionStatus::Active) } });
    s.add(Body::Condition { value: Condition { began: Some(on("2018")), ended: Some(on("2019-01-05")), ..condition("Anaemia", ConditionStatus::Resolved) } });
    s.add(Body::Condition { value: condition("Coeliac disease", ConditionStatus::RuledOut) });
    s.add(Body::Condition { value: condition("Asthma", ConditionStatus::Suspected) });
    s.add(Body::Condition { value: Condition { ended: Some(on("2021")), ..condition("Epilepsy", ConditionStatus::Unknown) } });

    // One course per way of writing a schedule.
    let kinds = [
        ScheduleKind::Daily { times: strings(&["08:00", "20:00"]), meals: vec![] },
        ScheduleKind::Daily { times: vec![], meals: vec![Meal::Lunch] },
        ScheduleKind::IntervalHours { every: 8 },
        ScheduleKind::IntervalDays { every: 2, times: strings(&["09:00"]) },
        ScheduleKind::Weekly { days: vec![Weekday::Monday, Weekday::Thursday], times: strings(&["09:00"]) },
        ScheduleKind::Cycle { days_on: 21, days_off: 7, times: vec![] },
        ScheduleKind::AsNeeded { condition: "pain".into(), minimum_gap_hours: Some(4), daily_maximum: Some(qty("4", "g")) },
    ];
    for (i, kind) in kinds.into_iter().enumerate() {
        let c = s.course(&format!("Medicine {i}"));
        let p = s.product(&format!("Brand {i}"), &format!("Medicine {i}"));
        s.add(Body::Regimen { value: Regimen { product: Some(p), dose: Some(qty("0.50", "mg")), schedule: sched(kind), instructions: Some(term("с едой")), route: Some(term("by mouth")), ..regimen(&c, RegimenChange::Start, on("2026-03-11")) } });
    }
    let combo = s.add(Body::Course { value: Course { ingredients: vec![coded("Amoxicillin", "atc", "J01CA04"), term("Clavulanic acid")], reasons: vec![], started_by: None, goal: None } });
    s.add(plain(&combo, RegimenChange::Start, unknown()));
    s.add(plain(&combo, RegimenChange::Stop, on("2026-03-20")));

    let result = |test: Term, value, taken: Option<FuzzyDate>, lab: Option<Id>| Body::LabResult { value: LabResult { test, value, reference_range: Some("< 5.0".into()), flag: Some(ResultFlag::High), taken_at: taken, reported_at: None, lab, method: Some("PCR".into()), panel: None, visit: None } };
    let number = Quantity { comparator: Some(Comparator::Less), ..qty("0.50", "mg/L") };
    s.add(result(coded("CRP", "loinc", "1988-5"), ResultValue::Number { quantity: number }, Some(FuzzyDate { time_zone: Some("Asia/Singapore".into()), ..on("2026-03-02T21:00") }), Some(lab.clone())));
    s.add(result(coded("INR", "loinc", "6301-6"), ResultValue::Number { quantity: qty("2.5", "1") }, Some(on("2026-03-02")), Some(lab.clone())));
    s.add(result(term("Virus"), ResultValue::Negative, Some(on("2026-03-02T21:00")), Some(lab)));
    s.add(result(term("Blood film"), ResultValue::Text { text: "normal".into() }, None, None));

    let shot = |name: &str, given_at, n| Body::Vaccination { value: Vaccination { vaccine: term(name), targets: vec![term("measles")], dose_number: n, lot: Some("AB1".into()), given_at, given_by: Some(doctor.clone()), country: Some("SG".into()) } };
    s.add(shot("MMR", on("1990"), Some(2)));
    s.add(shot("BCG", season("1989-03"), None));
    s.add(shot("Polio", unknown(), None));
    let operation = |name: &str, happened_at| Body::Procedure { value: Procedure { name: term(name), happened_at, provider: Some(doctor.clone()), body_site: Some(term("knee")), outcome: Some("good".into()), complications: Some("bleeding".into()) } };
    s.add(operation("Arthroscopy", FuzzyDate { end: Some("2021-06".into()), ..on("2021-05") }));
    s.add(operation("Appendectomy", unknown()));
    s
}

#[test]
fn a_full_summary() {
    let patient = IpsPatient { name: Some("Test Person".into()), birth_date: Some("1985-04-25".into()) };
    let (v, text) = export("full", &full(), patient);
    for code in ["30954-2", "11369-6", "47519-4", "11348-0"] {
        assert!(section(&v, code).is_some(), "{code}");
    }
    assert!(text.contains(r#""value":0.50"#), "decimals keep their digits");
    assert!(!text.contains("$decimal"));
    assert!(text.contains("Penicillin &lt;b&gt;"), "recorded text is escaped in the narrative");
    assert_eq!(resources(&v, "Practitioner").len(), 1);
    let statuses: Vec<_> = resources(&v, "MedicationStatement").iter().map(|m| m["status"].as_str().unwrap()).collect();
    assert_eq!(statuses, ["active", "active", "active", "active", "active", "active", "active", "stopped"]);
    let crp = resources(&v, "Observation").into_iter().find(|o| o["code"]["text"] == "CRP").unwrap();
    assert_eq!(crp["effectiveDateTime"], "2026-03-02T21:00:00+08:00");
    assert_eq!(crp["valueQuantity"]["comparator"], "<");
    let virus = resources(&v, "Observation").into_iter().find(|o| o["code"]["text"] == "Virus").unwrap();
    assert_eq!(virus["effectiveDateTime"], "2026-03-02", "no zone, so no made-up offset");
    let inr = resources(&v, "Observation").into_iter().find(|o| o["code"]["text"] == "INR").unwrap();
    assert_eq!((&inr["valueQuantity"]["code"], &inr["valueQuantity"]["unit"]), (&"1".into(), &Value::Null));
    let dust = resources(&v, "AllergyIntolerance").into_iter().find(|a| a["code"]["text"] == "Dust").unwrap();
    assert!(dust["verificationStatus"].is_null() && dust["clinicalStatus"].is_object());
    let refuted: Vec<_> = resources(&v, "AllergyIntolerance").into_iter().filter(|a| a["verificationStatus"]["coding"][0]["code"] == "refuted").collect();
    assert_eq!(refuted.len(), 1);
    // A status that nobody knows gets no code, and FHIR allows no end without one. The text still says both.
    let epilepsy = resources(&v, "Condition").into_iter().find(|c| c["code"]["text"] == "Epilepsy").expect("an unknown status is not left out");
    assert!(["clinicalStatus", "verificationStatus", "abatementDateTime"].iter().all(|k| epilepsy[k].is_null()), "{epilepsy}");
    assert!(v.to_string().contains("Epilepsy: status unknown, ended 2021"));
}

#[test]
fn only_past_problems_is_not_the_same_as_none() {
    let mut s = Store::default();
    s.add(Body::Condition { value: condition("Anaemia", ConditionStatus::Resolved) });
    let (v, _) = export("past-only", &s, IpsPatient::default());
    assert_eq!(section(&v, "11450-4").unwrap()["emptyReason"]["coding"][0]["code"], "unavailable");
    assert!(section(&v, "11348-0").is_some());
}

#[test]
fn an_unreadable_dose_is_left_out() {
    let mut s = Store::default();
    let c = s.course("A");
    s.add(plain(&c, RegimenChange::Start, on("2026-03-11")));
    let (v, _) = export("no-dose", &s, IpsPatient::default());
    let dosage = &resources(&v, "MedicationStatement")[0]["dosage"][0];
    assert!(dosage["doseAndRate"].is_null() && dosage["timing"].is_null());
    assert_eq!(dosage["text"], "dose not recorded, schedule not recorded");
}

#[test]
fn proposals_and_mistakes_are_not_exported() {
    let mut s = Store::default();
    let mut r = s.draft(Body::Allergy { value: allergy("Hearsay") });
    r.envelope.state = RecordState::Proposed;
    s.write(r, AuthorKind::Agent).unwrap();
    let id = s.add(Body::Allergy { value: allergy("Typo") });
    s.mark_error(&id);
    let text = export_ips(NOW, &s);
    assert!(!text.contains("Hearsay") && !text.contains("Typo") && text.contains("notasked"));
    assert_eq!(text, export_ips(NOW, &s), "same input, same document");
}
