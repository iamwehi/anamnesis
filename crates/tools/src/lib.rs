//! What an AI can do with a record: section 12.1. The chat and the MCP server use the same tools.
//! Reading gives typed JSON in which everything that somebody wrote is marked. Writing gives proposals: nothing here
//! saves anything before a person has said yes to that one entry.
mod cards;
mod read;
mod view;
mod write;

pub use cards::{Card, Cards, Outcome};
pub use write::{Proposal, note_missing_time};

use hl_core::{Core, Error, Id, Kind, TYPES, id_hex, parse_id};
use serde_json::{Value as Json, json};
use std::collections::BTreeSet;

/// One conversation, about one person.
pub struct Session {
    person: Id,
    /// `chat` or `mcp`.
    source: &'static str,
    /// Private entries that the user added to this conversation.
    shared: BTreeSet<Id>,
}

impl Session {
    pub fn new(person: Id, source: &'static str) -> Self {
        Self { person, source, shared: BTreeSet::new() }
    }
    pub fn person(&self) -> &Id {
        &self.person
    }
    /// Only the user does this, for one entry at a time, and never a tool.
    pub fn share(&mut self, core: &Core, id: Id) -> hl_core::Result<()> {
        match core.state(&self.person)?.record(&id) {
            Some(r) if r.collection == "private" && !r.retracted => {
                self.shared.insert(id);
                Ok(())
            }
            _ => Err(Error::usage("this is not a private entry of this person")),
        }
    }
}

/// Said to the model instead of a result.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal(pub Json);
impl Refusal {
    pub(crate) fn new(why: impl Into<String>) -> Self {
        Self(json!({"error": why.into()}))
    }
}
impl From<Error> for Refusal {
    fn from(e: Error) -> Self {
        Self::new(e.to_string())
    }
}
pub(crate) type Result<T> = std::result::Result<T, Refusal>;

pub enum Answer {
    /// `collections`: what was read, for the log of accesses.
    Read { result: Json, collections: BTreeSet<String> },
    /// Each of them waits for the user.
    Proposals(Vec<Proposal>),
}

pub struct Definition {
    pub name: &'static str,
    pub description: String,
    pub read_only: bool,
    pub schema: Json,
}

const READ: [&str; 6] =
    ["list_medicines", "medicine_history", "list_appointments", "list_background", "timeline", "prepare_visit_summary"];
const WRITE: [&str; 5] = ["log_dose", "log_symptom", "plan_appointment", "log_visit", "log_record"];

/// Types that a model may propose with `log_record`.
pub(crate) fn is_recordable(kind: &str) -> bool {
    let own = matches!(kind, "DoseTaken" | "DoseSkipped" | "AttachmentAdded" | "AccessLogged" | "ChatMessageAdded");
    !own && TYPES.iter().any(|t| t.name == kind && t.collection.is_some())
}

fn kind_text(k: &Kind) -> String {
    match k {
        Kind::Text | Kind::Unit | Kind::IdOrText | Kind::DecimalOrText => "text".into(),
        Kind::Enum(values) => values.join("|"),
        Kind::Open(values) => format!("{} or other text", values.join("|")),
        Kind::Bool => "true|false".into(),
        Kind::Uint => "whole number".into(),
        Kind::Decimal => "decimal as text, \"2.5\"".into(),
        Kind::Date => "YYYY-MM-DD".into(),
        Kind::PartialDate => "YYYY, YYYY-MM or YYYY-MM-DD".into(),
        Kind::Hhmm => "HH:MM".into(),
        Kind::Moment => "YYYY-MM-DDTHH:MM on the user's clock".into(),
        Kind::Id(types) => format!("ID of a {}", types.join("|")),
        Kind::List(item, _) => format!("[{}]", kind_text(item)),
        Kind::Object(fields) => format!("{{{}}}", fields_text(fields)),
        Kind::Rule => "{kind: daily} | {kind: weekdays, days: [1-7, 1 is Monday]} | {kind: every_n_days, n, anchor: \
                       YYYY-MM-DD} | {kind: as_needed, max_per_day?: \"3\"}"
            .into(),
        Kind::Slot | Kind::AnyMap | Kind::Bytes16 | Kind::Bytes32 => "not for you".into(),
    }
}
fn fields_text(fields: &[hl_core::Field]) -> String {
    let fields = fields.iter().filter(|f| f.name != "code");
    fields
        .map(|f| format!("{}{}: {}", f.name, if f.required { "" } else { "?" }, kind_text(&f.kind)))
        .collect::<Vec<_>>()
        .join(", ")
}
fn types_text() -> String {
    let types = TYPES.iter().filter(|t| is_recordable(t.name));
    types.map(|t| format!("\n{}: {}", t.name, fields_text(t.fields))).collect()
}

