//! The `Client`: shared state, secrets and sessions. Records are in `records.rs`.
use crate::{db, http::*, keys::*, types::*};
use anamnesis_crypto::{AccountKey, PrincipalSecret};
use anamnesis_protocol::{Access, Challenge, KeyLogin, PairingRequest, PrincipalCert, PrincipalKind, Session};
use reqwest::Method;
use rusqlite::{Connection, Transaction, TransactionBehavior};
use serde::{Serialize, de::DeserializeOwned};
use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicU64, Ordering::SeqCst},
    },
};
use zeroize::Zeroizing;

const DB_FILE: &str = "anamnesis.db";
const DB_FILES: [&str; 3] = [DB_FILE, "anamnesis.db-wal", "anamnesis.db-shm"];
const SECRETS: [&str; 9] = ["principal", "account_key", "principal2", "account_key2", "session", "join", "replace", "words", "db_key"];
/// There is room for two accounts, for the time of a move. This file exists while the second one is in use.
const SECOND: &str = "second";
const IN_USE: &str = "second-in-use";
type OnChange = Arc<dyn Fn() + Send + Sync>;

/// One device or agent. Cheap to share; safe to call from any thread.
pub struct Client {
    pub(crate) base: PathBuf,
    pub(crate) second: bool,
    /// Set when the app moved to another account: nothing more may be written here.
    pub(crate) moved: AtomicBool,
    /// One step of a move at a time, and the account it goes to.
    pub(crate) moving: tokio::sync::Mutex<()>,
    pub(crate) next: Mutex<Option<Arc<Client>>>,
    dir: PathBuf,
    pub(crate) secure: Arc<dyn SecureStore>,
    db: Mutex<Option<Connection>>,
    server: RwLock<Option<Api>>,
    server_url: RwLock<Option<String>>,
    name: RwLock<Option<String>>,
    me: RwLock<Option<Me>>,
    pub(crate) ring: RwLock<Keyring>,
    /// One sync, revocation or deletion at a time.
    pub(crate) online: tokio::sync::Mutex<()>,
    /// Requests whose keys matched the code. Approval uses exactly these keys.
    phase: RwLock<Phase>,
    pub(crate) previews: Mutex<HashMap<String, PairingRequest>>,
    /// Credential ID and PRF output of a sign-in that is not unlocked yet. Memory only.
    pub(crate) prf: Mutex<Option<(String, Zeroizing<Vec<u8>>)>>,
    on_change: RwLock<Option<OnChange>>,
    /// Grows with every stored change, and what it was when the app was last told.
    revision: AtomicU64,
    told: AtomicU64,
    /// Held while an approval is stored or a request is cancelled, so only one of them happens.
    pub(crate) joining: Mutex<()>,
    pub(crate) cancelled: tokio::sync::Notify,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
pub(crate) fn read<T: Clone>(m: &RwLock<T>) -> T {
    m.read().unwrap_or_else(PoisonError::into_inner).clone()
}
pub(crate) fn write<T>(m: &RwLock<T>, v: T) {
    *m.write().unwrap_or_else(PoisonError::into_inner) = v;
}
pub(crate) fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok().and_then(|d| d.as_millis().try_into().ok()).unwrap_or(0)
}
pub(crate) fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
/// Names are chosen by whoever asks to connect. Characters that cannot be seen or that turn the text
/// around could make one look like another.
pub(crate) fn clean_name(name: &str) -> String {
    let hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' | '\u{180b}'..='\u{180f}'
                | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}'
                | '\u{feff}' | '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}')
    };
    let name: String = name.chars().map(|c| if c.is_whitespace() { ' ' } else { c }).filter(|c| !hidden(*c)).collect();
    let mut name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    while name.len() > 200 {
        name.pop();
    }
    name.trim_end().to_owned()
}
pub(crate) fn shown_name(name: &str) -> String {
    Some(clean_name(name)).filter(|n| !n.is_empty()).unwrap_or_else(|| "Unnamed".into())
}
fn random_32() -> Result<Zeroizing<[u8; 32]>> {
    let mut out = Zeroizing::new([0; 32]);
    getrandom::fill(&mut *out).map_err(|_| ClientError::Other("no source of randomness".into()))?;
    Ok(out)
}
fn secure_failed(_: String) -> ClientError {
    // The store's own message is not repeated: nothing guarantees that it is free of secrets.
    ClientError::Storage("the system's secure storage failed".into())
}
#[cfg(unix)]
fn private(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
}
#[cfg(not(unix))]
fn private(_: &Path, _: u32) {}
fn store_config(db: &Connection, url: &Option<String>, name: &Option<String>) -> Result<()> {
    for (k, v) in [("server_url", url), ("name", name)] {
        if let Some(v) = v {
            db::set_meta(db, k, Some(v))?;
        }
    }
    Ok(())
}

