//! What the database means, in memory: logs replayed, entries opened, state computed.
use crate::{Env, Error, Result};
use hl_account::{Account, LogOwner, Rights, Role, Vault, build, build::Epochs};
use hl_crypto::{
    Hash, Secret,
    admin::SignedAdmin,
    entry::Entry,
    keys::{self, Unlocker},
};
use hl_log::{Damage, Item, KeyRing, Notice, State, VaultRead, read_vault};
use hl_schema::{Id, id_hex};
use hl_store::{StoredEntry, Tx};
use jiff::Timestamp;
use serde::Serialize;
use std::collections::BTreeMap;

pub(crate) struct Model {
    pub env: Env,
    pub secret: Secret,
    pub device: Unlocker,
    /// The account, or the app: an app has the same database, and no account.
    pub me: Hash,
    pub is_app: bool,
    pub accounts: BTreeMap<Hash, Account>,
    pub account_keys: Epochs,
    pub vaults: BTreeMap<Id, Person>,
    /// Records whose vault log does not check out. One of them must not lock the others.
    pub broken: BTreeMap<Id, Error>,
    /// What the last sync found wrong, by vault. The account's own problems are under its zero ID.
    pub problems: BTreeMap<Id, String>,
    /// What the user calls accounts, devices and apps, by their ID in hex. Only on this device.
    pub names: BTreeMap<String, String>,
    /// Address of the server, once there is one.
    pub server: Option<String>,
    version: i64,
}

/// One vault: one person's record.
pub(crate) struct Person {
    pub vault: Vault,
    who: LogOwner,
    /// `None` when this account is no member any more. What was downloaded before stays readable by nobody here.
    pub keys: Option<Epochs>,
    pub ring: KeyRing,
    /// The log this device writes to, or has asked for. A copy of this device has the same key and another log.
    pub log: Option<Id>,
    pub entries: BTreeMap<Id, Vec<Entry>>,
    /// The first entry of each log of this account that the server did not confirm.
    unsent: BTreeMap<Id, u64>,
    pub read: VaultRead,
    pub state: State,
    /// Names and ends of apps, also of former ones.
    pub app_notes: BTreeMap<Hash, crate::apps::Noted>,
}

impl Person {
    pub fn load(
        vault: Vault,
        who: LogOwner,
        account_keys: &Epochs,
        device: &Unlocker,
        log: Option<Id>,
        stored: Vec<StoredEntry>,
    ) -> Result<Self> {
        let (keys, ring) = match who {
            LogOwner::Account(me) => {
                let keys = match vault.sealed.contains_key(&me) {
                    true => Some(build::open_vault(&vault, &me, account_keys)?),
                    false => None,
                };
                let ring = keys.as_ref().map(|k| KeyRing::of_member(&vault.id, k)).unwrap_or_default();
                // Someone who left goes on reading what they have, and nothing else.
                (keys.filter(|_| vault.member(&me).is_some()), ring)
            }
            // An app whose access ended has nothing to read here any more.
            LogOwner::App(app) if vault.app(&app).is_none() => (None, KeyRing::default()),
            LogOwner::App(app) => (None, KeyRing::of_app(&vault, build::open_app(&vault, &app, device)?)),
        };
        let mut entries: BTreeMap<Id, Vec<Entry>> = BTreeMap::new();
        let mut unsent = BTreeMap::new();
        for e in stored {
            if !e.sent && vault.logs.get(&e.log).is_some_and(|l| l.owner == who) {
                unsent.entry(e.log).or_insert(e.seq);
            }
            entries.entry(e.log).or_default().push(e.entry);
        }
        let read = read_vault(&vault, &ring, &entries);
        let state = State::new(&read.items);
        let app_notes = crate::apps::noted(&read.items, &state);
        Ok(Self { vault, who, keys, ring, log, entries, unsent, read, state, app_notes })
    }
    /// The last entry of a log that counts when it is closed. Others cannot know what was never sent, and the server
    /// refuses to close a log behind it; the author writes it again in another log.
    pub fn last(&self, log: &Id) -> i64 {
        let have = self.entries.get(log).map_or(0, Vec::len) as u64;
        self.unsent.get(log).map_or(have, |u| have.min(*u)) as i64 - 1
    }
    pub fn role(&self, me: &Hash) -> Option<Role> {
        self.vault.member(me).map(|m| m.role)
    }
    /// Whether the record is shared with this account or app now.
    pub fn has_access(&self) -> bool {
        match self.who {
            LogOwner::Account(me) => self.vault.member(&me).is_some(),
            LogOwner::App(app) => self.vault.app(&app).is_some(),
        }
    }
    /// No device of this account, or of this app, ever had a log here.
    pub fn is_new(&self) -> bool {
        !self.vault.logs.values().any(|l| l.owner == self.who)
    }
    /// There is no place to write, and that is right: the user did not accept yet, or the app may only read.
    pub fn needs_no_log(&self) -> bool {
        match self.who {
            LogOwner::Account(_) => self.log.is_none() && self.is_new(),
            LogOwner::App(app) => !self.vault.app(&app).is_some_and(|a| a.write),
        }
    }
    /// The log this device writes to. Not a damaged one: whatever comes after the damage does not count.
    pub fn my_log(&self, device: &Unlocker) -> Option<(Id, &Rights)> {
        let id = self.log.filter(|id| !self.read.damaged.contains_key(id))?;
        let log = self.vault.logs.get(&id)?;
        (log.sign_pk == device.sign.public() && log.closed.is_none()).then_some((id, &log.rights))
    }
    pub fn name(&self) -> String {
        // Two vaults without a name must still look different.
        let name = self.state.name().map(|n| crate::text::clean(&n)).filter(|n| !n.trim().is_empty());
        name.unwrap_or_else(|| format!("Unnamed {}", &id_hex(&self.vault.id)[..6]))
    }
    /// After this device wrote an entry. Everything in it was checked while writing.
    pub fn append(&mut self, entry: Entry, item: Item, hash: Hash) {
        self.read.heads.insert(item.log, (item.seq, hash));
        self.read.clock = self.read.clock.max(item.event.clock);
        self.entries.entry(item.log).or_default().push(entry);
        self.read.items.push(item);
        self.state = State::new(&self.read.items);
        self.app_notes = crate::apps::noted(&self.read.items, &self.state);
    }
}

