use crate::{
    Core, Env, Error, Result,
    model::{Model, log_meta},
    sync::{Session, lock, stamp},
};
use hl_account::{
    Account, LogOwner, UnlockerKind, Vault,
    build::{self, NewUnlocker},
};
use hl_crypto::{Hash, Secret, admin::SignedAdmin, entry::Header, keys};
use hl_store::{Backup, Database, DeviceSecret, RecoveryFile, SecretStore, StoredEntry, Tx, database_path};
use hl_sync::Transport;
use std::{collections::BTreeMap, path::Path, sync::Mutex};

/// Adds a recovery unlocker and writes its file. With a server, the server has to know of it, too.
pub fn export_recovery(core: &Mutex<Core>, transport: Option<&dyn Transport>, path: &Path) -> Result<()> {
    let file = new_recovery(core)?;
    // First the file: an unlocker without its file would be useless, and the reverse is harmless.
    file.save(path)?;
    add_recovery(core, transport, &file).map_err(|e| {
        let path = path.display();
        Error::Server(format!("{path} was written, but it does not work yet. Delete it and make a new one ({e})"))
    })
}
/// A file that opens nothing until [`add_recovery`]. Store it and read it back in between.
pub fn new_recovery(core: &Mutex<Core>) -> Result<RecoveryFile> {
    let m = &mut lock(core).m;
    Ok(RecoveryFile { account: m.me, secret: Secret::random(m.env.random.as_mut())? })
}
/// From now on this file opens the account.
pub fn add_recovery(core: &Mutex<Core>, transport: Option<&dyn Transport>, file: &RecoveryFile) -> Result<()> {
    let connected = lock(core).server().is_some();
    if let Some(transport) = transport.filter(|_| connected) {
        let stamp = stamp(core);
        return Session::new(core, transport, &stamp).change_account(|m| recovery_entry(m, file));
    }
    lock(core).add_recovery(|m| recovery_entry(m, file))
}

fn recovery_entry(m: &mut Model, file: &RecoveryFile) -> Result<Option<SignedAdmin>> {
    let unlocker = keys::unlocker(&file.secret);
    let account = m.account()?.clone();
    if account.id != file.account {
        return Err(Error::usage("this file belongs to another account"));
    }
    if account.unlocker(&unlocker.sign.public()).is_some() {
        return Ok(None);
    }
    let new = NewUnlocker::of(UnlockerKind::Recovery, &unlocker);
    let key = m.account_keys.current()?;
    Ok(Some(build::add_unlocker(&account, key, new, &m.device.sign, m.env.random.as_mut())?))
}

/// A restored record, and what the backup had that does not count.
pub struct Restored {
    pub core: Core,
    pub damaged: bool,
}

/// Stands beside the database while it is made, and names the key that was made for it.
const FIRST_START: &str = "first-start";
fn first_start(secret: &DeviceSecret) -> String {
    hex::encode(hl_crypto::h("hl/first-start", secret.database.expose()))
}
/// If a first start was interrupted after the key was saved, that key never opened anything. Only then it is deleted: any
/// other key without a database may be the only way to one that somebody moved.
fn forget_first_start(directory: &Path, secrets: &dyn SecretStore) -> Result<()> {
    let mark = directory.join(FIRST_START);
    let Ok(named) = std::fs::read_to_string(&mark) else { return Ok(()) };
    if secrets.load().is_ok_and(|s| first_start(&s) == named) {
        secrets.delete()?;
        let _ = std::fs::remove_file(directory.join("keyring-item"));
    }
    std::fs::remove_file(mark).map_err(|e| hl_store::Error::from(e).into())
}

/// Where a new record goes.
pub(crate) enum Place<'a> {
    Disk(&'a Path, &'a dyn SecretStore),
    /// For simulations.
    Memory,
}

