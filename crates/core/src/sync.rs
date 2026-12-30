//! Section 8.1. The server is not trusted: everything it sends is checked against what this device knows, and what
//! members wrote about each other's entries shows whether it hides something.
//!
//! The core is locked only between requests, so a client can show and write entries while a sync runs.
use crate::{
    Core, Error, Result,
    model::{Model, Person, log_meta},
    write::{is_same, places_of, retracted_places, targets},
};
use hl_account::{Account, AccountSource, LogInfo, LogOwner, Rights, Role, Vault, build};
use hl_crypto::{
    Hash,
    admin::SignedAdmin,
    entry::{Entry, Header, header_hash, open_body},
    keys,
};
use hl_log::{NoticeKind, may_write};
use hl_schema::{Event, Id, Read, Value, cbor, id_hex};
use hl_store::{RecoveryFile, StoredEntry, Tx};
use hl_sync::{Api, Transport, VaultHead};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Mutex, MutexGuard, PoisonError},
};

/// Something a sync found that the user has to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, thiserror::Error)]
pub enum Problem {
    /// Someone's entry names data that the server did not deliver, or it delivered less than before.
    #[error("The server is holding back data")]
    HoldingBack,
    /// Perhaps they were deleted by a program that does not say so.
    #[error("Some entries came without their content, and no entry says that they were deleted")]
    NoContent,
    /// What it shows now contradicts what it showed before, or what others saw.
    #[error("The server shows a different history than before")]
    OtherHistory,
    #[error("The server sent data that is not valid; it was not used")]
    Invalid,
    #[error("This record is not on the server any more: it was deleted, or the server hides it")]
    NotAvailable,
    #[error("Part of this record was written by a newer version; update this program")]
    NewerVersion,
    /// They stay on this device.
    #[error("Some entries made here cannot be sent, because your role in this record changed")]
    NotAllowed,
    /// It stays on this device.
    #[error("An entry made here is too long to be sent now; write it again in two parts")]
    TooLong,
    /// They stay on this device, and go out when there is room again.
    #[error(
        "There is no more room on the server for new entries in this record; they are only on this device, and nobody \
         else sees them. Clearing old chats makes room"
    )]
    Full,
    #[error("The room on the server for entries in this record is almost used up")]
    AlmostFull,
    #[error("This record changes too often right now; sync again")]
    Busy,
    /// A member sealed something useless. New entries wait, because the older keys may be known to people who left.
    #[error("Someone changed the key of this record to one that does not open here; an owner has to sync")]
    Locked,
}

impl Problem {
    /// The server does not do what it should. The others are for the user to solve.
    pub fn is_serious(self) -> bool {
        matches!(self, Self::HoldingBack | Self::OtherHistory | Self::Invalid | Self::NotAvailable)
    }
    /// Whether this remembered text speaks of anything but room. Only then everything is downloaded again: a record
    /// that is almost full is large.
    fn is_doubt(text: &str) -> bool {
        text.lines().any(|l| l != Self::Full.to_string() && l != Self::AlmostFull.to_string())
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct SyncReport {
    pub sent: usize,
    pub received: usize,
    /// Vault ID and what is wrong; without an ID it concerns the account.
    pub problems: Vec<(Option<String>, Problem)>,
    /// Vault and account ID of members whose entries name data that the server does not have. Either it holds back data,
    /// or the program of that member is faulty or lies.
    pub claims: Vec<(String, String)>,
    /// Records that ended for this account since the last sync.
    pub ended: Vec<String>,
    /// Records that could not be synced, and why.
    pub failed: Vec<(String, String)>,
}

/// Percent of the room on the server from which on the user is warned.
const ALMOST: u64 = 80;
/// Under this ID the problems of the account itself are stored.
const ACCOUNT: Id = [0; 16];
pub(crate) const SENT_ACCOUNT: &str = "sent/account";
fn sent_meta(vault: &Id) -> String {
    format!("sent/vault/{}", id_hex(vault))
}
fn problem_meta(vault: &Id) -> String {
    format!("problem/{}", id_hex(vault))
}
/// A log that must be closed, because a copy of this device wrote to it as well.
fn retire_meta(vault: &Id) -> String {
    format!("retire/{}", id_hex(vault))
}
/// The last entry of a log that the server took. It must come back with the next download.
fn echo_meta(vault: &Id) -> String {
    format!("echo/{}/", id_hex(vault))
}
/// The body of this entry was deleted, and its author had retracted it.
fn erased_meta(vault: &Id, log: &Id, seq: u64) -> String {
    format!("erased/{}/{}/{seq}", id_hex(vault), id_hex(log))
}
/// An entry that was retracted and whose content has to go as well, everywhere. By event, because an entry that was not
/// sent yet can still get another place.
pub(crate) fn erase_meta(vault: &Id, event: &Id) -> String {
    format!("erase/{}/{}", id_hex(vault), id_hex(event))
}
/// Entries of this device, still encrypted, that its present role does not allow.
fn refused_meta(vault: &Id) -> String {
    format!("refused/{}/", id_hex(vault))
}

/// How many entries of an admin log the server has confirmed.
fn count(tx: &Tx, name: &str) -> Result<u64> {
    Ok(tx.meta(name)?.and_then(|b| b.try_into().ok()).map_or(0, u64::from_be_bytes))
}
pub(crate) fn set_count(tx: &Tx, name: &str, n: usize) -> Result<()> {
    Ok(tx.set_meta(name, &(n as u64).to_be_bytes())?)
}

pub(crate) fn lock(core: &Mutex<Core>) -> MutexGuard<'_, Core> {
    core.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Core {
    /// Runs in one transaction. If it fails, memory goes back to what is stored.
    pub(crate) fn change<T>(&mut self, f: impl FnOnce(&mut Model, &Tx) -> Result<T>) -> Result<T> {
        let m = &mut self.m;
        let done = self.db.write(|tx| {
            m.reload_if_changed(tx)?;
            f(m, tx)
        });
        if done.is_err() {
            self.db.read(|tx| m.reload(tx))?;
        }
        done
    }

    /// Address of the server, if this device is connected.
    pub fn server(&self) -> Option<&str> {
        self.m.server.as_deref()
    }
    /// What the last sync found wrong: vault, or `None` for the account, and a text.
    pub fn sync_problems(&self) -> Vec<(Option<Id>, String)> {
        self.m.problems.iter().map(|(id, text)| ((*id != ACCOUNT).then_some(*id), text.clone())).collect()
    }
    /// Entries that are only on this device, also those of records that ended.
    pub fn all_unsent(&mut self) -> Result<usize> {
        let all: Vec<Id> = self.m.vaults.keys().copied().collect();
        all.iter().map(|id| self.unsent(id)).sum()
    }
    /// Entries of a person that are only on this device.
    pub fn unsent(&mut self, person: &Id) -> Result<usize> {
        self.db.read(|tx| Ok(tx.unsent(person)?.len() + tx.metas(&refused_meta(person))?.len()))
    }
}

/// Connects this device to a server for the first time, and registers the account there. After a restore, others may
/// have changed the account since the backup; then the recovery file has to let this device in again.
pub fn connect(
    core: &Mutex<Core>,
    transport: &dyn Transport,
    address: &str,
    recovery: Option<&RecoveryFile>,
) -> Result<()> {
    if lock(core).server().is_some_and(|s| s != address) {
        return Err(Error::Refused("this record is already connected to another server"));
    }
    let stamp = stamp(core);
    let s = Session::new(core, transport, &stamp);
    match s.register() {
        Err(Error::Server(_)) if s.moved.get() => {
            let recovery = recovery.ok_or(Error::Refused(
                "the account changed since this backup was made; connect with the recovery file (--recovery PATH)",
            ))?;
            let opener = keys::unlocker(&recovery.secret);
            let api = Api::new(transport, recovery.account, keys::unlocker(&recovery.secret).sign, &stamp);
            let append = |seq, entry: &SignedAdmin| api.append_account(seq, std::slice::from_ref(entry));
            rejoin(core, &opener, || Ok(api.account_log(&recovery.account, 0)?), append)?;
        }
        other => other?,
    }
    set_server(core, address)
}
pub(crate) fn set_server(core: &Mutex<Core>, address: &str) -> Result<()> {
    lock(core).change(|m, tx| {
        tx.set_meta("server", address.as_bytes())?;
        m.server = Some(address.into());
        Ok(())
    })
}

pub(crate) fn stamp(core: &Mutex<Core>) -> impl Fn() -> hl_sync::Result<(u64, [u8; 16])> + Sync + '_ {
    || {
        let mut core = lock(core);
        let now = core.now().as_second().try_into().unwrap_or(0);
        Ok((now, core.m.env.bytes().map_err(|_| hl_sync::Error::Random)?))
    }
}

/// Adds this device to the account log as it is on the server, signed with the recovery file or a passkey.
pub(crate) fn rejoin(
    core: &Mutex<Core>,
    opener: &keys::Unlocker,
    fetch: impl Fn() -> Result<Vec<SignedAdmin>>,
    append: impl Fn(u64, &SignedAdmin) -> hl_sync::Result<()>,
) -> Result<()> {
    let me = lock(core).m.me;
    for _ in 0..5 {
        let mut log = fetch()?;
        let mut account = Account::replay(&log)?;
        let mut guard = lock(core);
        let m = &mut guard.m;
        let mine = m.device.sign.public();
        let known = guard.db.read(|tx| tx.account_log(&me))?;
        let known = known.iter().take_while(|e| !adds(e, &mine));
        if account.id != me
            || !known.zip(log.iter().map(Some).chain(std::iter::repeat(None))).all(|(a, b)| Some(a) == b)
        {
            return Err(Error::Server(Problem::OtherHistory.to_string()));
        }
        if account.unlocker(&mine).is_none() {
            let m = &mut guard.m;
            let account_keys = build::open_account(&account, opener)?;
            let new = build::NewUnlocker::of(hl_account::UnlockerKind::Device, &m.device);
            let entry =
                build::add_unlocker(&account, account_keys.current()?, new, &opener.sign, m.env.random.as_mut())?;
            drop(guard);
            match append(account.head.seq + 1, &entry) {
                Err(e) if e.is_conflict() => continue,
                other => other?,
            }
            account.apply(&entry)?;
            log.push(entry);
        } else {
            drop(guard);
        }
        return lock(core).change(|m, tx| {
            tx.cut_account_log(&me, 0)?;
            log.iter().enumerate().try_for_each(|(i, e)| tx.add_account_entry(&me, i as u64, e))?;
            set_count(tx, SENT_ACCOUNT, log.len())?;
            m.reload(tx)
        });
    }
    Err(Error::Server(Problem::Busy.to_string()))
}

/// Whether an entry adds this key to the account.
fn adds(e: &SignedAdmin, key: &[u8; 32]) -> bool {
    use hl_schema::Read;
    e.open().is_ok_and(|e| {
        let new = e.payload.get("unlocker").and_then(|u| u.get("sign_pk"));
        new.and_then(|k| k.as_fixed().ok()) == Some(*key)
    })
}

/// Sends what is new here and fetches what is new there. Fails only if the server cannot be reached or does not know
/// this device; everything else is in the report.
pub fn sync(core: &Mutex<Core>, transport: &dyn Transport) -> Result<SyncReport> {
    if lock(core).server().is_none() {
        return Err(Error::usage("this record is not connected to a server; use hl sync --server ADDRESS"));
    }
    let stamp = stamp(core);
    let s = Session::new(core, transport, &stamp);
    let mut report = SyncReport::default();
    // An app has no account, no passkeys and no alerts.
    let is_app = lock(core).m.is_app;
    if !is_app {
        s.register()?;
        let problems = s.own_account()?;
        s.settle(&mut report, ACCOUNT, problems)?;
        for (_, why) in s.upload_passkeys()? {
            let why = format!("a passkey cannot sign in; remove it and add it again ({why})");
            report.failed.push(("account".into(), why));
        }
        s.note_registered()?;
    }

    let heads: BTreeMap<Id, VaultHead> = s.api.vaults()?.into_iter().map(|h| (h.vault, h)).collect();
    let mut all: BTreeSet<Id> = heads.keys().copied().collect();
    all.extend(lock(core).db.read(|tx| tx.vaults())?);
    let mut synced = Vec::new();
    for id in all {
        let mut run = Run::new(id);
        let had_access = lock(core).m.vaults.get(&id).is_some_and(Person::has_access);
        let result = s.vault(&mut run, heads.get(&id));
        report.sent += run.sent;
        report.received += run.received;
        if result.is_ok() {
            synced.push(id);
        }
        match result {
            Ok(()) if is_app => {}
            Ok(()) => match s.update_timers(&id) {
                Ok(()) => {}
                Err(Error::Offline) => return Err(Error::Offline),
                Err(e) => report.failed.push((id_hex(&id), format!("alerts: {e}"))),
            },
            Err(Error::Offline) => return Err(Error::Offline),
            // One record that fails must not stop the others.
            Err(e) => report.failed.push((id_hex(&id), e.to_string())),
        }
        if had_access && lock(core).m.vaults.get(&id).is_some_and(|p| !p.has_access()) {
            report.ended.push(id_hex(&id));
        }
        report.claims.extend(run.claims.iter().map(|a| (id_hex(&id), hex::encode(a))));
        let mut found = &run.problems | &run.warnings;
        found.extend(run.room);
        s.settle(&mut report, id, found)?;
    }
    s.send_files(&mut report, synced)?;
    Ok(report)
}

pub(crate) struct Session<'a> {
    core: &'a Mutex<Core>,
    pub api: Api<'a>,
    me: Hash,
    /// The server has another version of our account log.
    moved: std::cell::Cell<bool>,
}

