//! The forms of all clients, made from the type table. So a new field appears everywhere at once, and every type that a
//! person can write has a form.
use crate::{Core, Error, Result, text};
use hl_account::{Rights, Role};
use hl_schema::{Kind, Moment, TypeDef, type_def, types::Field};
use serde_json::{Value as Json, json};

/// Group, then type, title and what it is for. Types with their own screen are here too, so that they can be corrected.
const GROUPS: &[(&str, &[(&str, &str)])] = &[
    (
        "Symptoms and measurements",
        &[
            ("SymptomObserved", "Symptom"),
            ("MeasurementRecorded", "Measurement"),
            ("DayContextRecorded", "About a day"),
            ("CycleRecorded", "Cycle"),
            ("PregnancyRecorded", "Pregnancy"),
        ],
    ),
    (
        "Visits and tests",
        &[
            ("AppointmentPlanned", "Appointment"),
            ("VisitResultRecorded", "Visit"),
            ("TestResultRecorded", "Test result"),
            ("TestOrdered", "Ordered test"),
            ("RecommendationRecorded", "Recommendation"),
        ],
    ),
    (
        "Conditions and treatments",
        &[
            ("DiagnosisRecorded", "Diagnosis"),
            ("ProcedureRecorded", "Operation or procedure"),
            ("HospitalStayRecorded", "Hospital stay"),
            ("VaccinationRecorded", "Vaccination"),
            ("ImplantRecorded", "Implant"),
        ],
    ),
    ("Medicines", &[("MedicineDefined", "Medicine"), ("RegimenStarted", "Medicine plan"), ("SupplyUpdated", "Supply")]),
    (
        "About the person",
        &[
            ("AllergyRecorded", "Allergy or intolerance"),
            ("PersonDetailsUpdated", "Personal details"),
            ("ContactRecorded", "Contact"),
            ("FamilyHistoryRecorded", "Family history"),
            ("LifestyleRecorded", "Lifestyle"),
            ("CareWishRecorded", "Care wish"),
        ],
    ),
    ("Notes", &[("NoteAdded", "Note"), ("PrivateRecordAdded", "Private note")]),
];
/// They need an entry to act on, so they are offered there and not in the list.
const ACTIONS: &[(&str, &str)] = &[
    ("RegimenChanged", "Change of a plan"),
    ("RegimenStopped", "End of a plan"),
    ("DoseTaken", "Dose"),
    ("DoseSkipped", "Skipped dose"),
    ("SymptomResolved", "Symptom is over"),
    ("AppointmentMoved", "Moved appointment"),
    ("AppointmentCancelled", "Cancelled appointment"),
    ("AppointmentCompleted", "Appointment took place"),
    ("DiagnosisClosed", "Diagnosis is over"),
    ("RecommendationClosed", "Recommendation is settled"),
    ("AllergyEnded", "Allergy is over"),
    ("NoKnownAllergies", "No known allergies"),
    ("ImplantRemoved", "Removed implant"),
];

/// What a person calls an entry of this type.
pub fn title(kind: &str) -> String {
    let mut all = GROUPS.iter().flat_map(|(_, list)| *list).chain(ACTIONS);
    all.find(|(k, _)| *k == kind).map_or_else(|| text::type_title(kind), |(_, t)| (*t).into())
}

/// What a person calls a field.
pub fn label(name: &str) -> String {
    let known = match name {
        "scale_max" => "highest value of the scale",
        "severity" => "how strong",
        "body_site" => "where on the body",
        "suspected" => "what you suspect",
        "onset" => "began",
        "mri_info" => "MRI information",
        "height_cm" => "height in cm",
        "sleep_hours" => "hours of sleep",
        "left" => "how much is left",
        "display_name" => "name",
        "blood_type_source" => "where the blood type is from",
        "taken" => "taken on",
        "since" => "since",
        "at" => "time",
        "reference" => "reference range as printed",
        "confirmed_by" => "confirmed by",
        other => &other.replace('_', " "),
    };
    let mut c = known.chars();
    c.next().map_or(String::new(), |first| first.to_uppercase().chain(c).collect())
}

