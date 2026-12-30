use crate::{Device, World, free, lock, net::Link};
use hl_core::{Error, Id, SyncReport, id_hex, parse_id, time};
use hl_server::storage::{Storage, Tx};
use serde_json::Value as Json;
use std::{collections::BTreeMap, sync::atomic::Ordering::Relaxed};

impl World {
    /// The network is good again. After a while everyone has everything, once.
    pub(crate) fn settle(&self) {
        while !lock(&self.late).is_empty() {
            self.deliver_late();
        }
        for round in 0.. {
            assert!(round < 12, "the devices never agree");
            self.note(|| format!("--- round {round}"));
            let mut quiet = true;
            for i in 0..self.count() {
                if let Some(r) = self.calm_sync(i) {
                    self.note(|| format!("{i}: {r:?}"));
                    quiet &= r.sent == 0 && r.received == 0 && r.ended.is_empty() && r.problems.iter().all(not_allowed);
                }
            }
            quiet &= self.calm_sync_app();
            if quiet && round > 0 {
                break;
            }
        }
        self.check();
    }

    /// `None` for a device that was removed.
    pub(crate) fn calm_sync(&self, i: usize) -> Option<SyncReport> {
        let d = self.device(i);
        let result = hl_core::sync(&d.core, &Link { world: self, device: i });
        self.note_held(&d);
        match result {
            Ok(r) => {
                assert!(r.failed.is_empty(), "device {i}: {:?}", r.failed);
                Some(r)
            }
            Err(Error::UnknownDevice) => {
                assert!(self.was_removed(&d), "device {i} is shut out");
                d.gone.store(true, Relaxed);
                None
            }
            Err(e) => panic!("device {i}: {e:?}"),
        }
    }
    /// Looks at what the server really has.
    fn was_removed(&self, d: &Device) -> bool {
        let (me, account) = {
            let core = free(&d.core);
            let mine = core.devices().expect("the list of devices").into_iter().find(|d| d.this);
            (mine.expect("this device").id, core.account_id())
        };
        let log = self.runtime.block_on(async {
            let mut tx = self.storage.begin().await.expect("a transaction");
            tx.account_log(&account, 0).await.expect("a log").expect("the account")
        });
        let account = hl_account::Account::replay(&log).expect("a valid log");
        account.unlockers.iter().all(|u| hex::encode(u.sign_pk) != me)
    }

