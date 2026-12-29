use crate::{Device, World, Written, free, lock, net::Link};
use hl_core::{Core, Draft, Error, Id, Pairing, Problem, Role, parse_id};
use serde_json::json;
use std::{
    collections::BTreeSet,
    sync::{Arc, atomic::Ordering::Relaxed},
};

const ROLES: [Role; 4] = [Role::Owner, Role::Editor, Role::Logger, Role::Viewer];

/// What may happen to an honest user. Anything else is a bug.
pub(crate) fn expected(what: &str, e: &Error) {
    let fine = matches!(
        e,
        Error::Offline
            | Error::Server(_)
            | Error::UnknownDevice
            | Error::Refused(_)
            | Error::Usage(_)
            | Error::NotFound(_)
    );
    assert!(fine, "{what}: {e:?}");
}

impl World {
    /// One random thing by one random device.
    pub(crate) fn act(&self) {
        if self.chance(20) {
            self.clock.fetch_add(self.below(60_000) as u64, Relaxed);
            return self.act_app();
        }
        let (i, kind) = {
            let mut rng = lock(&self.rng);
            (rng.below(self.count()), rng.below(100))
        };
        let d = self.device(i);
        self.clock.fetch_add(self.below(60_000) as u64, Relaxed);
        match kind {
            0..45 => self.write(i, &d),
            45..80 => self.sync(i, &d),
            _ => self.manage(i, &d),
        }
    }

    pub(crate) fn sync(&self, i: usize, d: &Device) {
        let result = hl_core::sync(&d.core, &Link { world: self, device: i });
        self.note(|| match &result {
            Ok(r) => format!("{i} syncs: {r:?}"),
            Err(e) => format!("{i} syncs: {e:?}"),
        });
        self.note_held(d);
        match result {
            Ok(r) if !self.was_evil.load(Relaxed) => {
                let accused = r.problems.iter().find(|(_, p)| p.is_serious() || *p == Problem::Locked);
                assert!(accused.is_none() && r.claims.is_empty(), "device {i} accuses an honest server: {r:?}");
            }
            Ok(_) => {}
            Err(e) => expected("sync", &e),
        }
    }

    /// Remembers what waits for a role. Every call that syncs can make something wait.
    pub(crate) fn note_held(&self, d: &Device) {
        for p in d.people() {
            let held = free(&d.core).held_back(&p).expect("the queue");
            lock(&self.held).extend(held);
        }
    }

    /// A person this device can write about.
    fn person(&self, d: &Device) -> Option<Id> {
        self.pick(&d.people())
    }

    pub(crate) fn write(&self, i: usize, d: &Device) {
        let Some(p) = self.person(d) else { return };
        let mut core = free(&d.core);
        let knew = known(&core, &p);
        let shut_out = Arc::new(core.shut_out(&p).expect("the accounts"));
        let vault_seq = core.vault_seq(&p).expect("a vault");
        let kind = self.below(100);
        let result = match kind {
            0..40 => note(&mut core, &p, self),
            40..55 => medicine(&mut core, &p, self),
            55..70 => dose(&mut core, &p, self),
            70..85 => correct(&mut core, &p, self),
            85..92 => retract(&mut core, &p, self),
            _ => resolve(&mut core, &p),
        };
        match result {
            Ok(ids) => {
                self.note(|| format!("{i} writes {ids:?}"));
                let one = |id| Written { person: p, id, knew: knew.clone(), shut_out: shut_out.clone(), vault_seq };
                lock(&d.written).extend(ids.into_iter().map(one));
            }
            Err(e) => {
                self.note(|| format!("{i} cannot write: {e}"));
                assert!(!matches!(e, Error::Damaged(_) | Error::Store(_) | Error::Crypto(_)), "{e:?}");
            }
        }
    }

    /// The first account shares its person with a device's account, which accepts.
    pub(crate) fn let_in(&self, i: usize) {
        let (owner, guest) = (self.device(0), self.device(i));
        let p = parse_id(&free(&owner.core).people()[0].id).expect("an ID");
        let theirs = free(&guest.core).account_id();
        let role = ROLES[self.below(3)];
        hl_core::sync(&owner.core, &Link { world: self, device: 0 }).expect("syncs");
        hl_core::share(&owner.core, &Link { world: self, device: 0 }, &p, &theirs, role).expect("shares");
        self.sync(i, &guest);
        hl_core::accept(&guest.core, &Link { world: self, device: i }, &p).expect("accepts");
    }

    /// Accounts, devices and members.
    fn manage(&self, i: usize, d: &Arc<Device>) {
        let link = Link { world: self, device: i };
        let kind = self.below(100);
        let other = self.device(self.below(self.count()));
        let (theirs, role) = (free(&other.core).account_id(), ROLES[self.below(4)]);
        let people = free(&d.core).people();
        let person = self.pick(&people).and_then(|p| parse_id(&p.id));
        let (what, result) = match (kind, person) {
            (0..30, Some(p)) => ("shares", hl_core::share(&d.core, &link, &p, &theirs, role)),
            (30..55, Some(p)) => ("accepts", hl_core::accept(&d.core, &link, &p)),
            (55..67, Some(p)) => ("changes a role", hl_core::set_role(&d.core, &link, &p, &theirs, role)),
            (67..72, Some(p)) => ("removes a member", hl_core::remove_member(&d.core, &link, &p, &theirs)),
            (72..75, Some(p)) => ("leaves", hl_core::leave(&d.core, &link, &p)),
            (75..90, _) if self.count() < 5 => ("pairs", self.pair(i, d)),
            (90..94, _) => ("removes a device", self.remove_device(i, d)),
            (94..97, _) if self.count() < 5 => ("is copied", self.copy(d)),
            (97..100, _) => {
                let name = format!("Person {}", self.clock.load(Relaxed));
                ("adds a person", free(&d.core).add_person(&name, "cli").map(drop))
            }
            _ => return,
        };
        self.note(|| format!("{i} {what} ({role:?}): {result:?}"));
        if let Err(e) = result {
            expected(what, &e);
        }
    }

