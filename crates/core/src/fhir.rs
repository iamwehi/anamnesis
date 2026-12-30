//! The readable export as FHIR R4: medicines, allergies, conditions, observations, immunizations and appointments.
//! What contradicts itself is exported as it is, with every version, and nothing is chosen.
use crate::{Core, Result};
use hl_log::{Allergies, DoseVersion, Record, Regimen};
use hl_schema::{Id, id_hex, time};
use serde_json::{Map, Value as Json, json};

/// A text that becomes a number in the file. FHIR counts the digits of a decimal, and a JSON number in memory does not
/// keep them. The mark is a code point that no text may contain.
const NUMBER: char = '\u{FDD0}';

fn number(text: &str) -> Json {
    Json::String(format!("{NUMBER}{text}"))
}
fn is_decimal(t: &str) -> bool {
    let t = t.strip_prefix('-').unwrap_or(t);
    let (whole, part) = t.split_once('.').map_or((t, None), |(w, p)| (w, Some(p)));
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    digits(whole) && (whole == "0" || !whole.starts_with('0')) && part.is_none_or(digits)
}
/// Turns marked texts into numbers and removes the mark everywhere else.
fn write(v: &Json, out: &mut String, depth: usize) {
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.push_str(&"  ".repeat(depth));
    };
    match v {
        Json::String(s) => match s.strip_prefix(NUMBER) {
            Some(n) if is_decimal(n) => out.push_str(n),
            _ => out.push_str(&Json::String(s.replace(NUMBER, "")).to_string()),
        },
        Json::Array(list) if !list.is_empty() => {
            out.push('[');
            for (i, v) in list.iter().enumerate() {
                out.push_str(if i > 0 { "," } else { "" });
                line(out, depth + 1);
                write(v, out, depth + 1);
            }
            line(out, depth);
            out.push(']');
        }
        Json::Object(map) if !map.is_empty() => {
            out.push('{');
            for (i, (k, v)) in map.iter().enumerate() {
                out.push_str(if i > 0 { "," } else { "" });
                line(out, depth + 1);
                out.push_str(&Json::String(k.clone()).to_string());
                out.push_str(": ");
                write(v, out, depth + 1);
            }
            line(out, depth);
            out.push('}');
        }
        other => out.push_str(&other.to_string()),
    }
}

/// An object without the fields that are missing.
fn object(fields: impl IntoIterator<Item = (&'static str, Json)>) -> Json {
    let kept = fields.into_iter().filter(|(_, v)| {
        !v.is_null() && v.as_array().is_none_or(|a| !a.is_empty()) && v.as_object().is_none_or(|o| !o.is_empty())
    });
    Json::Object(kept.map(|(k, v)| (k.to_owned(), v)).collect::<Map<_, _>>())
}
/// Text from people. The mark of a number has no place in it.
fn text(v: &Json) -> Json {
    match v.as_str() {
        Some(s) if !s.trim().is_empty() => Json::String(s.replace(NUMBER, "")),
        _ => Json::Null,
    }
}
fn urn(id: &str) -> String {
    let hex = id.replace('-', "");
    match (hex.get(..8), hex.get(8..12), hex.get(12..16), hex.get(16..20), hex.get(20..32)) {
        (Some(a), Some(b), Some(c), Some(d), Some(e)) => format!("urn:uuid:{a}-{b}-{c}-{d}-{e}"),
        _ => format!("urn:hl:{id}"),
    }
}
fn reference(id: &str) -> Json {
    json!({ "reference": urn(id) })
}
fn coded(system: &str, code: &str) -> Json {
    json!({"coding": [{"system": format!("http://terminology.hl7.org/CodeSystem/{system}"), "code": code}]})
}
/// A name, with the code if somebody entered one.
fn concept(name: &Json, code: &Json) -> Json {
    let system = match code["system"].as_str() {
        Some("rxnorm") => "http://www.nlm.nih.gov/research/umls/rxnorm",
        Some("atc") => "http://www.whocc.no/atc",
        Some("loinc") => "http://loinc.org",
        Some("icd10") => "http://hl7.org/fhir/sid/icd-10",
        Some("icd11") => "http://id.who.int/icd/release/11/mms",
        Some("snomed") => "http://snomed.info/sct",
        _ => "",
    };
    let coding = if system.is_empty() { Json::Null } else { json!([{"system": system, "code": text(&code["value"])}]) };
    object([("coding", coding), ("text", text(name))])
}
fn notes(list: impl IntoIterator<Item = Option<String>>) -> Json {
    list.into_iter()
        .flatten()
        .filter(|t| !t.trim().is_empty())
        .map(|t| json!({"text": text(&Json::String(t))}))
        .collect()
}
fn note(prefix: &str, v: &Json) -> Option<String> {
    v.as_str().filter(|s| !s.trim().is_empty()).map(|s| format!("{prefix}{s}"))
}
fn quantity(value: &str, unit: &Json) -> Json {
    object([("value", number(value)), ("unit", text(unit))])
}
/// `Several versions`: corrections contradict each other, and nobody has decided.
fn undecided(r: &Record) -> Option<String> {
    let all = || r.versions.iter().map(Json::to_string).collect::<Vec<_>>().join(" | ");
    (r.versions.len() > 1).then(|| format!("Contradicting corrections that nobody has decided: {}", all()))
}

struct Export<'a> {
    patient: Json,
    entries: Vec<Json>,
    state: &'a hl_log::State,
}

