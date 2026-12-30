//! Different events with the same ID. Honest devices never make them, but a member may copy an ID on purpose, and that
//! must not hide, change or bring back an entry of somebody else.
use crate::{
    Item,
    rights::{can_point_to, targets},
};
use hl_account::{LogOwner, Rights, Role};
use hl_crypto::sha256;
use hl_schema::{Id, Read, Value, cbor, is_meta};
use std::{
    borrow::Cow,
    collections::{BTreeMap, BTreeSet},
};

/// An owner's entry keeps its ID before a logger's, whatever either claims.
fn power(rights: &Rights) -> u8 {
    match rights {
        Rights::Role(Role::Owner | Role::Editor) => 0,
        Rights::Role(Role::Logger) | Rights::App(_) => 1,
        Rights::Role(Role::Viewer) => 2,
    }
}

/// The same event stored twice, such as after a restore.
fn same(a: &Item, b: &Item) -> bool {
    let (x, y) = (&a.event, &b.event);
    (&x.kind, &x.data, x.author, &x.at) == (&y.kind, &y.data, y.author, &y.at) && a.collection == b.collection
}

struct Copy {
    id: Id,
    kind: String,
    collection: String,
    owner: LogOwner,
    places: Vec<(Id, u64)>,
}

/// The items, the places of the renamed ones, and a name for the place of every event that shares its ID.
type Separated<'a> = (Cow<'a, [Item]>, Vec<(Id, u64)>, BTreeMap<Id, Id>);

/// Gives all but one of the events that share an ID another ID, the same on every device, and lets corrections,
/// retractions and resolutions point to the event that their authors saw.
pub(crate) fn separate(items: &[Item]) -> Separated<'_> {
    let mut by_id: BTreeMap<Id, Vec<usize>> = BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        by_id.entry(item.event.id).or_default().push(i);
    }
    by_id.retain(|_, list| list[1..].iter().any(|i| !same(&items[list[0]], &items[*i])));
    let named = uses_names(items);
    if by_id.is_empty() && !named {
        return (Cow::Borrowed(items), vec![], BTreeMap::new());
    }
    let mut names = BTreeMap::new();
    let mut out = items.to_vec();
    let mut renamed = Vec::new();
    let mut clashes: BTreeMap<Id, Vec<Copy>> = BTreeMap::new();
    for (id, mut list) in by_id {
        // The order of arrival must not matter.
        list.sort_by_key(|i| (items[*i].log, items[*i].seq));
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for i in list {
            match groups.iter_mut().find(|g| same(&items[g[0]], &items[i])) {
                Some(g) => g.push(i),
                None => groups.push(vec![i]),
            }
        }
        // Among equals, the one that does not know of the others.
        let knows = |a: &[usize], b: &[usize]| {
            a.iter().any(|x| b.iter().any(|y| items[*x].event.seen.get(&items[*y].log) >= Some(&items[*y].seq)))
        };
        let rank = |g: &Vec<usize>| {
            let strongest = g.iter().map(|i| power(&items[*i].rights)).min();
            let late = groups.iter().any(|o| o != g && knows(g, o));
            (strongest, late, items[g[0]].log, items[g[0]].seq)
        };
        let mut sorted = groups.clone();
        sorted.sort_by_key(rank);
        let copies = clashes.entry(id).or_default();
        for (n, g) in sorted.into_iter().enumerate() {
            let first = &items[g[0]];
            let name = place_name(first);
            let new = if n > 0 { name } else { id };
            names.insert(name, new);
            let places: Vec<(Id, u64)> = g.iter().map(|i| (items[*i].log, items[*i].seq)).collect();
            for i in g {
                out[i].event.id = new;
            }
            if n > 0 {
                renamed.extend(&places);
            }
            let (kind, collection) = (first.event.kind.clone(), first.collection.clone());
            copies.push(Copy { id: new, kind, collection, owner: first.owner, places });
        }
    }
    for item in out.iter_mut().filter(|i| is_meta(&i.event.kind)) {
        point(item, &clashes);
    }
    if named {
        // The clash may be over because the content of the other entry was deleted. The name still means this place.
        let all: BTreeMap<Id, Id> = items.iter().zip(&out).map(|(old, new)| (place_name(old), new.event.id)).collect();
        for item in out.iter_mut().filter(|i| is_meta(&i.event.kind)) {
            rename(item, |id| all.get(id).copied());
        }
    }
    renamed.sort_unstable();
    (Cow::Owned(out), renamed, names)
}

/// Another name for an entry: its place, bound to the ID it claims.
pub(crate) fn place_name(i: &Item) -> Id {
    let mut out = Id::default();
    out.copy_from_slice(&sha256(&[&b"hl/copy"[..], &i.event.id, &i.log, &i.seq.to_be_bytes()].concat())[..16]);
    out
}
/// Whether something points to an ID that no entry has. Only then the names of all places are needed.
pub(crate) fn uses_names(items: &[Item]) -> bool {
    let ids: BTreeSet<Id> = items.iter().map(|i| i.event.id).collect();
    items.iter().any(|i| targets(&i.event).iter().any(|t| !ids.contains(t)))
}
fn rename(item: &mut Item, new: impl Fn(&Id) -> Option<Id>) {
    let change = |v: &mut Value| {
        if let Some(id) = v.as_fixed().ok().and_then(|id| new(&id)) {
            *v = cbor::bytes(id);
        }
    };
    for field in ["target", "conflict", "keep"] {
        match item.event.data.get_mut(field) {
            Some(Value::Array(list)) => list.iter_mut().for_each(change),
            Some(v) => change(v),
            None => {}
        }
    }
}

fn point(item: &mut Item, clashes: &BTreeMap<Id, Vec<Copy>>) {
    let (log, seq, owner) = (item.log, item.seq, item.owner);
    let seen = &item.event.seen;
    let choose = |v: &Value| -> Option<Value> {
        let copies = clashes.get(&<Id>::try_from(v.as_bytes()?.as_slice()).ok()?)?;
        let fits = |c: &&Copy| can_point_to(&item.event.kind, &c.kind) && c.collection == item.collection;
        let saw =
            |c: &&Copy| c.places.iter().any(|(l, s)| seen.get(l).is_some_and(|x| x >= s) || *l == log && *s < seq);
        let fitting: Vec<&Copy> = copies.iter().filter(fits).collect();
        let seen: Vec<&Copy> = fitting.iter().copied().filter(saw).collect();
        let choice = if seen.is_empty() { fitting } else { seen };
        let own = choice.iter().find(|c| c.owner == owner);
        Some(cbor::bytes(own.or(choice.first())?.id))
    };
    let mut new = item.event.data.clone();
    for field in ["target", "conflict", "keep"] {
        match new.get_mut(field) {
            Some(Value::Array(list)) => list.iter_mut().for_each(|v| *v = choose(v).unwrap_or_else(|| v.clone())),
            Some(v) => *v = choose(v).unwrap_or_else(|| v.clone()),
            None => {}
        }
    }
    item.event.data = new;
}
