use crate::{Account, CHAIN, Error, Head, Result, SEALED, continues, ensure, epoch, kem_pk as read_kem_pk, sized};
use hl_crypto::{
    Hash,
    admin::{AdminEntry, SignedAdmin},
    hash::app_id,
    sign::SignPk,
};
use hl_schema::{COLLECTIONS, Id, Read, Value, cbor};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Owner,
    Editor,
    Logger,
    Viewer,
}

impl Role {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Owner => "owner",
            Self::Editor => "editor",
            Self::Logger => "logger",
            Self::Viewer => "viewer",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        [Self::Owner, Self::Editor, Self::Logger, Self::Viewer].into_iter().find(|r| r.as_str() == s)
    }
    fn read(v: &Value) -> Result<Self> {
        Self::parse(v.as_str()?).ok_or(Error::NewerVersion)
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Member {
    pub account: Hash,
    pub role: Role,
    pub kem_pk: Vec<u8>,
    pub sealed_vault_key: Vec<u8>,
    /// Epoch of the member's account that `kem_pk` belongs to. Devices removed by then can no longer sign.
    pub account_epoch: u32,
}

impl Member {
    pub fn to_value(&self) -> Value {
        cbor::map([
            ("account", cbor::bytes(self.account)),
            ("role", cbor::text(self.role.as_str())),
            ("kem_pk", cbor::bytes(&self.kem_pk)),
            ("sealed_vault_key", cbor::bytes(&self.sealed_vault_key)),
        ])
    }
    fn from_value(v: &Value, accounts: &dyn AccountSource) -> Result<Self> {
        let account: Hash = v.need("account")?.as_fixed()?;
        let kem_pk = read_kem_pk(v.need("kem_pk")?)?;
        // The account ID is the hash of the log's first entry, so nobody can slip in another key.
        let account_epoch = accounts.need(&account)?.epoch_of(&kem_pk).ok_or(Error::NeedAccount(account))?;
        Ok(Self {
            account,
            role: Role::read(v.need("role")?)?,
            kem_pk,
            sealed_vault_key: sized(v.need("sealed_vault_key")?, SEALED)?,
            account_epoch,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogOwner {
    Account(Hash),
    App(Hash),
}

/// Fixed when the log was added; a later role change closes the log instead.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rights {
    Role(Role),
    /// An app with write access, in these collections.
    App(BTreeSet<String>),
}

/// `closed` value of a log without any accepted entry. The specification gives none; -1 is "the seq before 0".
pub const NONE_ACCEPTED: i64 = -1;

#[derive(Clone, PartialEq, Eq)]
pub struct LogInfo {
    pub owner: LogOwner,
    pub sign_pk: SignPk,
    pub rights: Rights,
    /// Last accepted `seq`, once closed.
    pub closed: Option<i64>,
}

impl LogInfo {
    pub fn accepts(&self, seq: u64) -> bool {
        self.closed.is_none_or(|last| i64::try_from(seq).is_ok_and(|s| s <= last))
    }
}

/// A log as it is announced in `genesis` and `add_log`.
pub struct NewLog {
    pub log: Id,
    pub owner: LogOwner,
    pub sign_pk: SignPk,
}

impl NewLog {
    pub fn to_value(&self) -> Value {
        let (name, id) = match self.owner {
            LogOwner::Account(a) => ("account", a),
            LogOwner::App(a) => ("app_id", a),
        };
        cbor::map([("log", cbor::bytes(self.log)), (name, cbor::bytes(id)), ("sign_pk", cbor::bytes(self.sign_pk))])
    }
    fn from_value(v: &Value) -> Result<Self> {
        let owner = match (v.get("account"), v.get("app_id")) {
            (Some(a), None) => LogOwner::Account(a.as_fixed()?),
            (None, Some(a)) => LogOwner::App(a.as_fixed()?),
            _ => return Err(Error::Refused("a log belongs to one account or one app")),
        };
        Ok(Self { log: v.need("log")?.as_fixed()?, owner, sign_pk: v.need("sign_pk")?.as_fixed()? })
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct AppKey {
    pub epoch: u32,
    pub collection: String,
    pub sealed_collection_key: Vec<u8>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct App {
    pub app_id: Hash,
    pub sign_pk: SignPk,
    pub kem_pk: Vec<u8>,
    pub write: bool,
    pub keys: Vec<AppKey>,
    /// The account and the device that connected the app. Not in the payload; known from who signed.
    pub granted_by: Option<(Hash, SignPk)>,
}

impl App {
    pub fn collections(&self) -> BTreeSet<String> {
        self.keys.iter().map(|k| k.collection.clone()).collect()
    }
    pub fn to_value(&self) -> Value {
        let key = |k: &AppKey| {
            cbor::map([
                ("epoch", cbor::uint(k.epoch.into())),
                ("collection", cbor::text(&k.collection)),
                ("sealed_collection_key", cbor::bytes(&k.sealed_collection_key)),
            ])
        };
        cbor::map([
            ("app_id", cbor::bytes(self.app_id)),
            ("sign_pk", cbor::bytes(self.sign_pk)),
            ("kem_pk", cbor::bytes(&self.kem_pk)),
            ("rights", cbor::text(if self.write { "read_write" } else { "read" })),
            ("keys", cbor::array(self.keys.iter().map(key))),
        ])
    }
    fn from_value(v: &Value, granted_by: Option<(Hash, SignPk)>) -> Result<Self> {
        let write = match v.need("rights")?.as_str()? {
            "read" => false,
            "read_write" => true,
            _ => return Err(Error::NewerVersion),
        };
        let mut seen = BTreeSet::new();
        let mut keys = Vec::new();
        for k in v.need("keys")?.as_list()? {
            let key = AppKey {
                epoch: epoch(k.need("epoch")?)?,
                collection: k.need("collection")?.as_str()?.to_owned(),
                sealed_collection_key: sized(k.need("sealed_collection_key")?, SEALED)?,
            };
            ensure(COLLECTIONS.contains(&key.collection.as_str()), "there is no such collection")?;
            ensure(seen.insert((key.epoch, key.collection.clone())), "the same key twice")?;
            keys.push(key);
        }
        let app = Self {
            app_id: v.need("app_id")?.as_fixed()?,
            sign_pk: v.need("sign_pk")?.as_fixed()?,
            kem_pk: read_kem_pk(v.need("kem_pk")?)?,
            write,
            keys,
            granted_by,
        };
        ensure(app.app_id == app_id(&app.sign_pk, &app.kem_pk), "the app ID does not match its keys")?;
        Ok(app)
    }
}

/// Finds the checked log of an account.
pub trait AccountSource {
    fn account(&self, id: &Hash) -> Option<&Account>;
    fn need(&self, id: &Hash) -> Result<&Account> {
        self.account(id).ok_or(Error::NeedAccount(*id))
    }
}
impl AccountSource for BTreeMap<Hash, Account> {
    fn account(&self, id: &Hash) -> Option<&Account> {
        self.get(id)
    }
}

/// A vault log, replayed and checked.
#[derive(Clone, PartialEq, Eq)]
pub struct Vault {
    pub id: Id,
    pub epoch: u32,
    pub members: Vec<Member>,
    pub logs: BTreeMap<Id, LogInfo>,
    pub apps: Vec<App>,
    /// The accounts that a device key named when it added a log.
    speaks_for: BTreeMap<SignPk, BTreeSet<Hash>>,
    /// Bytes of this log that each account or app signed.
    pub written: BTreeMap<Hash, u64>,
    /// Each epoch's previous vault key, encrypted under the new one; from epoch 2.
    pub chains: Vec<Vec<u8>>,
    /// What each epoch's vault key must be, from epoch 1. Missing only in records from before there was one.
    pub commits: Vec<Option<Hash>>,
    /// Hash of every entry, so that an event's `vault_head` can be checked.
    pub hashes: Vec<Hash>,
    /// Someone who left, or an app that was revoked, still has the current key.
    pub needs_rotation: bool,
    /// Who left or was removed, apps too, and the `seq` of the entry that ended it.
    pub former: BTreeMap<Hash, u64>,
    /// Every vault key that was ever sealed to an account, by vault epoch. With these a member can read what was
    /// written while they were in the vault, even if a later rotation carried a wrong chain.
    pub sealed: BTreeMap<Hash, BTreeMap<u32, SealedKey>>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SealedKey {
    pub account_epoch: u32,
    pub key: Vec<u8>,
}

type Closed = BTreeMap<Id, i64>;

#[derive(Clone, Copy)]
enum Signer {
    Member(Hash, Role),
    App(Hash),
}

impl Vault {
    pub fn replay(log: &[SignedAdmin], accounts: &dyn AccountSource) -> Result<Self> {
        let (first, rest) = log.split_first().ok_or(Error::Refused("the vault log is empty"))?;
        let mut vault = Self::genesis(first, accounts)?;
        // A failed replay throws the vault away, so there is no need for a copy before every entry.
        rest.iter().try_for_each(|e| vault.apply_in_place(e, accounts))?;
        Ok(vault)
    }

    pub fn head(&self) -> Head {
        Head { seq: self.hashes.len().saturating_sub(1) as u64, hash: self.hashes.last().copied().unwrap_or_default() }
    }
    pub fn member(&self, account: &Hash) -> Option<&Member> {
        self.members.iter().find(|m| m.account == *account)
    }
    pub fn app(&self, id: &Hash) -> Option<&App> {
        self.apps.iter().find(|a| a.app_id == *id)
    }
    pub fn owners(&self) -> usize {
        self.members.iter().filter(|m| m.role == Role::Owner).count()
    }
    pub fn open_logs_of(&self, owner: LogOwner) -> BTreeSet<Id> {
        self.logs.iter().filter(|(_, l)| l.owner == owner && l.closed.is_none()).map(|(id, _)| *id).collect()
    }
    /// Apps whose connecting device does not belong to an owner or editor any more. Whoever was removed must not go on
    /// reading through an app that they connected. Another member who lists the same key does not keep the app.
    pub fn stale_apps(&self, members: &[Member], accounts: &dyn AccountSource) -> Result<BTreeSet<Hash>> {
        let mut out = BTreeSet::new();
        for a in &self.apps {
            let by = a.granted_by.and_then(|(who, key)| Some((members.iter().find(|m| m.account == who)?, key)));
            let stays = match by.filter(|(m, _)| matches!(m.role, Role::Owner | Role::Editor)) {
                Some((m, key)) => accounts.need(&m.account)?.is_device_in(&key, m.account_epoch),
                None => false,
            };
            if !stays {
                out.insert(a.app_id);
            }
        }
        Ok(out)
    }
    /// Open logs of devices that an account removed by the given epoch.
    pub fn logs_of_removed_devices(&self, account: &Account, epoch: u32) -> BTreeSet<Id> {
        self.open_logs_of(LogOwner::Account(account.id))
            .into_iter()
            .filter(|id| self.logs.get(id).is_some_and(|l| !account.is_device_in(&l.sign_pk, epoch)))
            .collect()
    }

    fn genesis(signed: &SignedAdmin, accounts: &dyn AccountSource) -> Result<Self> {
        let entry = signed.open()?;
        continues(None, &entry)?;
        ensure(entry.operation == "genesis", "the log does not begin with its first entry")?;
        let p = &entry.payload;
        ensure(epoch(p.need("epoch")?)? == 1, "a vault begins with epoch 1")?;
        let members = p.need("members")?.as_list()?;
        ensure(members.len() == 1, "a vault begins with one member")?;
        let owner = Member::from_value(&members[0], accounts)?;
        ensure(owner.role == Role::Owner, "a vault begins with an owner")?;
        let account = accounts.need(&owner.account)?;
        if !account.is_device_in(&signed.signer, owner.account_epoch) {
            return Err(unknown_signer(account, &signed.signer));
        }
        let mut vault = Self {
            id: p.need("vault")?.as_fixed()?,
            epoch: 1,
            members: vec![owner],
            logs: BTreeMap::new(),
            apps: vec![],
            speaks_for: BTreeMap::new(),
            written: BTreeMap::from([(account.id, signed.entry.len() as u64)]),
            chains: vec![],
            commits: vec![commit(p)?],
            hashes: vec![signed.hash()],
            needs_rotation: false,
            former: BTreeMap::new(),
            sealed: BTreeMap::new(),
        };
        vault.remember_keys();
        for log in p.need("logs")?.as_list()? {
            vault.add_log(NewLog::from_value(log)?, &signed.signer, &Signer::Member(account.id, Role::Owner))?;
        }
        Ok(vault)
    }

    /// Checks and applies many entries. On an error the vault is gone, so nothing half-done is left.
    pub fn extend(mut self, entries: &[SignedAdmin], accounts: &dyn AccountSource) -> Result<Self> {
        entries.iter().try_for_each(|e| self.apply_in_place(e, accounts))?;
        Ok(self)
    }

    /// Checks one more entry and applies it. On an error nothing changes.
    pub fn apply(&mut self, signed: &SignedAdmin, accounts: &dyn AccountSource) -> Result<()> {
        let mut next = self.clone();
        next.apply_in_place(signed, accounts)?;
        *self = next;
        Ok(())
    }

    /// Everyone this key speaks for. An account can list any public key as its own device, also one that belongs to
    /// somebody else, and it can do so long after the key was used here. That must not change how an older entry is
    /// judged. So a key speaks for the account that it named itself: a device signs the entry that adds its log, and
    /// does that before anything else. Only a key without a log can stand for several, strongest first.
    fn signers(&self, key: &SignPk, accounts: &dyn AccountSource) -> Result<Vec<Signer>> {
        let mut out: Vec<_> = self.apps.iter().filter(|a| a.sign_pk == *key).map(|a| Signer::App(a.app_id)).collect();
        let named = self.speaks_for.get(key);
        let mut members = Vec::new();
        for m in &self.members {
            let is_theirs = accounts.need(&m.account)?.is_device_in(key, m.account_epoch);
            if is_theirs && named.is_none_or(|n| n.contains(&m.account)) {
                members.push(m);
            }
        }
        members.sort_by_key(|m| match m.role {
            Role::Owner => 0,
            Role::Editor => 1,
            Role::Logger => 2,
            Role::Viewer => 3,
        });
        out.extend(members.into_iter().map(|m| Signer::Member(m.account, m.role)));
        Ok(out)
    }

    /// Nobody has the key. It may be a new device whose account log we have not seen.
    fn unknown(&self, entry: &AdminEntry, key: &SignPk, accounts: &dyn AccountSource) -> Error {
        let p = &entry.payload;
        let named = match entry.operation.as_str() {
            "add_log" => p.get("log").and_then(|l| l.get("account")),
            "leave" => p.get("account"),
            _ => None,
        };
        let named = named.and_then(|a| a.as_fixed().ok());
        match named.filter(|a| self.member(a).is_some()).and_then(|a| accounts.account(&a)) {
            Some(account) => unknown_signer(account, key),
            None if self
                .members
                .iter()
                .any(|m| accounts.account(&m.account).is_some_and(|a| a.keys.contains_key(key))) =>
            {
                Error::Refused("signed by a removed device, or by something that is not a device")
            }
            None => Error::UnknownSigner,
        }
    }

    /// Whatever fails here may leave the vault half changed; [`Vault::apply`] works on a copy.
    fn apply_in_place(&mut self, signed: &SignedAdmin, accounts: &dyn AccountSource) -> Result<()> {
        let entry = signed.open()?;
        continues(Some(self.head()), &entry)?;
        let signers = self.signers(&signed.signer, accounts)?;
        let before: Vec<Hash> = self.with_access().collect();
        let by = match signers[..] {
            [] => return Err(self.unknown(&entry, &signed.signer, accounts)),
            [one] => self.apply_as(one, signed, &entry, accounts).map(|()| one)?,
            _ => {
                // The entry counts if any of them may do this.
                let mut result = Err(Error::UnknownSigner);
                for signer in signers {
                    let mut next = self.clone();
                    result = next.apply_as(signer, signed, &entry, accounts).map(|()| signer);
                    if result.is_ok() {
                        *self = next;
                        break;
                    }
                }
                result?
            }
        };
        let (Signer::Member(by, _) | Signer::App(by)) = by;
        *self.written.entry(by).or_default() += signed.entry.len() as u64;
        ensure(self.owners() > 0, "a vault always keeps an owner")?;
        let now: BTreeSet<Hash> = self.with_access().collect();
        self.former.retain(|id, _| !now.contains(id));
        self.former.extend(before.into_iter().filter(|id| !now.contains(id)).map(|id| (id, entry.seq)));
        self.remember_keys();
        self.hashes.push(signed.hash());
        Ok(())
    }

    fn with_access(&self) -> impl Iterator<Item = Hash> {
        self.members.iter().map(|m| m.account).chain(self.apps.iter().map(|a| a.app_id))
    }

    fn remember_keys(&mut self) {
        for m in &self.members {
            let key = SealedKey { account_epoch: m.account_epoch, key: m.sealed_vault_key.clone() };
            self.sealed.entry(m.account).or_default().insert(self.epoch, key);
        }
    }
    /// A member never goes back to an older account key, not even after being away: devices that were removed
    /// since then would count again.
    fn not_older(&self, m: &Member) -> Result<()> {
        let known = self.sealed.get(&m.account).into_iter().flat_map(|k| k.values()).map(|k| k.account_epoch).max();
        ensure(known.is_none_or(|k| m.account_epoch >= k), "sealed to an old key of a member")
    }

    fn apply_as(
        &mut self,
        signer: Signer,
        signed: &SignedAdmin,
        entry: &AdminEntry,
        accounts: &dyn AccountSource,
    ) -> Result<()> {
        let p = &entry.payload;
        let (me, role) = match signer {
            Signer::Member(account, role) => (Some(account), Some(role)),
            Signer::App(_) => (None, None),
        };
        let owner = role == Some(Role::Owner);
        let editor = owner || role == Some(Role::Editor);
        match entry.operation.as_str() {
            "add_log" => self.add_log(NewLog::from_value(p.need("log")?)?, &signed.signer, &signer)?,
            "add_member" => {
                ensure(owner, "only an owner can add a member")?;
                let m = Member::from_value(p.need("member")?, accounts)?;
                ensure(self.member(&m.account).is_none(), "already a member")?;
                self.not_older(&m)?;
                self.members.push(m);
            }
            "set_role" => {
                ensure(owner, "only an owner can change a role")?;
                let account: Hash = p.need("account")?.as_fixed()?;
                let new_role = Role::read(p.need("role")?)?;
                let logs = self.open_logs_of(LogOwner::Account(account));
                let member = self.members.iter_mut().find(|m| m.account == account);
                let member = member.ok_or(Error::Refused("not a member"))?;
                ensure(member.role != new_role, "the role does not change")?;
                member.role = new_role;
                self.needs_rotation |= !self.stale_apps(&self.members, accounts)?.is_empty();
                self.close(closed(p)?, &logs, &BTreeSet::new())?;
            }
            "rotate" => self.rotate(p, me, owner, accounts)?,
            "leave" => {
                let account: Hash = p.need("account")?.as_fixed()?;
                ensure(me == Some(account), "a member can only leave for themselves")?;
                let logs = self.open_logs_of(LogOwner::Account(account));
                self.close(closed(p)?, &logs, &BTreeSet::new())?;
                self.members.retain(|m| m.account != account);
                self.needs_rotation = true;
            }
            "grant_app" => {
                ensure(editor, "only an owner or editor can connect an app")?;
                let app = App::from_value(p.need("app")?, me.map(|a| (a, signed.signer)))?;
                ensure(self.app(&app.app_id).is_none(), "the app is already connected")?;
                ensure(!app.keys.is_empty(), "an app needs at least one collection")?;
                ensure(app.keys.iter().all(|k| k.epoch <= self.epoch), "a key of a later epoch")?;
                self.apps.push(app);
            }
            "revoke_app" => {
                ensure(editor, "only an owner or editor can disconnect an app")?;
                let id: Hash = p.need("app_id")?.as_fixed()?;
                ensure(self.app(&id).is_some(), "the app is not connected")?;
                let logs = self.open_logs_of(LogOwner::App(id));
                self.close(closed(p)?, &logs, &BTreeSet::new())?;
                self.apps.retain(|a| a.app_id != id);
                self.needs_rotation = true;
            }
            "genesis" => return Err(Error::Refused("a second first entry")),
            _ => return Err(Error::NewerVersion),
        }
        Ok(())
    }

    fn add_log(&mut self, log: NewLog, signer_key: &SignPk, signer: &Signer) -> Result<()> {
        // A device adds only its own log. Otherwise one stolen key could speak for the others.
        ensure(log.sign_pk == *signer_key, "a device can only add its own log")?;
        let rights = match (*signer, log.owner) {
            (Signer::Member(a, role), LogOwner::Account(b)) if a == b => Rights::Role(role),
            (Signer::App(a), LogOwner::App(b)) if a == b => {
                let app = self.app(&a).ok_or(Error::Refused("the app is not connected"))?;
                ensure(app.write, "the app may only read")?;
                Rights::App(app.collections())
            }
            _ => return Err(Error::Refused("the log belongs to someone else")),
        };
        ensure(!self.logs.contains_key(&log.log), "the log ID is already used")?;
        if let LogOwner::Account(a) = log.owner {
            self.speaks_for.entry(log.sign_pk).or_default().insert(a);
        }
        self.logs.insert(log.log, LogInfo { owner: log.owner, sign_pk: log.sign_pk, rights, closed: None });
        Ok(())
    }

    /// Closes exactly the `must` logs, and any of `may`.
    fn close(&mut self, closed: Closed, must: &BTreeSet<Id>, may: &BTreeSet<Id>) -> Result<()> {
        ensure(must.iter().all(|l| closed.contains_key(l)), "a log that must be closed is missing")?;
        for (id, last) in closed {
            ensure(must.contains(&id) || may.contains(&id), "closes a log it must not close")?;
            if let Some(log) = self.logs.get_mut(&id) {
                ensure(log.closed.is_none_or(|old| last <= old), "opens a closed log again")?;
                log.closed = Some(last);
            }
        }
        Ok(())
    }

    fn rotate(&mut self, p: &Value, me: Option<Hash>, owner: bool, accounts: &dyn AccountSource) -> Result<()> {
        let me = me.ok_or(Error::Refused("an app cannot change the vault key"))?;
        let new_epoch = epoch(p.need("epoch")?)?;
        ensure(self.epoch.checked_add(1) == Some(new_epoch), "the epoch does not follow the last one")?;
        let chain = sized(p.need("chain")?, CHAIN)?;
        let commit = commit(p)?;
        ensure(commit.is_some() || self.commits.iter().all(Option::is_none), "does not say which key it is")?;
        let remove: BTreeSet<Hash> =
            p.need("remove")?.as_list()?.iter().map(Read::as_fixed).collect::<Result<_, _>>()?;
        ensure(remove.is_empty() || owner, "only an owner can remove a member")?;
        ensure(remove.iter().all(|a| self.member(a).is_some()), "not a member")?;
        ensure(!remove.contains(&me), "to go yourself, leave the vault")?;

        let given = p.need("members")?.as_list()?;
        let members = given.iter().map(|m| Member::from_value(m, accounts)).collect::<Result<Vec<_>>>()?;
        let staying: Vec<_> = self.members.iter().filter(|m| !remove.contains(&m.account)).collect();
        ensure(members.len() == staying.len(), "the key must be sealed to every member and no one else")?;
        let mut must: BTreeSet<Id> = remove.iter().flat_map(|a| self.open_logs_of(LogOwner::Account(*a))).collect();
        for old in staying {
            let new = members.iter().find(|m| m.account == old.account);
            let new = new.ok_or(Error::Refused("the key must be sealed to every member and no one else"))?;
            ensure(new.role == old.role, "a rotation cannot change a role")?;
            self.not_older(new)?;
            let removed = self.logs_of_removed_devices(accounts.need(&new.account)?, new.account_epoch);
            // Whoever closes a log decides which of its entries count.
            ensure(owner || new.account == me || removed.is_empty(), "only an owner can close another member's log")?;
            must.extend(removed);
        }

        let apps = p.need("apps")?.as_list()?.iter().map(|a| App::from_value(a, None)).collect::<Result<Vec<_>>>()?;
        let stale = self.stale_apps(&members, accounts)?;
        ensure(apps.iter().all(|a| !stale.contains(&a.app_id)), "an app of someone who left gets no new keys")?;
        ensure(apps.len() + stale.len() == self.apps.len(), "every connected app needs its new keys")?;
        // Whoever closes a log decides which of its entries count. Without that right, the app stays without a key until
        // an owner changes it again.
        let may_revoke = owner || self.member(&me).is_some_and(|m| m.role == Role::Editor);
        if may_revoke {
            must.extend(stale.iter().flat_map(|a| self.open_logs_of(LogOwner::App(*a))));
            self.apps.retain(|a| !stale.contains(&a.app_id));
        }
        for old in self.apps.iter_mut().filter(|a| !stale.contains(&a.app_id)) {
            let new = apps.iter().find(|a| a.app_id == old.app_id);
            let new = new.ok_or(Error::Refused("every connected app needs its new keys"))?;
            let same = new.write == old.write && new.collections() == old.collections();
            ensure(same && new.keys.iter().all(|k| k.epoch == new_epoch), "a rotation cannot change an app's rights")?;
            old.keys.extend(new.keys.iter().cloned());
        }

        // A member may retire a log of their own, for example after restoring an old copy. An owner, any; also a
        // closed one at a lower place, because someone who left chose the place themselves.
        let may = match owner {
            true => self.logs.keys().copied().collect(),
            false => self.open_logs_of(LogOwner::Account(me)),
        };
        self.close(closed(p)?, &must, &may)?;
        self.members = members;
        self.epoch = new_epoch;
        self.chains.push(chain);
        self.commits.push(commit);
        self.needs_rotation = !may_revoke && !stale.is_empty();
        Ok(())
    }
}

fn commit(p: &Value) -> Result<Option<Hash>> {
    Ok(p.get("commit").map(Read::as_fixed).transpose()?)
}

fn closed(p: &Value) -> Result<Closed> {
    let mut out = Closed::new();
    for (log, last) in p.need("closed")?.as_pairs()? {
        let last = last.as_i64()?;
        ensure(last >= NONE_ACCEPTED, "invalid position of a closed log")?;
        out.insert(log.as_fixed()?, last);
    }
    Ok(out)
}

fn unknown_signer(account: &Account, key: &SignPk) -> Error {
    match account.keys.get(key) {
        Some(_) => Error::Refused("signed by a removed device, or by something that is not a device"),
        None => Error::NeedAccount(account.id),
    }
}