impl Export<'_> {
    fn add(&mut self, id: &str, resource: Json) {
        self.entries.push(json!({"fullUrl": urn(id), "resource": resource}));
    }

    fn medicines(&mut self, today: jiff::civil::Date) {
        for r in self.state.regimens() {
            let medicine = r.medicine.as_deref().and_then(hl_schema::parse_id).and_then(|m| self.state.record(&m));
            let data = medicine.map(|m| m.data).unwrap_or_default();
            let name = r.medicine_name.clone().unwrap_or_else(|| "unknown medicine".into());
            let concept = concept(&json!(name), &data["code"]);
            let conflict = r.conflict.is_some();
            let status = match () {
                () if conflict => "unknown",
                () if r.is_current(today) => "active",
                () => "completed",
            };
            let about = conflict.then(|| {
                "Contradicting changes of this plan that nobody has decided. Every version is listed; none is \"the\" plan."
                    .to_owned()
            });
            let end = if conflict { None } else { last_day(&r) };
            // Each one with its time. Otherwise all of them would count at once.
            let ends = |i: usize| {
                let v = &r.versions[i];
                let next = r.versions.get(i + 1).filter(|_| !conflict).and_then(|n| time::date(&n.from));
                let before = next.and_then(|d| d.yesterday().ok()).map(|d| d.to_string());
                [v.until.clone(), before].into_iter().flatten().min()
            };
            let list = r.versions.iter().enumerate().filter(|(_, v)| !v.stopped);
            let list = list.filter(|(i, v)| ends(*i).is_none_or(|e| e >= v.from));
            let dosage: Vec<Json> = list.map(|(i, v)| dosage(v, ends(i), (!conflict).then_some(i + 1))).collect();
            let strength = note("Strength: ", &data["strength"]);
            self.add(
                &r.id,
                object([
                    ("resourceType", "MedicationStatement".into()),
                    ("status", status.into()),
                    ("medicationCodeableConcept", concept),
                    ("subject", self.patient.clone()),
                    ("effectivePeriod", object([("start", json!(r.start)), ("end", json!(end))])),
                    ("dosage", json!(dosage)),
                    ("note", notes([about, strength])),
                ]),
            );
        }
        // One that somebody put aside was not taken: whoever adds up the doses must not find it.
        for d in self.state.list("DoseTaken").into_iter().filter(|d| !d.set_aside) {
            let medicine = d.data["medicine"].as_str().and_then(hl_schema::parse_id);
            let medicine = medicine.and_then(|m| self.state.record(&m)).map(|m| m.data).unwrap_or_default();
            let name = if medicine["name"].is_string() { medicine["name"].clone() } else { "unknown medicine".into() };
            let dose = quantity(d.data["amount"].as_str().unwrap_or_default(), &d.data["unit"]);
            self.add(
                &d.id,
                object([
                    ("resourceType", "MedicationAdministration".into()),
                    ("status", "completed".into()),
                    ("medicationCodeableConcept", concept(&name, &medicine["code"])),
                    ("subject", self.patient.clone()),
                    ("effectiveDateTime", d.at["instant"].clone()),
                    ("dosage", json!({ "dose": dose })),
                    ("note", notes([note("", &d.data["note"]), undecided(&d)])),
                ]),
            );
        }
    }

    /// Always a list, and it is never just empty: a reader must see whether nothing is known or nothing was asked.
    fn allergies(&mut self) {
        let mut list = vec![
            ("resourceType", "List".into()),
            ("status", "current".into()),
            ("mode", "snapshot".into()),
            ("title", "Allergies and intolerances".into()),
            ("code", json!({"coding": [{"system": "http://loinc.org", "code": "48765-2"}]})),
            ("subject", self.patient.clone()),
        ];
        let records = match self.state.allergies() {
            Allergies::NotRecorded => {
                list.push(("emptyReason", concept_of("list-empty-reason", "notasked", "Not recorded")));
                vec![]
            }
            Allergies::NoneKnown { event } => {
                let code = json!({"coding": [{"system": "http://snomed.info/sct", "code": "716186003"}],
                    "text": "No known allergies"});
                self.add(
                    &event.id,
                    object([
                        ("resourceType", "AllergyIntolerance".into()),
                        ("clinicalStatus", coded("allergyintolerance-clinical", "active")),
                        ("code", code),
                        ("patient", self.patient.clone()),
                        ("recordedDate", json!(event.recorded)),
                        ("note", notes([note("Confirmed by: ", &event.data["confirmed_by"])])),
                    ]),
                );
                vec![*event]
            }
            Allergies::Active { allergies } => {
                for a in &allergies {
                    let d = &a.data;
                    let kind = d["kind"].as_str().filter(|k| ["allergy", "intolerance"].contains(k));
                    let severity = d["severity"].as_str().filter(|s| ["mild", "moderate", "severe"].contains(s));
                    let reaction = d["reaction"].as_str().map(|r| {
                        json!([object([
                            ("manifestation", json!([{ "text": text(&json!(r)) }])),
                            ("severity", json!(severity)),
                        ])])
                    });
                    let alone = if reaction.is_none() { note("Severity: ", &d["severity"]) } else { None };
                    self.add(
                        &a.id,
                        object([
                            ("resourceType", "AllergyIntolerance".into()),
                            ("clinicalStatus", coded("allergyintolerance-clinical", "active")),
                            ("type", json!(kind)),
                            ("code", concept(&d["substance"], &d["code"])),
                            ("patient", self.patient.clone()),
                            ("recordedDate", json!(a.recorded)),
                            ("reaction", reaction.unwrap_or_default()),
                            ("note", notes([alone, note("Confirmed by: ", &d["confirmed_by"]), undecided(a)])),
                        ]),
                    );
                }
                allergies
            }
        };
        list.push(("entry", records.iter().map(|r| json!({ "item": reference(&r.id) })).collect()));
        let id = id_hex(&hl_crypto::sha256(b"allergies")[..16].try_into().unwrap_or_default());
        self.add(&id, object(list));
    }

    fn conditions(&mut self) {
        let active: Vec<String> = self.state.active_diagnoses().into_iter().map(|d| d.id).collect();
        for r in self.state.list("DiagnosisRecorded") {
            let d = &r.data;
            let closed: Vec<Json> =
                self.state.list("DiagnosisClosed").iter().flat_map(crate::text::versions).cloned().collect();
            let closed: Vec<Json> = closed.into_iter().filter(|c| c["diagnosis"] == r.id.as_str()).collect();
            let is_active = active.contains(&r.id);
            let all =
                |outcome: &str| !is_active && !closed.is_empty() && closed.iter().all(|c| c["outcome"] == outcome);
            let clinical = match () {
                () if is_active => "active",
                () if all("resolved") => "resolved",
                () => "inactive",
            };
            let verification = match () {
                () if all("ruled_out") => "refuted",
                () if d["status"] == "confirmed" => "confirmed",
                () => "provisional",
            };
            let ended = closed.iter().map(|c| {
                let outcome = c["outcome"].as_str().unwrap_or("other").replace('_', " ");
                Some(format!("Closed: {outcome}{}", note(", ", &c["note"]).unwrap_or_default()))
            });
            let by = note("Diagnosed by: ", &d["clinician"]["name"]);
            self.add(
                &r.id,
                object([
                    ("resourceType", "Condition".into()),
                    ("clinicalStatus", coded("condition-clinical", clinical)),
                    ("verificationStatus", coded("condition-ver-status", verification)),
                    ("code", concept(&d["name"], &d["code"])),
                    ("subject", self.patient.clone()),
                    ("onsetDateTime", d["since"].clone()),
                    ("recordedDate", json!(r.recorded)),
                    ("note", notes([by, undecided(&r)].into_iter().chain(ended))),
                ]),
            );
        }
    }

    fn observation(&mut self, r: &Record, code: Json, when: Json, values: Json, more: Vec<Option<String>>) {
        let mut fields = vec![
            ("resourceType", "Observation".into()),
            ("status", if r.corrected { "corrected" } else { "final" }.into()),
            ("code", code),
            ("subject", self.patient.clone()),
            ("effectiveDateTime", when),
            ("note", notes(more.into_iter().chain([undecided(r)]))),
        ];
        fields.push(("component", values));
        self.add(&r.id, object(fields));
    }

    fn observations(&mut self) {
        let component = |v: &Json| {
            let value = v["value"].as_str().unwrap_or_default();
            // As the laboratory wrote it, such as "<0.1" or "negative".
            let is_number = is_decimal(value);
            object([
                ("code", concept(&v["name"], &v["code"])),
                ("valueQuantity", if is_number { quantity(value, &v["unit"]) } else { Json::Null }),
                ("valueString", if is_number { Json::Null } else { with_unit(value, &v["unit"]) }),
                (
                    "referenceRange",
                    v["reference"].as_str().map(|r| json!([{ "text": text(&json!(r)) }])).unwrap_or_default(),
                ),
            ])
        };
        let components = |list: &Json| list.as_array().into_iter().flatten().map(component).collect::<Vec<_>>();
        for r in self.state.list("MeasurementRecorded") {
            let code = concept(&r.data["kind"], &r.data["code"]);
            let more = vec![note("", &r.data["note"])];
            self.observation(&r, code, r.at["instant"].clone(), json!(components(&r.data["values"])), more);
        }
        for r in self.state.list("TestResultRecorded") {
            let more = vec![note("Laboratory: ", &r.data["laboratory"])];
            let code = concept(&r.data["name"], &Json::Null);
            self.observation(&r, code, r.data["taken"].clone(), json!(components(&r.data["results"])), more);
        }
        for r in self.state.list("SymptomObserved") {
            let d = &r.data;
            let severity = d["severity"].as_str().map(|s| {
                let of = d["scale_max"].as_str().map(|m| format!(" of {m}")).unwrap_or_default();
                format!("Severity: {s}{of}")
            });
            let more = vec![severity, note("Where: ", &d["body_site"]), note("", &d["note"])];
            let when = if d["onset"].is_object() { &d["onset"]["instant"] } else { &r.at["instant"] };
            self.observation(&r, concept(&d["name"], &Json::Null), when.clone(), Json::Null, more);
        }
    }

    fn immunizations(&mut self) {
        for r in self.state.list("VaccinationRecorded") {
            let d = &r.data;
            // Smart JSON of a uint is a number.
            let dose = d["dose_number"].as_u64().map(|n| json!([{ "doseNumberPositiveInt": n }]));
            self.add(
                &r.id,
                object([
                    ("resourceType", "Immunization".into()),
                    ("status", "completed".into()),
                    ("vaccineCode", concept(&d["vaccine"], &d["code"])),
                    ("patient", self.patient.clone()),
                    ("occurrenceDateTime", d["when"].clone()),
                    ("lotNumber", text(&d["batch"])),
                    ("protocolApplied", dose.unwrap_or_default()),
                    ("note", notes([note("Next due: ", &d["next_due"]), undecided(&r)])),
                ]),
            );
        }
    }

    fn appointments(&mut self) {
        for a in self.state.appointments() {
            let (r, starts) = (&a["appointment"], a["starts"].as_array().cloned().unwrap_or_default());
            let d = &r["data"];
            let status = match a["status"].as_str() {
                Some("completed") => "fulfilled",
                Some("cancelled") => "cancelled",
                // Contradicting entries, and nothing is chosen.
                Some("completed_and_cancelled") => "proposed",
                _ if starts.len() > 1 => "proposed",
                _ => "booked",
            };
            let instants: Vec<&str> = starts.iter().filter_map(|s| s["instant"].as_str()).collect();
            let several = (instants.len() > 1).then(|| format!("Contradicting times: {}", instants.join(", ")));
            let both = (a["status"] == "completed_and_cancelled")
                .then(|| "Recorded both as completed and as cancelled.".to_owned());
            let start = if let [one] = instants[..] { json!(one) } else { Json::Null };
            // FHIR wants an end with every start; it is not known, so both are the same moment.
            let mut people = vec![json!({"actor": self.patient.clone(), "status": "accepted"})];
            if let Some(c) = d["clinician"]["name"].as_str() {
                people.push(json!({"actor": {"display": text(&json!(c))}, "status": "accepted"}));
            }
            let id = r["id"].as_str().unwrap_or_default().to_owned();
            let comment: Vec<String> = [several, both].into_iter().flatten().collect();
            self.add(
                &id,
                object([
                    ("resourceType", "Appointment".into()),
                    ("status", status.into()),
                    ("description", text(&d["purpose"])),
                    ("start", start.clone()),
                    ("end", start),
                    ("comment", if comment.is_empty() { Json::Null } else { comment.join(" ").into() }),
                    ("participant", json!(people)),
                ]),
            );
        }
    }
}

