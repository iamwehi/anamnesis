//! Real entries of a vault with members of every role.
use hl_account::{build::*, *};
use hl_crypto::{
    Hash, Random, Secret,
    entry::{self, Entry, Position, header_hash},
    keys,
};
use hl_log::*;
use hl_schema::{Clock, Event, Id, Moment, json::data_from_json, type_def};
use serde_json::{Value as Json, json};
use std::collections::BTreeMap;

struct Seeded(u64);
impl Random for Seeded {
    fn fill(&mut self, out: &mut [u8]) -> hl_crypto::Result<()> {
        for b in out {
            self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            *b = (self.0 >> 40) as u8;
        }
        Ok(())
    }
}

const V: Id = [1; 16];

struct Writer {
    id: Hash,
    log: Id,
    keys: keys::Unlocker,
}
struct Fixture {
    vault: Vault,
    accounts: BTreeMap<Hash, Account>,
    ring: KeyRing,
    writers: Vec<Writer>,
    entries: BTreeMap<Id, Vec<Entry>>,
    random: Seeded,
    count: u8,
}

const ROLES: [Role; 4] = [Role::Owner, Role::Editor, Role::Logger, Role::Viewer];

impl Fixture {
    fn new() -> Self {
        let mut r = Seeded(3);
        let mut accounts = BTreeMap::new();
        let mut writers = Vec::new();
        for i in 0..4u8 {
            let keys = keys::unlocker(&Secret::new([i + 1; 32]));
            let new = vec![NewUnlocker::of(UnlockerKind::Device, &keys)];
            let account = Account::replay(&[create_account(new, &keys.sign, &mut r).unwrap().0]).unwrap();
            writers.push(Writer { id: account.id, log: [i + 10; 16], keys });
            accounts.insert(account.id, account);
        }
        let owner = &accounts[&writers[0].id];
        let (g, key) = create_vault(V, writers[0].log, owner, &writers[0].keys.sign, &mut r).unwrap();
        let mut vault = Vault::replay(&[g], &accounts).unwrap();
        for (w, role) in writers.iter().zip(ROLES).skip(1) {
            let add = add_member(&vault, &key, &accounts[&w.id], role, &writers[0].keys.sign, &mut r).unwrap();
            vault.apply(&add, &accounts).unwrap();
            vault.apply(&add_log(&vault, w.log, LogOwner::Account(w.id), &w.keys.sign), &accounts).unwrap();
        }
        let me = &writers[0];
        let account_keys = open_account(&accounts[&me.id], &me.keys).unwrap();
        let ring = KeyRing::of_member(&V, &open_vault(&vault, &me.id, &account_keys).unwrap());
        Self { vault, accounts, ring, writers, entries: BTreeMap::new(), random: r, count: 0 }
    }
    fn write(&mut self, who: usize, kind: &str, data: Json) -> String {
        self.write_in(who, kind, data, None, None)
    }
    fn write_in(
        &mut self,
        who: usize,
        kind: &str,
        data: Json,
        collection: Option<&str>,
        author: Option<Hash>,
    ) -> String {
        self.count += 1;
        let def = type_def(kind);
        let at = Moment::new("2027-01-10T07:00:00Z".parse().unwrap(), "UTC").unwrap();
        let w = &self.writers[who];
        let event = Event {
            id: [self.count; 16],
            schema: 1,
            person: V,
            recorded: at.instant.clone(),
            at,
            author: author.unwrap_or(w.id),
            source: "cli".into(),
            clock: Clock { ms: self.count.into(), counter: 0 },
            seen: self.entries.iter().map(|(l, e)| (*l, e.len() as u64 - 1)).collect(),
            refs: None,
            vault_head: None,
            kind: kind.into(),
            data: def.map(|d| data_from_json(d, &data, None).unwrap()).unwrap_or_default(),
            extra: Default::default(),
        };
        let collection = collection.or(def.and_then(|d| d.collection)).unwrap_or("notes");
        let list = self.entries.entry(w.log).or_default();
        let prev = list.last().map_or([0; 32], |e| header_hash(&e.header));
        let at = Position { log: w.log, seq: list.len() as u64, prev };
        let key = self.ring.current(collection).unwrap();
        list.push(entry::seal(at, key, &w.keys.sign, &event.encode(), &mut self.random).unwrap());
        hex::encode([self.count; 16])
    }
    fn read(&self) -> VaultRead {
        read_vault(&self.vault, &self.ring, &self.entries)
    }
    /// The kinds of the events that count.
    fn kinds(&self) -> Vec<String> {
        self.read().items.into_iter().map(|i| i.event.kind).collect()
    }
}