    fn check(&self) {
        // What each person's record looks like, and on which device.
        let mut views: BTreeMap<Id, (usize, Json, Vec<String>)> = BTreeMap::new();
        for i in 0..self.count() {
            let d = self.device(i);
            if d.is_gone() {
                continue;
            }
            let people = d.people();
            let mut core = free(&d.core);
            for v in core.verify().expect("verify") {
                assert!(
                    v.damaged.is_empty() && (v.no_key == 0 || v.person.role.is_none()),
                    "device {i}: damaged {:?}, {} without key",
                    v.damaged,
                    v.no_key
                );
                // Someone who was removed may have gone on writing for a while.
                assert!(v.ignored.is_empty() || v.person.role.is_none(), "device {i} ignores {:?}", v.ignored);
            }
            for p in people {
                let now = "2027-01-10T12:00:00Z".parse().expect("a time");
                let zone = time::zone("Europe/Berlin").expect("a zone");
                let state = core.state(&p).expect("a state").snapshot("2027-01-10".parse().expect("a day"), &zone, now);
                let events = core.export_events(&p).expect("events");
                let mut ids: Vec<String> = events.iter().filter_map(|e| e["id"].as_str().map(str::to_owned)).collect();
                ids.sort();
                let all = ids.len();
                ids.dedup();
                assert_eq!(ids.len(), all, "device {i} has an entry twice");
                match views.get(&p) {
                    None => drop(views.insert(p, (i, state, ids))),
                    Some((first, s, n)) => {
                        assert_eq!(*n, ids, "devices {first} and {i} have different entries");
                        assert_eq!(*s, state, "devices {first} and {i} show different things");
                    }
                }
            }
        }
        // Written before the disk was copied, and only then sent: either copy may put it behind entries that the other
        // never saw. Then the other cannot say that it knew it. That can show a conflict too many, never hide one.
        let mut authors: BTreeMap<Id, usize> = BTreeMap::new();
        for i in 0..self.count() {
            for w in lock(&self.device(i).written).iter() {
                *authors.entry(parse_id(&w.id).expect("an ID")).or_default() += 1;
            }
        }
        // The same goes for what waited for a role while later entries went out.
        let held = lock(&self.held).clone();
        let moved = |k: &Id| held.contains(k) || authors.get(k).is_some_and(|n| *n > 1);
        for i in 0..self.count() {
            let d = self.device(i);
            if d.is_gone() {
                continue;
            }
            let people = d.people();
            let mut core = free(&d.core);
            let mut waiting = BTreeMap::new();
            for w in lock(&d.written).iter().filter(|w| people.contains(&w.person)) {
                let p = &w.person;
                let found = views.get(p).is_some_and(|(_, _, ids)| ids.contains(&w.id));
                let waiting = waiting.entry(*p).or_insert_with(|| core.waiting(p).expect("the queue"));
                assert!(
                    found || waiting.contains(&w.id),
                    "device {i} saved {} for {}, and it is lost",
                    w.id,
                    id_hex(p)
                );
                let state = core.state(p).expect("a state");
                let id = parse_id(&w.id).expect("an ID");
                let forgot = |k: &&Id| **k != id && !moved(k) && state.event(k).is_some() && !state.knew(&id, k);
                if found && let Some(k) = w.knew.iter().find(forgot) {
                    panic!("device {i} wrote {} and knew {}, but the entry does not say so", w.id, id_hex(k));
                }
            }
        }
        self.check_shut_out();
        self.check_app();
    }

    /// Whoever was removed opens nothing that was written by someone who knew it, whatever the server gives them.
    fn check_shut_out(&self) {
        let all: Vec<_> = (0..self.count()).map(|i| self.device(i)).collect();
        for (i, d) in all.iter().enumerate().filter(|(_, d)| !d.is_gone()) {
            let written: Vec<_> = lock(&d.written).iter().filter(|w| !w.shut_out.is_empty()).cloned().collect();
            if written.is_empty() {
                continue;
            }
            let (backup, places, people) = {
                let mut core = free(&d.core);
                let people = d_people(&core);
                let places: BTreeMap<Id, _> =
                    people.iter().map(|p| (*p, core.places(p).expect("the entries"))).collect();
                (core.backup().expect("a backup"), places, people)
            };
            for (n, other) in all.iter().enumerate() {
                let core = free(&other.core);
                let key = core.device_key();
                let has = d_people(&core);
                let opens = core.could_open(&backup).expect("logs that check out");
                for w in written.iter().filter(|w| w.shut_out.contains(&key) && people.contains(&w.person)) {
                    // Invited again, they may read everything.
                    if !other.is_gone() && has.contains(&w.person) {
                        continue;
                    }
                    // So may who was invited again and has left since: they had the key in between.
                    if core.let_in_after(&backup, &w.person, w.vault_seq).expect("logs that check out") {
                        continue;
                    }
                    let at = places[&w.person].get(&w.id).map_or(&[][..], Vec::as_slice);
                    assert!(
                        !at.iter().any(|a| opens.contains(a)),
                        "device {n} was removed and can read {} of {i}",
                        w.id
                    );
                }
            }
        }
    }
}

fn d_people(core: &hl_core::Core) -> Vec<Id> {
    core.people().iter().filter(|p| p.role.is_some()).filter_map(|p| parse_id(&p.id)).collect()
}

fn not_allowed((_, p): &(Option<String>, hl_core::Problem)) -> bool {
    *p == hl_core::Problem::NotAllowed
}