fn field(f: &Field) -> Json {
    let mut out = kind(&f.kind);
    out["name"] = f.name.into();
    out["label"] = label(f.name).into();
    out["required"] = f.required.into();
    out
}
fn fields(list: &[Field]) -> Vec<Json> {
    // Codes are for programs. What has one keeps it when it is corrected.
    list.iter().filter(|f| f.name != "code").map(field).collect()
}
fn choices(values: &[&str]) -> Vec<Json> {
    values.iter().map(|v| json!({"value": v, "label": label(v)})).collect()
}
fn kind(k: &Kind) -> Json {
    match k {
        Kind::Text | Kind::IdOrText | Kind::DecimalOrText => json!({"kind": "text"}),
        Kind::Unit => json!({"kind": "unit"}),
        Kind::Enum(values) => json!({"kind": "choice", "choices": choices(values)}),
        Kind::Open(values) => json!({"kind": "open", "choices": choices(values)}),
        Kind::Bool => json!({"kind": "bool"}),
        Kind::Uint => json!({"kind": "whole"}),
        Kind::Decimal => json!({"kind": "decimal"}),
        Kind::Date => json!({"kind": "date"}),
        Kind::PartialDate => json!({"kind": "partial_date"}),
        Kind::Hhmm => json!({"kind": "time"}),
        Kind::Moment => json!({"kind": "moment"}),
        Kind::Id(types) => json!({"kind": "record", "types": types}),
        Kind::List(item, min) => json!({"kind": "list", "item": kind(item), "min": min}),
        // It has its own editor in every client.
        Kind::Object(list) if list.iter().any(|f| matches!(f.kind, Kind::Rule)) => json!({"kind": "schedule"}),
        Kind::Object(list) => json!({"kind": "group", "fields": fields(list)}),
        // Not for people. No form has one, and a test makes sure of it.
        Kind::Slot | Kind::Rule | Kind::AnyMap | Kind::Bytes16 | Kind::Bytes32 => json!({"kind": "hidden"}),
    }
}
fn form(name: &str, title: &str) -> Option<Json> {
    let def: &TypeDef = type_def(name)?;
    let private = def.collection.is_some_and(hl_schema::is_private);
    // Whether someone who may only log can write it.
    let logger = hl_log::may_write(&Rights::Role(Role::Logger), name, def.collection.unwrap_or_default(), false);
    Some(json!({"type": name, "title": title, "private": private, "logger": logger, "fields": fields(def.fields)}))
}

/// `groups`: what "Add" offers. `actions`: forms for entries that act on another one.
pub fn forms() -> Json {
    let list = |types: &[(&str, &str)]| types.iter().filter_map(|(n, t)| form(n, t)).collect::<Vec<_>>();
    let groups: Vec<Json> = GROUPS.iter().map(|(t, types)| json!({"title": t, "forms": list(types)})).collect();
    json!({"groups": groups, "actions": list(ACTIONS)})
}

impl Core {
    /// Forms give a moment as the local time on this device, such as `2027-02-01T14:30`. This makes it complete.
    pub fn complete_form(&self, name: &str, data: &mut Json) -> Result<()> {
        self.complete_correction(name, data, &Json::Null)
    }
    /// The same for a correction of `old`. A moment stays in the zone in which it was entered: the form shows its local
    /// time there, and the device may be somewhere else by now.
    pub fn complete_correction(&self, name: &str, data: &mut Json, old: &Json) -> Result<()> {
        let def = type_def(name).ok_or_else(|| Error::usage(format!("there is no type {name}")))?;
        for f in def.fields.iter().filter(|f| matches!(f.kind, Kind::Moment)) {
            let Some(local) = data.get(f.name).and_then(Json::as_str) else { continue };
            let moment = match old[f.name]["zone"].as_str() {
                Some(zone) => Moment::from_local(local_time(local)?, zone)?,
                None => self.moment_of(local)?,
            };
            data[f.name] = json!({"instant": moment.instant, "zone": moment.zone, "local": moment.local});
        }
        unit_codes(data);
        Ok(())
    }
    /// A local time on this device.
    pub fn moment_of(&self, local: &str) -> Result<Moment> {
        Ok(Moment::from_local(local_time(local)?, self.zone())?)
    }
}

fn local_time(text: &str) -> Result<jiff::civil::DateTime> {
    hl_schema::time::local(text).ok_or_else(|| Error::usage("this is not a time"))
}

fn unit_codes(data: &mut Json) {
    match data {
        Json::Object(map) => {
            for (name, value) in map {
                match value.as_str() {
                    Some(unit) if name == "unit" => *value = text::unit_code(unit).into(),
                    _ => unit_codes(value),
                }
            }
        }
        Json::Array(list) => list.iter_mut().for_each(unit_codes),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hl_schema::TYPES;

    #[test]
    fn every_type_that_a_person_writes_has_a_form_without_hidden_fields() {
        let all = forms().to_string();
        for t in TYPES.iter().filter(|t| t.collection.is_some()) {
            // Files come from a file. Access and chats are logged by the program.
            let own = matches!(t.name, "AttachmentAdded" | "AccessLogged" | "ChatMessageAdded");
            assert_eq!(all.contains(&format!("\"{}\"", t.name)), !own, "{}", t.name);
        }
        for group in forms()["groups"].as_array().into_iter().flatten() {
            assert!(!group.to_string().contains("hidden"));
        }
        assert_eq!(title("AllergyRecorded"), "Allergy or intolerance");
    }
}
