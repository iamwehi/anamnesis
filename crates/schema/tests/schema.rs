use hl_schema::{Event, Map, Mode, TYPES, Value, cbor, json, type_def, validate_data};
use proptest::prelude::*;
use serde_json::{Value as Json, json};

fn vectors() -> Json {
    serde_json::from_str(include_str!("../../../tests-data/vectors.json")).unwrap()
}

/// One valid sample of each type, and one change that makes it invalid (`null` removes the field).
fn samples() -> Vec<(&'static str, Json, Json)> {
    let id = "0123456789abcdef0123456789abcdef";
    let hash = id.repeat(2);
    let slot = format!("{id}/2027-01-10T08:00");
    let schedule = json!({"rule": {"kind": "daily"}, "times": [{"at": "08:00", "amount": "2.50"}], "zone": "Europe/Berlin", "follow": "zone"});
    let moment = json!({"instant": "2027-02-01T13:30:00Z", "zone": "Europe/Berlin", "local": "2027-02-01T14:30"});
    let wrong_moment = json!({"instant": "2027-02-01T13:30:00Z", "zone": "Europe/Berlin", "local": "2027-02-01T13:30"});
    let doctor = json!({"name": "Dr. Ada", "specialty": "cardiology"});
    vec![
        (
            "MedicineDefined",
            json!({"name": "A", "supplement": true, "code": {"system": "atc", "value": "C09"}}),
            json!({"name": " "}),
        ),
        (
            "RegimenStarted",
            json!({"medicine": id, "dose": {"amount": "50", "unit": "mg"}, "schedule": schedule, "start": "2027-01-01", "prescriber": doctor}),
            json!({"dose": {"amount": "050", "unit": "mg"}}),
        ),
        (
            "RegimenChanged",
            json!({"regimen": id, "effective": "2027-02-01", "end": "2027-03-01"}),
            json!({"end": null}),
        ),
        ("RegimenStopped", json!({"regimen": id, "effective": "2027-02-01"}), json!({"effective": "2027-02-30"})),
        ("DoseTaken", json!({"medicine": id, "amount": "50", "unit": "mg", "slot": slot}), json!({"amount": "+50"})),
        ("DoseSkipped", json!({"slot": slot}), json!({"slot": "0123/2027-01-10T08:00"})),
        (
            "SupplyUpdated",
            json!({"medicine": id, "left": "12", "pack_expiry": "2028-04"}),
            json!({"pack_expiry": "2028-13"}),
        ),
        (
            "SymptomObserved",
            json!({"name": "Headache", "severity": "6", "scale_max": "10", "onset": moment, "suspected": [id, "stress"]}),
            json!({"severity": "6/10"}),
        ),
        ("SymptomResolved", json!({"symptom": id}), json!({"symptom": null})),
        (
            "MeasurementRecorded",
            json!({"kind": "blood pressure", "values": [{"name": "systolic", "value": "120", "unit": "mmHg"}]}),
            json!({"values": []}),
        ),
        ("DayContextRecorded", json!({"day": "2027-01-10", "sleep_hours": "7.5"}), json!({"day": "2027-1-10"})),
        (
            "AppointmentPlanned",
            json!({"starts": moment, "clinician": doctor, "questions": ["Why?"]}),
            json!({"starts": wrong_moment}),
        ),
        ("AppointmentMoved", json!({"appointment": id, "starts": moment}), json!({"starts": null})),
        ("AppointmentCancelled", json!({"appointment": id}), json!({"appointment": null})),
        ("AppointmentCompleted", json!({"appointment": id}), json!({"appointment": null})),
        ("VisitResultRecorded", json!({"summary": "All fine", "follow_up": "2027-06-01"}), json!({"summary": null})),
        (
            "DiagnosisRecorded",
            json!({"name": "Asthma", "status": "confirmed", "since": "2019"}),
            json!({"status": "maybe"}),
        ),
        ("DiagnosisClosed", json!({"diagnosis": id, "outcome": "ruled_out"}), json!({"outcome": "gone"})),
        ("TestOrdered", json!({"name": "Blood count"}), json!({"due": "soon"})),
        (
            "TestResultRecorded",
            json!({"name": "Blood count", "taken": "2027-01", "results": [{"name": "Hb", "value": "13.9", "unit": "g/dL", "reference": "12.0-16.0"}, {"name": "Culture", "value": "negative"}]}),
            json!({"results": [{"name": "Hb"}]}),
        ),
        ("RecommendationRecorded", json!({"text": "Walk daily"}), json!({"text": null})),
        ("RecommendationClosed", json!({"recommendation": id, "outcome": "done"}), json!({"outcome": "maybe"})),
        ("ProcedureRecorded", json!({"name": "Appendectomy", "when": "2010"}), json!({"when": "10"})),
        ("HospitalStayRecorded", json!({"place": "City hospital", "admitted": "2010-05"}), json!({"place": null})),
        (
            "VaccinationRecorded",
            json!({"vaccine": "Tetanus", "when": "2020-02-02", "dose_number": 2}),
            json!({"when": null}),
        ),
        (
            "AllergyRecorded",
            json!({"substance": "Penicillin", "kind": "allergy", "severity": "severe"}),
            json!({"severity": "deadly"}),
        ),
        ("AllergyEnded", json!({"allergy": id}), json!({"allergy": null})),
        ("NoKnownAllergies", json!({"confirmed_by": "Dr. Ada"}), json!({"confirmed_by": ""})),
        ("ImplantRecorded", json!({"device": "Pacemaker", "when": "2021-03"}), json!({"device": null})),
        ("ImplantRemoved", json!({"implant": id, "when": "2024"}), json!({"when": null})),
        (
            "FamilyHistoryRecorded",
            json!({"relation": "mother", "condition": "Diabetes", "age_at_onset": 50}),
            json!({"relation": null}),
        ),
        ("LifestyleRecorded", json!({"topic": "sleep", "text": "Short"}), json!({"text": null})),
        (
            "PersonDetailsUpdated",
            json!({"display_name": "Mum", "languages": ["de"], "height_cm": "170.5"}),
            json!({"birth_date": "1950-02-31"}),
        ),
        ("ContactRecorded", json!({"name": "Ada", "role": "neighbour"}), json!({"role": null})),
        ("CareWishRecorded", json!({"kind": "organ_donor", "text": "Yes"}), json!({"text": null})),
        ("CycleRecorded", json!({"start": "2027-01-01"}), json!({"start": "2027-01"})),
        ("PregnancyRecorded", json!({"status": "expecting"}), json!({"status": null})),
        ("PrivateRecordAdded", json!({"title": "T", "text": "X"}), json!({"title": null})),
        ("NoteAdded", json!({"text": "Hello"}), json!({"text": null})),
        (
            "AttachmentAdded",
            json!({"name": "a.pdf", "media_type": "application/pdf", "size": 9, "blob": id, "key": hash, "sha256": hash}),
            json!({"sha256": null}),
        ),
        ("EventCorrected", json!({"target": id, "data": {}}), json!({"data": null})),
        ("EventRetracted", json!({"target": id}), json!({"target": null})),
        (
            "ConflictResolved",
            json!({"conflict": [id, "1123456789abcdef0123456789abcdef"], "keep": [id]}),
            json!({"conflict": [id, id]}),
        ),
        ("ChatMessageAdded", json!({"chat": id, "from": "user", "text": "Hello"}), json!({"from": "system"})),
        ("AccessLogged", json!({"accessor": "Claude", "collections": ["care"]}), json!({"collections": []})),
    ]
}

