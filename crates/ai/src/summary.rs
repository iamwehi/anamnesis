//! A short brief before a visit. Allergies, medicines, questions and warning signs are written here from
//! the records; the model only words recent changes, symptoms and open advice.
use crate::answer::{RULES, Statement, check, parse, statements};
use crate::model::{ChatRequest, Model, Task};
use crate::retrieve::{Facts, date_of, is_allergy, select};
use crate::text::{nonce, one_line, quoted};
use crate::{AiError, Answer, Result, dates};
use anamnesis_core::model::*;
use anamnesis_core::rules::{CourseStatus, course_view, section_known, symptom_stats};
use serde::Deserialize;
use serde_json::json;

/// How far back "recent" goes.
const RECENT_DAYS: i64 = 180;
const SYMPTOM_DAYS: i64 = 90;

#[derive(Deserialize)]
struct Reply {
    changes: Vec<Statement>,
    symptoms: Vec<Statement>,
    advice: Vec<Statement>,
}

fn quantity(q: &Quantity) -> String {
    let sign = match q.comparator {
        None => "",
        Some(Comparator::Less) => "<",
        Some(Comparator::LessOrEqual) => "≤",
        Some(Comparator::Greater) => ">",
        Some(Comparator::GreaterOrEqual) => "≥",
    };
    let unit = if q.unit.trim() == "1" { "" } else { q.unit.trim() };
    format!("{sign}{} {unit}", q.value).trim_end().to_string()
}

#[derive(Default)]
struct Brief {
    text: String,
    cites: Vec<Id>,
}
impl Brief {
    fn heading(&mut self, title: &str) {
        if !self.text.is_empty() {
            self.text.push('\n');
        }
        self.text.push_str(title);
        self.text.push('\n');
    }
    fn line(&mut self, line: &str) {
        for part in line.lines() {
            self.text.push_str(&format!("- {part}\n"));
        }
    }
    fn cite(&mut self, id: &str) {
        if !self.cites.iter().any(|c| c == id) {
            self.cites.push(id.into());
        }
    }
}

pub async fn visit_summary(model: &dyn Model, appointment: Option<&str>, records: &[Record], today: &str) -> Result<Answer> {
    let facts = Facts::new(records);
    let bad_day = || AiError::BadInput("today must be YYYY-MM-DD".into());
    let since = dates::minus_days(today, RECENT_DAYS).ok_or_else(bad_day)?;
    let since_symptoms = dates::minus_days(today, SYMPTOM_DAYS).ok_or_else(bad_day)?;
    let appointment = match appointment {
        None => None,
        Some(id) => match facts.find(id).map(|r| (r, &r.body)) {
            Some((r, Body::Appointment { value })) => Some((r, value)),
            _ => return Err(AiError::BadInput("that appointment is not in the confirmed records".into())),
        },
    };
    let mut brief = Brief::default();
    if let Some((r, _)) = appointment {
        brief.cite(&r.envelope.id);
    }
    allergies(&facts, &mut brief);
    medicines(&facts, today, &mut brief);

    // What the model words, chosen by date and status. "2026-06" counts as recent from 2026-06-20.
    let recent = |r: &Record, from: &str| date_of(&r.body).is_some_and(|d| d.get(..from.len()).unwrap_or(d) >= &from[..d.len().min(from.len())]);
    let mut wanted: Vec<usize> = appointment.iter().filter_map(|(r, _)| facts.index(&r.envelope.id)).collect();
    let mut warnings = vec![];
    let mut has_material = false;
    for (i, r) in facts.all.iter().enumerate() {
        let (take, material) = match &r.body {
            Body::Regimen { .. } => (recent(r, &since), true),
            Body::Symptom { value } => (value.ended.is_none(), true),
            Body::Condition { value } => (matches!(value.status, ConditionStatus::Active | ConditionStatus::Suspected | ConditionStatus::Unknown), false),
            Body::Recommendation { value } if !matches!(value.status, RecommendationStatus::Open | RecommendationStatus::Planned) => (false, false),
            Body::Recommendation { value } if value.kind == RecommendationKind::ReturnIf => {
                warnings.push((r, value));
                (false, false)
            }
            Body::Recommendation { .. } => (true, true),
            Body::SymptomEntry { .. } => (recent(r, &since_symptoms), false),
            Body::Visit { .. } => (recent(r, &since), false),
            _ => (false, false),
        };
        if take {
            has_material |= material;
            wanted.push(i);
        }
    }
    let mut complete = true;
    if has_material {
        let selection = select(&facts, "", &wanted);
        complete = !selection.left_out;
        let nonce = nonce()?;
        let schema = json!({
            "type": "object",
            "properties": { "changes": statements(), "symptoms": statements(), "advice": statements() },
            "required": ["changes", "symptoms", "advice"], "additionalProperties": false,
        });
        let request = ChatRequest {
            task: Task::Answer,
            system: format!(
                "{RULES}\n\nWrite notes that the person can read before a visit to a clinician, in the main language of the records. The app itself adds allergies, the list of current medicines, severity scores, warning signs and the person's questions: leave those out.\n\
                 - changes: each medicine change since {since}, with its date and the recorded reason, oldest first.\n\
                 - symptoms: each ongoing symptom, when it began and what was logged about it since {since_symptoms}, such as triggers.\n\
                 - advice: each recommendation that is open or planned, and what was planned for it.\n\
                 Use at most six statements in each list, one fact in each. Use an empty list when there is nothing."
            ),
            user: format!("=== records {nonce} ===\n{}\n=== end of records {nonce} ===\n\nToday is {today}.", selection.prompt()),
            image: None,
            schema: Some(("brief", schema)),
        };
        let reply: Reply = parse(&model.chat(request).await?)?;
        let sections = [
            ("Recent medicine changes", reply.changes, vec![]),
            ("Symptoms", reply.symptoms, severities(&facts, &since_symptoms, today)),
            ("Open advice", reply.advice, vec![]),
        ];
        for (title, list, scores) in sections {
            let checked = check(&selection, list);
            complete &= !checked.removed;
            if checked.lines.is_empty() && scores.is_empty() {
                continue;
            }
            brief.heading(title);
            checked.lines.iter().for_each(|l| brief.line(l));
            checked.cites.iter().for_each(|c| brief.cite(c));
            for (id, line) in scores {
                brief.line(&line);
                brief.cite(&id);
            }
        }
    }
    if !warnings.is_empty() {
        brief.heading("When to come back, as recorded");
        for (r, value) in warnings {
            brief.line(&quoted(&value.text.text));
            brief.cite(&r.envelope.id);
        }
    }
    let questions: Vec<_> = appointment.iter().flat_map(|(_, a)| &a.questions).filter(|q| q.answer.is_none()).collect();
    if !questions.is_empty() {
        brief.heading("Your questions");
        questions.iter().for_each(|q| brief.line(&one_line(&q.question)));
    }
    let supported = !brief.cites.is_empty();
    Ok(Answer { text: brief.text.trim_end().to_string(), cites: brief.cites, complete, supported })
}

