//! The event types of section 6.1 as data. Validation, JSON input and the clients' forms all read this one table.
use Kind::*;

pub enum Kind {
    Text,
    /// Text that may be empty: an INR has no unit.
    Unit,
    /// Closed list of values. Only writing enforces it, so a newer version may add one.
    Enum(&'static [&'static str]),
    /// Any text; these are the values with a known meaning.
    Open(&'static [&'static str]),
    Bool,
    Uint,
    Bytes16,
    Bytes32,
    Date,
    PartialDate,
    Decimal,
    Hhmm,
    Moment,
    Slot,
    /// ID of an event of one of these types; empty means any type that may be a target.
    Id(&'static [&'static str]),
    IdOrText,
    DecimalOrText,
    /// Items, and how many at least.
    List(&'static Kind, usize),
    /// Fields, and whether this version may write other ones too.
    Object(&'static [Field]),
    Rule,
    AnyMap,
}

pub struct Field {
    pub name: &'static str,
    pub required: bool,
    pub kind: Kind,
}

pub struct TypeDef {
    pub name: &'static str,
    /// `None` for the types that go where their target is.
    pub collection: Option<&'static str>,
    pub fields: &'static [Field],
}

const fn req(name: &'static str, kind: Kind) -> Field {
    Field { name, required: true, kind }
}
const fn opt(name: &'static str, kind: Kind) -> Field {
    Field { name, required: false, kind }
}

pub const COLLECTIONS: [&str; 8] = ["medicines", "symptoms", "care", "background", "private", "notes", "chat", "audit"];
/// Shown and handed out only when a person asks for it. A chat can be about private entries.
pub fn is_private(collection: &str) -> bool {
    matches!(collection, "private" | "chat")
}
pub const SOURCES: &[&str] = &["ui", "cli", "chat", "mcp", "import", "app"];

const CODE: Kind =
    Object(&[req("system", Open(&["rxnorm", "atc", "loinc", "icd10", "icd11", "snomed"])), req("value", Text)]);
const DOSE: Kind = Object(&[req("amount", Decimal), req("unit", Text)]);
const CLINICIAN: Kind = Object(&[req("name", Text), opt("specialty", Text), opt("place", Text)]);
const TIME: Kind = Object(&[req("at", Hhmm), opt("amount", Decimal)]);
const SCHEDULE: Kind = Object(&[
    req("rule", Rule),
    req("times", List(&TIME, 0)),
    req("zone", Text),
    req("follow", Enum(&["zone", "traveller"])),
]);
const MEASURED: Kind = Object(&[req("name", Text), req("value", Decimal), req("unit", Unit)]);
/// Where an entry is stored. An addition to section 6.1, which allows other fields.
const PLACE: Kind = Object(&[req("log", Bytes16), req("seq", Uint)]);
const TEST_VALUE: Kind = Object(&[
    req("name", Text),
    req("value", DecimalOrText),
    opt("unit", Text),
    opt("reference", Text),
    opt("code", CODE),
]);

const fn def(name: &'static str, collection: &'static str, fields: &'static [Field]) -> TypeDef {
    TypeDef { name, collection: Some(collection), fields }
}
const fn meta(name: &'static str, fields: &'static [Field]) -> TypeDef {
    TypeDef { name, collection: None, fields }
}

const MEDICINE: Kind = Id(&["MedicineDefined"]);
const REGIMEN: Kind = Id(&["RegimenStarted"]);
const APPOINTMENT: Kind = Id(&["AppointmentPlanned"]);

pub const TYPES: &[TypeDef] = &[
    def(
        "MedicineDefined",
        "medicines",
        &[req("name", Text), opt("form", Text), opt("strength", Text), opt("supplement", Bool), opt("code", CODE)],
    ),
    def(
        "RegimenStarted",
        "medicines",
        &[
            req("medicine", MEDICINE),
            req("dose", DOSE),
            req("schedule", SCHEDULE),
            req("start", Date),
            opt("end", Date),
            opt("route", Text),
            opt("prescriber", CLINICIAN),
            opt("reason", Text),
        ],
    ),
    def(
        "RegimenChanged",
        "medicines",
        &[
            req("regimen", REGIMEN),
            req("effective", Date),
            opt("dose", DOSE),
            opt("schedule", SCHEDULE),
            opt("end", Date),
            opt("changed_by", CLINICIAN),
            opt("reason", Text),
        ],
    ),
    def("RegimenStopped", "medicines", &[req("regimen", REGIMEN), req("effective", Date), opt("reason", Text)]),
    def(
        "DoseTaken",
        "medicines",
        &[req("medicine", MEDICINE), req("amount", Decimal), req("unit", Text), opt("slot", Slot), opt("note", Text)],
    ),
    def("DoseSkipped", "medicines", &[req("slot", Slot), opt("reason", Text)]),
    def(
        "SupplyUpdated",
        "medicines",
        &[
            req("medicine", MEDICINE),
            opt("left", Decimal),
            opt("unit", Text),
            opt("pack_expiry", PartialDate),
            opt("prescription_until", Date),
        ],
    ),
    def(
        "SymptomObserved",
        "symptoms",
        &[
            req("name", Text),
            opt("severity", Decimal),
            opt("scale_max", Decimal),
            opt("onset", Moment),
            opt("body_site", Text),
            opt("suspected", List(&IdOrText, 0)),
            opt("note", Text),
        ],
    ),
    def("SymptomResolved", "symptoms", &[req("symptom", Id(&["SymptomObserved"]))]),
    def(
        "MeasurementRecorded",
        "symptoms",
        &[req("kind", Text), req("values", List(&MEASURED, 1)), opt("code", CODE), opt("note", Text)],
    ),
    def(
        "DayContextRecorded",
        "symptoms",
        &[
            req("day", Date),
            opt("sleep_hours", Decimal),
            opt("activity", Text),
            opt("food", Text),
            opt("alcohol", Text),
            opt("stress", Decimal),
        ],
    ),
    def(
        "AppointmentPlanned",
        "care",
        &[req("starts", Moment), opt("clinician", CLINICIAN), opt("purpose", Text), opt("questions", List(&Text, 0))],
    ),
    def("AppointmentMoved", "care", &[req("appointment", APPOINTMENT), req("starts", Moment), opt("reason", Text)]),
    def("AppointmentCancelled", "care", &[req("appointment", APPOINTMENT), opt("reason", Text)]),
    def("AppointmentCompleted", "care", &[req("appointment", APPOINTMENT)]),
    def(
        "VisitResultRecorded",
        "care",
        &[
            opt("appointment", APPOINTMENT),
            opt("clinician", CLINICIAN),
            req("summary", Text),
            opt("findings", Text),
            opt("follow_up", Date),
        ],
    ),
    def(
        "DiagnosisRecorded",
        "care",
        &[
            req("name", Text),
            req("status", Enum(&["suspected", "confirmed"])),
            opt("clinician", CLINICIAN),
            opt("since", PartialDate),
            opt("code", CODE),
        ],
    ),
    def(
        "DiagnosisClosed",
        "care",
        &[
            req("diagnosis", Id(&["DiagnosisRecorded"])),
            req("outcome", Enum(&["resolved", "ruled_out", "other"])),
            opt("note", Text),
        ],
    ),
    def("TestOrdered", "care", &[req("name", Text), opt("clinician", CLINICIAN), opt("due", Date)]),
    def(
        "TestResultRecorded",
        "care",
        &[
            opt("order", Id(&["TestOrdered"])),
            req("name", Text),
            req("taken", PartialDate),
            opt("laboratory", Text),
            req("results", List(&TEST_VALUE, 1)),
        ],
    ),
    def("RecommendationRecorded", "care", &[req("text", Text), opt("clinician", CLINICIAN), opt("due", Date)]),
    def(
        "RecommendationClosed",
        "care",
        &[
            req("recommendation", Id(&["RecommendationRecorded"])),
            req("outcome", Enum(&["done", "declined", "replaced"])),
            opt("note", Text),
        ],
    ),
    def(
        "ProcedureRecorded",
        "care",
        &[
            req("name", Text),
            req("when", PartialDate),
            opt("place", Text),
            opt("reason", Text),
            opt("outcome", Text),
            opt("complications", Text),
        ],
    ),
    def(
        "HospitalStayRecorded",
        "care",
        &[
            req("place", Text),
            req("admitted", PartialDate),
            opt("discharged", PartialDate),
            opt("reason", Text),
            opt("outcome", Text),
        ],
    ),
    def(
        "VaccinationRecorded",
        "care",
        &[
            req("vaccine", Text),
            req("when", PartialDate),
            opt("dose_number", Uint),
            opt("batch", Text),
            opt("next_due", PartialDate),
        ],
    ),
    def(
        "AllergyRecorded",
        "background",
        &[
            req("substance", Text),
            req("kind", Enum(&["allergy", "intolerance", "unknown"])),
            opt("reaction", Text),
            opt("severity", Enum(&["mild", "moderate", "severe", "unknown"])),
            opt("confirmed_by", Text),
        ],
    ),
    def("AllergyEnded", "background", &[req("allergy", Id(&["AllergyRecorded"])), opt("reason", Text)]),
    def("NoKnownAllergies", "background", &[opt("confirmed_by", Text)]),
    def(
        "ImplantRecorded",
        "background",
        &[req("device", Text), opt("model", Text), opt("when", PartialDate), opt("mri_info", Text)],
    ),
    def("ImplantRemoved", "background", &[req("implant", Id(&["ImplantRecorded"])), req("when", PartialDate)]),
    def(
        "FamilyHistoryRecorded",
        "background",
        &[req("relation", Text), req("condition", Text), opt("age_at_onset", Uint)],
    ),
    def(
        "LifestyleRecorded",
        "background",
        &[req("topic", Open(&["smoking", "alcohol", "occupation", "diet"])), req("text", Text)],
    ),
    def(
        "PersonDetailsUpdated",
        "background",
        &[
            opt("display_name", Text),
            opt("birth_date", PartialDate),
            opt("sex", Text),
            opt("blood_type", Text),
            opt("blood_type_source", Text),
            opt("height_cm", Decimal),
            opt("languages", List(&Text, 0)),
        ],
    ),
    def(
        "ContactRecorded",
        "background",
        &[
            req("name", Text),
            req("role", Open(&["emergency", "doctor", "pharmacy"])),
            opt("phone", Text),
            opt("note", Text),
        ],
    ),
    def(
        "CareWishRecorded",
        "background",
        &[req("kind", Open(&["advance_directive", "organ_donor"])), req("text", Text)],
    ),
    def("CycleRecorded", "private", &[req("start", Date), opt("end", Date), opt("note", Text)]),
    def("PregnancyRecorded", "private", &[req("status", Text), opt("due", Date), opt("outcome", Text)]),
    def("PrivateRecordAdded", "private", &[req("title", Text), req("text", Text)]),
    def("NoteAdded", "notes", &[req("text", Text)]),
    def(
        "AttachmentAdded",
        "notes",
        &[
            req("name", Text),
            req("media_type", Text),
            req("size", Uint),
            req("blob", Bytes16),
            req("key", Bytes32),
            req("sha256", Bytes32),
        ],
    ),
    meta("EventCorrected", &[req("target", Id(&[])), req("data", AnyMap), opt("reason", Text)]),
    meta("EventRetracted", &[req("target", Id(&[])), opt("reason", Text), opt("places", List(&PLACE, 0))]),
    meta(
        "ConflictResolved",
        &[req("conflict", List(&Id(&[]), 2)), req("keep", List(&Id(&[]), 0)), opt("reason", Text)],
    ),
    // An addition: section 6.2 has a collection for the history of the chat, and section 6.1 no type for it.
    def(
        "ChatMessageAdded",
        "chat",
        &[req("chat", Bytes16), req("from", Enum(&["user", "assistant"])), req("text", Text)],
    ),
    def("AccessLogged", "audit", &[req("accessor", Text), req("collections", List(&Text, 1)), opt("tool", Text)]),
];

pub fn type_def(name: &str) -> Option<&'static TypeDef> {
    TYPES.iter().find(|t| t.name == name)
}

/// Corrections, retractions and resolutions: they point at other events and cannot be targets themselves.
pub fn is_meta(name: &str) -> bool {
    type_def(name).is_some_and(|t| t.collection.is_none())
}