fn read(name: &str, data: &Json) -> hl_schema::Result<Map> {
    let def = type_def(name).unwrap();
    let map = json::data_from_json(def, data, None)?;
    validate_data(def, &map, Mode::Write)?;
    Ok(map)
}

#[test]
fn all_44_types_accept_a_good_and_refuse_a_bad_sample() {
    let samples = samples();
    // The 44 of the specification, and the history of the chat.
    assert_eq!(TYPES.len(), 45);
    assert_eq!(samples.len(), 45);
    for (def, (name, good, change)) in TYPES.iter().zip(samples) {
        assert_eq!(def.name, name);
        if let Err(e) = read(name, &good) {
            panic!("{name}: {e}");
        }
        let mut bad = good.clone();
        for (k, v) in change.as_object().unwrap() {
            if v.is_null() { drop(bad.as_object_mut().unwrap().remove(k)) } else { bad[k] = v.clone() }
        }
        assert!(read(name, &bad).is_err(), "{name} accepted {bad}");
    }
}

fn vector_event() -> (Vec<u8>, Event) {
    let bytes = hex::decode(vectors()["entry"]["event_cbor"].as_str().unwrap()).unwrap();
    let event = Event::decode(&bytes).unwrap();
    (bytes, event)
}

#[test]
fn the_vector_event_is_valid_and_encodes_to_the_same_bytes() {
    let (bytes, event) = vector_event();
    assert_eq!(event.encode(), bytes);
    event.validate_for_writing().unwrap();
    assert_eq!(event.text("amount"), Some("50"));
}