    pub(crate) fn pair(&self, i: usize, d: &Device) -> Result<(), Error> {
        let (mut env, skew) = self.env();
        // The new device gets its own connection; its number is not known yet.
        let new = self.link();
        let pairing = Pairing::start(&mut env, &new)?;
        hl_core::approve_pairing(&d.core, &Link { world: self, device: i }, &pairing.code())?;
        if let Some(core) = pairing.finish_in_memory(env, &new)? {
            self.join(core, skew);
        }
        Ok(())
    }

    fn remove_device(&self, i: usize, d: &Device) -> Result<(), Error> {
        let devices = free(&d.core).devices()?;
        // Most accounts need all they have.
        let Some(target) = self.pick(&devices) else { return Ok(()) };
        let key = free(&d.core).find_device(&target.id)?;
        hl_core::remove_device(&d.core, &Link { world: self, device: i }, &key)
    }

    /// The disk of a device is copied, and both go on.
    fn copy(&self, d: &Device) -> Result<(), Error> {
        let (mut env, _) = self.env();
        let (clock, skew) = (self.clock.clone(), d.skew);
        env.clock = Box::new(move || {
            jiff::Timestamp::from_millisecond(clock.load(Relaxed) as i64 + skew).expect("a time in this century")
        });
        let core = free(&d.core).duplicate(env)?;
        let copy = self.join(core, d.skew);
        *lock(&self.device(copy).written) = lock(&d.written).clone();
        Ok(())
    }
}

pub(crate) fn known(core: &Core, p: &Id) -> Arc<BTreeSet<Id>> {
    Arc::new(core.state(p).expect("a state").ids().copied().collect())
}

type Ids = Result<Vec<String>, Error>;

fn add(core: &mut Core, p: &Id, kind: &str, data: &serde_json::Value) -> Ids {
    Ok(vec![core.add(p, Draft::from_json(kind, data, "cli")?)?.id])
}
fn note(core: &mut Core, p: &Id, w: &World) -> Ids {
    let text = format!("note {}", w.below(1000));
    add(core, p, "NoteAdded", &json!({ "text": text }))
}
fn medicine(core: &mut Core, p: &Id, w: &World) -> Ids {
    let regimens = core.state(p)?.regimens();
    let (choice, n) = (w.pick(&regimens), 1 + w.below(90));
    let dose = json!({"amount": n.to_string(), "unit": "mg"});
    match choice.filter(|_| n > 30) {
        Some(r) if n % 5 == 0 => add(core, p, "RegimenStopped", &json!({"regimen": r.id, "effective": "2027-01-20"})),
        Some(r) => add(core, p, "RegimenChanged", &json!({"regimen": r.id, "effective": "2027-01-10", "dose": dose})),
        None => {
            let schedule = json!({"rule": {"kind": "daily"}, "times": [{"at": "08:00"}, {"at": "20:00"}],
                "zone": "Europe/Berlin", "follow": "zone"});
            let mut ids = add(core, p, "MedicineDefined", &json!({"name": format!("Medicine {n}")}))?;
            let plan = json!({"medicine": ids[0], "dose": dose, "schedule": schedule, "start": "2027-01-01"});
            // Saved or not, the first entry is there.
            ids.extend(add(core, p, "RegimenStarted", &plan).unwrap_or_default());
            Ok(ids)
        }
    }
}
fn dose(core: &mut Core, p: &Id, w: &World) -> Ids {
    let slots = core.slots(p, core.today())?;
    let Some(s) = w.pick(&slots) else { return note(core, p, w) };
    if w.chance(30) {
        return add(core, p, "DoseSkipped", &json!({"slot": s.id}));
    }
    let dose = json!({"medicine": s.medicine, "amount": "1", "unit": "mg", "slot": s.id});
    add(core, p, "DoseTaken", &dose)
}
fn any_note(core: &Core, p: &Id, w: &World) -> Result<Option<Id>, Error> {
    let notes = core.state(p)?.list("NoteAdded");
    Ok(w.pick(&notes).and_then(|n| parse_id(&n.id)))
}
fn correct(core: &mut Core, p: &Id, w: &World) -> Ids {
    let Some(n) = any_note(core, p, w)? else { return note(core, p, w) };
    let text = format!("corrected {}", w.below(1000));
    add(core, p, "EventCorrected", &json!({"target": hl_core::id_hex(&n), "data": {"text": text}}))
}
fn retract(core: &mut Core, p: &Id, w: &World) -> Ids {
    let Some(n) = any_note(core, p, w)? else { return note(core, p, w) };
    Ok(vec![core.retract(p, &n, None, "cli")?.id])
}
fn resolve(core: &mut Core, p: &Id) -> Ids {
    let Some(c) = core.state(p)?.conflicts().first().cloned() else { return Ok(vec![]) };
    let ids: Vec<Id> = c.events.iter().filter_map(|e| parse_id(e)).collect();
    Ok(vec![core.resolve(p, &ids, &ids[..1], None, "cli")?.id])
}