fn concept_of(system: &str, code: &str, text: &str) -> Json {
    let mut c = coded(system, code);
    c["text"] = text.into();
    c
}
fn with_unit(value: &str, unit: &Json) -> Json {
    match unit.as_str().filter(|u| !u.is_empty()) {
        Some(u) => text(&json!(format!("{value} {u}"))),
        None => text(&json!(value)),
    }
}
/// The day on which a plan ends, if it does.
fn last_day(r: &Regimen) -> Option<String> {
    let last = r.versions.last()?;
    if last.stopped {
        // The first day without the medicine.
        let day = time::date(&last.from)?.yesterday().ok()?;
        return Some(day.to_string());
    }
    last.until.clone()
}
fn dosage(v: &DoseVersion, until: Option<String>, sequence: Option<usize>) -> Json {
    let s = &v.schedule.0;
    let times: Vec<String> =
        s["times"].as_array().into_iter().flatten().filter_map(|t| Some(format!("{}:00", t["at"].as_str()?))).collect();
    const DAYS: [&str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];
    let rule = &s["rule"];
    let mut repeat = match rule["kind"].as_str() {
        Some("daily") => json!({"frequency": times.len().max(1), "period": 1, "periodUnit": "d", "timeOfDay": times}),
        Some("weekdays") => {
            let days = rule["days"].as_array().into_iter().flatten().filter_map(Json::as_u64);
            let days: Vec<&str> =
                days.filter_map(|d| DAYS.get(usize::try_from(d).ok()?.checked_sub(1)?).copied()).collect();
            json!({"dayOfWeek": days, "timeOfDay": times})
        }
        Some("every_n_days") => {
            json!({"frequency": times.len().max(1), "period": rule["n"], "periodUnit": "d", "timeOfDay": times})
        }
        _ => json!({}),
    };
    repeat["boundsPeriod"] = object([("start", json!(v.from)), ("end", json!(until))]);
    let max = rule["max_per_day"].as_str().map(|m| format!("; at most {m} a day, as entered")).unwrap_or_default();
    let words = format!(
        "{} {}, {}{max}, from {}",
        v.dose.amount,
        v.dose.unit,
        crate::text::schedule(&v.schedule, s["zone"].as_str().unwrap_or("UTC")),
        v.from
    );
    // A single time can have its own amount, which only the words can say.
    let same = s["times"].as_array().into_iter().flatten().all(|t| t["amount"].is_null());
    let dose =
        if same { json!([{ "doseQuantity": quantity(&v.dose.amount, &json!(v.dose.unit)) }]) } else { Json::Null };
    object([
        ("sequence", json!(sequence)),
        ("text", text(&json!(words))),
        ("timing", json!({ "repeat": repeat })),
        ("asNeededBoolean", if v.schedule.is_as_needed() { true.into() } else { Json::Null }),
        ("doseAndRate", dose),
    ])
}