#[test]
fn unknown_types_and_fields_survive_unchanged() {
    let (_, mut event) = vector_event();
    event.kind = "MoonPhaseRecorded".into();
    event.data = Map::from([("phase".into(), cbor::array([cbor::uint(3), Value::Float(1.5), Value::Null]))]);
    event.extra.insert("future".into(), cbor::map([("x", cbor::bytes([1, 2]))]));
    event.at.extra.insert("precision".into(), cbor::text("day"));
    let bytes = event.encode();
    let back = Event::decode(&bytes).unwrap();
    assert_eq!(back, event);
    assert_eq!(back.encode(), bytes);
    assert!(back.validate_for_writing().is_err(), "but this version does not write them");
}

#[test]
fn a_known_field_with_a_wrong_type_is_an_error_when_reading() {
    let (_, event) = vector_event();
    for (field, value) in [("amount", cbor::uint(50)), ("medicine", cbor::text("x")), ("slot", cbor::text("x"))] {
        let mut e = event.clone();
        e.data.insert(field.into(), value);
        assert!(Event::decode(&e.encode()).is_err(), "{field}");
    }
}

#[test]
fn only_deterministic_cbor_is_read() {
    let bad: [&[u8]; 7] = [
        &[0x18, 0x01],                                           // 1 in two bytes
        &[0xa2, 0x61, b'a', 1, 0x61, b'a', 2],                   // duplicate key
        &[0xa2, 0x61, b'b', 1, 0x61, b'a', 2],                   // keys out of order
        &[0x01, 0x00],                                           // trailing byte
        &[0x9f, 0x01, 0xff],                                     // indefinite length
        &[0xfb, 0x3f, 0xf8, 0, 0, 0, 0, 0, 0],                   // 1.5 in eight bytes
        &[0x9b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff], // huge length
    ];
    for b in bad {
        assert!(cbor::decode(b).is_err(), "{b:x?}");
    }
    assert!(cbor::decode(&[0x81; 100_000]).is_err(), "deep nesting");
}

#[test]
fn json_keeps_numbers_as_written_and_refuses_typing_mistakes() {
    let def = type_def("MeasurementRecorded").unwrap();
    let data = json!({"kind": "weight", "values": [{"name": "weight", "value": "70.50", "unit": "kg"}]});
    let map = json::data_from_json(def, &data, None).unwrap();
    assert_eq!(json::map_to_json(&map), data);
    let number = json!({"kind": "weight", "values": [{"name": "weight", "value": 70.5, "unit": "kg"}]});
    assert!(json::data_from_json(def, &number, None).is_err());
    assert!(json::data_from_json(def, &json!({"kind": "w", "valeus": []}), None).is_err());
}

#[test]
fn times_that_clocks_skip_or_repeat() {
    use hl_schema::{Moment, time};
    let at = |s| Moment::from_local(time::local(s).unwrap(), "Europe/Berlin").unwrap();
    assert_eq!(at("2027-03-28T02:30").instant, "2027-03-28T01:30:00Z");
    assert_eq!(at("2027-03-28T02:30").local, "2027-03-28T03:30:00");
    assert_eq!(at("2027-10-31T02:30").instant, "2027-10-31T00:30:00Z");
    for name in ["", "UTC+1", "CET-1CEST", "../etc/passwd", "europe/berlin", "Local"] {
        assert!(time::zone(name).is_none(), "{name}");
    }
}