/// The sync of one vault.
struct Run {
    id: Id,
    /// With these we do not know everything, so nothing is done that depends on it.
    problems: BTreeSet<Problem>,
    /// These are reported, and the work goes on. Otherwise one member could stop the others by claiming things.
    warnings: BTreeSet<Problem>,
    claims: BTreeSet<Hash>,
    /// `Full` or `AlmostFull`. Neither says anything about what we know.
    room: Option<Problem>,
    sent: usize,
    received: usize,
    /// Where the last admin entry was sent to, and how often in a row it was the same place. Accepted or not, there is
    /// something newer afterwards.
    tried: Option<((u64, u64), u32)>,
}
impl Run {
    fn new(id: Id) -> Self {
        let (problems, warnings, claims) = Default::default();
        Self { id, problems, warnings, claims, room: None, sent: 0, received: 0, tried: None }
    }
    fn clear(&mut self) {
        self.problems.clear();
        self.warnings.clear();
        self.claims.clear();
    }
}

/// What a download brought besides stored entries.
#[derive(Default)]
struct Pulled {
    /// Entries in this device's own log that it did not write: it was restored from an old copy.
    fork: Vec<(Id, Entry)>,
    /// Places whose content the server no longer has, and we do.
    emptied: Vec<(Id, u64)>,
    /// The newest cursor, for entries that close logs.
    cursor: u64,
    /// Entries that came before their predecessors: a deleted one is sent again, at the end.
    early: BTreeMap<(Id, u64), Entry>,
}

enum Next {
    Done,
    /// Something changed on the server: look again.
    Again,
}

