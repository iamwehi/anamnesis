//! The readable export says what is known, what contradicts itself, and what was never asked.
mod kit;
use kit::*;
use serde_json::{Value as Json, json};

fn resources(core: &hl_core::Core, p: &hl_core::Id, kind: &str) -> Vec<Json> {
    let all: Json = serde_json::from_str(&core.export_fhir(p).unwrap()).unwrap();
    let list = all["entry"].as_array().unwrap().iter().map(|e| e["resource"].clone());
    list.filter(|r| r["resourceType"] == kind).collect()
}

#[test]
fn fhir() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = create(dir.path());
    // Nothing recorded is not "no allergies".
    let list = &resources(&core, &p, "List")[0];
    assert_eq!(list["emptyReason"]["text"], "Not recorded");
    assert!(resources(&core, &p, "AllergyIntolerance").is_empty());

    add(&mut core, &p, "NoKnownAllergies", json!({}));
    let none = &resources(&core, &p, "AllergyIntolerance")[0];
    assert_eq!(none["code"]["text"], "No known allergies");
    assert_eq!(resources(&core, &p, "List")[0]["entry"].as_array().unwrap().len(), 1);
    add(&mut core, &p, "AllergyRecorded", json!({"substance": "Penicillin", "kind": "allergy", "severity": "severe"}));
    let allergies = resources(&core, &p, "AllergyIntolerance");
    assert_eq!((allergies.len(), &allergies[0]["code"]["text"]), (1, &json!("Penicillin")));
    assert_eq!(allergies[0]["note"][0]["text"], "Severity: severe");

    let m = add(
        &mut core,
        &p,
        "MedicineDefined",
        json!({"name": "Losartan", "code": {"system": "atc", "value": "C09CA01"}}),
    );
    let schedule = json!({"rule": {"kind": "weekdays", "days": [1, 3]}, "times": [{"at": "08:00"}],
        "zone": "Europe/Berlin", "follow": "zone"});
    let plan = json!({"medicine": m, "dose": {"amount": "12.50", "unit": "mg"}, "schedule": schedule,
        "start": "2027-01-01"});
    let r = add(&mut core, &p, "RegimenStarted", plan);
    let text = core.export_fhir(&p).unwrap();
    assert!(text.contains("\"value\": 12.50"), "digits are kept, as a number");
    let plan = &resources(&core, &p, "MedicationStatement")[0];
    assert_eq!(plan["medicationCodeableConcept"]["coding"][0]["code"], "C09CA01");
    assert_eq!(plan["dosage"][0]["timing"]["repeat"]["dayOfWeek"], json!(["mon", "wed"]));
    add(&mut core, &p, "RegimenStopped", json!({"regimen": r, "effective": "2027-01-05"}));
    assert_eq!(resources(&core, &p, "MedicationStatement")[0]["effectivePeriod"]["end"], "2027-01-04");

    let results = json!([{"name": "CRP", "value": "<0.1", "unit": "mg/l", "reference": "0-5"},
        {"name": "Hb", "value": "13.90", "unit": "g/dL"}]);
    add(&mut core, &p, "TestResultRecorded", json!({"name": "Blood", "taken": "2027-01", "results": results}));
    let test = &resources(&core, &p, "Observation")[0];
    assert_eq!(test["component"][0]["valueString"], "<0.1 mg/l");
    assert_eq!(test["component"][1]["valueQuantity"]["unit"], "g/dL");
    add(&mut core, &p, "DiagnosisRecorded", json!({"name": "Hypertension", "status": "suspected"}));
    let c = &resources(&core, &p, "Condition")[0];
    assert_eq!(c["verificationStatus"]["coding"][0]["code"], "provisional");

    add(&mut core, &p, "PrivateRecordAdded", json!({"title": "secret title", "text": "x"}));
    assert!(!core.export_fhir(&p).unwrap().contains("secret title"));
    assert!(!core.export_json(&p, false).unwrap().to_string().contains("secret title"));
    assert!(core.export_json(&p, true).unwrap().to_string().contains("secret title"));

    // Text cannot turn into something else.
    add(
        &mut core,
        &p,
        "MeasurementRecorded",
        json!({"kind": "\u{FDD0}1", "values": [{"name": "\"}", "value": "1", "unit": "\u{FDD0}2"}]}),
    );
    let odd = resources(&core, &p, "Observation").into_iter().find(|o| o["code"]["text"] == "1").unwrap();
    assert_eq!(
        (&odd["component"][0]["code"]["text"], &odd["component"][0]["valueQuantity"]["unit"]),
        (&json!("\"}"), &json!("2"))
    );
}
