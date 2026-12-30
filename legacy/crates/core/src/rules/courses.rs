//! What a course looks like today.
use super::{CourseStatus, CourseView, RecordView, dates, plan, timeline};
use crate::model::*;
use jiff::tz::TimeZone;

/// The state of one course on a local day.
///
/// - A change with a vague or unknown date counts as done, because people record those about the past.
///   The exception is one recorded before the period it names: during that period the old regimen
///   stays current, and the status is Unknown if the change would start, pause, resume or stop it.
/// - A schedule that has surely run out (a seven-day course, a taper, `once`) reads as Stopped, even
///   without a `stop`.
/// - `current` is None when planned or stopped. `history` holds every regimen, future ones too.
/// - Unknown also covers a course without a `start`.
///
/// None when the course is not a fact or `today` is not a date.
pub fn course_view(course: &str, today: &str, view: &dyn RecordView) -> Option<CourseView> {
    let today = dates::date(today)?;
    let record = view.get(course).filter(|r| r.body.kind() == RecordKind::Course && r.envelope.state == RecordState::Confirmed)?;
    let steps = timeline::regimens_of(course, view);
    let history: Vec<Record> = steps.iter().map(|s| s.record.clone()).collect();
    let has_start = steps.first().is_some_and(|s| s.regimen.change == RegimenChange::Start);
    let steps = timeline::dated(steps, &TimeZone::UTC, 1);

    let mut status = CourseStatus::Planned;
    let mut now: Option<usize> = None;
    for (i, (step, began)) in steps.iter().enumerate() {
        if began.earliest.is_some_and(|e| e.date() > today) {
            break;
        }
        let next = match step.regimen.change {
            RegimenChange::Pause => CourseStatus::Paused,
            RegimenChange::Stop => CourseStatus::Stopped,
            _ => CourseStatus::Active,
        };
        if began.vague_plan && today < began.surely.date() {
            if next != status {
                status = CourseStatus::Unknown;
            }
            break;
        }
        (status, now) = (next, Some(i));
    }
    if let (CourseStatus::Active, Some((step, began))) = (status, now.map(|i| &steps[i]))
        && let Some(s) = &step.regimen.schedule
    {
        let exact_time = step.regimen.effective_from.precision == Precision::Minute;
        if plan::limits(s, began, exact_time).over_after.is_some_and(|last| today > last) {
            status = CourseStatus::Stopped;
        }
    }
    if !has_start {
        status = CourseStatus::Unknown;
    }
    let product = now
        .and_then(|i| steps[..=i].iter().rev().find_map(|(s, _)| s.regimen.product.as_ref()))
        .or_else(|| steps.iter().find_map(|(s, _)| s.regimen.product.as_ref()))
        .and_then(|id| view.get(id));
    let current = now.filter(|_| !matches!(status, CourseStatus::Stopped | CourseStatus::Planned)).map(|i| steps[i].0.record.clone());
    Some(CourseView { course: record, status, current, history, product })
}