impl<'a> Session<'a> {
    pub fn new(core: &'a Mutex<Core>, transport: &'a dyn Transport, stamp: &'a hl_sync::Stamp<'a>) -> Self {
        let guard = lock(core);
        let (me, key) = (guard.m.me, keys::unlocker(&guard.m.secret).sign);
        drop(guard);
        Self { core, api: Api::new(transport, me, key, stamp), me, moved: false.into() }
    }
    pub fn lock(&self) -> MutexGuard<'a, Core> {
        lock(self.core)
    }

    /// Remembers problems, so that every command can warn until a later sync finds that they are gone.
    fn settle(&self, report: &mut SyncReport, id: Id, problems: BTreeSet<Problem>) -> Result<()> {
        report.problems.extend(problems.iter().map(|p| ((id != ACCOUNT).then(|| id_hex(&id)), *p)));
        let text = problems.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n");
        let mut core = self.lock();
        if core.m.problems.get(&id).map_or("", String::as_str) == text {
            return Ok(());
        }
        core.change(|m, tx| {
            if text.is_empty() {
                tx.delete_meta(&problem_meta(&id))?;
                m.problems.remove(&id);
            } else {
                tx.set_meta(&problem_meta(&id), text.as_bytes())?;
                m.problems.insert(id, text);
            }
            Ok(())
        })
    }

    // ---- Accounts

    /// Sends our account log if the server does not have it yet.
    fn register(&self) -> Result<()> {
        let me = self.me;
        let (log, sent) =
            self.lock().db.read(|tx| Ok::<_, Error>((tx.account_log(&me)?, count(tx, SENT_ACCOUNT)? as usize)))?;
        if sent >= log.len() {
            return Ok(());
        }
        if let Err(e) = self.api.create_account(&log) {
            self.moved.set(e.is_conflict() && e.code() == "log_moved");
            return Err(e.into());
        }
        self.lock().change(|_, tx| set_count(tx, SENT_ACCOUNT, log.len()))
    }

    fn own_account(&self) -> Result<BTreeSet<Problem>> {
        let me = self.me;
        let known = self.lock().db.read(|tx| tx.account_log(&me))?;
        let list = self.api.account_log(&me, known.len() as u64 - 1)?;
        let Some((first, new)) = list.split_first() else { return Ok(BTreeSet::from([Problem::HoldingBack])) };
        if Some(first) != known.last() {
            return Ok(BTreeSet::from([Problem::OtherHistory]));
        }
        if new.is_empty() {
            return Ok(BTreeSet::new());
        }
        let done = self.lock().change(|m, tx| {
            if tx.account_log(&me)?.len() == known.len() {
                new.iter().try_for_each(|e| m.apply_account_entry(tx, e))?;
                set_count(tx, SENT_ACCOUNT, known.len() + new.len())?;
                // The vault keys may be sealed to the new account key.
                m.reload(tx)?;
            }
            Ok(())
        });
        match done {
            Ok(()) => Ok(BTreeSet::new()),
            Err(Error::NewerVersion) => Ok(BTreeSet::from([Problem::NewerVersion])),
            Err(e @ Error::Store(_)) => Err(e),
            Err(_) => Ok(BTreeSet::from([Problem::Invalid])),
        }
    }

    /// Fetches the account log of someone else. Returns whether there was anything new.
    pub fn fetch_account(&self, id: &Hash) -> Result<Result<bool, Problem>> {
        if *id == self.me {
            // Another device of ours may have changed it since the sync began.
            let before = self.lock().m.account()?.head;
            let problem = self.own_account()?.first().copied();
            return Ok(problem.map_or(Ok(self.lock().m.account()?.head != before), Err));
        }
        let known = self.lock().db.read(|tx| tx.account_log(id))?;
        let from = known.len().saturating_sub(1);
        let list = match self.api.account_log(id, from as u64) {
            Err(hl_sync::Error::Refused { status: 404, .. }) => return Ok(Err(Problem::HoldingBack)),
            other => other?,
        };
        if known.last().is_some_and(|k| list.first() != Some(k)) {
            return Ok(Err(if list.is_empty() { Problem::HoldingBack } else { Problem::OtherHistory }));
        }
        let new = list.get(known.len() - from..).unwrap_or_default();
        if new.is_empty() {
            return Ok(Ok(false));
        }
        let account = Account::replay(&[&known[..], new].concat()).ok().filter(|a| a.id == *id);
        let Some(account) = account else { return Ok(Err(Problem::Invalid)) };
        self.lock().change(|m, tx| {
            if tx.account_log(id)?.len() == known.len() {
                for (i, e) in new.iter().enumerate() {
                    tx.add_account_entry(id, (known.len() + i) as u64, e)?;
                }
                m.accounts.insert(*id, account);
            }
            Ok(Ok(true))
        })
    }

    /// Adds an entry to our own account log. `make` sees the newest state, and returns `None` if nothing is to do.
    pub fn change_account(&self, make: impl Fn(&mut Model) -> Result<Option<SignedAdmin>>) -> Result<()> {
        self.register()?;
        for _ in 0..8 {
            if let Some(p) = self.own_account()?.first() {
                return Err(Error::Server(p.to_string()));
            }
            let (seq, entry) = {
                let mut core = self.lock();
                let seq = core.m.account()?.head.seq + 1;
                let Some(entry) = make(&mut core.m)? else { return Ok(()) };
                (seq, entry)
            };
            match self.api.append_account(seq, &[entry]) {
                Err(e) if !e.is_conflict() => return Err(e.into()),
                // Seen with the next download, where `make` finds nothing left to do.
                _ => {}
            }
        }
        Err(Error::Server(Problem::Busy.to_string()))
    }

    /// The same for a vault log. Refuses while something is wrong: who closes logs must know all entries.
    pub fn change_vault(
        &self,
        id: &Id,
        mut make: impl FnMut(&mut Model, &Person) -> Result<Option<SignedAdmin>>,
    ) -> Result<()> {
        if self.lock().m.is_app {
            return Err(Error::Refused("an app cannot do this"));
        }
        self.register()?;
        if let Some(p) = self.own_account()?.first() {
            return Err(Error::Server(p.to_string()));
        }
        let mut run = Run::new(*id);
        self.lock().m.person(id)?;
        self.upload_vault(id)?;
        for _ in 0..8 {
            // Our own entries first, so that a new role or key does not find them waiting.
            self.vault(&mut run, None)?;
            if let Some(p) = run.problems.iter().find(|p| !matches!(p, Problem::NotAllowed | Problem::TooLong)) {
                return Err(Error::Server(p.to_string()));
            }
            let cursor = {
                let Some(pulled) = self.pull(&mut run)? else {
                    let core = self.lock();
                    return match (run.problems.first(), core.m.person(id)?.role(&self.me)) {
                        (Some(p), _) => Err(Error::Server(p.to_string())),
                        // We left, or were removed.
                        (None, _) => make_nothing(&mut make, core, id),
                    };
                };
                pulled
            };
            if !cursor.fork.is_empty() {
                // A copy of this device has just written. Its entries must be here before any log is closed.
                continue;
            }
            // A key must not be sealed to an account key that a removed device of a member has.
            if let Some(p) = self.refresh_members(id)? {
                return Err(Error::Server(p.to_string()));
            }
            let mut done = false;
            let entry = |m: &mut Model, p: &Person| match make(m, p)? {
                Some(e) => Ok(Some(e)),
                None => {
                    done = true;
                    Ok(None)
                }
            };
            self.append_if(&mut run, &cursor, entry)?;
            if done {
                return Ok(());
            }
        }
        Err(Error::Server(Problem::Busy.to_string()))
    }

    /// Fetches the newest account keys of everyone in the record.
    fn refresh_members(&self, id: &Id) -> Result<Option<Problem>> {
        let members: Vec<Hash> = self.lock().m.person(id)?.vault.members.iter().map(|m| m.account).collect();
        for account in members {
            if let Err(p) = self.fetch_account(&account)? {
                return Ok(Some(p));
            }
        }
        Ok(None)
    }

    // ---- One vault

    fn vault(&self, run: &mut Run, head: Option<&VaultHead>) -> Result<()> {
        let id = run.id;
        if let Some(e) = self.lock().m.broken.get(&id) {
            return Err(Error::Damaged(e.to_string()));
        }
        if self.is_idle(&id, head)? {
            return Ok(());
        }
        if head.is_none() && !self.upload_vault(&id)? {
            // Not shared with us any more, and we know why.
            return Ok(());
        }
        for _ in 0..12 {
            run.clear();
            let Some(pulled) = self.pull(run)? else { return Ok(()) };
            if let Next::Done = self.step(run, pulled)? {
                return Ok(());
            }
        }
        // If others were faster every time, there was something new every time. A server that speaks of something newer
        // and never shows it hides it.
        let hides = run.tried.is_some_and(|(_, times)| times > 2);
        run.problems.insert(if hides { Problem::HoldingBack } else { Problem::Busy });
        Ok(())
    }

    /// Nothing to send, and the server says that there is nothing new.
    fn is_idle(&self, id: &Id, head: Option<&VaultHead>) -> Result<bool> {
        let mut core = self.lock();
        let Core { db, m } = &mut *core;
        db.read(|tx| {
            m.reload_if_changed(tx)?;
            let Some(p) = m.vaults.get(id) else { return Ok(false) };
            let known = VaultHead { vault: *id, seq: p.vault.head().seq, cursor: tx.cursor(id)? };
            Ok(head == Some(&known)
                && count(tx, &sent_meta(id))? == known.seq + 1
                && !m.problems.contains_key(id)
                && !p.read.is_damaged()
                && (p.my_log(&m.device).is_some() || p.needs_no_log())
                && !must_rotate(m, p)
                && crate::apps::ended(m, p).is_none()
                && tx.meta(&retire_meta(id))?.is_none()
                && tx.metas(&refused_meta(id))?.is_empty()
                && tx.unsent(id)?.is_empty())
        })
    }

    /// A vault that was made here. Returns whether there is something to sync.
    fn upload_vault(&self, id: &Id) -> Result<bool> {
        let (log, sent) =
            self.lock().db.read(|tx| Ok::<_, Error>((tx.vault_log(id)?, count(tx, &sent_meta(id))? as usize)))?;
        if sent > 0 {
            let core = self.lock();
            return Ok(core.m.person(id)?.has_access());
        }
        let (first, rest) = log.split_at(log.len().min(100));
        if let Err(e) = self.api.create_vault(first) {
            // A copy of this device uploaded it, and our access ended since. The log says how.
            let known = matches!(e, hl_sync::Error::Refused { status: 404, .. })
                && self.api.vault_log(id, 0).is_ok_and(|l| l.first() == log.first());
            if !known {
                return Err(e.into());
            }
            self.lock().change(|_, tx| set_count(tx, &sent_meta(id), 1))?;
            return Ok(true);
        }
        for (i, part) in rest.chunks(100).enumerate() {
            self.api.append_vault(id, 100 * (i as u64 + 1), 0, part)?;
        }
        self.lock().change(|_, tx| set_count(tx, &sent_meta(id), log.len()))?;
        Ok(true)
    }

    /// Downloads the vault log and all new entries. `None` if we cannot go on; the reason is in `run`.
    fn pull(&self, run: &mut Run) -> Result<Option<Pulled>> {
        let id = run.id;
        let mut full = {
            let core = self.lock();
            core.m.problems.get(&id).is_some_and(|t| Problem::is_doubt(t))
                || core.m.vaults.get(&id).is_some_and(|p| p.read.is_damaged())
        };
        let mut behind = None;
        for _ in 0..8 {
            if !self.pull_log(run)? {
                return Ok(None);
            }
            let head = self.lock().m.person(&id)?.vault.head().seq;
            if behind == Some(head) {
                // It speaks of admin entries and does not send them.
                run.problems.insert(Problem::HoldingBack);
                return Ok(None);
            }
            if !self.lock().m.person(&id)?.has_access() {
                return Ok(None);
            }
            run.clear();
            let Some(pulled) = self.pull_entries(run, full)? else {
                behind = Some(head);
                continue;
            };
            if pulled.fork.is_empty() {
                let Core { db, m } = &mut *self.lock();
                db.read(|tx| undelivered(m, tx, run))?;
                if locked(m.person(&id)?) {
                    run.warnings.insert(Problem::Locked);
                }
            }
            // A second look, at everything, before anyone is accused.
            if run.problems.is_empty() && run.warnings.is_empty() || full {
                return Ok(Some(pulled));
            }
            full = true;
        }
        run.problems.insert(Problem::Busy);
        Ok(None)
    }

    fn pull_log(&self, run: &mut Run) -> Result<bool> {
        let id = run.id;
        let (known, sent) =
            self.lock().db.read(|tx| Ok::<_, Error>((tx.vault_log(&id)?, count(tx, &sent_meta(&id))? as usize)))?;
        let from = sent.saturating_sub(1);
        let list = match self.api.vault_log(&id, from as u64) {
            Ok(list) => list,
            Err(hl_sync::Error::Refused { status: 404, .. }) => {
                run.problems.insert(Problem::NotAvailable);
                return Ok(false);
            }
            Err(e) => return Err(e.into()),
        };
        // Everything we know must be there: what the server confirmed, and what a backup had from others.
        let mine = self.lock().m.device.sign.public();
        let must = known.iter().skip(from).enumerate().take_while(|(i, e)| from + i < sent || e.signer != mine);
        for (i, e) in must {
            if list.get(i) != Some(e) {
                let short = list.len() <= i;
                run.problems.insert(if short { Problem::HoldingBack } else { Problem::OtherHistory });
                return Ok(false);
            }
        }
        let new = list.get(sent - from..).unwrap_or_default();
        if new.is_empty() {
            return Ok(sent > 0);
        }
        // At most one missing account per member, and one round for new devices of all of them.
        for _ in 0..40 {
            match self.store_log(&id, &known, sent, new) {
                Ok(()) => return Ok(true),
                Err(Refusal::Need(accounts)) => {
                    let mut any = false;
                    for a in accounts {
                        match self.fetch_account(&a)? {
                            Ok(new) => any |= new,
                            Err(p) => {
                                run.problems.insert(p);
                            }
                        }
                    }
                    if !any {
                        run.problems.insert(Problem::HoldingBack);
                        return Ok(false);
                    }
                }
                Err(Refusal::Not(p)) => {
                    run.problems.insert(p);
                    return Ok(false);
                }
                Err(Refusal::Failed(e)) => return Err(e),
            }
        }
        run.problems.insert(Problem::Invalid);
        Ok(false)
    }

    /// Checks new admin entries and stores them after the confirmed ones, in place of ours that were not sent.
    fn store_log(&self, id: &Id, known: &[SignedAdmin], sent: usize, new: &[SignedAdmin]) -> Result<(), Refusal> {
        let mut core = self.lock();
        let accounts = &core.m.accounts;
        let mut vault = match known.get(..sent) {
            Some(k) if !k.is_empty() => Some(Vault::replay(k, accounts).map_err(|e| Refusal::Failed(e.into()))?),
            _ => None,
        };
        for e in new {
            let next = match &mut vault {
                Some(v) => v.apply(e, accounts),
                None => Vault::replay(std::slice::from_ref(e), accounts).map(|v| vault = Some(v)),
            };
            next.map_err(|e| match e {
                hl_account::Error::NeedAccount(a) => Refusal::Need(vec![a]),
                hl_account::Error::UnknownSigner => {
                    let members = vault.iter().flat_map(|v| &v.members);
                    Refusal::Need(members.map(|m| m.account).collect())
                }
                hl_account::Error::NewerVersion => Refusal::Not(Problem::NewerVersion),
                _ => Refusal::Not(Problem::Invalid),
            })?;
        }
        if vault.is_none_or(|v| v.id != *id) {
            return Err(Refusal::Not(Problem::Invalid));
        }
        let stored = core.change(|m, tx| {
            // Another process may have done the same.
            if count(tx, &sent_meta(id))? as usize == sent {
                tx.cut_vault_log(id, sent as u64)?;
                new.iter().enumerate().try_for_each(|(i, e)| tx.add_vault_entry(id, (sent + i) as u64, e))?;
                set_count(tx, &sent_meta(id), sent + new.len())?;
                let person = m.load_person(tx, id)?;
                m.vaults.insert(*id, person);
            }
            Ok(())
        });
        stored.map_err(Refusal::Failed)
    }

    /// `None` if the vault log moved on meanwhile and has to be read first. `full` reads everything again.
    fn pull_entries(&self, run: &mut Run, full: bool) -> Result<Option<Pulled>> {
        let id = run.id;
        // What the server has to send. Noted first, because another program may sync at the same time.
        let (mut after, expected) = self.lock().change(|m, tx| {
            let after = if full { 0 } else { tx.cursor(&id)? };
            Ok((after, if full { confirmed(m, tx, &id)? } else { echoes(tx, &id)? }))
        })?;
        let mut out = Pulled::default();
        let mut delivered: BTreeSet<(Id, u64)> = BTreeSet::new();
        let mut repeated = 0;
        loop {
            let head = self.lock().m.person(&id)?.vault.head().seq;
            let page = self.api.entries(&id, after)?;
            if page.seq > head {
                return Ok(None);
            }
            if page.cursor > i64::MAX as u64 {
                run.problems.insert(Problem::Invalid);
                return Ok(Some(out));
            }
            run.room = (page.used >= ALMOST).then_some(Problem::AlmostFull);
            if page.seq < head || page.cursor < after {
                run.problems.insert(Problem::HoldingBack);
                return Ok(Some(out));
            }
            let mut last = after;
            for (c, _) in &page.entries {
                // Otherwise a wrong order could make us skip something.
                if *c <= last || *c > page.cursor {
                    run.problems.insert(Problem::Invalid);
                    return Ok(Some(out));
                }
                last = *c;
            }
            let clean = out.fork.is_empty() && run.problems.is_empty();
            self.lock().change(|m, tx| {
                let before = (run.received, run.problems.len(), out.fork.len());
                for (_, e) in &page.entries {
                    if let Some(at) = store_entry(m, tx, run, &mut out, e, full)? {
                        // Once more is fine: its body may have been deleted while we read.
                        repeated += usize::from(!delivered.insert(at));
                    }
                }
                let clean =
                    clean && out.early.is_empty() && (run.problems.len(), out.fork.len()) == (before.1, before.2);
                if clean && !full {
                    tx.set_cursor(&id, if page.more { last } else { page.cursor })?;
                }
                if run.received != before.0 || full {
                    let person = m.load_person(tx, &id)?;
                    m.vaults.insert(id, person);
                }
                // Deleted for good. Only the retraction, which its author signed, makes us believe it. It can be in the
                // same part of the download, so this comes after everything was read.
                let state = &m.person(&id)?.state;
                let gone: Vec<_> = std::mem::take(&mut out.emptied)
                    .into_iter()
                    .filter(|(l, s)| state.is_retracted_at(l, *s))
                    .collect();
                for (log, seq) in &gone {
                    tx.delete_body(&id, log, *seq)?;
                    tx.set_meta(&erased_meta(&id, log, *seq), &[])?;
                    run.received += 1;
                }
                if !gone.is_empty() {
                    let person = m.load_person(tx, &id)?;
                    m.vaults.insert(id, person);
                }
                Ok(())
            })?;
            after = last;
            out.cursor = page.cursor;
            if !page.more {
                break;
            }
            // It must come to an end.
            if page.entries.is_empty() || repeated > 1000 || run.problems.contains(&Problem::Invalid) {
                run.problems.insert(Problem::Invalid);
                return Ok(Some(out));
            }
        }
        if !out.early.is_empty() {
            run.problems.insert(Problem::HoldingBack);
        }
        let clean = run.problems.is_empty() && out.fork.is_empty();
        let missing: Vec<(Id, u64)> = expected.into_iter().filter(|e| !delivered.contains(e)).collect();
        self.lock().change(|m, tx| {
            if missing.is_empty() && clean {
                if full {
                    tx.set_cursor(&id, out.cursor)?;
                }
                for (log, seq) in echoes(tx, &id)?.intersection(&delivered) {
                    delete_echo(tx, &id, log, *seq)?;
                }
            } else if full {
                resend(m, tx, &id, &missing)?;
            }
            Ok(())
        })?;
        if !missing.is_empty() {
            run.problems.insert(Problem::HoldingBack);
        }
        Ok(Some(out))
    }

    // ---- What this device has to do in a vault

    /// Downloads one record again, after the server said that it moved.
    pub(crate) fn pull_again(&self, id: &Id) -> Result<()> {
        self.vault(&mut Run::new(*id), None)
    }

    fn step(&self, run: &mut Run, pulled: Pulled) -> Result<Next> {
        let id = run.id;
        if !run.problems.is_empty() {
            // Our own entries still go out, but nothing that depends on knowing everything.
            return self.push(run);
        }
        let forked = pulled.fork.first().map(|(log, _)| *log);
        let new_log = self.lock().change(|m, tx| {
            let p = m.person(&id)?;
            if p.needs_no_log() {
                return Ok(None);
            }
            // A log that was closed since is no way out of a fork.
            let open = p.log.and_then(|l| p.vault.logs.get(&l)).is_none_or(|l| l.closed.is_none());
            if forked.is_none() && p.my_log(&m.device).is_some() || forked.is_some() && p.log != forked && open {
                let waits = p.log.is_some_and(|l| !p.vault.logs.contains_key(&l));
                return Ok(p.log.filter(|_| waits));
            }
            if let Some(log) = p.log.filter(|l| !p.vault.logs.contains_key(l)) {
                // Asked for before; the answer was lost, or it was in a backup.
                return Ok(Some(log));
            }
            let log: Id = m.env.bytes()?;
            tx.set_meta(&log_meta(&id), &log)?;
            // An app cannot close its old log. It just does not use it any more.
            if let Some(old) = forked.filter(|_| !m.is_app) {
                tx.set_meta(&retire_meta(&id), &old)?;
            }
            m.person_mut(&id)?.log = Some(log);
            Ok(Some(log))
        })?;
        if let Some(log) = new_log {
            return self.append(run, &pulled, |m, p| Ok(build::add_log(&p.vault, log, m.owner(), &m.device.sign)));
        }
        {
            let core = self.lock();
            let p = core.m.person(&id)?;
            // Not accepted yet. The key still changes after a device of ours was removed, because it has the old one.
            let behind = match p.vault.member(&core.m.me) {
                Some(member) => member.account_epoch < core.m.account()?.epoch && p.keys.is_some(),
                None => false,
            };
            if p.my_log(&core.m.device).is_none() && !(p.is_new() && behind) {
                return Ok(Next::Done);
            }
        }
        if self.lock().m.person(&id)?.is_new() {
            if let Some(p) = self.refresh_members(&id)? {
                run.problems.insert(p);
                return Ok(Next::Done);
            }
            return self.append(run, &pulled, |m, p| rotation(m, p, BTreeSet::new(), BTreeSet::new(), &pulled.fork));
        }
        self.lock().change(|m, tx| {
            for (log, from) in cut_off(m, tx, &id)? {
                tx.mark_unsent(&id, &log, from)?;
                tx.delete_meta(&format!("{}{}", echo_meta(&id), id_hex(&log)))?;
            }
            Ok(())
        })?;
        let lost_key = {
            let core = self.lock();
            let p = core.m.person(&id)?;
            locked(p) && !must_rotate(&core.m, p)
        };
        if lost_key {
            return Ok(Next::Done);
        }
        let rewritten = !self.must_rotate(&id)? && self.lock().change(|m, tx| rewrite(m, tx, &id, &pulled.fork))?;
        if rewritten && !pulled.fork.is_empty() {
            return Ok(Next::Again);
        }
        let ended = {
            let core = self.lock();
            crate::apps::ended(&core.m, core.m.person(&id)?)
        };
        if let Some(app) = ended {
            // Its last entries are here, because everything was just read. The key changes in the next round.
            let revoke = |m: &mut Model, p: &Person| {
                let last = |l: &Id| p.last(l);
                Ok(p.vault.app(&app).map(|_| build::revoke_app(&p.vault, app, &last, &m.device.sign)))
            };
            return self.append_if(run, &pulled, revoke).map(|()| Next::Again);
        }
        let retire = self.lock().change(|m, tx| {
            let Some(log) = tx.meta(&retire_meta(&id))?.and_then(|b| b.try_into().ok()) else { return Ok(None) };
            if m.person(&id)?.vault.logs.get(&log).is_some_and(|l| l.closed.is_none()) {
                return Ok(Some(log));
            }
            tx.delete_meta(&retire_meta(&id))?;
            Ok(None::<Id>)
        })?;
        if retire.is_some() || self.must_rotate(&id)? {
            if let Some(p) = self.refresh_members(&id)? {
                run.problems.insert(p);
                return Ok(Next::Done);
            }
            return self.append(run, &pulled, |m, p| {
                rotation(m, p, BTreeSet::new(), retire.into_iter().collect(), &pulled.fork)
            });
        }
        self.push(run)
    }

    fn must_rotate(&self, id: &Id) -> Result<bool> {
        let core = self.lock();
        Ok(must_rotate(&core.m, core.m.person(id)?))
    }

    /// Adds one entry to the vault log on the server. It comes back with the next download, like everyone's.
    fn append(
        &self,
        run: &mut Run,
        pulled: &Pulled,
        make: impl FnOnce(&mut Model, &Person) -> Result<SignedAdmin>,
    ) -> Result<Next> {
        self.append_if(run, pulled, |m, p| make(m, p).map(Some)).map(|()| Next::Again)
    }
    fn append_if(
        &self,
        run: &mut Run,
        pulled: &Pulled,
        make: impl FnOnce(&mut Model, &Person) -> Result<Option<SignedAdmin>>,
    ) -> Result<()> {
        let (seq, entry) = {
            let mut core = self.lock();
            let Core { db, m } = &mut *core;
            // What was sent since it was loaded.
            let person = db.read(|tx| m.load_person(tx, &run.id))?;
            m.vaults.insert(run.id, person);
            // Taken out, because making an entry needs the random numbers of the model.
            let p = m.vaults.remove(&run.id).ok_or_else(|| Error::NotFound("this person".into()))?;
            let made = make(m, &p);
            let seq = p.vault.head().seq + 1;
            m.vaults.insert(run.id, p);
            (seq, made?)
        };
        let Some(entry) = entry else { return Ok(()) };
        let place = (seq, pulled.cursor);
        match self.api.append_vault(&run.id, seq, pulled.cursor, &[entry]) {
            Err(e) if !e.is_conflict() => Err(e.into()),
            _ => {
                let before = run.tried.filter(|(at, _)| *at == place).map_or(0, |(_, times)| times);
                run.tried = Some((place, before + 1));
                Ok(())
            }
        }
    }

    fn push(&self, run: &mut Run) -> Result<Next> {
        let id = run.id;
        // Nothing goes out under a key that a removed device or member has, however long the server stands in the way.
        let wait = {
            let core = self.lock();
            let p = core.m.person(&id)?;
            must_rotate(&core.m, p) || locked(p)
        };
        if wait {
            return Ok(if run.problems.is_empty() { Next::Again } else { Next::Done });
        }
        // How many at once, and whether deleting has already been tried to make room.
        let (mut most, mut erased) = (100, false);
        loop {
            let (seq, batch) = self.lock().change(|m, tx| {
                let p = m.person(&id)?;
                let ours = |e: &StoredEntry| {
                    let log = p.vault.logs.get(&e.log);
                    log.is_some_and(|l| l.owner == m.owner() && l.accepts(e.seq))
                };
                // Something new may have been written with an old key while we asked.
                let current = |e: &StoredEntry| {
                    p.log != Some(e.log) || Header::decode(&e.entry.header).is_ok_and(|h| p.ring.is_current(&h.key_id))
                };
                let list: Vec<StoredEntry> = tx.unsent(&id)?.into_iter().filter(ours).take(most).collect();
                let stale = list.iter().any(|e| !current(e));
                Ok((p.vault.head().seq, if stale { None } else { Some(list) }))
            })?;
            let again = if run.problems.is_empty() { Next::Again } else { Next::Done };
            let Some(batch) = batch else { return Ok(again) };
            if batch.is_empty() {
                break;
            }
            let entries: Vec<Entry> = batch.iter().map(|e| e.entry.clone()).collect();
            match self.api.add_entries(&id, seq, &entries) {
                Ok(()) => {}
                Err(e) if e.code() == "record_full" => {
                    // What was deleted here makes room, and perhaps not all of them are too much.
                    if !erased {
                        erased = true;
                        self.erase(&id)?;
                    } else if batch.len() > 1 {
                        most = batch.len() / 2;
                    } else {
                        run.room = Some(Problem::Full);
                        break;
                    }
                    continue;
                }
                Err(e) if e.is_conflict() || matches!(e.code(), "no_such_log" | "not_your_log") => {
                    return Ok(again);
                }
                Err(e) => return Err(e.into()),
            }
            run.sent += batch.len();
            self.lock().change(|_, tx| {
                for e in &batch {
                    tx.mark_sent(&id, &e.log, e.seq)?;
                    tx.set_meta(&format!("{}{}", echo_meta(&id), id_hex(&e.log)), &e.seq.to_be_bytes())?;
                }
                Ok(())
            })?;
        }
        {
            let Core { db, m } = &mut *self.lock();
            let p = m.person(&id)?;
            for entry in db.read(|tx| held_back(tx, &id))? {
                let may = p.my_log(&m.device).is_some_and(|(_, rights)| {
                    open_entry(p, &entry).is_some_and(|(collection, event)| allowed(m, p, rights, &collection, &event))
                });
                run.problems.insert(if may { Problem::TooLong } else { Problem::NotAllowed });
            }
        }
        self.erase(&id)?;
        Ok(Next::Done)
    }

    /// Files come last, after everything of all records: a slow connection, a full storage or somebody who is in the way
    /// must not hold back what is short and matters most, and never a new key.
    fn send_files(&self, report: &mut SyncReport, synced: Vec<Id>) -> Result<()> {
        for id in synced {
            let blobs = {
                let core = &mut *self.lock();
                let Ok(p) = core.m.person(&id) else { continue };
                let may = crate::attachments::may_send(p, &core.m.device);
                if may { core.db.read(|tx| tx.unsent_blobs(&id))? } else { vec![] }
            };
            let mut moved = false;
            for blob in blobs {
                match self.send_file(&id, &blob) {
                    Ok(new_place) => moved |= new_place,
                    Err(e) => {
                        report.failed.push((id_hex(&id), format!("a file was not sent: {e}")));
                        match e {
                            // The others would fail in the same way, and each of them would take its time.
                            Error::Offline => return Ok(()),
                            Error::Server(e) if e == crate::error::STORAGE_FULL => break,
                            _ => {}
                        }
                    }
                }
            }
            if moved {
                // The entry that says where the file is now.
                let mut run = Run::new(id);
                let done = self.vault(&mut run, None);
                report.sent += run.sent;
                report.received += run.received;
                if let Err(e) = done {
                    report.failed.push((id_hex(&id), e.to_string()));
                }
            }
        }
        Ok(())
    }
    /// Returns whether the file had to take another place than its entry says.
    fn send_file(&self, id: &Id, blob: &Id) -> Result<bool> {
        let Some(data) = self.lock().db.read(|tx| tx.blob(id, blob))? else { return Ok(false) };
        match self.api.put_blob(id, blob, &data) {
            Ok(()) => {
                self.lock().change(|_, tx| Ok(tx.mark_blob_sent(id, blob)?))?;
                return Ok(false);
            }
            // Something else is there: a member read the ID in the entry and was faster.
            Err(e) if e.code() == "exists" => {}
            Err(e) => return Err(e.into()),
        }
        let new: Id = self.lock().m.env.bytes()?;
        // First the file. Once the entry names the new place, it is taken.
        self.api.put_blob(id, &new, &data)?;
        self.lock().change(|m, tx| m.move_file(tx, id, blob, &new, data))?;
        Ok(true)
    }

    /// Everything was sent, also the retractions, without which nobody would believe that content is missing.
    fn erase(&self, id: &Id) -> Result<()> {
        let prefix = format!("erase/{}/", id_hex(id));
        // On a line of its own: in the head of the loop, the lock would be held all the way through.
        let list = self.lock().db.read(|tx| tx.metas(&prefix))?;
        let waiting: BTreeSet<(Id, u64)> = {
            let core = &mut *self.lock();
            let p = core.m.person(id)?;
            let ours = |e: &StoredEntry| p.vault.logs.get(&e.log).is_some_and(|l| l.accepts(e.seq));
            core.db.read(|tx| tx.unsent(id))?.iter().filter(|e| ours(e)).map(|e| (e.log, e.seq)).collect()
        };
        for (name, _) in list {
            let event = name.strip_prefix(&prefix).and_then(hl_schema::parse_id);
            let places = {
                let core = self.lock();
                let state = &core.m.person(id)?.state;
                event.filter(|e| state.is_retracted(e)).map(|e| state.places(&e))
            };
            // Still held back by a role that does not allow it.
            let Some(places) = places else { continue };
            // Without its content it could not be sent any more, nor anything after it.
            if places.iter().any(|at| waiting.contains(at)) {
                continue;
            }
            for (log, seq) in &places {
                match self.api.delete_body(id, log, *seq) {
                    // Not there any more, or not ours to delete now.
                    Ok(()) | Err(hl_sync::Error::Refused { status: 403 | 404, .. }) => {}
                    Err(e) => return Err(e.into()),
                }
            }
            self.lock().change(|m, tx| {
                for (log, seq) in &places {
                    tx.delete_body(id, log, *seq)?;
                    tx.set_meta(&erased_meta(id, log, *seq), &[])?;
                }
                tx.delete_meta(&name)?;
                let person = m.load_person(tx, id)?;
                m.vaults.insert(*id, person);
                Ok(())
            })?;
        }
        Ok(())
    }
}