impl Core {
    /// Makes a database with a new account, or with what `fill` stored. A device that was paired brings its
    /// unlocker secret.
    pub(crate) fn make(
        place: Place,
        unlocker: Option<Secret>,
        mut env: Env,
        fill: impl FnOnce(&Tx, &DeviceSecret, &mut Env) -> Result<()>,
    ) -> Result<Self> {
        if let Place::Disk(directory, _) = place
            && database_path(directory).exists()
        {
            return Err(Error::Refused("a health record already exists here"));
        }
        if let Place::Disk(directory, secrets) = &place {
            forget_first_start(directory, *secrets)?;
        }
        let secret = DeviceSecret {
            database: Secret::random(env.random.as_mut())?,
            unlocker: unlocker.map_or_else(|| Secret::random(env.random.as_mut()), Ok)?,
        };
        let device = keys::unlocker(&secret.unlocker);
        let mut failed = None;
        let fill = |tx: &Tx| {
            let done = (|| {
                fill(tx, &secret, &mut env)?;
                if tx.meta("account")?.is_none() {
                    let first = NewUnlocker::of(UnlockerKind::Device, &device);
                    let (genesis, _) = build::create_account(vec![first], &device.sign, env.random.as_mut())?;
                    let account = Account::replay(std::slice::from_ref(&genesis))?;
                    tx.add_account_entry(&account.id, 0, &genesis)?;
                    tx.set_meta("account", &account.id)?;
                }
                // The key is safe before the database appears, so a crash cannot leave one without the other.
                match place {
                    Place::Disk(directory, secrets) => {
                        hl_store::write_new(&directory.join(FIRST_START), first_start(&secret).as_bytes())?;
                        Ok(secrets.save(&secret)?)
                    }
                    Place::Memory => Ok(()),
                }
            })();
            done.map_err(|e: Error| {
                failed = Some(e);
                hl_store::Error::Position
            })
        };
        let made = match place {
            Place::Disk(directory, _) => Database::create(directory, &secret.database, fill),
            Place::Memory => Database::in_memory(fill),
        };
        if let Place::Disk(directory, _) = place {
            // Also after a failure that was reported: then the key was not saved, or it belongs to something else.
            let _ = std::fs::remove_file(directory.join(FIRST_START));
        }
        let mut db = match (made, failed) {
            (Ok(db), _) => db,
            (Err(_), Some(e)) => return Err(e),
            (Err(e), None) => return Err(e.into()),
        };
        let m = db.read(|tx| Model::load(tx, &secret.unlocker, env))?;
        Ok(Self { db, m })
    }

    /// For simulations: a record that lives only in memory.
    pub fn in_memory(env: Env) -> Result<Self> {
        Self::make(Place::Memory, None, env, |_, _, _| Ok(()))
    }
    /// For simulations: what a restored disk image is, the same device a second time. Works in memory only.
    pub fn duplicate(&mut self, env: Env) -> Result<Self> {
        let mut db = self.db.duplicate()?;
        let m = db.read(|tx| Model::load(tx, &self.m.secret, env))?;
        Ok(Self { db, m })
    }

    /// Without a server: writes a recovery file and adds it.
    pub fn export_recovery(&mut self, path: &Path) -> Result<()> {
        let file = RecoveryFile { account: self.m.me, secret: Secret::random(self.m.env.random.as_mut())? };
        file.save(path)?;
        self.add_recovery(|m| recovery_entry(m, &file))
    }
    fn add_recovery(&mut self, make: impl FnOnce(&mut Model) -> Result<Option<SignedAdmin>>) -> Result<()> {
        let m = &mut self.m;
        self.db.write(|tx| {
            m.reload_if_changed(tx)?;
            if m.server.is_some() {
                return Err(Error::Refused("the server has to know of a recovery file, so this needs a connection"));
            }
            make(m)?.map_or(Ok(()), |entry| m.apply_account_entry(tx, &entry))
        })
    }

    /// Whether a recovery file can open a backup that is made now.
    pub fn has_recovery(&self) -> bool {
        self.m.account().is_ok_and(|a| a.unlockers.iter().any(|u| u.kind == UnlockerKind::Recovery))
    }

    pub fn backup(&mut self) -> Result<Backup> {
        let me = self.m.me;
        self.db.read(|tx| {
            let mut out = Backup { account_log: tx.account_log(&me)?, ..Backup::default() };
            for id in tx.accounts()?.into_iter().filter(|id| *id != me) {
                out.other_account_logs.push(tx.account_log(&id)?);
            }
            for vault in tx.vaults()? {
                out.vault_logs.push(tx.vault_log(&vault)?);
                out.entries.extend(tx.entries(&vault)?.into_iter().map(|e| e.entry));
            }
            Ok(out)
        })
    }
    pub fn save_backup(&mut self, path: &Path) -> Result<()> {
        Ok(self.backup()?.save(path)?)
    }

    /// Checks the backup, opens it with an unlocker, and makes this device a new member of the account.
    pub fn restore(
        directory: &Path,
        secrets: &dyn SecretStore,
        env: Env,
        backup: &Backup,
        recovery: &RecoveryFile,
    ) -> Result<Restored> {
        let mut damaged = false;
        let core = Self::make(Place::Disk(directory, secrets), None, env, |tx, secret, env| {
            damaged = fill_from_backup(tx, secret, env, backup, recovery)?;
            Ok(())
        })?;
        damaged |= core.m.vaults.values().any(|p| p.read.is_damaged());
        Ok(Restored { core, damaged })
    }
}

