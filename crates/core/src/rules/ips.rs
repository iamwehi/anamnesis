//! Export as an International Patient Summary: a FHIR R4 document bundle following IPS 2.0.1.
//!
//! How gaps are written (see "Empty Sections and Missing Data" in the guide):
//!
//! | Here | In the allergies, medications and problems sections |
//! | --- | --- |
//! | none known | an entry with the SNOMED CT "no known ..." concept from the profile's value set |
//! | never asked | `emptyReason` `notasked` |
//! | declined | `emptyReason` `withheld` |
//! | records exist, but none belong in the section | `emptyReason` `unavailable`, explained in the text |
//!
//! The older `absent-unknown-uv-ips` code system was removed from the guide in version 2 and is not used.
use super::{CourseStatus, RecordView, course_view, dates, doses::join, history::{facts, section_answer}, text};
use crate::model::*;
use serde_json::{Map, Value, json};
use std::fmt::Write;

const PROFILE: &str = "http://hl7.org/fhir/uv/ips/StructureDefinition/";
const ABSENT: &str = "http://hl7.org/fhir/StructureDefinition/data-absent-reason";
const SNOMED: &str = "http://snomed.info/sct";
const TERMINOLOGY: &str = "http://terminology.hl7.org/CodeSystem/";
/// Object key that marks an exact decimal for `write_json`. Never taken from record text.
const DECIMAL: &str = "$decimal";

/// Who the summary is about. The record schema holds no name or birth date.
#[derive(Debug, Clone, Default, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct IpsPatient { pub name: Option<String>, pub birth_date: Option<LocalDate> }

/// FHIR R4 International Patient Summary document bundle, as JSON.
/// The name and birth date are marked as unknown; use `export_ips_for` to give them.
pub fn export_ips(now: Timestamp, view: &dyn RecordView) -> String {
    export_ips_for(now, &IpsPatient::default(), view)
}

/// As `export_ips`, with the person's name and birth date. "Today" is the UTC day of `now`.
pub fn export_ips_for(now: Timestamp, patient: &IpsPatient, view: &dyn RecordView) -> String {
    let now = dates::from_ms(now).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    let mut e = Export { view, seed: seed(now.as_millisecond(), view), entries: vec![], patient: String::new() };
    e.patient = urn(&e.id("patient"));
    e.patient(patient);
    let sections = [e.allergies(), e.medications(&now.strftime("%Y-%m-%d").to_string()), e.problems()];
    let more = [e.results(), e.immunizations(), e.procedures(), e.past_problems()];
    let sections: Vec<Value> = sections.into_iter().chain(more.into_iter().flatten()).collect();

    let stamp = now.strftime("%Y-%m-%dT%H:%M:%S%.3fZ").to_string();
    let id = e.id("composition");
    let composition = json!({
        "resourceType": "Composition", "id": id, "meta": { "profile": [format!("{PROFILE}Composition-uv-ips")] },
        "language": "en",
        "text": narrative("<p>International Patient Summary, compiled from the person's own records.</p>"),
        "status": "final",
        "type": { "coding": [{ "system": "http://loinc.org", "code": "60591-5" }] },
        "subject": { "reference": e.patient }, "date": stamp,
        "author": [{ "reference": e.patient }],
        "title": "International Patient Summary",
        "section": sections,
    });
    let mut entries = vec![json!({ "fullUrl": urn(&id), "resource": composition })];
    entries.append(&mut e.entries);
    let bundle = json!({
        "resourceType": "Bundle", "id": e.id("bundle"), "meta": { "profile": [format!("{PROFILE}Bundle-uv-ips")] },
        "language": "en",
        "identifier": { "system": "urn:ietf:rfc:3986", "value": urn(&e.id("bundle")) },
        "type": "document", "timestamp": stamp, "entry": entries,
    });
    let mut out = String::new();
    write_json(&bundle, &mut out);
    out
}

/// Writes JSON, with decimals exactly as recorded: FHIR treats "0.50" and "0.5" as different.
fn write_json(v: &Value, out: &mut String) {
    match v {
        Value::Object(m) => {
            if let Some(Value::String(d)) = m.get(DECIMAL) {
                out.push_str(d);
                return;
            }
            out.push('{');
            for (i, (k, v)) in m.iter().enumerate() {
                let _ = write!(out, "{}{}:", if i > 0 { "," } else { "" }, Value::from(k.as_str()));
                write_json(v, out);
            }
            out.push('}');
        }
        Value::Array(a) => {
            out.push('[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_json(v, out);
            }
            out.push(']');
        }
        other => {
            let _ = write!(out, "{other}");
        }
    }
}

