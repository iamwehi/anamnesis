//! Rules and derived views. The signatures are a shared contract.
//!
//! Everything here is a pure function of the records and the time the caller passes in.
use crate::model::*;

mod check;
mod check_ins;
mod courses;
mod dates;
mod doses;
mod history;
mod ips;
mod plan;
mod refs;
mod summary;
mod symptoms;
mod terms;
mod text;
mod timeline;
mod wearables;

pub use check::validate;
pub use check_ins::check_ins_for_day;
pub use courses::course_view;
pub use doses::doses_for_day;
pub use history::{fact, pending, section_known};
pub use ips::{IpsPatient, export_ips, export_ips_for};
pub use plan::needs_exact_start;
pub use refs::missing_references;
pub use summary::clinician_summary;
pub use symptoms::symptom_stats;
pub use wearables::{LOW_COVERAGE_PERCENT, StreamSpan, day_is_over, has_low_coverage, resolve_overlaps};

/// Read access to the current facts (see `fact`), implemented by the store.
pub trait RecordView {
    fn get(&self, id: &str) -> Option<Record>;
    fn list(&self, kind: RecordKind) -> Vec<Record>;
    /// Daily summaries of one day. A store with years of them should look the day up.
    fn summaries_on(&self, day: &LocalDate) -> Vec<Record> {
        self.list(RecordKind::DailySummary).into_iter().filter(|r| matches!(&r.body, Body::DailySummary { value } if value.day == *day)).collect()
    }
}
#[derive(Debug, Clone, PartialEq, thiserror::Error)]
#[error("rule {rule}: {message}")]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct Violation { pub rule: u8, pub field: Option<String>, pub message: String }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum CourseStatus { Planned, Active, Paused, Stopped, Unknown }
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CourseView { pub course: Record, pub status: CourseStatus, pub current: Option<Record>, /** Oldest first. */ pub history: Vec<Record>, pub product: Option<Record> }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Enum))]
pub enum DoseState { Upcoming, NotLogged, Taken, PartlyTaken, Skipped }
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct PlannedDose { pub course: Id, pub regimen: Id, pub product: Option<Id>, pub name: String, pub planned_for: Timestamp, /** The time is a guess from a meal or a missing time. */ pub approximate: bool, pub dose: Option<Quantity>, pub state: DoseState, pub intake: Option<Id> }

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct CheckIn { pub symptom: Id, pub name: String, pub planned_for: Timestamp, /** The time is a guess from a meal or a missing time. */ pub approximate: bool, pub logged: bool }

#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "uniffi", derive(uniffi::Record))]
pub struct SymptomStats { pub current: Option<u8>, pub average: Option<f64>, pub worst: Option<u8>, pub days_logged: u32, pub days_in_range: u32 }
