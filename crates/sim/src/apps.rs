//! One third-party app among the devices. It is connected and disconnected at random, and its time runs out.
use crate::{Device, World, Written, free, lock, net::Link, steps::expected, steps::known};
use hl_core::{AppGrant, Core, Draft, Error, Id, Problem, grant_app, id_hex, parse_id};
use serde_json::{Value as Json, json};
use std::{collections::BTreeMap, collections::BTreeSet, sync::Arc, sync::atomic::Ordering::Relaxed};

/// Its number, where devices have theirs.
pub(crate) const APP: usize = 1000;

fn note_ids(events: &[Json]) -> BTreeSet<String> {
    let notes = events.iter().filter(|e| e["type"] == "NoteAdded");
    notes.filter_map(|e| e["id"].as_str().map(str::to_owned)).collect()
}

impl World {
    /// A device, or the app.
    pub(crate) fn who(&self, i: usize) -> Option<Arc<Device>> {
        if i == APP { Some(self.app.clone()) } else { lock(&self.devices).get(i).cloned() }
    }

    pub(crate) fn act_app(&self) {
        let link = Link { world: self, device: APP };
        match self.below(100) {
            0..25 => self.connect_app(),
            25..32 => self.disconnect_app(),
            32..65 => self.write_app(),
            _ => {
                let result = hl_core::sync(&self.app.core, &link);
                self.note(|| format!("the app syncs: {result:?}"));
                match result {
                    Ok(r) if !self.was_evil.load(Relaxed) => {
                        let accused = r.problems.iter().any(|(_, p)| p.is_serious());
                        assert!(!accused && r.claims.is_empty(), "the app accuses an honest server: {r:?}");
                    }
                    Ok(_) => {}
                    Err(e) => expected("the app syncs", &e),
                }
            }
        }
    }

    fn connect_app(&self) {
        let i = self.below(self.count());
        let d = self.device(i);
        let Some(p) = self.pick(&d.people()) else { return };
        let request = free(&self.app.core).app_request("App", &["notes"], true).expect("a request");
        let minutes = jiff::SignedDuration::from_mins(5 + self.below(60) as i64);
        let grant = AppGrant {
            collections: request.collections.clone(),
            write: self.chance(90),
            history: self.chance(60),
            until: free(&d.core).now() + minutes,
        };
        let (knew, shut_out, vault_seq) = {
            let mut core = free(&d.core);
            let shut_out = Arc::new(core.shut_out(&p).expect("the accounts"));
            (known(&core, &p), shut_out, core.vault_seq(&p).expect("a vault"))
        };
        let result = grant_app(&d.core, &Link { world: self, device: i }, &p, &request, &grant);
        self.note_held(&d);
        // It writes a note, which is an entry like any other. The end tells it from the notes of other devices.
        let until = json!(hl_core::time::utc_text(grant.until));
        let events = free(&d.core).export_events(&p).unwrap_or_default();
        let is_new = |e: &&Json| e["id"].as_str().and_then(parse_id).is_some_and(|id| !knew.contains(&id));
        let mut notes = events.iter().filter(|e| e["type"] == "AccessLogged" && e["data"]["until"] == until);
        let mine = notes.find(is_new);
        if let Some(id) = mine.and_then(|e| e["id"].as_str()) {
            lock(&d.written).push(Written { person: p, id: id.into(), knew, shut_out, vault_seq });
        }
        self.note(|| format!("{i} connects the app: {result:?}"));
        if let Err(e) = result {
            expected("connects an app", &e);
        }
    }
    fn disconnect_app(&self) {
        let i = self.below(self.count());
        let d = self.device(i);
        let app = free(&self.app.core).account_id();
        let Some(p) = self.pick(&d.people()) else { return };
        let result = hl_core::revoke_app(&d.core, &Link { world: self, device: i }, &p, &app);
        self.note(|| format!("{i} disconnects the app: {result:?}"));
        if let Err(e) = result {
            expected("disconnects an app", &e);
        }
    }