#[test]
fn a_broken_chain_counts_up_to_the_damage() {
    let mut f = Fixture::new();
    for i in 0..5 {
        f.write(0, "NoteAdded", json!({"text": format!("note {i}")}));
    }
    f.write(1, "NoteAdded", json!({"text": "other log"}));
    let log = f.writers[0].log;
    let good = f.entries[&log].clone();
    let other = f.entries[&f.writers[1].log][0].clone();
    let e = |i: usize| good[i].clone();
    let mut changed = e(2);
    changed.body.as_mut().unwrap()[100] ^= 1;
    let mut resigned = e(2);
    resigned.signature = e(3).signature;
    let cases: Vec<(&str, Vec<Entry>, usize)> = vec![
        ("removed", vec![e(0), e(1), e(3), e(4)], 2),
        ("reordered", vec![e(0), e(2), e(1), e(3)], 1),
        ("repeated", vec![e(0), e(1), e(1), e(2)], 2),
        ("from another log", vec![e(0), e(1), other, e(2)], 2),
        ("changed", vec![e(0), e(1), changed, e(3)], 2),
        ("signature swapped", vec![e(0), e(1), resigned, e(3)], 2),
        ("first one missing", vec![e(1), e(2)], 0),
    ];
    for (name, entries, count) in cases {
        f.entries.insert(log, entries);
        let read = f.read();
        assert_eq!(read.damaged[&log].seq, count as u64, "{name}");
        assert_eq!(read.items.iter().filter(|i| i.log == log).count(), count, "{name}");
        assert_eq!(read.items.len(), count + 1, "{name}: the other log still counts");
    }
    f.entries.insert(log, good);
    assert!(!f.read().is_damaged());
}

#[test]
fn a_fork_is_damage() {
    let mut f = Fixture::new();
    f.write(0, "NoteAdded", json!({"text": "a"}));
    let log = f.writers[0].log;
    let start = f.entries[&log].clone();
    f.write(0, "NoteAdded", json!({"text": "b"}));
    f.write(0, "NoteAdded", json!({"text": "c"}));
    let first = f.entries[&log].clone();
    f.entries.insert(log, start);
    f.write(0, "NoteAdded", json!({"text": "other b"}));
    let fork = f.entries[&log][1].clone();
    f.entries.insert(log, vec![first[0].clone(), fork, first[2].clone()]);
    assert_eq!(f.read().damaged[&log].seq, 2);
}

#[test]
fn deleted_bodies_and_missing_keys_are_not_damage() {
    let mut f = Fixture::new();
    for _ in 0..3 {
        f.write(0, "NoteAdded", json!({"text": "x"}));
    }
    f.write(0, "AllergyRecorded", json!({"substance": "Nuts", "kind": "allergy"}));
    f.entries.get_mut(&f.writers[0].log).unwrap()[1].body = None;
    let mut ring = KeyRing::default();
    ring.insert(1, "notes", f.ring.current("notes").unwrap().clone());
    f.ring = ring;
    let read = f.read();
    assert!(!read.is_damaged());
    assert_eq!(read.items.len(), 2);
    let kinds: Vec<_> = read.notices.iter().map(|n| n.kind.clone()).collect();
    assert_eq!(kinds, [NoticeKind::Deleted, NoticeKind::NoKey]);
}

#[test]
fn a_type_in_the_wrong_collection_is_damage_but_an_unknown_type_is_fine() {
    let mut f = Fixture::new();
    f.write_in(0, "MoonPhaseRecorded", json!({}), Some("care"), None);
    assert_eq!(f.kinds(), ["MoonPhaseRecorded"]);
    f.write_in(0, "AllergyRecorded", json!({"substance": "Nuts", "kind": "allergy"}), Some("notes"), None);
    assert!(f.read().is_damaged());
}