/// After our access ended: `make` may find that this is what was wanted.
fn make_nothing(
    make: &mut impl FnMut(&mut Model, &Person) -> Result<Option<SignedAdmin>>,
    mut core: MutexGuard<'_, Core>,
    id: &Id,
) -> Result<()> {
    let m = &mut core.m;
    let p = m.vaults.remove(id).ok_or_else(|| Error::NotFound("this person".into()))?;
    let made = make(m, &p);
    m.vaults.insert(*id, p);
    match made? {
        None => Ok(()),
        Some(_) => Err(Error::Refused("this record is no longer shared with you")),
    }
}

enum Refusal {
    Need(Vec<Hash>),
    Not(Problem),
    Failed(Error),
}

impl Person {
    /// How many entries of a log are stored.
    fn have(&self, log: &Id) -> u64 {
        self.entries.get(log).map_or(0, Vec::len) as u64
    }
}

/// Someone who left or was removed still has the key: an owner changes it. After removing one of its own devices, a
/// member changes the key as well.
fn must_rotate(m: &Model, p: &Person) -> bool {
    let Some(member) = p.vault.member(&m.me) else { return false };
    let (Some(account), Some(keys)) = (m.accounts.get(&m.me), &p.keys) else { return false };
    let owner = member.role == Role::Owner;
    if keys.current().is_err() {
        // Unless our own account has a newer key that we do not know yet.
        return owner && keys.newest().is_ok() && member.account_epoch <= account.epoch;
    }
    account.epoch > member.account_epoch || p.vault.needs_rotation && owner
}
/// The newest key does not open.
fn locked(p: &Person) -> bool {
    match &p.keys {
        Some(k) => k.current().is_err(),
        // A former member has no keys and no access. An app has keys of its collections only.
        None => p.has_access() && !p.ring.has_current(),
    }
}