fn any_value() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        any::<u64>().prop_map(cbor::uint),
        any::<i64>().prop_map(|i| Value::Integer(i.into())),
        ".{0,12}".prop_map(cbor::text),
        proptest::collection::vec(any::<u8>(), 0..40).prop_map(cbor::bytes),
        any::<bool>().prop_map(Value::Bool),
        any::<f64>().prop_filter("NaN", |f| !f.is_nan()).prop_map(Value::Float),
        Just(Value::Null),
    ];
    leaf.prop_recursive(4, 40, 6, |inner| {
        prop_oneof![
            proptest::collection::vec(inner.clone(), 0..6).prop_map(Value::Array),
            proptest::collection::btree_map(".{0,8}", inner, 0..6).prop_map(cbor::map),
        ]
    })
}

proptest! {
    #[test]
    fn events_round_trip(data in proptest::collection::btree_map("[a-z]{1,8}", any_value(), 0..5),
                         extra in proptest::collection::btree_map("x_[a-z]{1,8}", any_value(), 0..4),
                         seen in proptest::collection::btree_map(any::<[u8; 16]>(), any::<u64>(), 0..5),
                         refs in proptest::option::of(proptest::collection::vec(any::<[u8; 16]>(), 0..4)),
                         head in proptest::option::of((any::<u64>(), any::<[u8; 32]>()))) {
        let (_, mut event) = vector_event();
        event.kind = "FutureType".into();
        (event.data, event.extra, event.seen, event.refs, event.vault_head) = (data, extra, seen, refs, head);
        let bytes = event.encode();
        let back = Event::decode(&bytes).unwrap();
        prop_assert_eq!(back.encode(), bytes);
        prop_assert_eq!(back.kind, event.kind);
    }

    #[test]
    fn decoding_never_panics(bytes in proptest::collection::vec(any::<u8>(), 0..200)) {
        let _ = Event::decode(&bytes);
    }

    #[test]
    fn a_flipped_bit_never_panics(at in 0usize..364, bit in 0u8..8) {
        let (mut bytes, _) = vector_event();
        let at = at % bytes.len();
        bytes[at] ^= 1 << bit;
        if let Ok(e) = Event::decode(&bytes) { prop_assert_eq!(e.encode(), bytes); }
    }
}

#[test]
fn odd_schedules_can_be_read_but_not_written() {
    let def = hl_schema::type_def("RegimenStarted").unwrap();
    let rule = |rule: serde_json::Value| {
        let data = serde_json::json!({
            "medicine": "00".repeat(16), "dose": {"amount": "1", "unit": "mg"}, "start": "2027-01-01",
            "schedule": {"rule": rule, "times": [{"at": "08:00"}], "zone": "Europe/Berlin", "follow": "zone"},
        });
        let data = hl_schema::json::data_from_json(def, &data, None).unwrap();
        let check = |mode| hl_schema::validate_data(def, &data, mode).is_ok();
        (check(hl_schema::Mode::Read), check(hl_schema::Mode::Write))
    };
    use serde_json::json;
    assert_eq!(rule(json!({"kind": "weekdays", "days": [1, 1]})), (true, false));
    assert_eq!(rule(json!({"kind": "weekdays", "days": [9]})), (true, false));
    assert_eq!(rule(json!({"kind": "every_n_days", "n": 0, "anchor": "2027-01-01"})), (true, false));
    assert_eq!(rule(json!({"kind": "every_n_days", "n": 40000, "anchor": "2027-01-01"})), (true, false));
    assert_eq!(rule(json!({"kind": "every_n_days", "n": 2, "anchor": "soon"})), (false, false));
    assert_eq!(rule(json!({"kind": "every_n_days", "n": 2, "anchor": "2027-01-01"})), (true, true));
}

#[test]
fn a_measurement_may_have_no_unit() {
    let def = hl_schema::type_def("MeasurementRecorded").unwrap();
    let data = serde_json::json!({"kind": "INR", "values": [{"name": "INR", "value": "2.5", "unit": ""}]});
    let data = hl_schema::json::data_from_json(def, &data, None).unwrap();
    assert!(hl_schema::validate_data(def, &data, hl_schema::Mode::Write).is_ok());
}