/// A modified client writes whatever it wants. The others ignore what its role does not allow.
#[test]
fn the_rights_table() {
    let dose = json!({"medicine": "77".repeat(16), "amount": "1", "unit": "mg"});
    let allergy = json!({"substance": "Nuts", "kind": "allergy"});
    let access = json!({"accessor": "Claude", "collections": ["care"]});
    let cases = [
        ("DoseTaken", dose, [true, true, true, false]),
        ("SymptomObserved", json!({"name": "Headache"}), [true, true, true, false]),
        (
            "MeasurementRecorded",
            json!({"kind": "w", "values": [{"name": "w", "value": "1", "unit": "kg"}]}),
            [true, true, true, false],
        ),
        ("NoteAdded", json!({"text": "x"}), [true, true, true, false]),
        ("AllergyRecorded", allergy, [true, true, false, false]),
        ("MedicineDefined", json!({"name": "A"}), [true, true, false, false]),
        ("PersonDetailsUpdated", json!({"display_name": "Eve"}), [true, true, false, false]),
        ("AccessLogged", access, [true; 4]),
    ];
    for (kind, data, allowed) in cases {
        for (who, ok) in allowed.into_iter().enumerate() {
            let mut f = Fixture::new();
            f.write(who, kind, data.clone());
            let read = f.read();
            assert_eq!(read.items.len() == 1, ok, "{kind} by {:?}", ROLES[who]);
            assert_eq!(read.notices.len(), usize::from(!ok), "ignored entries are reported");
            assert!(!read.is_damaged());
        }
    }
}

#[test]
fn corrections_of_others_need_an_editor() {
    for (who, ok) in [true, true, false, false].into_iter().enumerate() {
        for kind in ["EventCorrected", "EventRetracted"] {
            let mut f = Fixture::new();
            let note = f.write(0, "NoteAdded", json!({"text": "by the owner"}));
            let data = if kind == "EventCorrected" {
                json!({"target": note, "data": {"text": "y"}})
            } else {
                json!({"target": note})
            };
            f.write(who, kind, data);
            assert_eq!(f.kinds().len() == 2, ok, "{kind} by {:?}", ROLES[who]);
        }
    }
    let mut f = Fixture::new();
    let own = f.write(2, "NoteAdded", json!({"text": "by the logger"}));
    f.write(2, "EventRetracted", json!({"target": own}));
    assert_eq!(f.kinds().len(), 2, "a logger can take back their own entry");
}

#[test]
fn nobody_writes_in_the_name_of_another() {
    let mut f = Fixture::new();
    let owner = f.writers[0].id;
    f.write_in(1, "NoteAdded", json!({"text": "x"}), None, Some(owner));
    assert!(f.kinds().is_empty());
}

#[test]
fn entries_after_a_log_was_closed_are_ignored() {
    let mut f = Fixture::new();
    f.write(1, "NoteAdded", json!({"text": "before"}));
    let editor = f.writers[1].id;
    let entry = set_role(&f.vault, editor, Role::Viewer, &|_| 0, &f.writers[0].keys.sign);
    f.vault.apply(&entry, &f.accounts).unwrap();
    f.write(1, "NoteAdded", json!({"text": "after"}));
    let read = f.read();
    assert_eq!(read.items.len(), 1);
    assert!(matches!(read.notices[0].kind, NoticeKind::Ignored(_)));
    assert!(!read.is_damaged());
}

#[test]
fn meta_events_cannot_be_targets_and_stay_in_the_collection_of_their_target() {
    let mut f = Fixture::new();
    let note = f.write(0, "NoteAdded", json!({"text": "x"}));
    let retraction = f.write(0, "EventRetracted", json!({"target": note}));
    f.write(0, "EventRetracted", json!({"target": retraction}));
    f.write_in(0, "EventRetracted", json!({"target": note}), Some("care"), None);
    let read = f.read();
    assert_eq!(read.items.len(), 2);
    assert_eq!(read.notices.len(), 2);
    assert!(State::new(&read.items).timeline().is_empty());
}
