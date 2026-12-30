use crate::{Device, World, Written, free, lock, server, steps::known};
use hl_core::{Draft, Id, Problem, id_hex, parse_id};
use hl_schema::{Read, Value, cbor};
use hl_server::{Server, memory::Memory, storage::*};
use hl_sync::{Request, Response};
use serde_json::json;
use std::{collections::BTreeSet, sync::atomic::Ordering::Relaxed};

/// What a hostile server does to some devices.
pub enum Evil {
    /// Leaves out one entry.
    Hide { device: usize, vault: Id, cursor: u64 },
    /// Shows a state from the past.
    Rollback { device: usize, old: Server<Memory> },
    /// Keeps two histories.
    Fork { devices: BTreeSet<usize>, other: Server<Memory> },
    /// Leaves out the newest admin entries, and lies about how many there are.
    CutLog { device: usize, vault: Id, last: u64 },
    /// Says that the content of the newest entries was deleted.
    Strip { device: usize, vault: Id, after: u64 },
}

impl Evil {
    pub(crate) fn server(&self, d: usize, method: &str) -> Option<&Server<Memory>> {
        match self {
            Self::Rollback { device, old } if *device == d && method == "GET" => Some(old),
            Self::Fork { devices, other } if devices.contains(&d) => Some(other),
            _ => None,
        }
    }
    pub(crate) fn change(&self, d: usize, r: &Request, answer: &mut Response) {
        if r.method != "GET" || answer.status != 200 {
            return;
        }
        let Ok(mut v) = cbor::decode(&answer.body) else { return };
        match self {
            Self::Hide { device, vault, cursor }
                if *device == d && r.path.starts_with(&format!("/v1/vaults/{}/entries", id_hex(vault))) =>
            {
                let hidden = |e: &Value| e.as_list().is_ok_and(|e| e[0].as_u64() == Ok(*cursor));
                if let Some(Value::Array(list)) = field(&mut v, "entries") {
                    list.retain(|e| !hidden(e));
                }
            }
            Self::Strip { device, vault, after }
                if *device == d && r.path.starts_with(&format!("/v1/vaults/{}/entries", id_hex(vault))) =>
            {
                let Some(Value::Array(list)) = field(&mut v, "entries") else { return };
                for e in list {
                    if let Value::Array(e) = e
                        && e[0].as_u64().is_ok_and(|c| c > *after)
                        && let Value::Array(entry) = &mut e[1]
                    {
                        entry[2] = Value::Null;
                    }
                }
            }
            Self::CutLog { device, vault, last } if *device == d => {
                if r.path.starts_with(&format!("/v1/vaults/{}/entries", id_hex(vault))) {
                    if let Some(seq) = field(&mut v, "seq") {
                        *seq = cbor::uint(*last);
                    }
                } else if let Some(from) = r.path.strip_prefix(&format!("/v1/vaults/{}/log?from=", id_hex(vault))) {
                    let from: u64 = from.parse().unwrap_or(0);
                    if let Value::Array(list) = &mut v {
                        list.truncate((last + 1).saturating_sub(from) as usize);
                    }
                }
            }
            _ => return,
        }
        answer.body = cbor::encode(&v);
    }
}

fn field<'a>(v: &'a mut Value, name: &str) -> Option<&'a mut Value> {
    let Value::Map(fields) = v else { return None };
    fields.iter_mut().find(|(k, _)| k.as_text() == Some(name)).map(|(_, v)| v)
}

impl World {
    /// Two devices that write to the same record: the victim and a witness.
    fn pair_of_writers(&self) -> Option<(usize, usize, Id)> {
        let writes = |d: &Device, p: &Id| {
            let core = free(&d.core);
            core.person_info(p).is_ok_and(|i| matches!(i.role, Some("owner" | "editor" | "logger")) && !i.pending)
        };
        let all: Vec<_> = (0..self.count()).map(|i| (i, self.device(i))).filter(|(_, d)| !d.is_gone()).collect();
        for (a, x) in &all {
            for p in x.people() {
                if let Some((b, _)) = all.iter().find(|(b, y)| b != a && writes(x, &p) && writes(y, &p)) {
                    return Some((*a, *b, p));
                }
            }
        }
        None
    }

    /// Pairs a new device with one that can write.
    fn second_writer(&self) {
        let writes = |i: &usize| {
            let d = self.device(*i);
            let people = free(&d.core).people();
            !d.is_gone() && people.iter().any(|p| matches!(p.role, Some("owner" | "editor" | "logger")) && !p.pending)
        };
        let Some(i) = (0..self.count()).find(writes) else { return };
        if self.pair(i, &self.device(i)).is_ok() {
            self.calm_sync(self.count() - 1);
        }
    }