/// Identifies this export, so the same records at the same moment give the same document.
fn seed(now: i64, view: &dyn RecordView) -> String {
    use RecordKind::*;
    let mut ids: Vec<String> = [Allergy, Course, Regimen, Condition, LabResult, Vaccination, Procedure]
        .into_iter()
        .flat_map(|k| facts(view, k))
        .map(|r| r.envelope.version_id)
        .collect();
    ids.sort();
    format!("{now}/{}", ids.join("/"))
}

/// A version 8 (made by our own method) UUID. It needs to be distinct, not secret.
fn derived_uuid(text: &str) -> String {
    let hash = |start: u64| text.bytes().fold(start, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)).rotate_left(29).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    let (a, b) = (hash(0xcbf2_9ce4_8422_2325), hash(0x6c62_272e_07bb_0142));
    format!("{:08x}-{:04x}-8{:03x}-{:04x}-{:012x}", a >> 32, (a >> 16) & 0xffff, a & 0xfff, 0x8000 | (b >> 48 & 0x3fff), b & 0xffff_ffff_ffff)
}

fn urn(id: &str) -> String {
    format!("urn:uuid:{id}")
}
fn absent() -> Value {
    json!({ "extension": [{ "url": ABSENT, "valueCode": "unknown" }] })
}
fn escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            // Not allowed in XHTML.
            c if c.is_control() && !matches!(c, '\n' | '\t') => out.push(' '),
            c => out.push(c),
        }
    }
    out
}
/// `html` must already be escaped.
fn narrative(html: &str) -> Value {
    json!({ "status": "generated", "div": format!("<div xmlns=\"http://www.w3.org/1999/xhtml\" xml:lang=\"en\" lang=\"en\">{html}</div>") })
}
fn coded(system: &str, code: &str) -> Value {
    json!({ "coding": [{ "system": system, "code": code }] })
}
fn system_uri(system: &str) -> &str {
    match system {
        "atc" => "http://www.whocc.no/atc",
        "rxnorm" => "http://www.nlm.nih.gov/research/umls/rxnorm",
        "loinc" => "http://loinc.org",
        "snomed" => SNOMED,
        "icd10" => "http://hl7.org/fhir/sid/icd-10",
        uri => uri,
    }
}
/// The original words, plus any codes. Labels are left out: the text already says what the paper said,
/// and receivers look the code up themselves.
fn concept(t: &Term) -> Value {
    let mut c = json!({ "text": t.text });
    if !t.codes.is_empty() {
        c["coding"] = t.codes.iter().map(|c| json!({ "system": system_uri(&c.system), "code": c.code })).collect();
    }
    c
}
fn quantity(q: &Quantity) -> Value {
    let mut v = json!({ "value": { DECIMAL: q.value } });
    if q.unit.trim() != "1" {
        v["unit"] = q.unit.clone().into();
    }
    if let Some(c) = q.comparator {
        v["comparator"] = match c {
            Comparator::Less => "<",
            Comparator::LessOrEqual => "<=",
            Comparator::Greater => ">",
            Comparator::GreaterOrEqual => ">=",
        }.into();
    }
    // Only units that are certainly the same text in UCUM. Others keep their words alone.
    const UCUM: [&str; 25] = ["1", "mg", "g", "kg", "ug", "ng", "mL", "L", "dL", "mmol/L", "umol/L", "nmol/L", "pmol/L", "mol/L", "mg/dL", "g/dL", "g/L", "mg/L", "ug/L", "ng/mL", "pg/mL", "%", "U/L", "kPa", "cm"];
    if UCUM.contains(&q.unit.as_str()) {
        v["system"] = "http://unitsofmeasure.org".into();
        v["code"] = q.unit.clone().into();
    }
    v
}

