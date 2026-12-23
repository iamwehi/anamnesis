//! A tiny store: real version histories, with facts worked out by `fact`.
#![allow(dead_code)]
use anamnesis_core::{model::*, rules::*};

pub const NOW: Timestamp = 1_774_000_000_000; // 2026-03-20T09:46:40Z

pub fn uuid(n: u32) -> Id {
    format!("{n:08x}-0000-4000-8000-000000000000")
}
pub fn term(t: &str) -> Term {
    Term { text: t.into(), language: None, codes: vec![] }
}
pub fn coded(t: &str, system: &str, code: &str) -> Term {
    Term { codes: vec![Code { system: system.into(), code: code.into(), label: t.into() }], ..term(t) }
}
pub fn qty(v: &str, u: &str) -> Quantity {
    Quantity { value: v.into(), unit: u.into(), comparator: None }
}
/// Precision is read from the length; see `season` and `unknown` for the others.
pub fn on(s: &str) -> FuzzyDate {
    let precision = match s.len() {
        4 => Precision::Year,
        7 => Precision::Month,
        10 => Precision::Day,
        _ => Precision::Minute,
    };
    FuzzyDate { start: Some(s.into()), end: None, precision, time_zone: None }
}
pub fn season(s: &str) -> FuzzyDate {
    FuzzyDate { precision: Precision::Season, ..on(s) }
}
pub fn unknown() -> FuzzyDate {
    FuzzyDate { start: None, end: None, precision: Precision::Unknown, time_zone: None }
}
/// Local time in a zone, as a timestamp.
pub fn at(local: &str, zone: &str) -> Timestamp {
    let dt: jiff::civil::DateTime = local.parse().unwrap();
    dt.in_tz(zone).unwrap().timestamp().as_millisecond()
}
pub fn sched(kind: ScheduleKind) -> Option<Schedule> {
    Some(Schedule { kind, end: None })
}
pub fn daily(times: &[&str]) -> Option<Schedule> {
    sched(ScheduleKind::Daily { times: strings(times), meals: vec![] })
}
pub fn strings(s: &[&str]) -> Vec<String> {
    s.iter().map(|s| s.to_string()).collect()
}

#[derive(Default, Clone)]
pub struct Store {
    pub logs: Vec<Vec<(Record, AuthorKind)>>,
    next: u32,
    /// Used for records written next.
    pub recorded_at: Option<Timestamp>,
}
impl RecordView for Store {
    fn get(&self, id: &str) -> Option<Record> {
        self.logs.iter().filter_map(|l| fact(l)).find(|r| r.envelope.id == id).cloned()
    }
    fn list(&self, kind: RecordKind) -> Vec<Record> {
        self.logs.iter().filter_map(|l| fact(l)).filter(|r| r.body.kind() == kind).cloned().collect()
    }
}
pub type Outcome = Result<Id, Vec<Violation>>;
impl Store {
    pub fn id(&mut self) -> Id {
        self.next += 1;
        uuid(self.next)
    }
    pub fn draft(&mut self, body: Body) -> Record {
        let (id, version_id) = (self.id(), self.id());
        Record {
            envelope: Envelope {
                id, collection: Collection::General, version: 1, previous: None, version_id,
                recorded_at: self.recorded_at.unwrap_or(NOW), first_recorded_at: self.recorded_at.unwrap_or(NOW), recorded_by: uuid(0xffff),
                source: Source { kind: SourceKind::Myself, person: None, confidence: None },
                state: RecordState::Confirmed, documents: vec![], note: None,
            },
            body,
        }
    }
    pub fn write(&mut self, r: Record, author: AuthorKind) -> Outcome {
        let log = self.logs.iter().position(|l| l[0].0.envelope.id == r.envelope.id);
        validate(&r, log.map(|i| &self.logs[i].last().unwrap().0), author, self)?;
        let id = r.envelope.id.clone();
        match log {
            Some(i) => self.logs[i].push((r, author)),
            None => self.logs.push(vec![(r, author)]),
        }
        Ok(id)
    }
    pub fn try_add(&mut self, body: Body) -> Outcome {
        let r = self.draft(body);
        self.write(r, AuthorKind::Device)
    }
    #[track_caller]
    pub fn add(&mut self, body: Body) -> Id {
        self.try_add(body).unwrap_or_else(|v| panic!("{v:?}"))
    }
    /// The next version of a record, not yet written.
    pub fn next_version(&mut self, id: &str) -> Record {
        let version_id = self.id();
        let mut r = self.logs.iter().find(|l| l[0].0.envelope.id == id).unwrap().last().unwrap().0.clone();
        r.envelope.previous = Some(std::mem::replace(&mut r.envelope.version_id, version_id));
        r.envelope.version += 1;
        r
    }
    pub fn mark_error(&mut self, id: &str) {
        let mut r = self.next_version(id);
        r.envelope.state = RecordState::EnteredInError;
        self.write(r, AuthorKind::Device).unwrap();
    }

