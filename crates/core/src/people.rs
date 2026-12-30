use crate::{
    Core, Draft, Error, PersonInfo, Result, Verification,
    model::{Model, log_meta},
};
use hl_account::build;
use hl_log::State;
use hl_schema::{Id, Map, cbor, json};
use hl_store::Tx;
use serde_json::Value as Json;
use std::collections::BTreeMap;

const NAMES: &str = "name/";
pub(crate) fn names(tx: &Tx) -> Result<BTreeMap<String, String>> {
    let one =
        |(key, name): (String, Vec<u8>)| Some((key.strip_prefix(NAMES)?.to_owned(), String::from_utf8(name).ok()?));
    Ok(tx.metas(NAMES)?.into_iter().filter_map(one).collect())
}

impl Core {
    /// Everyone this account can see, by name.
    pub fn people(&self) -> Vec<PersonInfo> {
        self.records(true)
    }
    /// Those this account has access to now, or those that ended.
    fn records(&self, active: bool) -> Vec<PersonInfo> {
        let mut out: Vec<_> = self.m.vaults.values().map(|p| p.info(&self.m.me, &self.m.device)).collect();
        out.retain(|p| p.role.is_some() == active);
        out.sort_by(|a, b| (a.name.to_lowercase(), &a.id).cmp(&(b.name.to_lowercase(), &b.id)));
        out
    }
    pub fn person_info(&self, person: &Id) -> Result<PersonInfo> {
        Ok(self.m.person(person)?.info(&self.m.me, &self.m.device))
    }

    /// Finds a person by full name, ignoring case, or by the beginning of the vault ID. A record that is no longer
    /// shared with this account can still be read here.
    pub fn find_person(&self, name: &str) -> Result<Id> {
        match self.find_in(&self.people(), name) {
            Err(Error::NotFound(_)) => self.find_in(&self.records(false), name),
            other => other,
        }
    }
    fn find_in(&self, people: &[PersonInfo], name: &str) -> Result<Id> {
        let wanted = name.trim().to_lowercase();
        let mut found: Vec<_> = people.iter().filter(|p| p.name.to_lowercase() == wanted).collect();
        if found.is_empty() && wanted.len() >= 6 {
            found = people.iter().filter(|p| p.id.starts_with(&wanted)).collect();
        }
        match found[..] {
            [one] => hl_schema::parse_id(&one.id).ok_or_else(|| Error::NotFound("this person".into())),
            [] => Err(Error::NotFound("a person with this name".into())),
            _ => Err(Error::usage("two people have this name; use the ID from `person list`")),
        }
    }

    /// The person for a command. Never guesses: with more than one person, one must be named.
    pub fn choose_person(&self, name: Option<&str>) -> Result<Id> {
        if let Some(name) = name {
            return self.find_person(name);
        }
        let people = self.people();
        match &people[..] {
            // A record that cannot be opened is still somebody's.
            [one] if self.m.broken.is_empty() => {
                hl_schema::parse_id(&one.id).ok_or_else(|| Error::NotFound("this person".into()))
            }
            [] if self.m.broken.is_empty() => Err(Error::usage("there is no person yet")),
            [] if self.m.broken.values().any(|e| matches!(e, Error::NewerVersion)) => Err(Error::NewerVersion),
            [] => Err(Error::Damaged("the record cannot be opened; run `hl verify`".into())),
            _ => Err(Error::usage("there is more than one person; say which one with --person NAME")),
        }
    }