/// A FHIR dateTime no more precise than what was recorded. A time without a zone keeps only its day,
/// because FHIR requires an offset. None for a season, which FHIR cannot express as one date.
fn fhir_date(s: &str, f: &FuzzyDate) -> Option<String> {
    match f.precision {
        Precision::Unknown | Precision::Season => None,
        Precision::Minute => {
            let (day, _) = s.split_once('T')?;
            let exact = f.time_zone.as_deref().and_then(dates::zone).and_then(|tz| {
                let one = FuzzyDate { start: Some(s.into()), end: None, precision: Precision::Minute, time_zone: None };
                let at = dates::to_instant(dates::start(&one)?.lo, &tz)?;
                Some(at.to_zoned_datetime(tz).strftime("%Y-%m-%dT%H:%M:%S%:z").to_string())
            });
            Some(exact.unwrap_or_else(|| day.into()))
        }
        _ => Some(s.into()),
    }
}
fn one_date(f: &FuzzyDate) -> Option<String> {
    fhir_date(f.start.as_deref()?, f)
}
/// First and last month of a season.
fn season(f: &FuzzyDate) -> Option<(String, String)> {
    let range = (f.precision == Precision::Season).then(|| dates::start(f))??;
    let last = dates::end(f).unwrap_or(range);
    let month = |d: jiff::civil::DateTime| d.strftime("%Y-%m").to_string();
    Some((month(range.lo), month(last.hi)))
}

/// Sets `<name>DateTime`, or `<name>Period` for seasons and ranges.
fn set_when(r: &mut Value, name: &str, f: Option<&FuzzyDate>, required: bool) {
    let ends = f.and_then(|f| Some((one_date(f)?, fhir_date(f.end.as_deref()?, f)?)));
    if let Some((start, end)) = f.and_then(season).or(ends) {
        r[format!("{name}Period")] = json!({ "start": start, "end": end });
    } else if let Some(d) = f.and_then(one_date) {
        r[format!("{name}DateTime")] = d.into();
    } else if required {
        r[format!("_{name}DateTime")] = absent();
    }
}

struct Entry {
    /// Escaped line for the section's text.
    line: String,
    reference: String,
}

struct Export<'a> {
    view: &'a dyn RecordView,
    seed: String,
    entries: Vec<Value>,
    patient: String,
}