impl Model {
    pub fn load(tx: &Tx, secret: &Secret, env: Env) -> Result<Self> {
        let device = keys::unlocker(secret);
        let me: Hash = tx
            .meta("account")?
            .and_then(|b| b.try_into().ok())
            .ok_or_else(|| Error::Damaged("the account is missing".into()))?;
        let is_app = tx.meta(APP)?.is_some();
        let mut accounts = BTreeMap::new();
        for id in tx.accounts()? {
            let account = Account::replay(&tx.account_log(&id)?)?;
            if account.id != id {
                return Err(Error::Damaged("an account log does not match its ID".into()));
            }
            accounts.insert(id, account);
        }
        let account_keys = match accounts.get(&me) {
            Some(account) => build::open_account(account, &device)?,
            None if is_app => Epochs::default(),
            None => return Err(Error::Damaged("the account log is missing".into())),
        };
        let mut model = Self {
            env,
            secret: secret.clone(),
            device,
            me,
            is_app,
            accounts,
            account_keys,
            vaults: BTreeMap::new(),
            broken: BTreeMap::new(),
            problems: BTreeMap::new(),
            names: crate::people::names(tx)?,
            server: tx.meta("server")?.and_then(|b| String::from_utf8(b).ok()),
            version: tx.version()?,
        };
        for (name, text) in tx.metas("problem/")? {
            let id = name.strip_prefix("problem/").and_then(hl_schema::parse_id);
            model.problems.extend(id.zip(String::from_utf8(text).ok()));
        }
        for id in tx.vaults()? {
            match model.load_person(tx, &id) {
                Ok(person) => drop(model.vaults.insert(id, person)),
                Err(e @ Error::Store(_)) if !e.is_damage() => return Err(e),
                Err(e) => drop(model.broken.insert(id, e)),
            }
        }
        Ok(model)
    }

    pub fn load_person(&self, tx: &Tx, id: &Id) -> Result<Person> {
        let vault = Vault::replay(&tx.vault_log(id)?, &self.accounts)?;
        if vault.id != *id {
            return Err(Error::Damaged("a vault log does not match its ID".into()));
        }
        let log = tx.meta(&log_meta(id))?.and_then(|b| b.try_into().ok());
        Person::load(vault, self.owner(), &self.account_keys, &self.device, log, tx.entries(id)?)
    }
    /// Who this device writes for.
    pub fn owner(&self) -> LogOwner {
        if self.is_app { LogOwner::App(self.me) } else { LogOwner::Account(self.me) }
    }

    pub fn reload_if_changed(&mut self, tx: &Tx) -> Result<()> {
        if tx.version()? != self.version {
            self.reload(tx)?;
        }
        Ok(())
    }
    pub fn reload(&mut self, tx: &Tx) -> Result<()> {
        let mut new = Self::load(tx, &self.secret, Env::new("UTC".into()))?;
        std::mem::swap(&mut new.env, &mut self.env);
        *self = new;
        Ok(())
    }

    pub fn account(&self) -> Result<&Account> {
        self.accounts.get(&self.me).ok_or_else(|| Error::Damaged("the account log is missing".into()))
    }
    pub fn person(&self, id: &Id) -> Result<&Person> {
        self.vaults.get(id).ok_or_else(|| Error::NotFound("this person".into()))
    }
    pub fn person_mut(&mut self, id: &Id) -> Result<&mut Person> {
        self.vaults.get_mut(id).ok_or_else(|| Error::NotFound("this person".into()))
    }