    pub fn course(&mut self, name: &str) -> Id {
        self.add(course(name))
    }
    pub fn product(&mut self, brand: &str, ingredient: &str) -> Id {
        self.add(product(brand, &[term(ingredient)]))
    }
}

pub fn course(name: &str) -> Body {
    Body::Course { value: Course { ingredients: vec![term(name)], reasons: vec![], started_by: None, goal: None } }
}
pub fn product(brand: &str, ingredients: &[Term]) -> Body {
    let ingredients = ingredients.iter().map(|t| Ingredient { name: t.clone(), strength: None }).collect();
    Body::Product { value: Product { brand: Some(term(brand)), ingredients, form: ProductForm::Tablet, country: None, category: ProductCategory::Unknown } }
}
pub fn regimen(course: &str, change: RegimenChange, from: FuzzyDate) -> Regimen {
    Regimen {
        course: course.into(), change, effective_from: from, product: None, dose: None, route: None, schedule: None,
        instructions: None, reason: None, because_of: vec![], decided_by: Decider::Unknown, decided_in: None,
    }
}
pub fn dosed(course: &str, change: RegimenChange, from: FuzzyDate, mg: &str, schedule: Option<Schedule>) -> Body {
    Body::Regimen { value: Regimen { dose: Some(qty(mg, "mg")), schedule, ..regimen(course, change, from) } }
}
pub fn plain(course: &str, change: RegimenChange, from: FuzzyDate) -> Body {
    Body::Regimen { value: regimen(course, change, from) }
}
pub fn intake(product: &str, course: Option<&str>, regimen: Option<&str>, planned_for: Option<Timestamp>, status: IntakeStatus) -> Intake {
    Intake {
        product: product.into(), course: course.map(Into::into), regimen: regimen.map(Into::into), planned_for,
        happened_at: on("2026-03-15"), status, amount: None, reason: None, effect: None,
    }
}
pub fn entry(symptom: &str, when: FuzzyDate, severity: Option<u8>) -> Body {
    Body::SymptomEntry { value: SymptomEntry { symptom: symptom.into(), happened_at: when, severity, count: None, triggers: vec![], related: vec![] } }
}
pub fn symptom(name: &str) -> Body {
    Body::Symptom { value: Symptom { name: term(name), began: None, ended: None, body_site: None, pattern: None, suspected_causes: vec![], check_in: None } }
}
pub fn allergy(name: &str) -> Allergy {
    Allergy { substance: term(name), kind: ReactionKind::Allergy, reaction: None, severity: Severity::Unknown, certainty: Certainty::Confirmed, first_seen: None, status: ActiveStatus::Active }
}
pub fn condition(name: &str, status: ConditionStatus) -> Condition {
    Condition { name: term(name), status, began: None, ended: None, body_site: None, diagnosed_in: None }
}
pub fn section(section: RecordKind, known: Known, asked_at: Timestamp) -> Body {
    Body::SectionStatus { value: SectionStatus { section, known, asked_at } }
}
pub fn document() -> Body {
    Body::Document { value: Document { kind: "prescription".into(), title: None, issued_at: None, issuer: None, language: None, files: vec![], pages: None, expires_at: None, text: None } }
}

#[track_caller]
pub fn refused<T: std::fmt::Debug>(r: Result<T, Vec<Violation>>, rule: u8, field: &str) {
    let v = r.expect_err("should be refused");
    assert!(v.iter().any(|v| v.rule == rule && v.field.as_deref() == Some(field)), "wanted rule {rule} on {field}, got {v:?}");
}