impl Export<'_> {
    fn id(&self, what: &str) -> String {
        derived_uuid(&format!("{what}/{}", self.seed))
    }
    fn me(&self) -> Value {
        json!({ "reference": self.patient })
    }

    fn push(&mut self, id: &str, profile: &str, mut resource: Value, line: &str) -> Entry {
        resource["id"] = id.into();
        resource["meta"] = json!({ "profile": [format!("{PROFILE}{profile}")] });
        resource["text"] = narrative(&format!("<p>{line}</p>"));
        self.entries.push(json!({ "fullUrl": urn(id), "resource": resource }));
        Entry { line: line.into(), reference: urn(id) }
    }

    fn patient(&mut self, p: &IpsPatient) {
        let name = p.name.as_deref().map(str::trim).filter(|n| !n.is_empty());
        let birth = p.birth_date.as_deref().filter(|d| dates::date(d).is_some());
        let mut r = json!({ "resourceType": "Patient" });
        r["name"] = match name {
            Some(n) => json!([{ "text": n }]),
            None => json!([{ "_text": absent() }]),
        };
        match birth {
            Some(d) => r["birthDate"] = d.into(),
            None => r["_birthDate"] = absent(),
        }
        let line = format!("{}, born {}", escape(name.unwrap_or("Name not given")), birth.unwrap_or("on an unknown date"));
        let id = self.patient.trim_start_matches("urn:uuid:").to_string();
        self.push(&id, "Patient-uv-ips", r, &line);
    }

    fn section(title: &str, loinc: &str, entries: Vec<Entry>, empty: Option<(&str, &str)>) -> Value {
        let mut s = json!({ "title": title, "code": coded("http://loinc.org", loinc) });
        if entries.is_empty() {
            let (reason, words) = empty.unwrap_or(("unavailable", "No information available."));
            s["text"] = narrative(&format!("<p>{}</p>", escape(words)));
            s["emptyReason"] = json!({ "coding": [{ "system": format!("{TERMINOLOGY}list-empty-reason"), "code": reason }], "text": words });
        } else {
            let lines: String = entries.iter().map(|e| format!("<li>{}</li>", e.line)).collect();
            s["text"] = narrative(&format!("<ul>{lines}</ul>"));
            s["entry"] = entries.iter().map(|e| json!({ "reference": e.reference })).collect();
        }
        s
    }

    /// A required section. `none` makes the entry that says nothing is known.
    fn required(&mut self, title: &str, loinc: &str, kind: RecordKind, entries: Vec<Entry>, nothing_here: &str, none: fn(&mut Self) -> Entry) -> Value {
        if !entries.is_empty() {
            return Self::section(title, loinc, entries, None);
        }
        if !facts(self.view, kind).is_empty() {
            return Self::section(title, loinc, vec![], Some(("unavailable", nothing_here)));
        }
        match section_answer(kind, self.view).map(|a| a.0) {
            Some(Known::NoneKnown) => {
                let entry = none(self);
                Self::section(title, loinc, vec![entry], None)
            }
            Some(Known::Declined) => Self::section(title, loinc, vec![], Some(("withheld", "Unknown: the person preferred not to answer."))),
            Some(Known::Present) => Self::section(title, loinc, vec![], Some(("unavailable", "Reported as present, but no details are recorded."))),
            Some(Known::NotAsked) | None => Self::section(title, loinc, vec![], Some(("notasked", "Unknown: never asked."))),
        }
    }

    fn allergies(&mut self) -> Value {
        let mut entries = vec![];
        for r in facts(self.view, RecordKind::Allergy) {
            let Body::Allergy { value: v } = r.body else { continue };
            let refuted = v.certainty == Certainty::Refuted;
            let mut a = json!({ "resourceType": "AllergyIntolerance", "patient": self.me(), "code": concept(&v.substance) });
            // The binding is required and has no "unknown", so an unknown status is written as active: the safer reading.
            let status = if refuted || v.status == ActiveStatus::Inactive { "inactive" } else { "active" };
            a["clinicalStatus"] = coded(&format!("{TERMINOLOGY}allergyintolerance-clinical"), status);
            let verified = match v.certainty {
                Certainty::Suspected => Some("unconfirmed"),
                Certainty::Confirmed => Some("confirmed"),
                Certainty::Refuted => Some("refuted"),
                // Optional in the profile, and no code says "unknown".
                Certainty::Unknown => None,
            };
            if let Some(code) = verified {
                a["verificationStatus"] = coded(&format!("{TERMINOLOGY}allergyintolerance-verification"), code);
            }
            match v.kind {
                ReactionKind::Allergy => a["type"] = "allergy".into(),
                ReactionKind::Intolerance => a["type"] = "intolerance".into(),
                // FHIR has no code for it; saying either of the others would be a claim.
                ReactionKind::SideEffect => {}
            }
            let severity = match v.severity {
                Severity::Mild => Some("mild"),
                Severity::Moderate => Some("moderate"),
                Severity::Severe | Severity::LifeThreatening => Some("severe"),
                Severity::Unknown => None,
            };
            if v.severity == Severity::LifeThreatening {
                a["criticality"] = "high".into();
            }
            if v.reaction.is_some() || severity.is_some() {
                let manifestation = v.reaction.as_ref().map_or_else(|| coded(&format!("{TERMINOLOGY}data-absent-reason"), "unknown"), concept);
                let mut reaction = json!({ "manifestation": [manifestation] });
                if let Some(s) = severity {
                    reaction["severity"] = s.into();
                }
                a["reaction"] = json!([reaction]);
            }
            set_when(&mut a, "onset", v.first_seen.as_ref(), false);
            let mut line = format!("{} ({}, {}, severity {})", escape(&v.substance.text), text::words(v.kind), if refuted { "RULED OUT".into() } else { text::words(v.certainty) }, text::words(v.severity));
            if let Some(t) = &v.reaction {
                let _ = write!(line, ": {}", escape(&t.text));
            }
            match v.status {
                ActiveStatus::Inactive => line += ", no longer active",
                ActiveStatus::Unknown => line += ", not known whether still active",
                ActiveStatus::Active => {}
            }
            a["note"] = json!([{ "text": format!("Recorded as {}, severity {}.", text::words(v.kind), text::words(v.severity)) }]);
            entries.push(self.push(&r.envelope.id, "AllergyIntolerance-uv-ips", a, &line));
        }
        self.required("Allergies and Intolerances", "48765-2", RecordKind::Allergy, entries, "", |e| {
            let r = json!({
                "resourceType": "AllergyIntolerance", "patient": e.me(),
                "code": { "coding": [{ "system": SNOMED, "code": "716186003", "display": "No known allergy" }] },
                "clinicalStatus": coded(&format!("{TERMINOLOGY}allergyintolerance-clinical"), "active"),
                "verificationStatus": coded(&format!("{TERMINOLOGY}allergyintolerance-verification"), "confirmed"),
            });
            e.push(&e.id("no-allergies"), "AllergyIntolerance-uv-ips", r, "No known allergies")
        })
    }

    fn medications(&mut self, today: &str) -> Value {
        let mut found = vec![];
        for r in facts(self.view, RecordKind::Course) {
            let (Some(c), Body::Course { value: course }) = (course_view(&r.envelope.id, today, self.view), r.body) else { continue };
            let regimens: Vec<&Regimen> = c.history.iter().filter_map(|r| match &r.body {
                Body::Regimen { value } => Some(value),
                _ => None,
            }).collect();
            let stop = regimens.iter().find(|r| r.change == RegimenChange::Stop);
            let status = match c.status {
                CourseStatus::Planned => "intended",
                CourseStatus::Active => "active",
                CourseStatus::Paused => "on-hold",
                CourseStatus::Stopped if stop.is_some() => "stopped",
                CourseStatus::Stopped => "completed",
                CourseStatus::Unknown => "unknown",
            };
            let mut m = json!({ "resourceType": "MedicationStatement", "status": status, "subject": self.me() });
            let name = join(course.ingredients.iter().cloned());
            if let [one] = course.ingredients.as_slice() {
                m["medicationCodeableConcept"] = concept(one);
            } else {
                let id = derived_uuid(&format!("medication/{}/{}", r.envelope.id, self.seed));
                let parts: Vec<Value> = course.ingredients.iter().map(|t| json!({ "itemCodeableConcept": concept(t) })).collect();
                let e = self.push(&id, "Medication-uv-ips", json!({ "resourceType": "Medication", "code": { "text": name }, "ingredient": parts }), &escape(&name));
                m["medicationReference"] = json!({ "reference": e.reference });
            }
            let mut period = Map::new();
            let start = regimens.first().filter(|r| r.change == RegimenChange::Start).map(|r| &r.effective_from);
            // A season has no single date; its first month would claim too much for a start.
            if let Some(d) = start.and_then(one_date) {
                period.insert("start".into(), d.into());
            }
            if let Some(d) = stop.and_then(|r| one_date(&r.effective_from)) {
                period.insert("end".into(), d.into());
            }
            if period.is_empty() {
                m["_effectiveDateTime"] = absent();
            } else {
                m["effectivePeriod"] = Value::Object(period);
            }
            let mut line = format!("{}: {}", escape(&name), if c.status == CourseStatus::Unknown { "not clear whether it is being taken".into() } else { text::words(c.status) });
            let planned = regimens.first().filter(|_| c.status == CourseStatus::Planned).copied();
            let current = c.current.as_ref().and_then(|r| match &r.body {
                Body::Regimen { value } => Some(value),
                _ => None,
            });
            if let Some(r) = current.or(planned).filter(|r| r.change != RegimenChange::Pause) {
                m["dosage"] = json!([dosage(r)]);
                let _ = write!(line, ", {}", escape(&text::regimen(r)));
            }
            if let Some(f) = start {
                let _ = write!(line, ", started {}", text::date(f));
            }
            if let Some(r) = stop {
                let _ = write!(line, ", stopped {}", text::date(&r.effective_from));
            }
            if let Some(Body::Product { value: p }) = c.product.map(|r| r.body) {
                let parts: Vec<_> = p.ingredients.iter().map(|i| format!("{}{}", i.name.text, i.strength.as_ref().map_or_else(String::new, |q| format!(" {}", text::quantity(q))))).collect();
                m["note"] = json!([{ "text": format!("Product: {}{} ({})", p.brand.map_or_else(String::new, |b| format!("{}, ", b.text)), parts.join(" + "), text::words(p.form)) }]);
            }
            found.push((matches!(c.status, CourseStatus::Stopped), r.envelope.id, m, line));
        }
        found.sort_by_key(|f| f.0);
        let entries = found.into_iter().map(|(_, id, m, line)| self.push(&id, "MedicationStatement-uv-ips", m, &line)).collect();
        self.required("Medication Summary", "10160-0", RecordKind::Course, entries, "", |e| {
            let r = json!({
                "resourceType": "MedicationStatement", "status": "unknown", "subject": e.me(),
                "medicationCodeableConcept": { "coding": [{ "system": SNOMED, "code": "787481004", "display": "No known medications" }] },
                "_effectiveDateTime": absent(),
            });
            e.push(&e.id("no-medications"), "MedicationStatement-uv-ips", r, "No known medications")
        })
    }

    fn conditions(&mut self, past: bool) -> Vec<Entry> {
        let mut entries = vec![];
        for r in facts(self.view, RecordKind::Condition) {
            let Body::Condition { value: v } = r.body else { continue };
            let is_past = matches!(v.status, ConditionStatus::Resolved | ConditionStatus::RuledOut);
            if is_past != past {
                continue;
            }
            let mut c = json!({ "resourceType": "Condition", "subject": self.me(), "code": concept(&v.name) });
            let clinical = match v.status {
                ConditionStatus::Suspected | ConditionStatus::Active => Some("active"),
                ConditionStatus::InRemission => Some("remission"),
                ConditionStatus::Resolved => Some("resolved"),
                ConditionStatus::RuledOut => Some("inactive"),
                // FHIR R4 has no code for it, and another code would be a false claim.
                ConditionStatus::Unknown => None,
            };
            if let Some(code) = clinical {
                c["clinicalStatus"] = coded(&format!("{TERMINOLOGY}condition-clinical"), code);
            }
            let verified = match v.status {
                ConditionStatus::Suspected => Some("unconfirmed"),
                ConditionStatus::RuledOut => Some("refuted"),
                // Only a clinician's word makes it a confirmed diagnosis.
                _ if v.diagnosed_in.is_some() || r.envelope.source.kind == SourceKind::Clinician => Some("confirmed"),
                _ => None,
            };
            if let Some(code) = verified {
                c["verificationStatus"] = coded(&format!("{TERMINOLOGY}condition-ver-status"), code);
            }
            c["category"] = json!([coded(&format!("{TERMINOLOGY}condition-category"), "problem-list-item")]);
            if let Some(site) = &v.body_site {
                c["bodySite"] = json!([concept(site)]);
            }
            set_when(&mut c, "onset", v.began.as_ref(), false);
            // FHIR allows an end only for a condition that is over or in remission.
            if !matches!(v.status, ConditionStatus::Active | ConditionStatus::Suspected | ConditionStatus::Unknown) {
                set_when(&mut c, "abatement", v.ended.as_ref(), false);
            }
            let status = match v.status {
                ConditionStatus::RuledOut => "RULED OUT".into(),
                ConditionStatus::Unknown => "status unknown".into(),
                other => text::words(other),
            };
            let mut line = format!("{}: {status}", escape(&v.name.text));
            if let Some(d) = &v.began {
                let _ = write!(line, ", began {}", text::date(d));
            }
            if let Some(d) = &v.ended {
                let _ = write!(line, ", ended {}", text::date(d));
            }
            entries.push(self.push(&r.envelope.id, "Condition-uv-ips", c, &line));
        }
        entries
    }

    fn problems(&mut self) -> Value {
        let entries = self.conditions(false);
        self.required("Problem List", "11450-4", RecordKind::Condition, entries, "No current problem is recorded. See past problems.", |e| {
            let r = json!({
                "resourceType": "Condition", "subject": e.me(),
                "code": { "coding": [{ "system": SNOMED, "code": "160245001", "display": "No current problems or disability" }] },
                "clinicalStatus": coded(&format!("{TERMINOLOGY}condition-clinical"), "active"),
                "category": [coded(&format!("{TERMINOLOGY}condition-category"), "problem-list-item")],
            });
            e.push(&e.id("no-problems"), "Condition-uv-ips", r, "No known problems")
        })
    }

    fn optional(title: &str, loinc: &str, entries: Vec<Entry>) -> Option<Value> {
        (!entries.is_empty()).then(|| Self::section(title, loinc, entries, None))
    }

    fn past_problems(&mut self) -> Option<Value> {
        let entries = self.conditions(true);
        Self::optional("History of Past Problems", "11348-0", entries)
    }

    /// A provider as a reference, added to the bundle once.
    fn provider(&mut self, id: Option<&Id>) -> Option<Value> {
        let id = id?;
        let Some(Body::Provider { value: p }) = self.view.get(id).map(|r| r.body) else { return None };
        let reference = urn(id);
        if !self.entries.iter().any(|e| e["fullUrl"] == reference.as_str()) {
            let line = escape(&p.name);
            if p.kind == ProviderKind::Clinician {
                self.push(id, "Practitioner-uv-ips", json!({ "resourceType": "Practitioner", "name": [{ "text": p.name }] }), &line);
            } else {
                self.push(id, "Organization-uv-ips", json!({ "resourceType": "Organization", "name": p.name }), &line);
            }
        }
        Some(json!({ "reference": reference }))
    }

    fn results(&mut self) -> Option<Value> {
        let mut entries = vec![];
        for r in facts(self.view, RecordKind::LabResult) {
            let Body::LabResult { value: v } = r.body else { continue };
            let performer = self.provider(v.lab.as_ref()).unwrap_or_else(|| {
                let mut unknown = absent();
                unknown["display"] = "Laboratory not recorded".into();
                unknown
            });
            let mut o = json!({
                "resourceType": "Observation", "status": "final", "subject": self.me(), "code": concept(&v.test),
                "category": [coded(&format!("{TERMINOLOGY}observation-category"), "laboratory")],
                "performer": [performer],
            });
            set_when(&mut o, "effective", v.taken_at.as_ref(), true);
            match &v.value {
                ResultValue::Number { quantity: q } => o["valueQuantity"] = quantity(q),
                ResultValue::Coded { code } => {
                    let mut c = coded(system_uri(&code.system), &code.code);
                    if !code.label.trim().is_empty() {
                        c["text"] = code.label.clone().into();
                    }
                    o["valueCodeableConcept"] = c;
                }
                ResultValue::Text { text } => o["valueString"] = text.clone().into(),
                ResultValue::Positive => o["valueCodeableConcept"] = json!({ "coding": [{ "system": SNOMED, "code": "10828004", "display": "Positive" }] }),
                ResultValue::Negative => o["valueCodeableConcept"] = json!({ "coding": [{ "system": SNOMED, "code": "260385009", "display": "Negative" }] }),
            }
            if let Some(range) = v.reference_range.as_deref().filter(|s| !s.trim().is_empty()) {
                o["referenceRange"] = json!([{ "text": range }]);
            }
            if let Some(f) = v.flag {
                let code = match f {
                    ResultFlag::Low => "L",
                    ResultFlag::Normal => "N",
                    ResultFlag::High => "H",
                    ResultFlag::CriticalLow => "LL",
                    ResultFlag::CriticalHigh => "HH",
                    ResultFlag::Abnormal => "A",
                };
                o["interpretation"] = json!([coded(&format!("{TERMINOLOGY}v3-ObservationInterpretation"), code)]);
            }
            if let Some(m) = v.method.as_deref().filter(|s| !s.trim().is_empty()) {
                o["method"] = json!({ "text": m });
            }
            let mut line = format!("{}: {}", escape(&v.test.text), escape(&text::result(&v.value)));
            if let Some(range) = &v.reference_range {
                let _ = write!(line, " (lab's range {})", escape(range));
            }
            let _ = write!(line, ", {}", v.taken_at.as_ref().map_or_else(|| "date unknown".into(), text::date));
            entries.push(self.push(&r.envelope.id, "Observation-results-laboratory-pathology-uv-ips", o, &line));
        }
        Self::optional("Results", "30954-2", entries)
    }

    fn immunizations(&mut self) -> Option<Value> {
        let mut entries = vec![];
        for r in facts(self.view, RecordKind::Vaccination) {
            let Body::Vaccination { value: v } = r.body else { continue };
            let mut i = json!({ "resourceType": "Immunization", "status": "completed", "patient": self.me(), "vaccineCode": concept(&v.vaccine) });
            // This element takes no period, so a season is written out.
            match one_date(&v.given_at) {
                Some(d) => i["occurrenceDateTime"] = d.into(),
                None if v.given_at.start.is_some() => i["occurrenceString"] = text::date(&v.given_at).into(),
                None => i["_occurrenceDateTime"] = absent(),
            }
            if let Some(lot) = v.lot.as_deref().filter(|s| !s.trim().is_empty()) {
                i["lotNumber"] = lot.into();
            }
            if let Some(actor) = self.provider(v.given_by.as_ref()) {
                i["performer"] = json!([{ "actor": actor }]);
            }
            if v.dose_number.is_some() || !v.targets.is_empty() {
                let mut p = match v.dose_number {
                    Some(n) => json!({ "doseNumberPositiveInt": n }),
                    None => json!({ "_doseNumberString": absent() }),
                };
                if !v.targets.is_empty() {
                    p["targetDisease"] = v.targets.iter().map(concept).collect();
                }
                i["protocolApplied"] = json!([p]);
            }
            if let Some(c) = &v.country {
                i["note"] = json!([{ "text": format!("Given in {c}.") }]);
            }
            let line = format!("{}{}, {}", escape(&v.vaccine.text), v.dose_number.map_or_else(String::new, |n| format!(", dose {n}")), text::date(&v.given_at));
            entries.push(self.push(&r.envelope.id, "Immunization-uv-ips", i, &line));
        }
        Self::optional("Immunizations", "11369-6", entries)
    }

    fn procedures(&mut self) -> Option<Value> {
        let mut entries = vec![];
        for r in facts(self.view, RecordKind::Procedure) {
            let Body::Procedure { value: v } = r.body else { continue };
            let mut p = json!({ "resourceType": "Procedure", "status": "completed", "subject": self.me(), "code": concept(&v.name) });
            set_when(&mut p, "performed", Some(&v.happened_at), true);
            if let Some(actor) = self.provider(v.provider.as_ref()) {
                p["performer"] = json!([{ "actor": actor }]);
            }
            if let Some(site) = &v.body_site {
                p["bodySite"] = json!([concept(site)]);
            }
            if let Some(t) = v.outcome.as_deref().filter(|s| !s.trim().is_empty()) {
                p["outcome"] = json!({ "text": t });
            }
            if let Some(t) = v.complications.as_deref().filter(|s| !s.trim().is_empty()) {
                p["complication"] = json!([{ "text": t }]);
            }
            let line = format!("{}, {}", escape(&v.name.text), text::date(&v.happened_at));
            entries.push(self.push(&r.envelope.id, "Procedure-uv-ips", p, &line));
        }
        Self::optional("History of Procedures", "47519-4", entries)
    }
}