/// A new vault key. Logs are closed after the last entry we have; the server refuses if it has more.
/// `fork`: entries of a copy of this device that the server just showed. They count although they are not stored yet.
pub(crate) fn rotation(
    m: &mut Model,
    p: &Person,
    remove: BTreeSet<Hash>,
    retire: BTreeSet<Id>,
    fork: &[(Id, Entry)],
) -> Result<SignedAdmin> {
    let shown = |log: &Id| {
        let seqs = fork.iter().filter(|(l, _)| l == log).filter_map(|(_, e)| Header::decode(&e.header).ok());
        seqs.map(|h| h.seq as i64).max().unwrap_or(-1)
    };
    let keys = p.keys.as_ref().ok_or(Error::Refused("this record is no longer shared with you"))?;
    let last = |log: &Id| p.last(log).max(shown(log));
    let how = build::Rotation { remove, retire, last: &last, accounts: &m.accounts, me: m.me };
    Ok(build::rotate_vault(&p.vault, keys.newest()?.1, how, &m.device.sign, m.env.random.as_mut())?.0)
}

/// Stores one entry that the server sent, if it is what it should be. Returns its place.
fn store_entry(
    m: &Model,
    tx: &Tx,
    run: &mut Run,
    out: &mut Pulled,
    e: &Entry,
    full: bool,
) -> Result<Option<(Id, u64)>> {
    let id = run.id;
    let p = m.person(&id)?;
    let header = Header::decode(&e.header).ok();
    let Some((h, info)) = header.as_ref().and_then(|h| Some((h, p.vault.logs.get(&h.log)?))) else {
        run.problems.insert(Problem::Invalid);
        return Ok(None);
    };
    if e.verify_signature(&info.sign_pk).is_err() || e.verify_body(h).is_err() {
        run.problems.insert(Problem::Invalid);
        return Ok(None);
    }
    let place = Some((h.log, h.seq));
    let new = StoredEntry { log: h.log, seq: h.seq, entry: e.clone(), sent: true };
    if let Some(old) = tx.entry(&id, &h.log, h.seq)? {
        if old.entry.header == e.header {
            if !old.sent {
                tx.mark_sent(&id, &h.log, h.seq)?;
            }
            let ours = old.entry.verify_signature(&info.sign_pk).is_ok() && old.entry.verify_body(h).is_ok();
            if !ours || old.entry.body.is_none() && e.body.is_some() {
                tx.repair_entry(&id, &new)?;
                run.received += 1;
            } else if e.body.is_none() && old.entry.body.is_some() {
                out.emptied.push((h.log, h.seq));
            }
            return Ok(place);
        }
        if old.entry.verify_signature(&info.sign_pk).is_err() {
            tx.repair_entry(&id, &new)?;
            run.received += 1;
        } else if !old.sent && info.sign_pk == m.device.sign.public() {
            out.fork.push((h.log, e.clone()));
        } else {
            run.problems.insert(Problem::OtherHistory);
            if full && info.sign_pk == m.device.sign.public() {
                // The server took ours and now shows what a copy of this device wrote. This is reported, and the
                // next sync writes ours again in another log.
                tx.mark_unsent(&id, &h.log, h.seq)?;
            }
        }
        return Ok(place);
    }
    if p.log == Some(h.log) || out.fork.iter().any(|(l, _)| *l == h.log) {
        // Nobody but this device writes here, and it did not write this.
        out.fork.push((h.log, e.clone()));
        return Ok(place);
    }
    let (next, prev) = match tx.last_entry(&id, &h.log)? {
        Some(l) => (l.seq + 1, header_hash(&l.entry.header)),
        None => (0, [0; 32]),
    };
    if h.seq > next {
        out.early.insert((h.log, h.seq), e.clone());
    } else if h.prev != prev {
        run.problems.insert(Problem::OtherHistory);
    } else {
        tx.add_entry(&id, &new)?;
        run.received += 1;
        // Those that waited for it. Each of them looks for the next one in turn.
        let mut after = h.seq + 1;
        let mut head = header_hash(&e.header);
        while let Some(e) = out.early.remove(&(h.log, after)) {
            let h = Header::decode(&e.header)?;
            if h.prev != head {
                run.problems.insert(Problem::OtherHistory);
                break;
            }
            head = header_hash(&e.header);
            tx.add_entry(&id, &StoredEntry { log: h.log, seq: h.seq, entry: e, sent: true })?;
            run.received += 1;
            after += 1;
        }
    }
    Ok(place)
}

