//! A summary to hand to a clinician. It reports what is recorded and interprets nothing.
use super::{CourseStatus, RecordView, course_view, dates, doses::join, history::{facts, section_answer}, text};
use crate::model::*;
use std::fmt::Write;

/// Keeps recorded text on one line and stops it from acting as Markdown or HTML.
fn safe(s: &str) -> String {
    let mut out = String::new();
    for c in s.split_whitespace().collect::<Vec<_>>().join(" ").chars() {
        if matches!(c, '\\' | '`' | '*' | '_' | '[' | ']' | '<' | '>' | '#' | '|' | '~') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

struct Page<'a> {
    out: String,
    view: &'a dyn RecordView,
}

impl Page<'_> {
    fn line(&mut self, parts: &[String]) {
        let parts: Vec<_> = parts.iter().filter(|p| !p.is_empty()).map(String::as_str).collect();
        let _ = writeln!(self.out, "- {}", parts.join("; "));
    }

    /// Rule 13: an empty section says why it is empty, and "unknown" when nobody asked.
    fn section(&mut self, title: &str, kind: RecordKind, lines: Vec<Vec<String>>, nothing_now: &str) {
        let _ = writeln!(self.out, "\n## {title}\n");
        if !lines.is_empty() {
            for l in lines {
                self.line(&l);
            }
        } else if !facts(self.view, kind).is_empty() {
            let _ = writeln!(self.out, "{nothing_now}");
        } else {
            let text = match section_answer(kind, self.view) {
                None | Some((Known::NotAsked, _)) => "Unknown: never asked.".to_string(),
                Some((Known::NoneKnown, at)) => format!("None known (asked {}).", text::day_of(at)),
                Some((Known::Declined, at)) => format!("Unknown: preferred not to answer (asked {}).", text::day_of(at)),
                Some((Known::Present, at)) => format!("Reported as present, but no details are recorded (asked {}).", text::day_of(at)),
            };
            let _ = writeln!(self.out, "{text}");
        }
    }

    fn name_of(&self, id: &str) -> Option<String> {
        Some(match self.view.get(id)?.body {
            Body::Provider { value } => value.name,
            Body::Symptom { value } => value.name.text,
            Body::Condition { value } => value.name.text,
            Body::Allergy { value } => value.substance.text,
            Body::LabResult { value } => format!("{} {}", value.test.text, text::result(&value.value)),
            Body::Course { value } => join(value.ingredients),
            Body::Recommendation { value } => value.text.text,
            _ => return None,
        })
    }
    fn names(&self, label: &str, ids: &[Id]) -> String {
        let names: Vec<_> = ids.iter().filter_map(|id| self.name_of(id)).map(|n| safe(&n)).collect();
        if names.is_empty() { String::new() } else { format!("{label} {}", names.join(", ")) }
    }
}

fn opt(label: &str, s: Option<impl AsRef<str>>) -> String {
    s.map_or_else(String::new, |s| format!("{label}{}", safe(s.as_ref())))
}
fn when(label: &str, d: &Option<FuzzyDate>) -> String {
    d.as_ref().map_or_else(String::new, |d| format!("{label}{}", text::date(d)))
}
fn bold(t: &str) -> String {
    format!("**{}**", safe(t))
}
/// Newest first; undated last.
fn newest<T>(mut items: Vec<(Option<FuzzyDate>, T)>) -> Vec<T> {
    items.sort_by_key(|(d, _)| std::cmp::Reverse(d.as_ref().and_then(dates::start).map(|r| r.lo)));
    items.into_iter().map(|(_, t)| t).collect()
}

