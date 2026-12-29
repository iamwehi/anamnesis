//! Which version counts, and what is known about a section.
use super::RecordView;
use crate::model::*;

/// Pick the version that counts as fact. `versions` is one linear history, oldest first, with verified authors.
/// From the newest back: skip agent-authored, proposed and rejected versions; the first left decides.
/// Confirmed gives that version; EnteredInError gives None.
pub fn fact(versions: &[(Record, AuthorKind)]) -> Option<&Record> {
    versions
        .iter()
        .rev()
        .find(|(r, author)| {
            *author == AuthorKind::Device && matches!(r.envelope.state, RecordState::Confirmed | RecordState::EnteredInError)
        })
        .map(|(r, _)| r)
        .filter(|r| r.envelope.state == RecordState::Confirmed)
}

/// The newest version, if it is a proposal still waiting for the user.
/// A version written by an agent is a proposal whatever state it claims.
pub fn pending(versions: &[(Record, AuthorKind)]) -> Option<&Record> {
    versions.last().filter(|(r, author)| *author == AuthorKind::Agent || r.envelope.state == RecordState::Proposed).map(|(r, _)| r)
}

/// Confirmed records only, even if a view hands out more.
pub(crate) fn facts(view: &dyn RecordView, kind: RecordKind) -> Vec<Record> {
    view.list(kind).into_iter().filter(|r| r.envelope.state == RecordState::Confirmed).collect()
}

/// The newest answer to "do you have any?", with the time it was asked.
pub(crate) fn section_answer(section: RecordKind, view: &dyn RecordView) -> Option<(Known, Timestamp)> {
    facts(view, RecordKind::SectionStatus)
        .into_iter()
        .filter_map(|r| match r.body {
            Body::SectionStatus { value } if value.section == section => Some((value.asked_at, r.envelope.recorded_at, r.envelope.id, value.known)),
            _ => None,
        })
        .max_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)))
        .map(|(asked_at, _, _, known)| (known, asked_at))
}

/// Rule 13: any record gives Present; else the newest SectionStatus; else NotAsked.
pub fn section_known(section: RecordKind, view: &dyn RecordView) -> Known {
    if section != RecordKind::SectionStatus && !facts(view, section).is_empty() {
        return Known::Present;
    }
    section_answer(section, view).map_or(Known::NotAsked, |(known, _)| known)
}
