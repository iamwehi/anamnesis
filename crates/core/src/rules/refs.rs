//! Links from one record to others, and the kinds each link may point to.
use super::RecordView;
use crate::model::*;
use RecordKind as K;

pub(crate) struct Link<'a> {
    pub field: &'static str,
    pub id: &'a Id,
    /// Empty means any kind.
    pub kinds: &'static [RecordKind],
}

struct Links<'a>(Vec<Link<'a>>);
impl<'a> Links<'a> {
    fn add(&mut self, field: &'static str, ids: impl IntoIterator<Item = &'a Id>, kinds: &'static [RecordKind]) {
        self.0.extend(ids.into_iter().map(|id| Link { field, id, kinds }));
    }
}

const PROBLEM: &[K] = &[K::Condition, K::Symptom];
const PROVIDER: &[K] = &[K::Provider];
const VISIT: &[K] = &[K::Visit];

pub(crate) fn links(record: &Record) -> Vec<Link<'_>> {
    let mut l = Links(Vec::new());
    l.add("documents", &record.envelope.documents, &[K::Document]);
    l.add("source.person", &record.envelope.source.person, PROVIDER);
    match &record.body {
        Body::Course { value: v } => {
            l.add("reasons", &v.reasons, PROBLEM);
            l.add("started_by", &v.started_by, PROVIDER);
        }
        Body::Regimen { value: v } => {
            l.add("course", [&v.course], &[K::Course]);
            l.add("product", &v.product, &[K::Product]);
            l.add("because_of", &v.because_of, &[]);
            if let Decider::Provider { id } = &v.decided_by {
                l.add("decided_by", [id], PROVIDER);
            }
            l.add("decided_in", &v.decided_in, VISIT);
        }
        Body::Intake { value: v } => {
            l.add("product", [&v.product], &[K::Product]);
            l.add("course", &v.course, &[K::Course]);
            l.add("regimen", &v.regimen, &[K::Regimen]);
            if let Some(IntakeReason::Symptom { id }) = &v.reason {
                l.add("reason", [id], &[K::Symptom]);
            }
        }
        Body::Provider { value: v } => l.add("part_of", &v.part_of, PROVIDER),
        Body::Appointment { value: v } => {
            l.add("provider", &v.provider, PROVIDER);
            l.add("reasons", &v.reasons, &[K::Condition, K::Symptom, K::Recommendation]);
            l.add("visit", &v.visit, VISIT);
            l.add("replaces", &v.replaces, &[K::Appointment]);
        }
        Body::Visit { value: v } => {
            l.add("provider", &v.provider, PROVIDER);
            l.add("reasons", &v.reasons, PROBLEM);
            l.add("diagnoses", &v.diagnoses, &[K::Condition]);
        }
        Body::Recommendation { value: v } => {
            l.add("given_by", &v.given_by, PROVIDER);
            l.add("given_in", &v.given_in, VISIT);
            l.add("reasons", &v.reasons, &[K::Condition]);
            // The spec says "course, appointment, result or procedure"; the last four are results or courses of action too.
            l.add("acted_on_by", &v.acted_on_by, &[K::Course, K::Appointment, K::LabResult, K::Procedure, K::Regimen, K::Imaging, K::Vaccination, K::Measurement]);
            l.add("conflicts_with", &v.conflicts_with, &[K::Recommendation]);
        }
        Body::Condition { value: v } => l.add("diagnosed_in", &v.diagnosed_in, VISIT),
        // The spec names Intake and Course; the others are causes of the same sort.
        Body::Symptom { value: v } => l.add("suspected_causes", &v.suspected_causes, &[K::Intake, K::Course, K::Regimen, K::Product, K::Condition, K::Vaccination, K::Procedure, K::Allergy]),
        Body::SymptomEntry { value: v } => {
            l.add("symptom", [&v.symptom], &[K::Symptom]);
            l.add("related", &v.related, &[K::Intake, K::Measurement]);
        }
        Body::LabResult { value: v } => {
            l.add("lab", &v.lab, PROVIDER);
            l.add("visit", &v.visit, VISIT);
        }
        Body::Vaccination { value: v } => l.add("given_by", &v.given_by, PROVIDER),
        Body::Procedure { value: v } => l.add("provider", &v.provider, PROVIDER),
        Body::Document { value: v } => l.add("issuer", &v.issuer, PROVIDER),
        Body::DailySummary { value: v } => l.add("streams", &v.streams, &[K::Stream]),
        Body::Session { value: v } => l.add("stream", [&v.stream], &[K::Stream]),
        Body::Product { .. }
        | Body::Allergy { .. }
        | Body::Measurement { .. }
        | Body::Imaging { .. }
        | Body::Implant { .. }
        | Body::FamilyHistory { .. }
        | Body::Habit { .. }
        | Body::SectionStatus { .. }
        | Body::Stream { .. }
        | Body::DeviceAlert { .. } => {}
    }
    l.0
}

/// Records this one points to that are not facts yet. A proposal may have some, for example a scanned
/// regimen whose course is also still a proposal; they must be confirmed first.
pub fn missing_references(record: &Record, view: &dyn RecordView) -> Vec<Id> {
    let mut out: Vec<Id> = Vec::new();
    for link in links(record) {
        if !out.contains(link.id) && view.get(link.id).is_none() {
            out.push(link.id.clone());
        }
    }
    out
}