    fn say(&self, i: usize, p: &Id) {
        let d = self.device(i);
        let draft = Draft::from_json("NoteAdded", &json!({"text": "seen by some"}), "cli").expect("a note");
        {
            let mut core = free(&d.core);
            let vault_seq = core.vault_seq(p).expect("a vault");
            let (knew, shut_out) = (known(&core, p), core.shut_out(p).expect("the accounts").into());
            let id = core.add(p, draft).expect("can write").id;
            lock(&d.written).push(Written { person: *p, id, knew, shut_out, vault_seq });
        }
        self.calm_sync(i);
    }
    fn storage_of(&self, vault: &Id) -> (u64, u64) {
        self.runtime.block_on(async {
            let mut tx = self.storage.begin().await.expect("a transaction");
            let cursor = tx.vault_cursor(vault, false).await.expect("a cursor").expect("the vault");
            (cursor, tx.vault_log(vault, 0).await.expect("a log").len() as u64 - 1)
        })
    }

    /// One hostile action, and proof that the victim says so. Afterwards the server is honest again.
    pub(crate) fn be_evil(&self, seed: u64) -> Option<&'static str> {
        let writers = self.pair_of_writers().or_else(|| {
            self.second_writer();
            self.pair_of_writers()
        });
        let (victim, witness, p) = writers?;
        let is_reported = |what: &str| {
            let r = self.calm_sync(victim).expect("the victim is not removed");
            self.note(|| format!("{victim} after {what}: {r:?}"));
            use Problem::{HoldingBack, NoContent, NotAvailable, OtherHistory};
            let bad = |x: &Problem| matches!(x, HoldingBack | OtherHistory | NotAvailable | NoContent);
            let mine = |id: &Option<String>| id.as_deref().and_then(parse_id) == Some(p);
            assert!(r.problems.iter().any(|(id, x)| mine(id) && bad(x)), "{what} was not reported");
            let core = free(&self.device(victim).core).sync_problems();
            assert!(!core.is_empty(), "the problem was forgotten");
        };
        self.was_evil.store(true, Relaxed);
        let done = match seed % 5 {
            0 => {
                self.say(witness, &p);
                let cursor = self.storage_of(&p).0;
                *lock(&self.evil) = Some(Evil::Hide { device: victim, vault: p, cursor });
                self.say(witness, &p);
                is_reported("a hidden entry");
                Some("hidden entry")
            }
            4 => {
                let after = self.storage_of(&p).0;
                *lock(&self.evil) = Some(Evil::Strip { device: victim, vault: p, after });
                self.say(witness, &p);
                is_reported("an entry without content");
                Some("entry without content")
            }
            1 => {
                let old = self.runtime.block_on(self.storage.copy());
                self.say(witness, &p);
                self.calm_sync(victim);
                *lock(&self.evil) = Some(Evil::Rollback { device: victim, old: server(old, &self.clock) });
                is_reported("an old state");
                Some("old state")
            }
            2 => {
                let copy = self.runtime.block_on(self.storage.copy());
                let other = server(copy, &self.clock);
                *lock(&self.evil) = Some(Evil::Fork { devices: BTreeSet::from([victim]), other });
                // In all records: a sync is never about one alone.
                let admin = || {
                    let d = self.device(victim);
                    let people = d.people();
                    let core = free(&d.core);
                    people.into_iter().map(|q| (q, core.vault_seq(&q).expect("a vault"))).collect::<Vec<_>>()
                };
                let before = admin();
                self.say(victim, &p);
                // The access of an app that is over ends with any sync, so also on the wrong server.
                self.torn.store(admin() != before, Relaxed);
                self.say(witness, &p);
                self.say(witness, &p);
                *lock(&self.evil) = None;
                is_reported("two histories");
                Some("two histories")
            }
            _ => {
                let last = self.storage_of(&p).1;
                *lock(&self.evil) = Some(Evil::CutLog { device: victim, vault: p, last });
                let owner = (0..self.count()).find(|i| {
                    let d = self.device(*i);
                    *i != victim
                        && !d.is_gone()
                        && free(&d.core).person_info(&p).is_ok_and(|i| i.role == Some("owner") && !i.pending)
                });
                // A new member makes the log longer.
                let Some(owner) = owner else {
                    *lock(&self.evil) = None;
                    return None;
                };
                let (env, skew) = self.env();
                let guest = self.join(hl_core::Core::in_memory(env).expect("a record"), skew);
                let g = self.device(guest);
                hl_core::connect(&g.core, &self.link(), "memory", None).expect("connects");
                let theirs = free(&g.core).account_id();
                let link = crate::net::Link { world: self, device: owner };
                if hl_core::share(&self.device(owner).core, &link, &p, &theirs, hl_core::Role::Viewer).is_ok() {
                    self.say(owner, &p);
                    is_reported("a shortened log");
                    Some("shortened log")
                } else {
                    None
                }
            }
        };
        *lock(&self.evil) = None;
        done
    }
}