/// Everything the server once had: what it confirmed, and entries of others, which come from it or from a backup.
fn confirmed(m: &Model, tx: &Tx, id: &Id) -> Result<BTreeSet<(Id, u64)>> {
    let p = m.person(id)?;
    let ours = |log: &Id| p.vault.logs.get(log).is_some_and(|l| l.owner == m.owner());
    let list = tx.entries(id)?.into_iter().filter(|e| e.sent || !ours(&e.log));
    Ok(list.map(|e| (e.log, e.seq)).collect())
}
/// What we sent since the last download.
fn echoes(tx: &Tx, id: &Id) -> Result<BTreeSet<(Id, u64)>> {
    let prefix = echo_meta(id);
    let one = |(name, seq): (String, Vec<u8>)| {
        let log = hl_schema::parse_id(name.strip_prefix(&prefix)?)?;
        Some((log, u64::from_be_bytes(seq.try_into().ok()?)))
    };
    Ok(tx.metas(&prefix)?.into_iter().filter_map(one).collect())
}
fn delete_echo(tx: &Tx, id: &Id, log: &Id, seq: u64) -> Result<()> {
    // Unless more was sent meanwhile.
    if echoes(tx, id)?.contains(&(*log, seq)) {
        tx.delete_meta(&format!("{}{}", echo_meta(id), id_hex(log)))?;
    }
    Ok(())
}
/// The server lost entries that it had taken. Those of our account go out once more.
fn resend(m: &Model, tx: &Tx, id: &Id, missing: &[(Id, u64)]) -> Result<()> {
    let p = m.person(id)?;
    for (log, seq) in missing {
        if p.vault.logs.get(log).is_some_and(|l| l.owner == m.owner()) {
            tx.mark_unsent(id, log, *seq)?;
            tx.delete_meta(&format!("{}{}", echo_meta(id), id_hex(log)))?;
        }
    }
    Ok(())
}

