//! `validate`: everything that can be checked about one new version without I/O.
//! Messages never repeat what a record says, because they may be logged.
use super::{RecordView, Violation, dates, history::{facts, section_known}, refs::links, terms::same_ingredients, timeline::regimens_of};
use crate::model::*;
use std::cmp::Ordering;
use std::collections::HashSet;

/// 0 marks a plain input error.
const INPUT: u8 = 0;
/// The server stores no larger blob.
const MAX_FILE: u64 = 64 * 1024 * 1024;

struct Check<'a> {
    found: Vec<Violation>,
    view: &'a dyn RecordView,
    /// Confirmed versions must be complete; proposals may still have gaps.
    confirmed: bool,
}

/// Check one new version. `replaces` is the version named by `previous`. An agent may only write `Proposed` (rule 10).
///
/// - A link to a record that is not a fact yet is accepted in a proposal and refused in a confirmed
///   version, so the user confirms a course before its regimen. See `missing_references`.
/// - `rejected` and `entered_in_error` versions are checked for history only: a broken record can
///   always be removed.
pub fn validate(new: &Record, replaces: Option<&Record>, author: AuthorKind, view: &dyn RecordView) -> Result<(), Vec<Violation>> {
    let state = new.envelope.state;
    let mut c = Check { found: Vec::new(), view, confirmed: state == RecordState::Confirmed };
    c.envelope(&new.envelope);
    c.history(new, replaces);
    c.trust(new, replaces, author);
    if matches!(state, RecordState::Proposed | RecordState::Confirmed) {
        c.links(new, replaces);
        c.body(new, replaces);
    }
    if c.found.is_empty() { Ok(()) } else { Err(c.found) }
}

fn is_uuid_v4(s: &str) -> bool {
    s.len() == 36
        && s.bytes().enumerate().all(|(i, b)| match i {
            8 | 13 | 18 | 23 => b == b'-',
            14 => b == b'4',
            19 => matches!(b, b'8' | b'9' | b'a' | b'b'),
            _ => matches!(b, b'0'..=b'9' | b'a'..=b'f'),
        })
}