    /// Checks an admin entry against the vault, stores it and applies it.
    pub fn apply_vault_entry(&mut self, tx: &Tx, id: &Id, entry: &SignedAdmin) -> Result<()> {
        let mut vault = self.person(id)?.vault.clone();
        vault.apply(entry, &self.accounts)?;
        tx.add_vault_entry(id, vault.head().seq, entry)?;
        let person = self.load_person(tx, id)?;
        self.vaults.insert(*id, person);
        Ok(())
    }
    pub fn apply_account_entry(&mut self, tx: &Tx, entry: &SignedAdmin) -> Result<()> {
        let mut account = self.account()?.clone();
        account.apply(entry)?;
        tx.add_account_entry(&self.me, account.head.seq, entry)?;
        self.account_keys = build::open_account(&account, &self.device)?;
        self.accounts.insert(self.me, account);
        Ok(())
    }
}

/// Its presence in the table `meta` says that this is an app and not an account.
pub(crate) const APP: &str = "app";
/// Names in the table `meta` that belong to one vault.
pub(crate) fn log_meta(vault: &Id) -> String {
    format!("log/{}", id_hex(vault))
}

pub(crate) fn color_of(vault: &Id) -> &'static str {
    COLORS[usize::from(vault[0]) % COLORS.len()]
}

/// A person, as clients list them. Name and colour belong on every screen that writes.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct PersonInfo {
    pub id: String,
    pub name: String,
    pub color: &'static str,
    pub role: Option<&'static str>,
    pub members: Vec<MemberInfo>,
    /// Shared with this account but not accepted yet.
    pub pending: bool,
    /// Something in this record is damaged, and what is shown may be incomplete.
    pub damaged: bool,
    pub conflicts: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MemberInfo {
    pub account: String,
    pub role: &'static str,
    pub me: bool,
}

/// The same on every device, because it comes from the vault ID.
const COLORS: [&str; 8] = ["blue", "orange", "green", "purple", "red", "teal", "pink", "brown"];

impl Person {
    pub fn info(&self, me: &Hash, device: &Unlocker) -> PersonInfo {
        let members = self.vault.members.iter();
        PersonInfo {
            id: id_hex(&self.vault.id),
            name: self.name(),
            color: color_of(&self.vault.id),
            role: match self.who {
                LogOwner::Account(_) => self.role(me).map(Role::as_str),
                LogOwner::App(_) => self.has_access().then_some("app"),
            },
            members: members
                .map(|m| MemberInfo { account: hex::encode(m.account), role: m.role.as_str(), me: m.account == *me })
                .collect(),
            pending: self.role(me).is_some() && self.my_log(device).is_none() && self.is_new(),
            damaged: self.read.is_damaged(),
            conflicts: self.state.conflicts().len(),
        }
    }
}

/// A program that was connected to a record.
#[derive(Debug, Clone, Serialize)]
pub struct AppInfo {
    pub id: String,
    /// What the user calls it, or what it called itself.
    pub name: String,
    pub write: bool,
    pub collections: Vec<String>,
    /// The first moment at which its access ends. Missing if a program connected it that did not note this.
    pub until: Option<Timestamp>,
}

/// Result of `verify` for one person.
#[derive(Debug, Clone, Serialize)]
pub struct Verification {
    pub person: PersonInfo,
    pub logs: usize,
    pub entries: usize,
    pub events: usize,
    pub deleted: usize,
    pub no_key: usize,
    /// Position, and why the entry does not count.
    pub ignored: Vec<String>,
    pub damaged: Vec<String>,
}

impl Person {
    pub fn verification(&self, me: &Hash, device: &Unlocker) -> Verification {
        use hl_log::NoticeKind::*;
        let place = |log: &Id, seq: u64| format!("log {}, entry {seq}", &id_hex(log)[..8]);
        let count = |f: fn(&Notice) -> bool| self.read.notices.iter().filter(|n| f(n)).count();
        let mut ignored: Vec<String> = Vec::new();
        for n in &self.read.notices {
            if let Ignored(why) = &n.kind {
                ignored.push(format!("{}: {why}", place(&n.log, n.seq)));
            }
        }
        for (log, seq) in self.state.reused_ids() {
            ignored.push(format!("{}: reuses the ID of another entry", place(log, *seq)));
        }
        let describe = |(log, d): (&Id, &Damage)| format!("{}: {}", place(log, d.seq), d.why);
        Verification {
            person: self.info(me, device),
            logs: self.vault.logs.len(),
            entries: self.entries.values().map(Vec::len).sum(),
            events: self.read.items.len(),
            deleted: count(|n| n.kind == Deleted),
            no_key: count(|n| n.kind == NoKey),
            ignored,
            damaged: self.read.damaged.iter().map(describe).collect(),
        }
    }
}