    fn write_app(&self) {
        let Some(p) = self.pick(&self.app.people()) else { return };
        let mut core = free(&self.app.core);
        let mine: Vec<Id> = lock(&self.app_wrote).iter().filter(|(q, _)| *q == p).map(|(_, id)| *id).collect();
        let text = json!({"text": format!("app note {}", self.below(1000))});
        let result = match self.pick(&mine) {
            Some(id) if self.chance(30) => core.correct(&p, &id, &text, None, "app").map(|_| None),
            Some(id) if self.chance(15) => core.retract(&p, &id, None, "app").map(|_| None),
            _ => add_note(&mut core, &p, &text).map(Some),
        };
        self.note(|| format!("the app writes: {result:?}"));
        match result {
            Ok(id) => lock(&self.app_wrote).extend(id.map(|id| (p, id))),
            Err(e) => expected("the app writes", &e),
        }
    }

    /// Returns whether nothing happened.
    pub(crate) fn calm_sync_app(&self) -> bool {
        match hl_core::sync(&self.app.core, &Link { world: self, device: APP }) {
            Ok(r) => {
                self.note(|| format!("app: {r:?}"));
                assert!(r.failed.is_empty(), "the app: {:?}", r.failed);
                let fine = |p: &Problem| matches!(p, Problem::NotAllowed | Problem::Locked);
                r.sent == 0 && r.received == 0 && r.ended.is_empty() && r.problems.iter().all(|(_, p)| fine(p))
            }
            // Nobody ever connected it.
            Err(Error::UnknownDevice) => {
                assert!(free(&self.app.core).people().is_empty(), "the app is shut out");
                true
            }
            Err(e) => panic!("the app: {e:?}"),
        }
    }

    /// It has all that it was given, nothing else, and nothing that it wrote is lost.
    pub(crate) fn check_app(&self) {
        let mut core = free(&self.app.core);
        for v in core.verify().expect("verify") {
            assert!(v.damaged.is_empty(), "the app: damaged {:?}", v.damaged);
        }
        let app = core.account_id();
        let rights = core.app_rights();
        // What members have.
        let mut views: BTreeMap<Id, (BTreeSet<String>, bool)> = BTreeMap::new();
        for d in (0..self.count()).map(|i| self.device(i)).filter(|d| !d.is_gone()) {
            for p in d.people() {
                let member = free(&d.core);
                let events = member.export_events(&p).expect("events");
                let found = member.apps(&p).expect("apps").into_iter().find(|a| a.id == hex::encode(app));
                let connected = found.is_some();
                let role = member.people().into_iter().find(|q| parse_id(&q.id) == Some(p)).and_then(|q| q.role);
                if let Some(until) = found.and_then(|a| a.until)
                    && matches!(role, Some("owner" | "editor"))
                {
                    // The clock may have moved a little since the last sync.
                    let late = member.now().duration_since(until);
                    assert!(late < jiff::SignedDuration::from_mins(10), "the app is connected {late:#} after its end");
                }
                assert_eq!(connected, rights.contains_key(&p), "the app and {p:?} disagree about its access");
                views.insert(p, (note_ids(&events), member.app_ended_before(&p, &app).expect("a vault")));
            }
        }
        for p in rights.keys() {
            let Some((all, _)) = views.get(p) else { continue };
            let events = core.export_events(p).expect("events");
            let notes = note_ids(&events);
            assert!(events.iter().all(|e| e["type"] != "MedicineDefined"), "the app reads too much");
            assert!(notes.is_subset(all), "the app has a note that members do not have");
            if core.app_has_every_key(p).expect("a vault") {
                assert_eq!(&notes, all, "the app misses notes");
            }
        }
        for (p, id) in lock(&self.app_wrote).iter() {
            // What was not sent when its access ended stays with the app.
            let Some((all, false)) = views.get(p) else { continue };
            let id = id_hex(id);
            assert!(all.contains(&id) || core.waiting(p).expect("the queue").contains(&id), "the app's {id} is lost");
        }
    }
}

fn add_note(core: &mut Core, p: &Id, text: &Json) -> Result<Id, Error> {
    let r = core.add(p, Draft::from_json("NoteAdded", text, "app")?)?;
    Ok(parse_id(&r.id).expect("an ID"))
}