fn allergies(facts: &Facts, brief: &mut Brief) {
    brief.heading("Allergies and bad reactions");
    let mut any = false;
    for r in &facts.all {
        let Body::Allergy { value: a } = &r.body else { continue };
        if a.status == ActiveStatus::Inactive || a.certainty == Certainty::Refuted {
            continue;
        }
        let reaction = a.reaction.as_ref().map(|r| format!(": {}", r.text)).unwrap_or_default();
        let kind = match a.kind {
            ReactionKind::Allergy => "allergy",
            ReactionKind::Intolerance => "intolerance",
            ReactionKind::SideEffect => "side effect",
        };
        let severity = match a.severity {
            Severity::Mild => ", mild",
            Severity::Moderate => ", moderate",
            Severity::Severe => ", severe",
            Severity::LifeThreatening => ", life-threatening",
            Severity::Unknown => "",
        };
        let certainty = match a.certainty {
            Certainty::Suspected => ", suspected",
            Certainty::Unknown => ", certainty not stated",
            Certainty::Confirmed | Certainty::Refuted => "",
        };
        brief.line(&one_line(&format!("{}{reaction} ({kind}{severity}{certainty})", a.substance.text)));
        brief.cite(&r.envelope.id);
        any = true;
    }
    if !any {
        // Rule 13: unknown is not none.
        brief.line(match section_known(RecordKind::Allergy, facts) {
            Known::NoneKnown => "None known.",
            Known::Declined => "Unknown: you chose not to say.",
            Known::Present => "None active.",
            Known::NotAsked => "Unknown: not recorded yet.",
        });
        facts.all.iter().filter(|r| is_allergy(r)).for_each(|r| brief.cite(&r.envelope.id));
    }
}

fn medicines(facts: &Facts, today: &str, brief: &mut Brief) {
    brief.heading("Current medicines");
    let mut any = false;
    for r in &facts.all {
        let Body::Course { value: course } = &r.body else { continue };
        let Some(view) = course_view(&r.envelope.id, today, facts) else { continue };
        let paused = match view.status {
            CourseStatus::Active => false,
            CourseStatus::Paused => true,
            CourseStatus::Planned | CourseStatus::Stopped | CourseStatus::Unknown => continue,
        };
        let mut line = course.ingredients.iter().map(|i| i.text.as_str()).collect::<Vec<_>>().join(" + ");
        if paused {
            line.push_str(" (paused)");
        }
        if let Some(regimen) = &view.current
            && let Body::Regimen { value: g } = &regimen.body
        {
            if !paused {
                line.push_str(&g.dose.as_ref().map_or(": dose not recorded".into(), |d| format!(": {}", quantity(d))));
                if let Some(words) = &g.instructions {
                    line.push_str(&format!(", {}", quoted(&words.text)));
                }
            }
            if let Some(from) = &g.effective_from.start {
                line.push_str(&format!(", since {from}"));
            }
            brief.cite(&regimen.envelope.id);
        }
        brief.line(&one_line(&line));
        brief.cite(&r.envelope.id);
        any = true;
    }
    if !any {
        brief.line(match section_known(RecordKind::Course, facts) {
            Known::NoneKnown => "None.",
            Known::Present => "None active.",
            Known::NotAsked | Known::Declined => "Unknown: not recorded yet.",
        });
    }
}

/// Severity from the entries, with how many days were logged (rule 21).
fn severities(facts: &Facts, from: &str, today: &str) -> Vec<(Id, String)> {
    let mut out = vec![];
    for r in &facts.all {
        let Body::Symptom { value: s } = &r.body else { continue };
        if s.ended.is_some() {
            continue;
        }
        let stats = symptom_stats(&r.envelope.id, from, today, facts);
        if let (Some(average), Some(worst)) = (stats.average, stats.worst) {
            let line = format!(
                "{}: average severity {average:.1} and worst {worst} out of 10, logged on {} of the last {} days",
                s.name.text, stats.days_logged, stats.days_in_range
            );
            out.push((r.envelope.id.clone(), one_line(&line)));
        }
    }
    out
}
