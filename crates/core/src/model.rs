//! Record types from `Personal health record schema.md`. Shared contract: change with care.
use serde::{Deserialize, Serialize};

/// Random UUID v4, lowercase and hyphenated.
pub type Id = String;
/// Exact decimal as written, such as "0.50". Never parsed to floating point for storage.
pub type Decimal = String;
/// UTC, milliseconds since the Unix epoch.
pub type Timestamp = i64;
/// `YYYY-MM-DD`.
pub type LocalDate = String;

macro_rules! records { ($($(#[$m:meta])* $name:ident { $($(#[$fm:meta])* $f:ident : $t:ty),* $(,)? })*) => {$(
    $(#[$m])*
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
    pub struct $name { $($(#[$fm])* pub $f: $t),* }
)*}}
macro_rules! choices { ($($(#[$m:meta])* $name:ident { $($(#[$vm:meta])* $v:ident),* $(,)? })*) => {$(
    $(#[$m])*
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
    #[serde(rename_all = "snake_case")]
    pub enum $name { $($(#[$vm])* $v),* }
)*}}

choices! {
    Collection { General, Sensitive, WearableRaw }
    RecordState { Proposed, Confirmed, Rejected, EnteredInError }
    AuthorKind { Device, Agent }
    Precision { Minute, Day, Month, Season, Year, Unknown }
    Comparator { Less, LessOrEqual, Greater, GreaterOrEqual }
    SourceKind { Clinician, #[serde(rename = "self")] Myself, Document, AiScan, Import, Device }
    Known { Present, NoneKnown, NotAsked, Declined }
    ProductForm { Tablet, Capsule, Liquid, Injection, Cream, Inhaler, Drops, Patch, Other }
    ProductCategory { Prescription, OverTheCounter, Supplement, Unknown }
    RegimenChange { Start, Increase, Decrease, SwitchProduct, Reschedule, Pause, Resume, Stop }
    Meal { Breakfast, Lunch, Dinner, Bedtime }
    Weekday { Monday, Tuesday, Wednesday, Thursday, Friday, Saturday, Sunday }
    IntakeStatus { Taken, PartlyTaken, Skipped }
    IntakeEffect { Helped, NoChange, Worse, Unsure }
    ProviderKind { Clinician, Clinic, Lab, Pharmacy }
    AppointmentKind { Consultation, FollowUp, Test, Procedure, Vaccination }
    AppointmentStatus { ToBook, Booked, Done, Cancelled, Missed }
    VisitMode { InPerson, Video, Phone, Message, Emergency, HospitalStay }
    RecommendationKind { Medicine, Test, Referral, Procedure, Lifestyle, Monitoring, Avoid, ReturnIf }
    RecommendationStatus { Open, Planned, Done, Declined, Replaced }
    ReactionKind { Allergy, Intolerance, SideEffect }
    Severity { Mild, Moderate, Severe, LifeThreatening, Unknown }
    Certainty { Suspected, Confirmed, Refuted, Unknown }
    ActiveStatus { Active, Inactive, Unknown }
    ConditionStatus { Suspected, Active, InRemission, Resolved, RuledOut, Unknown }
    ResultFlag { Low, Normal, High, CriticalLow, CriticalHigh, Abnormal }
    StreamVia { HealthConnect, Healthkit, VendorApi, File }
    SessionKind { Sleep, Workout, Ecg }
}

records! {
    FuzzyDate {
        /// ISO 8601 local date or date-time, no offset; shortened to its precision ("2019", "2026-06", "2026-03-02T21:00"). A season uses its first month. None only when unknown.
        start: Option<String>,
        end: Option<String>,
        precision: Precision,
        /// IANA name.
        time_zone: Option<String>,
    }
    /// A number that has no unit, such as INR, has the unit "1". Doses always need a real unit.
    Quantity { value: Decimal, unit: String, comparator: Option<Comparator> }
    /// `system` is "atc", "rxnorm", "loinc", "snomed", "icd10" or a URI.
    Code { system: String, code: String, label: String }
    Term { text: String, language: Option<String>, codes: Vec<Code> }
    Source { kind: SourceKind, person: Option<Id>, confidence: Option<f64> }
    Ingredient { name: Term, strength: Option<Quantity> }
    DoseStep { dose: Quantity, days: u32 }
    Question { question: String, answer: Option<String> }
    FileRef { blob_id: Id, sha256: String, media_type: String, size: u64 }
    DeviceInfo { maker: String, model: String, body_position: Option<String> }

    Envelope {
        id: Id, collection: Collection, version: u32,
        /// Version id (not record id) this one replaces.
        previous: Option<Id>,
        version_id: Id,
        recorded_at: Timestamp,
        /// When version 1 was written. Every later version repeats it.
        first_recorded_at: Timestamp,
        /// Principal id of the device or agent.
        recorded_by: Id,
        source: Source, state: RecordState,
        documents: Vec<Id>, note: Option<String>,
    }
    Record { envelope: Envelope, body: Body }

    Product { brand: Option<Term>, ingredients: Vec<Ingredient>, form: ProductForm, country: Option<String>, category: ProductCategory }
    Course { ingredients: Vec<Term>, reasons: Vec<Id>, started_by: Option<Id>, goal: Option<String> }
    Regimen {
        course: Id, change: RegimenChange, effective_from: FuzzyDate, product: Option<Id>,
        dose: Option<Quantity>, route: Option<Term>, schedule: Option<Schedule>, instructions: Option<Term>,
        reason: Option<String>, because_of: Vec<Id>, decided_by: Decider, decided_in: Option<Id>,
    }
    Schedule { kind: ScheduleKind, end: Option<ScheduleEnd> }
    Intake {
        product: Id, course: Option<Id>, regimen: Option<Id>, planned_for: Option<Timestamp>,
        happened_at: FuzzyDate, status: IntakeStatus, amount: Option<Quantity>,
        reason: Option<IntakeReason>, effect: Option<IntakeEffect>,
    }
    Provider { name: String, kind: ProviderKind, specialty: Option<Term>, part_of: Option<Id>, contact: Option<String>, languages: Vec<String> }
    Appointment {
        provider: Option<Id>, kind: AppointmentKind, planned_for: Option<FuzzyDate>, status: AppointmentStatus,
        reasons: Vec<Id>, preparation: Vec<String>, questions: Vec<Question>, visit: Option<Id>, replaces: Option<Id>,
    }
    Visit { happened_at: FuzzyDate, provider: Option<Id>, mode: VisitMode, ended_at: Option<FuzzyDate>, reasons: Vec<Id>, summary: Option<Term>, diagnoses: Vec<Id> }
    Recommendation {
        /// None means unknown.
        given_by: Option<Id>, given_in: Option<Id>, kind: RecommendationKind, text: Term, reasons: Vec<Id>,
        due: Option<FuzzyDate>, repeats: Option<Schedule>, status: RecommendationStatus, status_reason: Option<String>,
        acted_on_by: Vec<Id>, conflicts_with: Vec<Id>,
    }
    Allergy { substance: Term, kind: ReactionKind, reaction: Option<Term>, severity: Severity, certainty: Certainty, first_seen: Option<FuzzyDate>, status: ActiveStatus }
    Condition { name: Term, status: ConditionStatus, began: Option<FuzzyDate>, ended: Option<FuzzyDate>, body_site: Option<Term>, diagnosed_in: Option<Id> }
    Symptom { name: Term, began: Option<FuzzyDate>, ended: Option<FuzzyDate>, body_site: Option<Term>, pattern: Option<String>, suspected_causes: Vec<Id>, check_in: Option<Schedule> }
    SymptomEntry { symptom: Id, happened_at: FuzzyDate, severity: Option<u8>, count: Option<u32>, triggers: Vec<Term>, related: Vec<Id> }
    LabResult {
        test: Term, value: ResultValue, reference_range: Option<String>, flag: Option<ResultFlag>,
        taken_at: Option<FuzzyDate>, reported_at: Option<FuzzyDate>, lab: Option<Id>, method: Option<String>, panel: Option<Id>,
        /// Visit it belongs to.
        visit: Option<Id>,
    }
    /// Blood pressure is two measurements sharing `context`.
    Measurement { kind: Term, value: Quantity, happened_at: FuzzyDate, device: Option<DeviceInfo>, context: Option<String> }
    Vaccination { vaccine: Term, targets: Vec<Term>, dose_number: Option<u32>, lot: Option<String>, given_at: FuzzyDate, given_by: Option<Id>, country: Option<String> }
    Procedure { name: Term, happened_at: FuzzyDate, provider: Option<Id>, body_site: Option<Term>, outcome: Option<String>, complications: Option<String> }
    Imaging { kind: Term, body_site: Option<Term>, happened_at: FuzzyDate, report: Option<Term>, conclusion: Option<Term> }
    Implant { name: Term, model: Option<String>, serial: Option<String>, placed_at: Option<FuzzyDate>, removed_at: Option<FuzzyDate>, body_site: Option<Term> }
    FamilyHistory { relation: String, condition: Term, age_at_onset: Option<u32>, status: Known }
    Habit { kind: Term, amount: Option<String>, from: Option<FuzzyDate>, until: Option<FuzzyDate> }
    /// `section` is a `RecordKind`.
    SectionStatus { section: RecordKind, known: Known, asked_at: Timestamp }
    Document { kind: String, title: Option<String>, issued_at: Option<FuzzyDate>, issuer: Option<Id>, language: Option<String>, files: Vec<FileRef>, pages: Option<u32>, expires_at: Option<FuzzyDate>, text: Option<String> }
    Stream { metric: String, device: DeviceInfo, via: StreamVia, priority: i32, /** None means forever. */ keep_raw_for_days: Option<u32> }
    DailySummary { metric: String, day: LocalDate, time_zone: String, minimum: Option<Quantity>, maximum: Option<Quantity>, average: Option<Quantity>, total: Option<Quantity>, /** Percent of the day with data. None when the source does not say. */ coverage: Option<u8>, streams: Vec<Id>, method: String }
    SessionSegment { label: String, began: Timestamp, ended: Timestamp }
    Session { kind: SessionKind, began: Timestamp, ended: Timestamp, segments: Vec<SessionSegment>, stream: Id }
    DeviceAlert { kind: String, happened_at: FuzzyDate, device: DeviceInfo, text: String }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleKind {
    Once { time: Option<String> },
    /// Times are local "HH:MM".
    Daily { times: Vec<String>, meals: Vec<Meal> },
    IntervalHours { every: u32 },
    IntervalDays { every: u32, times: Vec<String> },
    Weekly { days: Vec<Weekday>, times: Vec<String> },
    Cycle { days_on: u32, days_off: u32, times: Vec<String> },
    Steps { steps: Vec<DoseStep>, times: Vec<String> },
    AsNeeded { condition: String, minimum_gap_hours: Option<u32>, daily_maximum: Option<Quantity> },
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScheduleEnd { On { date: LocalDate }, AfterDays { days: u32 }, AfterDoses { doses: u32 } }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Decider { Provider { id: Id }, Myself, Unknown }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum IntakeReason { Text { term: Term }, Symptom { id: Id } }
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResultValue { Number { quantity: Quantity }, Coded { code: Code }, Text { text: String }, Positive, Negative }

macro_rules! bodies { ($($v:ident($t:ty)),* $(,)?) => {
    choices! { RecordKind { $($v),* } }
    #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
    #[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
    #[serde(tag = "type", content = "data", rename_all = "snake_case")]
    #[allow(clippy::large_enum_variant)]
    pub enum Body { $($v { value: $t }),* }
    impl Body { pub fn kind(&self) -> RecordKind { match self { $(Body::$v { .. } => RecordKind::$v),* } } }
}}
bodies! {
    Product(Product), Course(Course), Regimen(Regimen), Intake(Intake), Provider(Provider), Appointment(Appointment),
    Visit(Visit), Recommendation(Recommendation), Allergy(Allergy), Condition(Condition), Symptom(Symptom),
    SymptomEntry(SymptomEntry), LabResult(LabResult), Measurement(Measurement), Vaccination(Vaccination),
    Procedure(Procedure), Imaging(Imaging), Implant(Implant), FamilyHistory(FamilyHistory), Habit(Habit),
    SectionStatus(SectionStatus), Document(Document), Stream(Stream), DailySummary(DailySummary),
    Session(Session), DeviceAlert(DeviceAlert),
}