fn place(base: &Path, second: bool) -> PathBuf {
    if second { base.join(SECOND) } else { base.to_owned() }
}
fn secret_name(second: bool, name: &str) -> String {
    if second { format!("second.{name}") } else { name.into() }
}
fn gone(path: &Path) -> bool {
    std::fs::remove_file(path).is_ok() || !path.exists()
}
/// Chooses the account that the next start opens. One file appears or disappears, so there is no state between.
pub(crate) fn use_place(base: &Path, second: bool) -> Result<()> {
    let marker = base.join(IN_USE);
    let done = if second { std::fs::File::create(&marker).and_then(|f| f.sync_all()).is_ok() } else { gone(&marker) };
    #[cfg(unix)]
    let done = done && std::fs::File::open(base).and_then(|d| d.sync_all()).is_ok();
    if done { Ok(()) } else { Err(ClientError::Storage("the account in use could not be changed".into())) }
}

/// Which of two sets this membership uses.
fn secret_names(second: bool) -> [&'static str; 2] {
    if second { ["principal2", "account_key2"] } else { ["principal", "account_key"] }
}
pub(crate) fn info(me: &Me, c: PrincipalCert, active: &HashSet<String>) -> PrincipalInfo {
    PrincipalInfo {
        is_agent: c.kind == PrincipalKind::Agent,
        is_this_device: c.principal == me.principal,
        ended: !active.contains(&c.principal),
        grants: c
            .grants
            .iter()
            .filter_map(|g| Some(AgentGrant { collection: db::collection(&g.collection)?, can_propose: g.access != Access::Read }))
            .collect(),
        id: c.principal,
        name: shown_name(&c.name),
        issued_at: c.issued_at,
        expires_at: c.expires_at,
    }
}