/// Plain-text Markdown summary for a clinician; allergies first; says "unknown" where not asked.
pub fn clinician_summary(today: &str, view: &dyn RecordView) -> String {
    let mut p = Page { out: String::new(), view };
    let day = dates::date(today).map_or_else(|| "date unknown".into(), |d| d.to_string());
    let _ = writeln!(p.out, "# Health summary\n\nWritten {day} from the person's own records. Values and units are as recorded.");

    let mut allergies = Vec::new();
    let mut implants = Vec::new();
    let (mut conditions, mut symptoms, mut results, mut vaccinations, mut procedures, mut imaging) = (vec![], vec![], vec![], vec![], vec![], vec![]);
    let (mut family, mut habits, mut advice, mut appointments) = (vec![], vec![], vec![], vec![]);
    let list = |k| facts(view, k).into_iter().map(|r| r.body);

    for b in list(RecordKind::Allergy) {
        let Body::Allergy { value: v } = b else { continue };
        let rank = (v.certainty == Certainty::Refuted || v.status == ActiveStatus::Inactive, std::cmp::Reverse(match v.severity {
            Severity::LifeThreatening => 4,
            Severity::Severe => 3,
            Severity::Unknown => 2, // Not known to be harmless.
            Severity::Moderate => 1,
            Severity::Mild => 0,
        }));
        allergies.push((rank, vec![
            bold(&v.substance.text),
            text::words(v.kind),
            opt("reaction: ", v.reaction.map(|t| t.text)),
            format!("severity {}", text::words(v.severity)),
            match v.certainty {
                Certainty::Suspected => "suspected".into(),
                Certainty::Confirmed => "confirmed".into(),
                Certainty::Refuted => "RULED OUT".into(),
                Certainty::Unknown => "certainty unknown".into(),
            },
            if v.status == ActiveStatus::Inactive { "no longer active".into() } else { String::new() },
            when("first seen ", &v.first_seen),
        ]));
    }
    allergies.sort_by_key(|a| a.0);
    p.section("Allergies and bad reactions", RecordKind::Allergy, allergies.into_iter().map(|a| a.1).collect(), "");

    let (mut now, mut past) = (vec![], vec![]);
    for r in facts(view, RecordKind::Course) {
        let (Some(c), Body::Course { value: course }) = (course_view(&r.envelope.id, today, view), r.body) else { continue };
        let regimens: Vec<Regimen> = c.history.iter().filter_map(|r| match &r.body {
            Body::Regimen { value } => Some(value.clone()),
            _ => None,
        }).collect();
        let current = c.current.as_ref().and_then(|r| match &r.body {
            Body::Regimen { value } => Some(value.clone()),
            _ => None,
        });
        let brand = c.product.and_then(|r| match r.body {
            Body::Product { value } => value.brand.map(|b| b.text),
            _ => None,
        });
        let mut line = vec![format!("{}{}", bold(&join(course.ingredients)), brand.map_or_else(String::new, |b| format!(" ({})", safe(&b))))];
        line.push(match c.status {
            CourseStatus::Unknown => "not clear whether it is being taken".into(),
            s => text::words(s),
        });
        if c.status != CourseStatus::Paused && let Some(r) = current.as_ref().or(regimens.first().filter(|_| c.status == CourseStatus::Planned)) {
            line.push(safe(&text::regimen(r)));
            line.push(opt("instructions: ", r.instructions.as_ref().map(|t| &t.text)));
        }
        line.push(p.names("for", &course.reasons));
        for r in &regimens {
            let why = [opt("", r.reason.as_ref()), p.names("because of", &r.because_of)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(", ");
            line.push(format!("{} {}{}", text::change(r.change), text::date(&r.effective_from), if why.is_empty() { why } else { format!(" ({why})") }));
        }
        if c.status == CourseStatus::Stopped { past.push(line) } else { now.push(line) }
    }
    p.section("Current medicines", RecordKind::Course, now, "No current medicine is recorded.");
    if !past.is_empty() {
        p.section("Past medicines", RecordKind::Course, past, "");
    }

    for b in list(RecordKind::Condition) {
        let Body::Condition { value: v } = b else { continue };
        conditions.push((v.began.clone(), vec![bold(&v.name.text), text::words(v.status), opt("", v.body_site.map(|t| t.text)), when("began ", &v.began), when("ended ", &v.ended)]));
    }
    p.section("Conditions", RecordKind::Condition, newest(conditions), "");
    for b in list(RecordKind::Symptom) {
        let Body::Symptom { value: v } = b else { continue };
        symptoms.push((v.began.clone(), vec![bold(&v.name.text), opt("", v.body_site.map(|t| t.text)), when("began ", &v.began), when("ended ", &v.ended), opt("pattern: ", v.pattern), p.names("person suspects", &v.suspected_causes)]));
    }
    p.section("Symptoms", RecordKind::Symptom, newest(symptoms), "");
    for b in list(RecordKind::LabResult) {
        let Body::LabResult { value: v } = b else { continue };
        results.push((v.taken_at.clone(), vec![
            format!("{}: {}", bold(&v.test.text), safe(&text::result(&v.value))),
            opt("lab's range ", v.reference_range),
            v.flag.map_or_else(String::new, |f| format!("marked {} by the lab", text::words(f))),
            when("taken ", &v.taken_at),
            if v.taken_at.is_none() { when("reported ", &v.reported_at) } else { String::new() },
        ]));
    }
    p.section("Results", RecordKind::LabResult, newest(results), "");
    for b in list(RecordKind::Imaging) {
        let Body::Imaging { value: v } = b else { continue };
        imaging.push((Some(v.happened_at.clone()), vec![bold(&v.kind.text), opt("", v.body_site.map(|t| t.text)), text::date(&v.happened_at), opt("conclusion: ", v.conclusion.map(|t| t.text))]));
    }
    p.section("Imaging", RecordKind::Imaging, newest(imaging), "");
    for b in list(RecordKind::Procedure) {
        let Body::Procedure { value: v } = b else { continue };
        procedures.push((Some(v.happened_at.clone()), vec![bold(&v.name.text), opt("", v.body_site.map(|t| t.text)), text::date(&v.happened_at), opt("outcome: ", v.outcome), opt("complications: ", v.complications)]));
    }
    p.section("Procedures", RecordKind::Procedure, newest(procedures), "");
    for b in list(RecordKind::Implant) {
        let Body::Implant { value: v } = b else { continue };
        implants.push(vec![bold(&v.name.text), opt("model ", v.model), opt("serial ", v.serial), opt("", v.body_site.map(|t| t.text)), when("placed ", &v.placed_at), when("REMOVED ", &v.removed_at)]);
    }
    p.section("Implants and devices", RecordKind::Implant, implants, "");
    for b in list(RecordKind::Vaccination) {
        let Body::Vaccination { value: v } = b else { continue };
        vaccinations.push((Some(v.given_at.clone()), vec![bold(&v.vaccine.text), v.dose_number.map_or_else(String::new, |n| format!("dose {n}")), text::date(&v.given_at), opt("lot ", v.lot), opt("", v.country)]));
    }
    p.section("Vaccinations", RecordKind::Vaccination, newest(vaccinations), "");
    for b in list(RecordKind::FamilyHistory) {
        let Body::FamilyHistory { value: v } = b else { continue };
        let known = match v.status {
            Known::Present => "yes",
            Known::NoneKnown => "not known to have it",
            Known::NotAsked => "unknown: never asked",
            Known::Declined => "unknown: preferred not to answer",
        };
        family.push(vec![format!("{}: {}", safe(&v.relation), bold(&v.condition.text)), known.into(), v.age_at_onset.map_or_else(String::new, |a| format!("from age {a}"))]);
    }
    p.section("Family history", RecordKind::FamilyHistory, family, "");
    for b in list(RecordKind::Habit) {
        let Body::Habit { value: v } = b else { continue };
        habits.push(vec![bold(&v.kind.text), opt("", v.amount), when("from ", &v.from), when("until ", &v.until)]);
    }
    p.section("Habits", RecordKind::Habit, habits, "");

    // Plans are not facts about the person, so an empty list is simply left out.
    for b in list(RecordKind::Recommendation) {
        let Body::Recommendation { value: v } = b else { continue };
        if matches!(v.status, RecommendationStatus::Open | RecommendationStatus::Planned) {
            advice.push(vec![safe(&v.text.text), text::words(v.status), when("due ", &v.due), v.given_by.map_or_else(String::new, |id| p.names("from", &[id])), p.names("conflicts with", &v.conflicts_with)]);
        }
    }
    if !advice.is_empty() {
        p.section("Open advice", RecordKind::Recommendation, advice, "");
    }
    for b in list(RecordKind::Appointment) {
        let Body::Appointment { value: v } = b else { continue };
        if matches!(v.status, AppointmentStatus::ToBook | AppointmentStatus::Booked) {
            let questions: Vec<_> = v.questions.iter().filter(|q| q.answer.is_none()).map(|q| safe(&q.question)).collect();
            appointments.push(vec![text::words(v.kind), text::words(v.status), when("", &v.planned_for), v.provider.map_or_else(String::new, |id| p.names("with", &[id])), if questions.is_empty() { String::new() } else { format!("questions: {}", questions.join(" / ")) }]);
        }
    }
    if !appointments.is_empty() {
        p.section("Planned appointments", RecordKind::Appointment, appointments, "");
    }
    p.out
}