impl Core {
    /// Everything FHIR has a place for, as one Bundle. Private entries, notes and files are not in it.
    pub fn export_fhir(&self, person: &Id) -> Result<String> {
        let state = &self.m.person(person)?.state;
        let id = id_hex(person);
        let mut e = Export { patient: reference(&id), entries: vec![], state };
        let details = state.details();
        // Only what is not disputed.
        let one = |field: &str| {
            let d = details.iter().find(|d| d.field == field).filter(|d| d.values.len() == 1);
            d.map(|d| text(&d.values[0])).unwrap_or_default()
        };
        let sex = match one("sex").as_str().map(str::to_lowercase).as_deref() {
            Some(s @ ("male" | "female" | "other")) => json!(s),
            _ => Json::Null,
        };
        let name = text(&json!(self.m.person(person)?.name()));
        let patient = object([
            ("resourceType", "Patient".into()),
            ("name", json!([{ "text": name }])),
            ("gender", sex),
            ("birthDate", one("birth_date")),
        ]);
        e.add(&id, patient);
        e.medicines(self.today());
        e.allergies();
        e.conditions();
        e.observations();
        e.immunizations();
        e.appointments();
        let bundle = json!({"resourceType": "Bundle", "type": "collection", "timestamp": time::utc_text(self.now()),
            "entry": e.entries});
        let mut out = String::new();
        write(&bundle, &mut out, 0);
        out.push('\n');
        Ok(out)
    }

    /// Every event with all its fields, as it was written.
    pub fn export_json(&self, person: &Id, private: bool) -> Result<Json> {
        let events = self.exported(person, private)?;
        Ok(json!({"format": "hl-export-v1", "person": {"id": id_hex(person), "name": self.m.person(person)?.name()},
            "exported": time::utc_text(self.now()), "events": events}))
    }
}