impl Client {
    pub fn open(config: Config, secure: Arc<dyn SecureStore>) -> Result<Arc<Client>> {
        let second = config.data_dir.join(IN_USE).exists();
        Self::open_place(config, secure, second)
    }
    pub(crate) fn open_place(config: Config, secure: Arc<dyn SecureStore>, second: bool) -> Result<Arc<Client>> {
        let base = config.data_dir;
        let dir = place(&base, second);
        std::fs::create_dir_all(&dir).map_err(|_| ClientError::Storage("its folder cannot be made".into()))?;
        private(&base, 0o700);
        private(&dir, 0o700);
        let given = config.server_url.as_deref().map(check_url).transpose()?;
        let client = Client {
            base,
            second,
            moved: AtomicBool::default(),
            moving: tokio::sync::Mutex::default(),
            next: Mutex::default(),
            dir,
            secure,
            db: Mutex::default(),
            server: RwLock::default(),
            server_url: RwLock::default(),
            name: RwLock::default(),
            me: RwLock::default(),
            ring: RwLock::default(),
            online: tokio::sync::Mutex::default(),
            phase: RwLock::default(),
            previews: Mutex::default(),
            prf: Mutex::default(),
            on_change: RwLock::default(),
            revision: AtomicU64::default(),
            told: AtomicU64::default(),
            joining: Mutex::default(),
            cancelled: tokio::sync::Notify::default(),
        };
        let (mut url, mut name) = (given.clone(), config.name);
        if client.dir.join(DB_FILE).exists() {
            let (stored_url, stored_name) = client.with_db(|db| Ok((db::meta(db, "server_url")?, db::meta(db, "name")?)))?;
            if let Some(me) = client.load_me()? {
                if given.is_some() && stored_url.is_some() && given != stored_url {
                    return Err(ClientError::NotAllowed("this device already belongs to an account on another server; disconnect first".into()));
                }
                write(&client.ring, client.with_db(|db| Keyring::load(db, &me))?);
                write(&client.me, Some(me));
                let phase = client.with_db(|db| db::meta(db, "phase"))?;
                write(&client.phase, phase.and_then(|p| serde_json::from_str(&p).ok()).unwrap_or_default());
            }
            url = url.or(stored_url);
            name = name.or(stored_name);
            client.with_db(|db| store_config(db, &url, &name))?;
        }
        if client.member().is_none() && let Some((asked_url, asked_name)) = client.pending_config()? {
            url = url.or(Some(asked_url));
            name = name.or(Some(asked_name));
        }
        write(&client.server, url.as_deref().map(Api::new).transpose()?);
        write(&client.server_url, url);
        write(&client.name, name);
        Ok(Arc::new(client))
    }

    /// Removes local data that can no longer be opened, such as a database restored from a backup
    /// without its key. The account on the server is not touched.
    pub fn erase_files(data_dir: &Path, secure: &dyn SecureStore) -> Result<()> {
        let both = [false, true].map(|second| Self::erase_place(data_dir, secure, second));
        use_place(data_dir, false)?;
        both.into_iter().collect()
    }
    pub(crate) fn erase_place(base: &Path, secure: &dyn SecureStore, second: bool) -> Result<()> {
        let dir = place(base, second);
        let mut failed = false;
        for file in DB_FILES {
            failed |= !gone(&dir.join(file));
        }
        for name in SECRETS {
            failed |= secure.remove(&secret_name(second, name)).is_err();
        }
        if second {
            let _ = std::fs::remove_dir(&dir);
        }
        if failed { Err(ClientError::Storage("some local data could not be erased".into())) } else { Ok(()) }
    }
    /// Everything on this device, also an account that this one was moved from or to.
    pub(crate) fn erase(&self) -> Result<()> {
        *lock(&self.next) = None;
        let other = Self::erase_place(&self.base, &*self.secure, !self.second);
        self.erase_here().and(other)
    }
    pub(crate) fn erase_here(&self) -> Result<()> {
        let mut db = lock(&self.db);
        *db = None;
        write(&self.me, None);
        write(&self.phase, Phase::Open);
        write(&self.ring, Keyring::default());
        lock(&self.previews).clear();
        *lock(&self.prf) = None;
        let result = Self::erase_place(&self.base, &*self.secure, self.second);
        // The folder must be there when this client is used again.
        let _ = std::fs::create_dir_all(&self.dir);
        drop(db);
        self.changed();
        result
    }

    /// Called after a change to records, proposals, conflicts, members or the sync state. A sync that
    /// brings nothing new does not call it, even though `last_synced` moves.
    pub fn set_on_change(&self, f: impl Fn() + Send + Sync + 'static) {
        write(&self.on_change, Some(Arc::new(f)));
    }
    /// Call without holding any lock.
    pub(crate) fn changed(&self) {
        self.told.store(self.revision.load(SeqCst), SeqCst);
        if let Some(f) = read(&self.on_change) {
            f();
        }
    }

    /// Only when something was stored since the app was last told.
    pub(crate) fn changed_if_stored(&self) {
        if self.told.load(SeqCst) != self.revision.load(SeqCst) {
            self.changed();
        }
    }