/// Takes the record off this device. First the key: without it, nobody can read what a failure would leave behind. Only
/// files that belong to the record, because somebody may have chosen a folder with other things in it.
pub fn erase(directory: &Path, secrets: &dyn SecretStore) -> Result<()> {
    match secrets.load() {
        Err(hl_store::Error::KeyMissing) => {}
        _ => secrets.delete()?,
    }
    let db = database_path(directory);
    let beside = |end: &str| std::path::PathBuf::from(format!("{}{end}", db.display()));
    for file in [
        db.clone(),
        beside("-wal"),
        beside("-shm"),
        beside("-journal"),
        directory.join("keyring-item"),
        directory.join(FIRST_START),
    ] {
        match std::fs::remove_file(file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(hl_store::Error::from(e).into()),
            _ => {}
        }
    }
    Ok(())
}

/// Returns whether something in the backup is damaged. Every entry before the damage is kept: this may be the only copy.
fn fill_from_backup(
    tx: &Tx,
    secret: &DeviceSecret,
    env: &mut Env,
    backup: &Backup,
    recovery: &RecoveryFile,
) -> Result<bool> {
    let mut account = Account::replay(&backup.account_log)?;
    if account.id != recovery.account {
        return Err(Error::Refused("the recovery file belongs to another account"));
    }
    let opener = keys::unlocker(&recovery.secret);
    let device = keys::unlocker(&secret.unlocker);
    if account.unlocker(&opener.sign.public()).is_none() {
        return Err(Error::Refused("what opens it is newer than the backup, or was removed; use a newer backup"));
    }
    let account_keys = build::open_account(&account, &opener)?;
    let store_log = |id: Hash, log: &[SignedAdmin]| {
        log.iter().enumerate().try_for_each(|(i, e)| tx.add_account_entry(&id, i as u64, e))
    };
    store_log(account.id, &backup.account_log)?;
    let new = NewUnlocker::of(UnlockerKind::Device, &device);
    let entry = build::add_unlocker(&account, account_keys.current()?, new, &opener.sign, env.random.as_mut())?;
    account.apply(&entry)?;
    tx.add_account_entry(&account.id, account.head.seq, &entry)?;
    tx.set_meta("account", &account.id)?;

    let me = account.id;
    let mut accounts = BTreeMap::from([(me, account)]);
    let mut damaged = false;
    // One that is broken must not take the others with it.
    for log in &backup.other_account_logs {
        let other = match Account::replay(log) {
            Ok(other) => other,
            Err(e) if matches!(Error::from(e.clone()), Error::NewerVersion) => return Err(e.into()),
            Err(_) => {
                damaged = true;
                continue;
            }
        };
        store_log(other.id, log)?;
        accounts.insert(other.id, other);
    }
    let mut vault_of_log = BTreeMap::new();
    for log in &backup.vault_logs {
        let mut vault = match Vault::replay(log, &accounts) {
            Ok(vault) => vault,
            Err(e) if matches!(Error::from(e.clone()), Error::NewerVersion) => return Err(e.into()),
            Err(_) => {
                damaged = true;
                continue;
            }
        };
        for (i, e) in log.iter().enumerate() {
            tx.add_vault_entry(&vault.id, i as u64, e)?;
        }
        vault_of_log.extend(vault.logs.keys().map(|l| (*l, vault.id)));
        if vault.member(&me).is_some() {
            let log = env.bytes()?;
            let entry = build::add_log(&vault, log, LogOwner::Account(me), &device.sign);
            tx.set_meta(&log_meta(&vault.id), &log)?;
            vault.apply(&entry, &accounts)?;
            tx.add_vault_entry(&vault.id, vault.head().seq, &entry)?;
        }
    }
    if vault_of_log.is_empty() && !backup.entries.is_empty() {
        return Err(Error::Damaged("the backup names no person, so its entries cannot be opened".into()));
    }
    for entry in &backup.entries {
        let Ok(header) = Header::decode(&entry.header) else {
            damaged = true;
            continue;
        };
        let Some(vault) = vault_of_log.get(&header.log) else {
            damaged = true;
            continue;
        };
        let stored = StoredEntry { log: header.log, seq: header.seq, entry: entry.clone(), sent: false };
        match tx.add_entry(vault, &stored) {
            Ok(()) => {}
            // An earlier entry of this log is missing, so nothing after it can be checked.
            Err(hl_store::Error::Position) => damaged = true,
            Err(e) => return Err(e.into()),
        }
    }
    Ok(damaged)
}