impl Check<'_> {
    fn add(&mut self, rule: u8, field: impl Into<String>, message: impl Into<String>) {
        self.found.push(Violation { rule, field: Some(field.into()), message: message.into() });
    }
    fn ensure(&mut self, ok: bool, rule: u8, field: &str, message: &str) {
        if !ok {
            self.add(rule, field, message);
        }
    }

    // --- Envelope and history ---

    fn envelope(&mut self, e: &Envelope) {
        for (field, id) in [("id", &e.id), ("version_id", &e.version_id), ("recorded_by", &e.recorded_by)] {
            self.uuid(field, id);
        }
        if let Some(id) = &e.previous {
            self.uuid("previous", id);
        }
        self.moment("recorded_at", e.recorded_at);
        self.moment("first_recorded_at", e.first_recorded_at);
        if let Some(x) = e.source.confidence {
            self.ensure((0.0..=1.0).contains(&x), INPUT, "source.confidence", "must be between 0 and 1");
        }
        self.unique("documents", &e.documents);
    }

    fn history(&mut self, new: &Record, replaces: Option<&Record>) {
        let e = &new.envelope;
        let Some(old) = replaces else {
            self.ensure(e.version == 1, 1, "version", "the first version is number 1");
            self.ensure(e.first_recorded_at == e.recorded_at, 1, "first_recorded_at", "the first version is recorded when the record is");
            self.ensure(e.previous.is_none(), 1, "previous", "the version this one replaces was not found");
            self.ensure(self.view.get(&e.id).is_none(), 3, "previous", "this record already exists; a change must name the version it replaces");
            self.ensure(e.state != RecordState::EnteredInError, 2, "state", "only an existing record can be marked as a mistake");
            self.ensure(e.state != RecordState::Rejected, 10, "state", "only an existing proposal can be rejected");
            return;
        };
        let o = &old.envelope;
        self.ensure(e.id == o.id, 1, "id", "a new version keeps the record's ID");
        self.ensure(e.previous.as_ref() == Some(&o.version_id), 3, "previous", "this was based on a version that is no longer the current one");
        self.ensure(o.version.checked_add(1) == Some(e.version), 1, "version", "each version number is one higher than the last");
        self.ensure(e.first_recorded_at == o.first_recorded_at, 1, "first_recorded_at", "a new version keeps the time the record was first written");
        self.ensure(e.version_id != o.version_id, 1, "version_id", "a new version needs its own ID");
        self.ensure(new.body.kind() == old.body.kind(), 1, "body", "a record cannot change into another kind");
    }

    fn trust(&mut self, new: &Record, replaces: Option<&Record>, author: AuthorKind) {
        let e = &new.envelope;
        if author == AuthorKind::Agent {
            self.ensure(e.state == RecordState::Proposed, 10, "state", "an agent can only propose; the user confirms on their own device");
            self.ensure(replaces.is_none_or(|o| o.envelope.collection == e.collection), 10, "collection", "an agent cannot move a record to another collection");
        }
        let scan = e.source.kind == SourceKind::AiScan;
        self.ensure(!(scan && self.confirmed && replaces.is_none()), 10, "state", "a scan is saved as a proposal first, then confirmed by the user");
        // A document record is the scan itself.
        if scan && matches!(e.state, RecordState::Proposed | RecordState::Confirmed) && new.body.kind() != RecordKind::Document {
            self.ensure(!e.documents.is_empty(), 11, "documents", "a record made from a scan must name the scanned document");
        }
        let Some(old) = replaces.filter(|_| self.confirmed) else { return };
        let o = &old.envelope;
        // Accepting a proposal, as opposed to the user writing their own version over it.
        let accepting = o.state == RecordState::Proposed && (e.source.kind == o.source.kind || new.body == old.body);
        let was_scan = o.state == RecordState::Confirmed && o.source.kind == SourceKind::AiScan;
        if accepting {
            self.ensure(e.source.kind == o.source.kind && e.source.person == o.source.person, 11, "source", "accepting a proposal keeps where it came from");
        }
        if accepting || was_scan {
            self.ensure(o.documents.iter().all(|d| e.documents.contains(d)), 11, "documents", "the documents behind this record must be kept");
        }
        if o.source.kind == SourceKind::AiScan && (accepting || was_scan) {
            let dropped = |x: &Option<Term>, y: &Option<Term>| x.is_some() && y.is_none();
            let lost = match (&old.body, &new.body) {
                (Body::Regimen { value: x }, Body::Regimen { value: y }) => dropped(&x.instructions, &y.instructions),
                (Body::Visit { value: x }, Body::Visit { value: y }) => dropped(&x.summary, &y.summary),
                (Body::Imaging { value: x }, Body::Imaging { value: y }) => dropped(&x.report, &y.report),
                (Body::Document { value: x }, Body::Document { value: y }) => x.text.is_some() && y.text.is_none(),
                _ => false,
            };
            self.ensure(!lost, 11, "body", "the original text from the document must be kept");
        }
    }

    fn links(&mut self, new: &Record, replaces: Option<&Record>) {
        // A link that was fine when confirmed stays fine if its target is later marked as a mistake.
        let known: HashSet<&Id> = replaces
            .filter(|o| o.envelope.state == RecordState::Confirmed)
            .map(|o| links(o).into_iter().map(|l| l.id).collect())
            .unwrap_or_default();
        for link in links(new) {
            if !is_uuid_v4(link.id) {
                self.add(INPUT, link.field, "is not a valid ID");
            } else if link.id == &new.envelope.id {
                self.add(INPUT, link.field, "a record cannot point to itself");
            } else {
                match self.view.get(link.id) {
                    Some(target) if !link.kinds.is_empty() && !link.kinds.contains(&target.body.kind()) => {
                        self.add(INPUT, link.field, "points to the wrong kind of record");
                    }
                    None if self.confirmed && !known.contains(link.id) => {
                        self.add(INPUT, link.field, "points to a record that does not exist or is not confirmed yet");
                    }
                    _ => {}
                }
            }
        }
    }

    // --- Small values ---

    fn uuid(&mut self, field: &str, id: &str) {
        self.ensure(is_uuid_v4(id), INPUT, field, "is not a valid ID (a lowercase version 4 UUID)");
    }
    fn moment(&mut self, field: &str, at: Timestamp) {
        self.ensure(dates::from_ms(at).is_some(), INPUT, field, "is not a valid time");
    }
    fn text(&mut self, field: &str, s: &str) {
        self.ensure(!s.trim().is_empty(), INPUT, field, "must not be empty");
    }
    fn unique<T: Eq + std::hash::Hash>(&mut self, field: &str, items: &[T]) {
        let mut seen = HashSet::new();
        self.ensure(items.iter().all(|x| seen.insert(x)), INPUT, field, "lists something twice");
    }
    fn language(&mut self, field: &str, s: &str) {
        let mut parts = s.split('-');
        let main = parts.next().is_some_and(|p| (2..=3).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphabetic()));
        let rest = parts.all(|p| (1..=8).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_alphanumeric()));
        self.ensure(main && rest, INPUT, field, "is not a language code");
    }
    fn country(&mut self, s: &Option<String>) {
        let ok = s.as_ref().is_none_or(|s| s.len() == 2 && s.bytes().all(|b| b.is_ascii_uppercase()));
        self.ensure(ok, INPUT, "country", "is not a two-letter country code");
    }
    fn code(&mut self, field: &str, c: &Code) {
        let known = ["atc", "rxnorm", "loinc", "snomed", "icd10"].contains(&c.system.as_str());
        self.ensure(known || c.system.contains(':'), INPUT, &format!("{field}.system"), "must be atc, rxnorm, loinc, snomed, icd10 or a URI");
        self.ensure(!c.code.is_empty() && !c.code.contains(char::is_whitespace), INPUT, &format!("{field}.code"), "is not a code");
    }
    fn term(&mut self, field: &str, t: &Term) {
        self.text(field, &t.text);
        if let Some(l) = &t.language {
            self.language(&format!("{field}.language"), l);
        }
        for c in &t.codes {
            self.code(&format!("{field}.codes"), c);
        }
    }
    fn terms<'t>(&mut self, field: &str, ts: impl IntoIterator<Item = &'t Term>) {
        for t in ts {
            self.term(field, t);
        }
    }
    fn quantity(&mut self, rule: u8, field: &str, q: &Quantity) {
        self.ensure(dates::is_decimal(&q.value), rule, &format!("{field}.value"), "is not one exact number; leave it empty if it cannot be read");
        self.ensure(!q.unit.trim().is_empty(), rule, &format!("{field}.unit"), "a number needs its unit");
    }
    /// Rule 5: a dose is one exact positive amount with a unit, or empty.
    fn dose(&mut self, field: &str, q: &Quantity) {
        self.quantity(5, field, q);
        self.ensure(q.unit.trim() != "1", 5, &format!("{field}.unit"), "a dose needs a real unit, such as mg or tablet");
        self.ensure(q.comparator.is_none(), 5, field, "a dose is an exact amount, not a limit");
        self.ensure(!dates::is_decimal(&q.value) || dates::is_positive(&q.value), 5, field, "a dose is more than zero");
    }
    fn date(&mut self, field: &str, d: &FuzzyDate) {
        if let Some(problem) = dates::problem(d) {
            self.add(INPUT, field, problem);
        }
    }
    fn dates<'d>(&mut self, field: &str, d: impl IntoIterator<Item = &'d FuzzyDate>) {
        for d in d {
            self.date(field, d);
        }
    }
    fn period(&mut self, from: (&str, &Option<FuzzyDate>), to: (&str, &Option<FuzzyDate>)) {
        self.dates(from.0, from.1);
        self.dates(to.0, to.1);
        if let (Some(a), Some(b)) = (from.1, to.1) {
            self.ensure(!dates::surely_before(b, a), INPUT, to.0, "is before it began");
        }
    }
    fn device(&mut self, d: &DeviceInfo) {
        self.text("device", &format!("{}{}", d.maker, d.model));
    }
    fn times(&mut self, field: &str, times: &[String]) {
        self.ensure(times.iter().all(|t| dates::time(t).is_some()), INPUT, field, "times are written HH:MM, from 00:00 to 23:59");
        self.unique(field, times);
    }

    fn schedule(&mut self, field: &str, s: &Schedule) {
        let at_least_one = |c: &mut Self, n: u32, what: &str| c.ensure(n > 0, INPUT, field, what);
        match &s.kind {
            ScheduleKind::Once { time } => {
                self.times(field, time.as_slice());
                let more = matches!(s.end, Some(ScheduleEnd::AfterDoses { doses }) if doses > 1);
                self.ensure(!more, 6, field, "once means one planned intake; anything more needs a new regimen");
            }
            ScheduleKind::Daily { times, meals } => {
                self.times(field, times);
                self.unique(field, meals);
                self.ensure(times.is_empty() || meals.is_empty(), INPUT, field, "use times or meals, not both, or each dose would be planned twice");
            }
            ScheduleKind::IntervalHours { every } => at_least_one(self, *every, "the interval must be at least 1"),
            ScheduleKind::IntervalDays { every, times } => {
                at_least_one(self, *every, "the interval must be at least 1");
                self.times(field, times);
            }
            ScheduleKind::Weekly { days, times } => {
                self.ensure(!days.is_empty(), INPUT, field, "a weekly schedule needs at least one day");
                self.unique(field, days);
                self.times(field, times);
            }
            ScheduleKind::Cycle { days_on, days_off, times } => {
                at_least_one(self, *days_on, "a cycle needs days on");
                at_least_one(self, *days_off, "a cycle needs days off");
                self.times(field, times);
            }
            ScheduleKind::Steps { steps, times } => {
                self.ensure(!steps.is_empty(), INPUT, field, "a taper needs at least one step");
                for step in steps {
                    self.dose(&format!("{field}.steps"), &step.dose);
                    at_least_one(self, step.days, "each step lasts at least one day");
                }
                self.times(field, times);
            }
            ScheduleKind::AsNeeded { daily_maximum, minimum_gap_hours, .. } => {
                if let Some(q) = daily_maximum {
                    self.dose(&format!("{field}.daily_maximum"), q);
                }
                if let Some(n) = minimum_gap_hours {
                    at_least_one(self, *n, "the gap must be at least one hour");
                }
            }
        }
        match &s.end {
            Some(ScheduleEnd::On { date }) => self.ensure(dates::date(date).is_some(), INPUT, field, "the end is not a real date"),
            Some(ScheduleEnd::AfterDays { days: n } | ScheduleEnd::AfterDoses { doses: n }) => at_least_one(self, *n, "the end must be after at least one"),
            None => {}
        }
    }

    // --- Each kind of record ---

    fn body(&mut self, new: &Record, replaces: Option<&Record>) {
        let id = &new.envelope.id;
        match &new.body {
            Body::Product { value: v } => {
                self.terms("brand", &v.brand);
                for i in &v.ingredients {
                    self.term("ingredients", &i.name);
                    if let Some(q) = &i.strength {
                        self.quantity(INPUT, "ingredients.strength", q);
                    }
                }
                self.ensure(v.brand.is_some() || !v.ingredients.is_empty(), INPUT, "brand", "a product needs a brand or an active ingredient");
                self.country(&v.country);
            }
            Body::Course { value: v } => {
                self.ensure(!v.ingredients.is_empty(), INPUT, "ingredients", "a course needs its medicine");
                self.terms("ingredients", &v.ingredients);
            }
            Body::Regimen { value: v } => self.regimen(new, v, replaces),
            Body::Intake { value: v } => self.intake(id, v),
            Body::Provider { value: v } => {
                self.text("name", &v.name);
                self.terms("specialty", &v.specialty);
                for l in &v.languages {
                    self.language("languages", l);
                }
            }
            Body::Appointment { value: v } => {
                self.dates("planned_for", &v.planned_for);
                for q in &v.questions {
                    self.text("questions", &q.question);
                }
            }
            Body::Visit { value: v } => {
                self.terms("summary", &v.summary);
                self.period(("happened_at", &Some(v.happened_at.clone())), ("ended_at", &v.ended_at));
            }
            Body::Recommendation { value: v } => {
                self.term("text", &v.text);
                self.dates("due", &v.due);
                if let Some(s) = &v.repeats {
                    self.schedule("repeats", s);
                }
            }
            Body::Allergy { value: v } => {
                self.term("substance", &v.substance);
                self.terms("reaction", &v.reaction);
                self.dates("first_seen", &v.first_seen);
            }
            Body::Condition { value: v } => {
                self.term("name", &v.name);
                self.terms("body_site", &v.body_site);
                self.period(("began", &v.began), ("ended", &v.ended));
            }
            Body::Symptom { value: v } => {
                self.term("name", &v.name);
                self.terms("body_site", &v.body_site);
                self.period(("began", &v.began), ("ended", &v.ended));
                if let Some(s) = &v.check_in {
                    self.schedule("check_in", s);
                }
            }
            Body::SymptomEntry { value: v } => {
                self.date("happened_at", &v.happened_at);
                self.ensure(v.severity.is_none_or(|s| s <= 10), INPUT, "severity", "goes from 0 to 10");
                self.ensure(!(v.severity == Some(0) && v.count.is_some_and(|n| n > 0)), 20, "severity", "0 means the symptom was absent, so it cannot have been counted");
                self.terms("triggers", &v.triggers);
            }
            Body::LabResult { value: v } => {
                self.term("test", &v.test);
                match &v.value {
                    ResultValue::Number { quantity } => self.quantity(INPUT, "value", quantity),
                    ResultValue::Coded { code } => self.code("value", code),
                    ResultValue::Text { text } => self.text("value", text),
                    ResultValue::Positive | ResultValue::Negative => {}
                }
                self.period(("taken_at", &v.taken_at), ("reported_at", &v.reported_at));
                if let Some(panel) = &v.panel {
                    self.uuid("panel", panel);
                }
            }
            Body::Measurement { value: v } => {
                self.term("kind", &v.kind);
                self.quantity(INPUT, "value", &v.value);
                self.date("happened_at", &v.happened_at);
                if let Some(d) = &v.device {
                    self.device(d);
                }
            }
            Body::Vaccination { value: v } => {
                self.term("vaccine", &v.vaccine);
                self.terms("targets", &v.targets);
                self.date("given_at", &v.given_at);
                self.ensure(v.dose_number != Some(0), INPUT, "dose_number", "starts at 1");
                self.country(&v.country);
            }
            Body::Procedure { value: v } => {
                self.term("name", &v.name);
                self.terms("body_site", &v.body_site);
                self.date("happened_at", &v.happened_at);
            }
            Body::Imaging { value: v } => {
                self.term("kind", &v.kind);
                self.terms("body_site", &v.body_site);
                self.terms("report", &v.report);
                self.terms("conclusion", &v.conclusion);
                self.date("happened_at", &v.happened_at);
            }
            Body::Implant { value: v } => {
                self.term("name", &v.name);
                self.terms("body_site", &v.body_site);
                self.period(("placed_at", &v.placed_at), ("removed_at", &v.removed_at));
            }
            Body::FamilyHistory { value: v } => {
                self.text("relation", &v.relation);
                self.term("condition", &v.condition);
                self.ensure(v.age_at_onset.is_none_or(|a| a <= 130), INPUT, "age_at_onset", "is not a likely age");
            }
            Body::Habit { value: v } => {
                self.term("kind", &v.kind);
                self.period(("from", &v.from), ("until", &v.until));
            }
            Body::SectionStatus { value: v } => {
                self.moment("asked_at", v.asked_at);
                let contradicts = v.known == Known::NoneKnown && section_known(v.section, self.view) == Known::Present && !facts(self.view, v.section).is_empty();
                self.ensure(!contradicts, 13, "known", "this section already has records, so it cannot be marked as having none");
            }
            Body::Document { value: v } => {
                self.text("kind", &v.kind);
                self.period(("issued_at", &v.issued_at), ("expires_at", &v.expires_at));
                if let Some(l) = &v.language {
                    self.language("language", l);
                }
                self.ensure(v.pages != Some(0), INPUT, "pages", "starts at 1");
                for f in &v.files {
                    self.uuid("files.blob_id", &f.blob_id);
                    self.ensure(f.sha256.len() == 64 && f.sha256.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')), INPUT, "files.sha256", "is not a SHA-256 in lowercase hexadecimal");
                    self.ensure((1..=MAX_FILE).contains(&f.size), INPUT, "files.size", "must be from 1 byte to 64 MiB");
                    self.ensure(f.media_type.split_once('/').is_some_and(|(a, b)| !a.is_empty() && !b.is_empty()), INPUT, "files.media_type", "is not a media type");
                }
            }
            Body::Stream { value: v } => {
                self.text("metric", &v.metric);
                self.device(&v.device);
            }
            Body::DailySummary { value: v } => self.daily_summary(id, v),
            Body::Session { value: v } => {
                self.moment("began", v.began);
                self.moment("ended", v.ended);
                self.ensure(v.began <= v.ended, INPUT, "ended", "is before it began");
                let inside = v.segments.iter().all(|s| v.began <= s.began && s.began <= s.ended && s.ended <= v.ended);
                self.ensure(inside, INPUT, "segments", "each segment lies within the session");
            }
            Body::DeviceAlert { value: v } => {
                self.text("kind", &v.kind);
                self.text("text", &v.text);
                self.date("happened_at", &v.happened_at);
                self.device(&v.device);
            }
        }
    }

    fn regimen(&mut self, new: &Record, v: &Regimen, replaces: Option<&Record>) {
        self.date("effective_from", &v.effective_from);
        self.ensure(v.effective_from.end.is_none(), INPUT, "effective_from", "a regimen ends when the next one begins; add a stop or a schedule end instead");
        self.terms("route", &v.route);
        self.terms("instructions", &v.instructions);
        if let Some(q) = &v.dose {
            self.dose("dose", q);
        }
        if let Some(s) = &v.schedule {
            self.schedule("schedule", s);
            if let (ScheduleKind::Steps { steps, .. }, Some(dose)) = (&s.kind, &v.dose) {
                self.ensure(steps.first().is_none_or(|first| first.dose == *dose), INPUT, "dose", "a taper gives the dose in its steps; leave this empty");
            }
            if let (Some(ScheduleEnd::On { date }), Some(from)) = (&s.end, dates::start(&v.effective_from)) {
                self.ensure(dates::date(date).is_none_or(|end| end >= from.lo.date()), INPUT, "schedule", "the schedule ends before it begins");
            }
        }
        if matches!(v.change, RegimenChange::Pause | RegimenChange::Stop) {
            let empty = v.product.is_none() && v.dose.is_none() && v.schedule.is_none();
            self.ensure(empty, INPUT, "change", "a pause or stop has no product, dose or schedule");
        }
        let was_fact = replaces.filter(|o| o.envelope.state == RecordState::Confirmed);
        if let Some(Body::Regimen { value: old }) = was_fact.map(|o| &o.body) {
            self.ensure(old.course == v.course, INPUT, "course", "a regimen stays in its course; mark it as a mistake and add it to the other one");
        }
        self.course_order(&new.envelope.id, v);
        self.ingredients(v);
    }

    /// Rule 7, whatever order the regimens were recorded in. Refuses only what is certainly wrong: with
    /// vague dates that could be in the right order, `start` counts as first and `stop` as last.
    fn course_order(&mut self, id: &Id, v: &Regimen) {
        use RegimenChange::{Resume, Start, Stop};
        let others: Vec<Regimen> = regimens_of(&v.course, self.view).into_iter().filter(|s| s.record.envelope.id != *id).map(|s| s.regimen).collect();
        let start = others.iter().find(|r| r.change == Start);
        let stop = others.iter().find(|r| r.change == Stop);
        let before = |a: &Regimen, b: &Regimen| dates::surely_before(&a.effective_from, &b.effective_from);
        match (v.change, start) {
            (Start, Some(_)) => self.add(7, "change", "this course already has a start; taking it again after a stop needs a new course"),
            (Start, None) => self.ensure(!others.iter().any(|o| before(o, v)), 7, "effective_from", "the start must be the first regimen of its course"),
            (_, Some(s)) => self.ensure(!before(v, s), 7, "effective_from", "this is dated before the start of its course"),
            // The course may be a proposal itself, with its start waiting beside it.
            (_, None) if !self.confirmed && self.view.get(&v.course).is_none() => {}
            (_, None) => self.add(7, "change", "the first regimen of a course is its start"),
        }
        match (v.change, stop) {
            (Stop, Some(_)) => self.add(7, "change", "this course has already been stopped"),
            (Stop, None) => self.ensure(!others.iter().any(|o| before(v, o)), 7, "effective_from", "a stop must be the last regimen of its course"),
            (_, Some(s)) => {
                self.ensure(!before(s, v), 7, "change", "this course was stopped; taking it again needs a new course");
                let explained = v.change != Resume || others.iter().any(|o| o.change == RegimenChange::Pause && !before(v, o));
                self.ensure(explained, 7, "change", "a resume follows a pause; taking it again after a stop needs a new course");
            }
            (_, None) => {}
        }
    }

    /// Rule 8. Applies to every change, so that a switch cannot be passed off as a resume.
    fn ingredients(&mut self, v: &Regimen) {
        let switch = v.change == RegimenChange::SwitchProduct;
        let Some(product) = &v.product else {
            self.ensure(!(switch && self.confirmed), 8, "product", "a switch needs the new product");
            return;
        };
        let (Some(Body::Course { value: course }), Some(Body::Product { value: product })) =
            (self.view.get(&v.course).map(|r| r.body), self.view.get(product).map(|r| r.body))
        else {
            return; // Reported by `links`, or still a proposal.
        };
        let names: Vec<Term> = product.ingredients.into_iter().map(|i| i.name).collect();
        if names.is_empty() {
            self.ensure(!switch, 8, "product", "the new product's active ingredients must be known, to be sure this is the same medicine");
        } else {
            self.ensure(same_ingredients(&course.ingredients, &names), 8, "product", "this product has different active ingredients, so it needs its own course");
        }
    }

    fn intake(&mut self, id: &Id, v: &Intake) {
        self.date("happened_at", &v.happened_at);
        if let Some(at) = v.planned_for {
            self.moment("planned_for", at);
        }
        if let Some(q) = &v.amount {
            self.dose("amount", q);
        }
        self.ensure(!(v.status == IntakeStatus::Skipped && v.amount.is_some()), INPUT, "amount", "a skipped intake has no amount");
        if let Some(IntakeReason::Text { term }) = &v.reason {
            self.term("reason", term);
        }
        let Some(regimen_id) = &v.regimen else { return };
        self.ensure(v.course.is_some(), INPUT, "course", "an intake that follows a regimen names its course");
        let Some(Body::Regimen { value: regimen }) = self.view.get(regimen_id).map(|r| r.body) else { return };
        self.ensure(v.course.as_ref().is_none_or(|c| *c == regimen.course), INPUT, "regimen", "belongs to another course");
        let once = regimen.schedule.as_ref().is_some_and(|s| matches!(s.kind, ScheduleKind::Once { .. }));
        let mut same_regimen = facts(self.view, RecordKind::Intake).into_iter().filter(|r| r.envelope.id != *id).filter_map(|r| match r.body {
            Body::Intake { value } if value.regimen.as_ref() == Some(regimen_id) => Some(value),
            _ => None,
        });
        if once {
            self.ensure(same_regimen.next().is_none(), 6, "regimen", "once allows one intake; anything more needs a new regimen");
        } else if v.planned_for.is_some() {
            self.ensure(!same_regimen.any(|o| o.planned_for == v.planned_for), INPUT, "planned_for", "this planned dose is already logged; change that entry instead");
        }
    }

    fn daily_summary(&mut self, id: &Id, v: &DailySummary) {
        self.text("metric", &v.metric);
        self.text("method", &v.method);
        self.ensure(dates::date(&v.day).is_some(), INPUT, "day", "is not a real date");
        self.ensure(dates::zone(&v.time_zone).is_some(), INPUT, "time_zone", "is not a known IANA name");
        self.ensure(v.coverage.is_none_or(|c| c <= 100), INPUT, "coverage", "goes from 0 to 100");
        let values = [("minimum", &v.minimum), ("maximum", &v.maximum), ("average", &v.average), ("total", &v.total)];
        for (field, q) in values {
            if let Some(q) = q {
                self.quantity(INPUT, field, q);
            }
        }
        self.ensure(v.coverage != Some(0) || values.iter().all(|(_, q)| q.is_none()), 16, "coverage", "a day without data has no values; missing data stays missing");
        let ordered = |a: &Option<Quantity>, b: &Option<Quantity>| match (a, b) {
            (Some(a), Some(b)) if a.unit == b.unit && dates::is_decimal(&a.value) && dates::is_decimal(&b.value) => dates::compare(&a.value, &b.value) != Ordering::Greater,
            _ => true,
        };
        self.ensure(ordered(&v.minimum, &v.maximum) && ordered(&v.minimum, &v.average) && ordered(&v.average, &v.maximum), INPUT, "average", "minimum, average and maximum are out of order");
        const NOT_SUMMED: [&str; 6] = ["heart_rate", "resting_heart_rate", "heart_rate_variability", "blood_oxygen", "skin_temperature", "glucose"];
        self.ensure(v.total.is_none() || !NOT_SUMMED.contains(&v.metric.as_str()), INPUT, "total", "a total makes no sense for this metric");
        self.unique("streams", &v.streams);
        let same_metric = v.streams.iter().all(|s| match self.view.get(s).map(|r| r.body) {
            Some(Body::Stream { value }) => value.metric == v.metric,
            _ => true,
        });
        self.ensure(same_metric, INPUT, "streams", "a stream measures something else");
        let second = self.view.summaries_on(&v.day).iter().any(|r| {
            r.envelope.id != *id
                && r.envelope.state == RecordState::Confirmed
                && matches!(&r.body, Body::DailySummary { value } if value.metric == v.metric && value.day == v.day)
        });
        self.ensure(!second, 15, "day", "this day already has a summary; devices are never added together, so change that one");
    }
}
