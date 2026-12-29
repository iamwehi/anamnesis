//! The rights table of section 5.2, applied when reading: a modified client can write anything, others ignore it.
use crate::{
    Item, Notice, NoticeKind, VaultRead,
    clash::{place_name, uses_names},
};
use hl_account::{LogOwner, Rights, Role};
use hl_schema::{Event, Id, Read, is_meta};
use std::collections::BTreeMap;

/// What a logger adds: doses, symptoms, measurements and notes.
const LOGGER: [&str; 7] = [
    "DoseTaken",
    "DoseSkipped",
    "SymptomObserved",
    "SymptomResolved",
    "MeasurementRecorded",
    "DayContextRecorded",
    "NoteAdded",
];

/// `own_target`: for a correction or retraction, whether the target was written by the same member or app.
pub fn may_write(rights: &Rights, kind: &str, collection: &str, own_target: bool) -> bool {
    let own_change = matches!(kind, "EventCorrected" | "EventRetracted") && own_target;
    match rights {
        Rights::Role(Role::Owner | Role::Editor) => true,
        Rights::Role(Role::Logger) => LOGGER.contains(&kind) || kind == "AccessLogged" || own_change,
        Rights::Role(Role::Viewer) => kind == "AccessLogged",
        Rights::App(collections) => collections.contains(collection) && (!is_meta(kind) || own_change),
    }
}

/// An entry that a correction, retraction or resolution may point to.
struct Target {
    owner: LogOwner,
    collection: String,
    kind: String,
}

/// Removes entries that break a rule and says so.
pub(crate) fn apply(read: &mut VaultRead) {
    // What others point to is judged first, and only what counts is a target. Otherwise an entry that is ignored, but
    // has the ID of another one, could make the corrections of that one invalid.
    let order = |i: &Item| match i.event.kind.as_str() {
        "ConflictResolved" => 2,
        k if is_meta(k) => 1,
        _ => 0,
    };
    let mut items: Vec<Item> = std::mem::take(&mut read.items);
    items.sort_by_key(|i| (order(i), i.log, i.seq));
    let named = uses_names(&items);
    let mut known: BTreeMap<Id, Vec<Target>> = BTreeMap::new();
    for i in items.iter().filter(|i| is_meta(&i.event.kind)) {
        // Pointing to one of these is wrong even if it does not count itself.
        known.entry(i.event.id).or_default();
    }
    for item in items {
        match problem(&item, &known) {
            None => {
                for id in [Some(item.event.id), named.then(|| place_name(&item))].into_iter().flatten() {
                    let (collection, kind) = (item.collection.clone(), item.event.kind.clone());
                    known.entry(id).or_default().push(Target { owner: item.owner, collection, kind });
                }
                read.items.push(item);
            }
            Some(why) => {
                read.notices.push(Notice { log: item.log, seq: item.seq, kind: NoticeKind::Ignored(why) });
            }
        }
    }
    read.items.sort_by_key(|i| (i.log, i.seq));
    read.notices.sort_by_key(|n| (n.log, n.seq));
}

fn problem(item: &Item, known: &BTreeMap<Id, Vec<Target>>) -> Option<&'static str> {
    let e = &item.event;
    let author = match item.owner {
        LogOwner::Account(id) | LogOwner::App(id) => id,
    };
    if e.author != author {
        return Some("names someone else as its author");
    }
    let targets = targets(e);
    let mut own = !targets.is_empty();
    for t in &targets {
        // An unknown target has no effect on anything, so there is nothing to refuse yet.
        let Some(copies) = known.get(t) else {
            own = false;
            continue;
        };
        // Several entries may have this ID. One that fits is enough.
        let mut fitting = copies.iter().filter(|c| can_point_to(&e.kind, &c.kind)).peekable();
        if fitting.peek().is_none() {
            return Some("changes a correction, retraction or resolution");
        }
        let mut fitting = fitting.filter(|c| c.collection == item.collection).peekable();
        if fitting.peek().is_none() {
            return Some("is not in the collection of the entry it points to");
        }
        own &= fitting.any(|c| c.owner == item.owner);
    }
    (!may_write(&item.rights, &e.kind, &item.collection, own)).then_some("its author had no right to add it")
}

/// Two corrections that contradict each other are listed in the resolution that ends this. Nothing else points to a
/// correction, retraction or resolution.
pub(crate) fn can_point_to(kind: &str, target: &str) -> bool {
    !is_meta(target) || kind == "ConflictResolved" && target == "EventCorrected"
}

/// What a correction, retraction or resolution points to.
pub(crate) fn targets(e: &Event) -> Vec<Id> {
    let mut out: Vec<Id> = Vec::new();
    if is_meta(&e.kind) {
        out.extend(e.data.get("target").and_then(|t| t.as_fixed().ok()));
        let list = e.data.get("conflict").and_then(|c| c.as_array());
        out.extend(list.into_iter().flatten().filter_map(|t| t.as_fixed::<16>().ok()));
    }
    out
}