    // ---- secrets and database ----

    pub(crate) fn secret(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        Ok(self.secure.get(&secret_name(self.second, name)).map_err(secure_failed)?.map(Zeroizing::new))
    }
    pub(crate) fn set_secret(&self, name: &str, value: &[u8]) -> Result<()> {
        self.secure.set(&secret_name(self.second, name), value).map_err(secure_failed)
    }
    pub(crate) fn remove_secret(&self, name: &str) -> Result<()> {
        self.secure.remove(&secret_name(self.second, name)).map_err(secure_failed)
    }
    fn open_db(&self) -> Result<Connection> {
        let path = self.dir.join(DB_FILE);
        let key = match self.secret("db_key")? {
            Some(k) => Zeroizing::new(<[u8; 32]>::try_from(k.as_slice()).map_err(|_| ClientError::Unreadable("its key is damaged".into()))?),
            // A new key would make the existing data unreadable for good.
            None if path.exists() => return Err(ClientError::Unreadable("its key is missing".into())),
            None => {
                let key = random_32()?;
                self.set_secret("db_key", &*key)?;
                key
            }
        };
        let db = db::open(&path, &key)?;
        private(&path, 0o600);
        store_config(&db, &read(&self.server_url), &read(&self.name))?;
        Ok(db)
    }
    pub(crate) fn with_db<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        self.with_db_quietly(|db| {
            let before = db.total_changes();
            let out = f(db)?;
            // After an error the changes were rolled back.
            if db.total_changes() != before {
                self.revision.fetch_add(1, SeqCst);
            }
            Ok(out)
        })
    }
    /// For what the app need not be told about.
    pub(crate) fn with_db_quietly<T>(&self, f: impl FnOnce(&mut Connection) -> Result<T>) -> Result<T> {
        let mut guard = lock(&self.db);
        if guard.is_none() {
            *guard = Some(self.open_db()?);
        }
        f(guard.as_mut().ok_or(ClientError::SignedOut)?)
    }
    /// Everything `f` does is stored, or nothing.
    pub(crate) fn transact<T>(&self, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        self.with_db(|db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let out = f(&tx)?;
            tx.commit()?;
            Ok(out)
        })
    }

    fn load_me(&self) -> Result<Option<Me>> {
        let (fields, unconfirmed, [principal_name, key_name]) = self.with_db(|db| {
            let fields = [db::meta(db, "account")?, db::meta(db, "principal")?, db::meta(db, "kind")?, db::meta(db, "account_sign_public")?];
            Ok((fields, db::meta(db, "unconfirmed")?, secret_names(db::meta(db, "second")?.is_some())))
        })?;
        let [Some(account), Some(principal), Some(kind), Some(account_sign_public)] = fields else { return Ok(None) };
        let missing = || ClientError::Unreadable("this device's key is missing".into());
        let secret = self.secret(principal_name)?.ok_or_else(missing)?;
        let secret = PrincipalSecret::from_bytes(<[u8; 64]>::try_from(secret.as_slice()).map_err(|_| missing())?);
        let kind = if kind == "agent" { PrincipalKind::Agent } else { PrincipalKind::Device };
        let account_key = match kind {
            PrincipalKind::Agent => None,
            _ => {
                let key = self.secret(key_name)?.ok_or_else(missing)?;
                let key = AccountKey::from_bytes(<[u8; 32]>::try_from(key.as_slice()).map_err(|_| missing())?);
                if key.sign_public() != account_sign_public {
                    return Err(ClientError::Integrity("the stored account key does not fit this account".into()));
                }
                Some(key)
            }
        };
        Ok(Some(Me { account, principal, kind, account_sign_public, secret, account_key, confirmed: unconfirmed.is_none() }))
    }
    /// Makes this client a member of an account. Secrets are stored first: a crash leaves an unused
    /// secret, never a membership without one.
    pub(crate) fn become_member(&self, me: Me, state: impl FnOnce(&Transaction) -> Result<Keyring>) -> Result<()> {
        let old = self.member();
        // Changes the server lost are as good as never sent. An agent sees too little to tell.
        let lost = self.phase() == Phase::LogChanged && !me.is_agent();
        // The old secrets stay until the new membership is stored, so a crash leaves one of the two whole.
        let second = old.is_some() && self.with_db(|db| Ok(db::meta(db, "second")?.is_none()))?;
        let [principal_name, key_name] = secret_names(second);
        self.set_secret(principal_name, &*Zeroizing::new(me.secret.to_bytes()))?;
        if let Some(k) = &me.account_key {
            self.set_secret(key_name, &*Zeroizing::new(k.to_bytes()))?;
        }
        let ring = self.transact(|tx| {
            match old.filter(|old| old.account == me.account) {
                Some(old) => {
                    // What this device has not sent moves over. `bring_over` writes it again.
                    tx.execute(
                        "INSERT INTO carried (record, version_id, branch, previous, json)
                         SELECT record, version_id, branch, json ->> '$.envelope.previous', json FROM versions
                         WHERE (seq IS NULL OR (?1 AND problem IS NULL)) AND branch IN (0, 1) AND json IS NOT NULL ORDER BY n",
                        [lost],
                    )?;
                    let sql = if lost { "UPDATE blobs SET todo = 1 WHERE todo = 0" } else { "DELETE FROM blobs WHERE todo = 0" };
                    tx.execute(sql, [])?;
                    // The log must still hold what this device saw, unless the user was told that it does not.
                    let (seq, hash) = db::head(tx)?;
                    let seen = format!("{seq} {hash}");
                    db::set_meta(tx, "seen", (!lost && !me.is_agent() && seq > 0).then_some(seen.as_str()))?;
                    tx.execute("DELETE FROM meta WHERE k = 'former'", [])?;
                    db::set_meta(tx, "former", Some(&old.principal))?;
                }
                // Nothing from another account may remain.
                None => tx.execute_batch("DELETE FROM carried; DELETE FROM blobs; DELETE FROM meta WHERE k IN ('former', 'seen');")?,
            }
            tx.execute_batch(
                "DELETE FROM certs; DELETE FROM revocations; DELETE FROM wraps; DELETE FROM versions; DELETE FROM records;
                 DELETE FROM chain; DELETE FROM manifests; DELETE FROM tombstones; DELETE FROM purged;
                 DELETE FROM meta WHERE k NOT IN ('server_url', 'name', 'former', 'seen', 'move', 'old_account');",
            )?;
            let kind = if me.is_agent() { "agent" } else { "device" };
            for (k, v) in [("account", me.account.as_str()), ("principal", &me.principal), ("account_sign_public", &me.account_sign_public), ("kind", kind)] {
                db::set_meta(tx, k, Some(v))?;
            }
            db::set_meta(tx, "unconfirmed", (!me.confirmed).then_some("1"))?;
            db::set_meta(tx, "second", second.then_some("1"))?;
            state(tx)
        })?;
        self.remove_secret("session")?;
        for name in secret_names(!second) {
            self.remove_secret(name)?;
        }
        write(&self.ring, ring);
        write(&self.me, Some(me));
        write(&self.phase, Phase::Open);
        Ok(())
    }
    pub(crate) fn mark_confirmed(&self) -> Result<()> {
        self.with_db(|db| db::set_meta(db, "unconfirmed", None))?;
        if let Some(me) = self.me.write().unwrap_or_else(PoisonError::into_inner).as_mut() {
            me.confirmed = true;
        }
        Ok(())
    }
    /// Even when the user has not confirmed the account yet.
    pub(crate) fn member(&self) -> Option<Me> {
        read(&self.me)
    }
    pub(crate) fn me(&self) -> Result<Me> {
        let me = self.member().ok_or(ClientError::SignedOut)?;
        if me.confirmed { Ok(me) } else { Err(ClientError::NotAllowed("first confirm that the six words match the approving device".into())) }
    }

    pub fn state(&self) -> State {
        match self.member() {
            // It connects again, and the user has not compared the words yet.
            Some(me) if me.is_agent() && self.phase() != Phase::Open && self.has_approval() => return State::Unconfirmed,
            Some(me) if me.confirmed => return State::Ready,
            Some(_) => return State::Unconfirmed,
            None => {}
        }
        match self.session() {
            Ok(Some(s)) if s.principal.is_none() && s.expires_at > now() => State::SignedInLocked,
            _ => State::NoAccount,
        }
    }
    /// Whether the account is frozen, being deleted, or closed to this device, as last heard.
    pub fn phase(&self) -> Phase {
        read(&self.phase)
    }
    pub(crate) fn set_phase(&self, phase: Phase) -> Result<()> {
        if self.phase() == phase {
            return Ok(());
        }
        if self.member().is_some() {
            let json = serde_json::to_string(&phase).map_err(|_| ClientError::Other("the state cannot be stored".into()))?;
            self.with_db(|db| db::set_meta(db, "phase", (phase != Phase::Open).then_some(json.as_str())))?;
        }
        write(&self.phase, phase);
        self.changed();
        Ok(())
    }
    /// Remembers what an answer says about the account.
    pub(crate) fn heard<T>(&self, answer: std::result::Result<T, Refusal>) -> Result<T> {
        match answer {
            Ok(value) => {
                // Only a good sync ends this one.
                if self.phase() != Phase::LogChanged {
                    self.set_phase(Phase::Open)?;
                }
                Ok(value)
            }
            Err(Refusal { error, phase }) => {
                if let Some(phase) = phase {
                    self.set_phase(phase)?;
                }
                Err(error)
            }
        }
    }
    pub fn server_url(&self) -> Option<String> {
        read(&self.server_url)
    }
    pub(crate) fn own_name(&self) -> Result<String> {
        let name = clean_name(&read(&self.name).unwrap_or_default());
        if name.is_empty() { Err(ClientError::Input("give this device or agent a name".into())) } else { Ok(name) }
    }
    pub fn status(&self) -> Result<Status> {
        let ready = self.state() == State::Ready;
        let me = if ready { self.principals()?.into_iter().find(|p| p.is_this_device) } else { None };
        Ok(Status { state: self.state(), server_url: self.server_url(), name: read(&self.name), me, sync: self.sync_status() })
    }
    /// Devices with access and all agents, also those whose access has ended, as last synced.
    pub fn principals(&self) -> Result<Vec<PrincipalInfo>> {
        let me = self.me()?;
        let (certs, active) = self.members()?;
        let listed = |c: &PrincipalCert| c.kind == PrincipalKind::Agent || (c.kind == PrincipalKind::Device && active.contains(&c.principal));
        Ok(certs.into_iter().filter(listed).map(|c| info(&me, c, &active)).collect())
    }
    /// Every device and agent there ever was, oldest first, and the IDs of those with access.
    pub(crate) fn members(&self) -> Result<(Vec<PrincipalCert>, HashSet<String>)> {
        let (mut certs, active) = self.with_db(|db| Ok((db::certs(db)?, db::active(db, now())?)))?;
        let active: HashSet<String> = active.into_iter().map(|c| c.principal).collect();
        certs.retain(|c| c.kind != PrincipalKind::Recovery);
        certs.sort_by_key(|c| c.issued_at);
        Ok((certs, active))
    }

    // ---- sessions and requests ----

    pub(crate) fn api(&self) -> Result<Api> {
        read(&self.server).ok_or_else(|| ClientError::Input("no server address was given".into()))
    }
    pub(crate) fn session(&self) -> Result<Option<Session>> {
        Ok(self.secret("session")?.and_then(|s| serde_json::from_slice(&s).ok()))
    }
    pub(crate) fn save_session(&self, s: &Session) -> Result<()> {
        let json = Zeroizing::new(serde_json::to_vec(s).map_err(|_| ClientError::Other("the session cannot be stored".into()))?);
        self.set_secret("session", &json)
    }
    pub(crate) async fn key_login(&self, principal: &str, secret: &PrincipalSecret) -> std::result::Result<Session, Refusal> {
        let api = self.api()?;
        let challenge: Challenge = api.json(Call::new(Method::POST, "/auth/challenge"), None::<&()>).await?;
        let signature = secret.sign_challenge(&challenge.challenge).map_err(|_| ClientError::Integrity("the sign-in challenge is malformed".into()))?;
        let login = KeyLogin { challenge_id: challenge.challenge_id, principal: principal.into(), signature };
        api.try_json(Call::new(Method::POST, "/auth/key"), Some(&login)).await
    }
    async fn token(&self, renew: bool) -> std::result::Result<String, Refusal> {
        let me = self.member();
        let stored = self.session()?.filter(|s| s.expires_at > now() + 60_000 && s.principal.as_ref() == me.as_ref().map(|m| &m.principal));
        match (stored, me) {
            (Some(s), _) if !renew => Ok(s.token),
            (_, Some(me)) => {
                let s = self.key_login(&me.principal, &me.secret).await?;
                self.save_session(&s)?;
                Ok(s.token)
            }
            _ => Err(ClientError::SignedOut.into()),
        }
    }
    /// For the Tinfoil relay (devices only): a valid bearer token. It ends within a day.
    pub async fn session_token(&self) -> Result<String> {
        self.me()?.device_key()?;
        let token = self.token(false).await;
        // A stored token proves nothing, so this is no reason to call the account open.
        match token {
            Ok(token) => Ok(token),
            refused => self.heard(refused),
        }
    }
    /// A stable secret for one use, derived from the account key. Devices only.
    pub fn derived_secret(&self, purpose: &str) -> Result<Zeroizing<[u8; 32]>> {
        derive(self.me()?.device_key()?, &format!("app/{purpose}"))
    }
    pub(crate) async fn authed_bytes(&self, method: Method, route: impl Into<Route<'_>>, query: &[(&str, &str)], body: Payload<'_>) -> Result<Vec<u8>> {
        let route = route.into();
        let api = self.api()?;
        let mut renew = false;
        loop {
            let token = match self.token(renew).await {
                Ok(token) => token,
                Err(refused) => return self.heard(Err(refused)),
            };
            let call = Call { method: method.clone(), route, query, token: Some(&token), poll_secret: None };
            match api.try_bytes(call, body.clone()).await {
                Err(Refusal { error: ClientError::SignedOut, .. }) if !renew => renew = true,
                r => return self.heard(r),
            }
        }
    }
    pub(crate) async fn authed<T: DeserializeOwned>(&self, method: Method, route: impl Into<Route<'_>>, query: &[(&str, &str)], body: Option<&impl Serialize>) -> Result<T> {
        let value = body.map(serde_json::to_value).transpose().map_err(|_| ClientError::Other("the request cannot be encoded".into()))?;
        parse(&self.authed_bytes(method, route, query, value.as_ref().map_or(Payload::None, Payload::Json)).await?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_hide_nothing() {
        assert_eq!(clean_name("  Zoë’s\u{a0}phone \n 2 "), "Zoë’s phone 2");
        assert_eq!(clean_name("Clau\u{200b}de\u{202e}gpj\u{2066}\u{feff}\u{e0041}"), "Claudegpj");
        assert_eq!(shown_name("\u{200b}\u{3164}"), "Unnamed");
        assert!(clean_name(&"é".repeat(500)).len() <= 200);
    }
}