/// What was signed, by members and in the vault log, compared with what is here.
fn undelivered(m: &Model, tx: &Tx, run: &mut Run) -> Result<()> {
    let id = run.id;
    let p = m.person(&id)?;
    for item in &p.read.items {
        let mut found = None;
        if item.event.seen.iter().any(|(log, seq)| p.have(log) <= *seq) {
            found = Some(Problem::HoldingBack);
        }
        if let Some((seq, hash)) = &item.event.vault_head {
            match usize::try_from(*seq).ok().and_then(|s| p.vault.hashes.get(s)) {
                Some(h) if h == hash => {}
                Some(_) => found = Some(Problem::OtherHistory),
                None => found = Some(Problem::HoldingBack),
            }
        }
        if let Some(problem) = found {
            run.warnings.insert(problem);
            let (LogOwner::Account(who) | LogOwner::App(who)) = item.owner;
            run.claims.insert(who);
        }
    }
    // Places, and by whom if that is someone who may only retract their own entries.
    let retracted: Vec<((Id, u64), Option<LogOwner>)> = p
        .read
        .items
        .iter()
        .flat_map(|i| {
            let by = (!matches!(i.rights, Rights::Role(Role::Owner | Role::Editor))).then_some(i.owner);
            retracted_places(&i.event).into_iter().map(move |place| (place, by))
        })
        .collect();
    for (log, l) in &p.vault.logs {
        if l.closed.is_some_and(|last| p.have(log) as i64 <= last) {
            run.problems.insert(Problem::HoldingBack);
        }
        // An app cannot read who retracted what in the collections that it was not given.
        let readable = |e: &Entry| Header::decode(&e.header).is_ok_and(|h| p.ring.key(&h.key_id).is_some());
        let without =
            |(seq, e): &(usize, &Entry)| e.body.is_none() && l.accepts(*seq as u64) && (!m.is_app || readable(e));
        for (seq, _) in p.entries.get(log).into_iter().flatten().enumerate().filter(without) {
            // We never had it. A retraction names the place of what it retracts, so that we can check.
            let named =
                retracted.iter().any(|(place, by)| *place == (*log, seq as u64) && by.is_none_or(|b| b == l.owner));
            if !named && tx.meta(&erased_meta(&id, log, seq as u64))?.is_none() {
                run.warnings.insert(Problem::NoContent);
            }
        }
    }
    if !cut_off(m, tx, &id)?.is_empty() {
        run.warnings.insert(Problem::OtherHistory);
    }
    // A member has every key up to the newest one in the vault log. If an entry has another one, part of that log is not
    // here, or its author made the key up.
    if p.keys.as_ref().is_some_and(|k| k.current().is_ok()) {
        for n in p.read.notices.iter().filter(|n| n.kind == NoticeKind::NoKey) {
            run.warnings.insert(Problem::HoldingBack);
            if let Some(LogOwner::Account(who) | LogOwner::App(who)) = p.vault.logs.get(&n.log).map(|l| l.owner) {
                run.claims.insert(who);
            }
        }
    }
    Ok(())
}

/// Entries of this device that the server had taken, and then let someone close the log before them. An honest server
/// refuses that. By log, from where on.
fn cut_off(m: &Model, tx: &Tx, id: &Id) -> Result<Vec<(Id, u64)>> {
    let p = m.person(id)?;
    let mine = m.device.sign.public();
    let cut =
        |(log, l): &(&Id, &LogInfo)| l.sign_pk == mine && l.closed.is_some_and(|last| p.have(log) as i64 > last + 1);
    let mut out = Vec::new();
    for (log, l) in p.vault.logs.iter().filter(cut) {
        let list = tx.entries(id)?.into_iter().filter(|e| e.log == *log && e.sent && !l.accepts(e.seq));
        // Unless it was written again already.
        let lost = |e: &StoredEntry| {
            open_entry(p, &e.entry).is_some_and(|(_, event)| !p.read.items.iter().any(|i| is_same(&i.event, &event)))
        };
        out.extend(list.filter(lost).map(|e| (*log, e.seq)).min());
    }
    Ok(out)
}

pub(crate) fn open_entry(p: &Person, e: &Entry) -> Option<(String, Event)> {
    let h = Header::decode(&e.header).ok()?;
    let (key, collection) = (p.ring.key(&h.key_id)?, p.ring.collection_of(&h.key_id)?);
    let plain = zeroize::Zeroizing::new(open_body(&h, e.body.as_ref()?, key).ok()?);
    Some((collection.to_owned(), Event::decode(&plain).ok()?))
}