/// The dose in words, and in FHIR's structure where that says exactly the same.
fn dosage(r: &Regimen) -> Value {
    let mut d = json!({ "text": text::regimen(r) });
    if let Some(i) = &r.instructions {
        d["patientInstruction"] = i.text.clone().into();
    }
    if let Some(route) = &r.route {
        d["route"] = concept(route);
    }
    let Some(s) = &r.schedule else {
        if let Some(q) = &r.dose {
            d["doseAndRate"] = json!([{ "doseQuantity": quantity(q) }]);
        }
        return d;
    };
    if let Some(q) = r.dose.as_ref().filter(|_| !matches!(s.kind, ScheduleKind::Steps { .. })) {
        d["doseAndRate"] = json!([{ "doseQuantity": quantity(q) }]);
    }
    if let ScheduleKind::AsNeeded { condition, .. } = &s.kind {
        if condition.trim().is_empty() {
            d["asNeededBoolean"] = true.into();
        } else {
            d["asNeededCodeableConcept"] = json!({ "text": condition });
        }
    }
    // A schedule with an end stays in words: a partial structure could be read as "keep taking it".
    if s.end.is_none() {
        let times = |t: &[String]| t.iter().map(|t| format!("{t}:00")).collect::<Vec<_>>();
        let repeat = match &s.kind {
            ScheduleKind::Daily { times: t, .. } if !t.is_empty() => Some(json!({ "frequency": t.len(), "period": 1, "periodUnit": "d", "timeOfDay": times(t) })),
            ScheduleKind::Daily { meals, .. } if !meals.is_empty() => Some(json!({ "frequency": meals.len(), "period": 1, "periodUnit": "d" })),
            ScheduleKind::IntervalHours { every } => Some(json!({ "frequency": 1, "period": every, "periodUnit": "h" })),
            ScheduleKind::IntervalDays { every, times: t } if !t.is_empty() => Some(json!({ "frequency": t.len(), "period": every, "periodUnit": "d", "timeOfDay": times(t) })),
            ScheduleKind::Weekly { days, times: t } if !t.is_empty() => {
                let days: Vec<_> = days.iter().map(|d| format!("{d:?}")[..3].to_lowercase()).collect();
                Some(json!({ "dayOfWeek": days, "timeOfDay": times(t) }))
            }
            _ => None,
        };
        if let Some(repeat) = repeat {
            d["timing"] = json!({ "repeat": repeat });
        }
    }
    d
}