fn schema(required: &[&str], properties: Json) -> Json {
    let mut all = json!({"person": {"type": "string", "description": "ID of the person of this conversation"}});
    if let (Some(all), Json::Object(more)) = (all.as_object_mut(), properties) {
        all.extend(more);
    }
    let required: Vec<&str> = std::iter::once("person").chain(required.iter().copied()).collect();
    json!({"type": "object", "properties": all, "required": required, "additionalProperties": false})
}
fn text(description: &str) -> Json {
    json!({"type": "string", "description": description})
}

/// `write`: whether the session may propose entries at all.
pub fn definitions(write: bool) -> Vec<Definition> {
    let date = || text("YYYY-MM-DD");
    let clinician = || {
        json!({"type": "object", "properties": {"name": text("Name"), "specialty": text("Specialty"),
            "place": text("Practice or hospital")}, "required": ["name"], "additionalProperties": false})
    };
    let time = || text("When it happened, YYYY-MM-DDTHH:MM on the user's clock. Leave it out for now");
    let make = |name: &'static str, description: String, schema: Json| Definition {
        name,
        description,
        read_only: READ.contains(&name),
        schema,
    };
    let objects = |what: &str| json!({"type": "array", "items": {"type": "object"}, "description": what});
    let mut out = vec![
        make(
            "list_medicines",
            "Medicines with their plans, today's planned doses and what is logged for them.".into(),
            schema(&[], json!({})),
        ),
        make(
            "medicine_history",
            "All versions of the plans of one medicine, and its logged doses, newest first.".into(),
            schema(&["medicine"], json!({"medicine": text("ID of the medicine"), "from": date(), "to": date()})),
        ),
        make(
            "list_appointments",
            "Appointments with their status and questions, by time.".into(),
            schema(&[], json!({})),
        ),
        make(
            "list_background",
            "Allergies, diagnoses, implants, personal details, contacts, vaccinations, procedures, family history, \
             lifestyle, care wishes and open recommendations."
                .into(),
            schema(&[], json!({})),
        ),
        make(
            "timeline",
            "Entries of any type, newest first. At most 200; `more` says whether there are older ones.".into(),
            schema(
                &[],
                json!({"from": date(), "to": date(),
                    "types": {"type": "array", "items": {"type": "string"}, "description": "Types of entries; leave it out for all"},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 200}}),
            ),
        ),
        make(
            "prepare_visit_summary",
            "What a doctor may want to know: medicines, allergies, diagnoses, and since a day the symptoms, \
             measurements, test results, changes of medicines and visits."
                .into(),
            schema(&[], json!({"since": date()})),
        ),
    ];
    if write {
        out.extend([
            make(
                "log_dose",
                "Proposes one dose that was taken or skipped. Give the amount only if the user said it; without one the \
                 planned dose is used."
                    .into(),
                schema(
                    &["medicine"],
                    json!({"medicine": text("ID of the medicine"),
                        "slot": text("The planned dose it was, as `slot` from list_medicines"),
                        "extra_dose": {"type": "boolean", "description": "The user said that it was not a planned one"},
                        "amount": text("Number as text, such as \"50\""), "unit": text("Such as \"mg\""),
                        "skipped": {"type": "boolean", "description": "It was not taken"},
                        "time": time(), "note": text("Note, or why it was skipped")}),
                ),
            ),
            make(
                "log_symptom",
                "Proposes one symptom, in the user's words.".into(),
                schema(
                    &["name"],
                    json!({"name": text("What it is"), "severity": text("Number that the user said"),
                        "scale_max": text("Highest value of that scale, such as \"10\""),
                        "onset": text("When it began, YYYY-MM-DDTHH:MM"), "body_site": text("Where on the body"),
                        "suspected": {"type": "array", "items": {"type": "string"},
                            "description": "What the user suspects as the cause; never your own guess"},
                        "note": text("Anything else they said"), "time": time()}),
                ),
            ),
            make(
                "plan_appointment",
                "Proposes one appointment.".into(),
                schema(
                    &["starts"],
                    json!({"starts": text("YYYY-MM-DDTHH:MM on the user's clock"), "clinician": clinician(),
                        "purpose": text("What it is for"),
                        "questions": {"type": "array", "items": {"type": "string"}, "description": "Questions to ask there"}}),
                ),
            ),
            make(
                "log_visit",
                "Proposes what came out of a visit, as separate entries: the result, diagnoses, tests, recommendations \
                 and changes of medicines. The fields of each are those of its type in log_record."
                    .into(),
                schema(
                    &["summary"],
                    json!({"appointment": text("ID of the appointment, if there is one"), "clinician": clinician(),
                        "summary": text("What was said and done"), "findings": text("What was found"),
                        "follow_up": date(), "time": time(),
                        "diagnoses": objects("Each as DiagnosisRecorded"),
                        "tests_ordered": objects("Each as TestOrdered"),
                        "test_results": objects("Each as TestResultRecorded"),
                        "recommendations": objects("Each as RecommendationRecorded"),
                        "medicine_changes": objects("Each as {type, data}, with type MedicineDefined, RegimenStarted, RegimenChanged or RegimenStopped")}),
                ),
            ),
            make(
                "log_record",
                format!(
                    "Proposes one entry of any other type. `?` marks fields that can be left out. A new medicine is \
                     proposed first; its plan needs its ID and comes after it was saved. Types:{}",
                    types_text()
                ),
                schema(
                    &["type", "data"],
                    json!({"type": text("One of the types above"), "data": {"type": "object"}, "time": time()}),
                ),
            ),
        ]);
    }
    out
}