/// Everything that is only on this device.
pub(crate) fn waiting(tx: &Tx, id: &Id) -> Result<Vec<Entry>> {
    let mut out: Vec<Entry> = tx.unsent(id)?.into_iter().map(|e| e.entry).collect();
    out.extend(held_back(tx, id)?);
    Ok(out)
}
/// What the role of this account does not allow at the moment.
pub(crate) fn held_back(tx: &Tx, id: &Id) -> Result<Vec<Entry>> {
    tx.metas(&refused_meta(id))?.iter().map(|(_, bytes)| Ok(decode_kept(bytes)?.0)).collect()
}

/// An entry that has to be written again.
struct Moving {
    /// Collection and event, if there is a key for it.
    opened: Option<(String, Event)>,
    entry: Entry,
    places: Places,
    /// What it saw of this device has a new place now.
    moved: bool,
}
/// What changed about the places that an entry says its author saw, since it was written.
#[derive(Clone, Default)]
struct Places {
    /// From where on each log was given up. Something else may be there now.
    gone: BTreeMap<Id, u64>,
    /// Up to where it was seen besides: entries that were moved while this one had to wait.
    also: BTreeMap<Id, u64>,
}
impl Places {
    /// Returns whether something that was seen lost its place.
    fn give_up(&mut self, cut: &BTreeMap<Id, u64>, seen: Option<&BTreeMap<Id, u64>>) -> bool {
        let mut lost = false;
        for (l, from) in cut {
            lost |= seen.is_some_and(|s| s.get(l).is_some_and(|s| s >= from));
            lost |= self.also.get(l).is_some_and(|s| s >= from);
            keep_before(&mut self.also, l, *from);
            self.gone.entry(*l).and_modify(|f| *f = (*f).min(*from)).or_insert(*from);
        }
        lost
    }
    fn apply(&self, seen: &mut BTreeMap<Id, u64>) {
        for (l, from) in &self.gone {
            keep_before(seen, l, *from);
        }
        for (l, last) in &self.also {
            seen.entry(*l).and_modify(|s| *s = (*s).max(*last)).or_insert(*last);
        }
    }
}
fn keep_before(seen: &mut BTreeMap<Id, u64>, log: &Id, from: u64) {
    if let Some(last) = seen.get(log).copied().filter(|s| *s >= from) {
        match from.checked_sub(1) {
            Some(before) => seen.insert(*log, before.min(last)),
            None => seen.remove(log),
        };
    }
}

/// An entry that waits until the role allows it.
fn encode_kept(entry: &Entry, places: &Places) -> Vec<u8> {
    let list =
        |m: &BTreeMap<Id, u64>| cbor::array(m.iter().map(|(l, n)| cbor::array([cbor::bytes(l), cbor::uint(*n)])));
    cbor::encode(&cbor::array([entry.to_value(), list(&places.gone), list(&places.also)]))
}
fn decode_kept(bytes: &[u8]) -> Result<(Entry, Places)> {
    let damaged = || Error::Damaged("an entry that waits".into());
    let v = cbor::decode(bytes)?;
    let [entry, gone, also] = v.as_list()? else { return Err(damaged()) };
    let read = |v: &Value| -> Result<BTreeMap<Id, u64>> {
        let one = |v: &Value| match v.as_list()? {
            [log, n] => Ok((log.as_fixed()?, n.as_u64()?)),
            _ => Err(damaged()),
        };
        v.as_list()?.iter().map(one).collect()
    };
    Ok((Entry::from_value(entry)?, Places { gone: read(gone)?, also: read(also)? }))
}

/// Entries of this device that were not sent and cannot be sent as they are: their log was closed, a copy of this
/// device used the same places, or the key changed. They get new places, with the same IDs. Returns whether anything
/// was done.
fn rewrite(m: &mut Model, tx: &Tx, id: &Id, fork: &[(Id, Entry)]) -> Result<bool> {
    let p = m.person(id)?;
    let mine = m.device.sign.public();
    let Some((log, rights)) = p.my_log(&m.device).map(|(l, r)| (l, r.clone())) else { return Ok(false) };

    // One entry that must move means that all move: the others may say that they saw it at its old place.
    let mut old = tx.unsent(id)?;
    // A backup may hold entries of a device that was removed before it sent them. Nobody else can save them.
    let left = |l: &LogInfo, seq| l.owner == m.owner() && !l.accepts(seq);
    old.retain(|e| p.vault.logs.get(&e.log).is_some_and(|l| l.sign_pk == mine || left(l, e.seq)));
    let stale =
        |e: &StoredEntry| e.log != log || Header::decode(&e.entry.header).is_ok_and(|h| !p.ring.is_current(&h.key_id));
    if fork.is_empty() && !old.iter().any(stale) {
        old.clear();
    }
    // From where on each log is written again.
    let mut cut: BTreeMap<Id, u64> = BTreeMap::new();
    for e in &old {
        cut.entry(e.log).and_modify(|f| *f = (*f).min(e.seq)).or_insert(e.seq);
    }
    let kept = tx.metas(&refused_meta(id))?;
    if old.is_empty() && fork.is_empty() && kept.is_empty() {
        return Ok(false);
    }

    let open = |e: &Entry| open_entry(p, e);
    // A copy of this device may have put the same event at the same place, only under a newer key. What was known then
    // is still known, up to the first place where the two differ.
    let mut gone = cut.clone();
    let theirs: BTreeMap<(Id, u64), Id> =
        fork.iter().filter_map(|(l, e)| Some(((*l, Header::decode(&e.header).ok()?.seq), open(e)?.1.id))).collect();
    for e in &old {
        // In the order of their places.
        let same = || open(&e.entry).is_some_and(|(_, event)| theirs.get(&(e.log, e.seq)) == Some(&event.id));
        if let Some(from) = gone.get_mut(&e.log).filter(|from| **from == e.seq && same()) {
            *from += 1;
        }
    }
    let mut events: Vec<Moving> = Vec::new();
    for (name, bytes) in &kept {
        let (entry, mut places) = decode_kept(bytes)?;
        let opened = open(&entry);
        let moved = places.give_up(&gone, opened.as_ref().map(|(_, e)| &e.seen));
        tx.delete_meta(name)?;
        events.push(Moving { opened, entry, places, moved });
    }
    let places = Places { gone, ..Places::default() };
    events.extend(old.into_iter().map(|e| Moving {
        opened: open(&e.entry),
        entry: e.entry,
        places: places.clone(),
        moved: true,
    }));
    // Entries that belong together stay in the order in which they were written.
    events.sort_by_key(|m| m.opened.as_ref().map(|(_, e)| (e.clock, e.id)));

    for (l, from) in &cut {
        tx.remove_unsent(id, l, *from)?;
    }
    for (l, e) in fork {
        let seq = tx.last_entry(id, l)?.map_or(0, |e| e.seq + 1);
        let h = Header::decode(&e.header)?;
        if h.seq == seq {
            tx.add_entry(id, &StoredEntry { log: *l, seq, entry: e.clone(), sent: true })?;
        }
    }
    let person = m.load_person(tx, id)?;
    m.vaults.insert(*id, person);

    let mut done = !fork.is_empty();
    for Moving { opened, entry, places, moved } in events {
        let p = m.person(id)?;
        let last = p.have(&log).checked_sub(1);
        let keep = |mut places: Places| {
            let name = format!("{}{}", refused_meta(id), hex::encode(&header_hash(&entry.header)[..16]));
            if let Some(last) = last.filter(|_| moved) {
                places.also.insert(log, last);
            }
            tx.set_meta(&name, &encode_kept(&entry, &places))
        };
        let writable = opened.filter(|(collection, event)| allowed(m, p, &rights, collection, event));
        let Some((collection, mut event)) = writable else {
            keep(places)?;
            continue;
        };
        if p.read.items.iter().any(|i| is_same(&i.event, &event)) {
            // The copy of this device sent it already.
            continue;
        }
        // Places that were given up do not exist for anybody else.
        places.apply(&mut event.seen);
        if let Some(target) = targets(&event).first().filter(|_| event.kind == "EventRetracted") {
            // The target may have moved as well.
            event.data.insert("places".into(), places_of(p, target));
        }
        if let Some(last) = p.have(&log).checked_sub(1) {
            event.seen.insert(log, last);
        }
        let head = p.vault.head();
        event.vault_head = Some((head.seq, head.hash));
        match m.append_event(tx, id, (log, rights.clone()), collection, event) {
            Ok(()) => done = true,
            // It saw more places than before. The others must not wait for it.
            Err(Error::Crypto(hl_crypto::Error::TooLarge)) => keep(places)?,
            Err(e) => return Err(e),
        }
    }
    Ok(done)
}
/// Whether this account may write the event now.
fn allowed(m: &Model, p: &Person, rights: &Rights, collection: &str, event: &Event) -> bool {
    let own = targets(event).iter().all(|t| p.state.event(t).is_some_and(|e| e.author == m.me));
    may_write(rights, &event.kind, collection, own)
}

impl AccountSource for Model {
    fn account(&self, id: &Hash) -> Option<&Account> {
        self.accounts.get(id)
    }
}