    /// A new vault with this device as the first owner's device.
    pub fn add_person(&mut self, name: &str, source: &'static str) -> Result<PersonInfo> {
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::usage("a person needs a name"));
        }
        if self.people().iter().any(|p| p.name.to_lowercase() == name.to_lowercase()) {
            return Err(Error::usage("there is already a person with this name"));
        }
        if self.m.server.is_some() && self.m.vaults.len() >= 20 {
            return Err(Error::Refused("an account can hold 20 records"));
        }
        let m = &mut self.m;
        let made = self.db.write(|tx| {
            m.reload_if_changed(tx)?;
            m.create_vault(tx, name, source)
        });
        if made.is_err() {
            self.db.read(|tx| m.reload(tx))?;
        }
        self.person_info(&made?)
    }

    /// "you", the name of an app, the name that was given to the account on this device, or the beginning of its ID.
    pub fn author_name(&self, author: &str) -> String {
        match self.m.names.get(author) {
            _ if author == hex::encode(self.m.me) => "you".into(),
            Some(name) => name.clone(),
            None => self.app_name(author).unwrap_or_else(|| author.get(..8).unwrap_or(author).into()),
        }
    }
    /// Such as "Pain diary (app)", so that an app cannot pass for a person.
    fn app_name(&self, author: &str) -> Option<String> {
        let id: hl_crypto::Hash = hex::decode(author).ok()?.try_into().ok()?;
        let name = self.m.vaults.values().find_map(|p| p.app_notes.get(&id))?;
        Some(format!("{} (app)", name.name))
    }
    pub fn names(&self) -> &BTreeMap<String, String> {
        &self.m.names
    }
    /// Names an account, a device or an app, by its ID in hex. An empty name takes it back. Nobody else sees it.
    pub fn set_name(&mut self, key: &str, name: &str) -> Result<()> {
        let name = name.trim();
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Error::usage("this is not an ID"));
        }
        if name == "you" || name.chars().count() > 60 {
            return Err(Error::usage("choose another name"));
        }
        let (key, m) = (key.to_lowercase(), &mut self.m);
        self.db.write(|tx| {
            let meta = format!("{NAMES}{key}");
            if name.is_empty() {
                tx.delete_meta(&meta)?
            } else {
                tx.set_meta(&meta, name.as_bytes())?
            }
            m.reload_if_changed(tx)?;
            m.names = names(tx)?;
            Ok(())
        })
    }

    /// Records that cannot be opened: the beginning of their ID, and why.
    pub fn broken_records(&self) -> Vec<(String, String)> {
        self.m.broken.iter().map(|(id, e)| (hl_schema::id_hex(id)[..8].to_owned(), e.to_string())).collect()
    }

    /// Turns the entries of a person into text. `private` allows naming private ones.
    pub fn words(&self, person: &Id, private: bool) -> Result<crate::text::Words<'_>> {
        Ok(crate::text::Words { state: self.state(person)?, zone: self.zone(), private, exact: None })
    }

    pub fn state(&self, person: &Id) -> Result<&State> {
        Ok(&self.m.person(person)?.state)
    }

    pub fn apps(&self, person: &Id) -> Result<Vec<crate::AppInfo>> {
        let p = self.m.person(person)?;
        let info = |a: &hl_account::App| {
            let id = hex::encode(a.app_id);
            let noted = p.app_notes.get(&a.app_id);
            let own = noted.map(|n| n.name.clone());
            crate::AppInfo {
                name: self.m.names.get(&id).cloned().or(own).unwrap_or_else(|| format!("App {}", &id[..8])),
                write: a.write,
                collections: a.collections().into_iter().collect(),
                until: noted.map(|n| n.until),
                id,
            }
        };
        Ok(p.vault.apps.iter().map(info).collect())
    }
    /// By the beginning of its ID.
    pub fn find_app(&self, person: &Id, text: &str) -> Result<hl_crypto::Hash> {
        let text = text.trim().to_lowercase();
        let apps = &self.m.person(person)?.vault.apps;
        let found: Vec<hl_crypto::Hash> =
            apps.iter().map(|a| a.app_id).filter(|a| hex::encode(a).starts_with(&text)).collect();
        match found[..] {
            [one] if text.len() >= 6 => Ok(one),
            [] => Err(Error::NotFound("this app".into())),
            _ => Err(Error::usage("write more characters of the app's ID")),
        }
    }

    /// Checks every chain and signature again, from the raw entries.
    pub fn verify(&mut self) -> Result<Vec<Verification>> {
        let m = &mut self.m;
        self.db.read(|tx| m.reload(tx))?;
        Ok(m.vaults.values().map(|p| p.verification(&m.me, &m.device)).collect())
    }

    /// Every event of a person, with all fields, for the readable export.
    pub fn export_events(&self, person: &Id) -> Result<Vec<Json>> {
        self.exported(person, true)
    }
    pub(crate) fn exported(&self, person: &Id, private: bool) -> Result<Vec<Json>> {
        let mut items: Vec<_> = self.m.person(person)?.read.items.iter().collect();
        // By where it is stored and by what it is. Its ID says nothing: another entry can have it, too.
        let hidden = |i: &hl_log::Item| {
            hl_schema::is_private(&i.collection) || i.event.collection().is_some_and(hl_schema::is_private)
        };
        items.retain(|i| private || !hidden(i));
        items.sort_by_key(|i| (i.event.clock, i.event.id, i.log, i.seq));
        // Two copies of one device can send the same entry at the same moment. Then it is stored in two places, and
        // whoever counts doses in the export must not count it twice.
        items.dedup_by(|b, a| crate::write::is_same(&a.event, &b.event));
        Ok(items.into_iter().map(|i| json::event_to_json(&i.event)).collect())
    }
}

impl Model {
    pub fn create_vault(&mut self, tx: &Tx, name: &str, source: &'static str) -> Result<Id> {
        let (id, log): (Id, Id) = (self.env.bytes()?, self.env.bytes()?);
        let owner = self.accounts.get(&self.me).ok_or(Error::NoRecord)?;
        let (genesis, _) = build::create_vault(id, log, owner, &self.device.sign, self.env.random.as_mut())?;
        tx.add_vault_entry(&id, 0, &genesis)?;
        tx.set_meta(&log_meta(&id), &log)?;
        let person = self.load_person(tx, &id)?;
        self.vaults.insert(id, person);
        let data = Map::from([("display_name".into(), cbor::text(name))]);
        self.append(tx, &id, Draft::new("PersonDetailsUpdated", data, source))?;
        Ok(id)
    }
}