/// Runs one call of a model. It may only be about the person of the session.
pub fn call(core: &mut Core, s: &Session, name: &str, args: &Json) -> Result<Answer> {
    let known = READ.contains(&name) || WRITE.contains(&name);
    if !known {
        return Err(Refusal::new("there is no such tool"));
    }
    let Some(person) = args["person"].as_str() else { return Err(Refusal::new("`person` is missing")) };
    if parse_id(person) != Some(s.person) {
        return Err(Refusal::new(
            "this conversation is about another person; nothing was read or proposed. Ask the user to start a new one",
        ));
    }
    let allowed = definitions(true).into_iter().find(|d| d.name == name).map(|d| d.schema);
    let fields = args.as_object().into_iter().flatten().map(|(name, _)| name);
    let properties = allowed.as_ref().map(|s| &s["properties"]);
    if let Some(unknown) = fields.into_iter().find(|f| properties.is_none_or(|p| p.get(f.as_str()).is_none())) {
        return Err(Refusal::new(format!("there is no field {}", hl_core::text::clean(&view::clip(unknown, 40)))));
    }
    core.refresh()?;
    match READ.contains(&name) {
        true => read::call(core, s, name, args),
        false => write::call(core, s, name, args).map(Answer::Proposals),
    }
}

/// A text of the arguments. Missing, null and empty are the same: models use all three.
pub(crate) fn arg<'a>(args: &'a Json, name: &str) -> Result<Option<&'a str>> {
    match &args[name] {
        Json::Null => Ok(None),
        Json::String(s) if s.trim().is_empty() => Ok(None),
        Json::String(s) => Ok(Some(s.trim())),
        _ => Err(Refusal::new(format!("`{name}` must be text"))),
    }
}
pub(crate) fn flag(args: &Json, name: &str) -> Result<bool> {
    match &args[name] {
        Json::Null => Ok(false),
        Json::Bool(b) => Ok(*b),
        _ => Err(Refusal::new(format!("`{name}` must be true or false"))),
    }
}

/// Whether a tool may know that this entry exists.
pub(crate) fn may_see(s: &Session, id: &Id, collection: &str) -> bool {
    collection != "audit" && (!hl_core::is_private(collection) || s.shared.contains(id))
}
/// The medicine of a call: its ID or its exact name.
pub(crate) fn medicine(core: &Core, s: &Session, args: &Json) -> Result<Id> {
    let name = arg(args, "medicine")?.ok_or_else(|| Refusal::new("`medicine` is missing"))?;
    core.find_medicine(&s.person, name)
        .map_err(|_| Refusal::new("this medicine is not in the record; see list_medicines, or ask the user"))
}
pub(crate) fn hex_id(id: &Id) -> String {
    id_hex(id)
}
