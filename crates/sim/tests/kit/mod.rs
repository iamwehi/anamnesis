//! A server in this process, and a client that follows no rules.
#![allow(dead_code)]
use hl_account::{build::*, *};
use hl_crypto::{
    Hash, Random, Secret,
    entry::{self, Entry, Position, header_hash},
    keys,
};
use hl_log::KeyRing;
use hl_schema::{Clock, Event, Id, Moment, cbor, json::data_from_json, type_def};
use hl_server::{Config, Server, push::LocalSink, storage::Storage};
use hl_sim::Rng;
use hl_sync::{Api, Request, Response, Result, Transport};
use serde_json::Value as Json;
use std::{
    collections::BTreeMap,
    net::IpAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering::Relaxed},
    },
};

pub const START: u64 = 1_799_564_400;

pub struct Local<S> {
    pub server: Server<S>,
    pub runtime: tokio::runtime::Runtime,
    pub clock: Arc<AtomicU64>,
    pub push: Arc<LocalSink>,
    pub blobs: Arc<object_store::memory::InMemory>,
    pub ip: Mutex<Option<IpAddr>>,
    pub last: Mutex<Option<Request>>,
}
impl<S: Storage> Local<S> {
    pub fn new(runtime: tokio::runtime::Runtime, storage: S, per_minute: u32) -> Self {
        Self::with_room(runtime, storage, per_minute, (hl_server::MAX_RECORD_BYTES, hl_server::MAX_MEMBER_BYTES))
    }
    /// `room`: how much a record holds, and how much of it one member can use who is not an owner.
    pub fn with_room(runtime: tokio::runtime::Runtime, storage: S, per_minute: u32, room: (u64, u64)) -> Self {
        let clock = Arc::new(AtomicU64::new(START));
        let now = clock.clone();
        let config = Config {
            clock: Box::new(move || now.load(Relaxed)),
            requests_per_minute: per_minute,
            anonymous_per_minute: per_minute,
            record_bytes: room.0,
            member_bytes: room.1,
            ..Config::default()
        };
        let (push, blobs) = (Arc::new(LocalSink::default()), Arc::new(object_store::memory::InMemory::new()));
        let server = Server::new(storage, blobs.clone(), push.clone(), config);
        Self { server, runtime, clock, push, blobs, ip: Mutex::default(), last: Mutex::default() }
    }
    pub fn pass(&self, seconds: u64) {
        self.clock.fetch_add(seconds, Relaxed);
    }
}
impl<S: Storage> Transport for Local<S> {
    fn send(&self, r: &Request) -> Result<Response> {
        *self.last.lock().unwrap() = Some(r.clone());
        let ip = *self.ip.lock().unwrap();
        Ok(self.runtime.block_on(hl_sim::carry(&self.server, r, ip)))
    }
}

/// An account with one device, made by hand.
pub struct Raw<'a> {
    pub t: &'a dyn Transport,
    secret: Secret,
    pub log: Vec<hl_crypto::admin::SignedAdmin>,
    pub account: Account,
    pub rng: Rng,
    /// Writes in this name instead of its own.
    pub author: Option<Hash>,
    /// The next random ID.
    pub next_id: Option<Id>,
    /// Claims to have seen this as well.
    pub seen: BTreeMap<Id, u64>,
    stamp: Box<hl_sync::Stamp<'static>>,
}
static NONCE: AtomicU64 = AtomicU64::new(1);

impl<'a> Raw<'a> {
    pub fn new(t: &'a dyn Transport, clock: &Arc<AtomicU64>) -> Self {
        let mut rng = Rng::new(NONCE.fetch_add(1, Relaxed) << 32);
        let secret = Secret::random(&mut rng).unwrap();
        let k = keys::unlocker(&secret);
        let log = vec![create_account(vec![NewUnlocker::of(UnlockerKind::Device, &k)], &k.sign, &mut rng).unwrap().0];
        let clock = clock.clone();
        let stamp = move || {
            let mut nonce = [7; 16];
            nonce[..8].copy_from_slice(&NONCE.fetch_add(1, Relaxed).to_be_bytes());
            Ok((clock.load(Relaxed), nonce))
        };
        let account = Account::replay(&log).unwrap();
        Self {
            t,
            secret,
            log,
            account,
            rng,
            author: None,
            next_id: None,
            seen: BTreeMap::new(),
            stamp: Box::new(stamp),
        }
    }
    /// The same, known to the server.
    pub fn joined(t: &'a dyn Transport, clock: &Arc<AtomicU64>) -> Self {
        let raw = Self::new(t, clock);
        raw.api().create_account(&raw.log).unwrap();
        raw
    }
    /// A device that `core` lets into its account.
    pub fn paired(t: &'a dyn Transport, clock: &Arc<AtomicU64>, core: &Mutex<hl_core::Core>) -> Self {
        let mut raw = Self::new(t, clock);
        let (k, id, secret) = (raw.keys(), raw.id(), Secret::random(&mut raw.rng).unwrap());
        hl_sync::pairing::start(t, &id, &k.kem.public()).unwrap();
        let code = cbor::array([
            cbor::uint(1),
            cbor::bytes(id),
            cbor::bytes(secret.expose()),
            cbor::bytes(k.sign.public()),
            cbor::bytes(hl_crypto::sha256(&k.kem.public())),
        ]);
        hl_core::approve_pairing(core, t, &cbor::encode(&code)).unwrap();
        raw.log = core.lock().unwrap().backup().unwrap().account_log;
        raw.account = Account::replay(&raw.log).unwrap();
        raw
    }
    /// How many of the entries it can read with the help of a server that gives it everything, old and new.
    pub fn readable(&self, b: &hl_core::Backup) -> usize {
        let mine = self.keys().sign.public();
        let logs = || b.other_account_logs.iter().chain([&b.account_log]);
        let accounts: BTreeMap<Hash, Account> =
            logs().map(|l| Account::replay(l).unwrap()).map(|a| (a.id, a)).collect();
        let mut keys_found: Vec<KeyRing> = Vec::new();
        for log in logs() {
            for n in 1..=log.len() {
                let account = Account::replay(&log[..n]).unwrap();
                if account.unlocker(&mine).is_none() {
                    continue;
                }
                let account_keys = open_account(&account, &self.keys()).unwrap();
                for log in &b.vault_logs {
                    for n in 1..=log.len() {
                        let vault = Vault::replay(&log[..n], &accounts).unwrap();
                        let epochs = open_vault(&vault, &account.id, &account_keys);
                        keys_found.extend(epochs.map(|e| KeyRing::of_member(&vault.id, &e)));
                    }
                }
            }
        }
        let opens = |e: &&Entry| {
            let header = entry::Header::decode(&e.header).unwrap();
            let body = e.body.as_deref().unwrap();
            keys_found.iter().filter_map(|r| r.key(&header.key_id)).any(|k| entry::open_body(&header, body, k).is_ok())
        };
        b.entries.iter().filter(opens).count()
    }
    pub fn keys(&self) -> keys::Unlocker {
        keys::unlocker(&self.secret)
    }
    pub fn api(&self) -> Api<'_> {
        Api::new(self.t, self.account.id, self.keys().sign, &*self.stamp)
    }
    pub fn id(&mut self) -> Id {
        if let Some(id) = self.next_id.take() {
            return id;
        }
        let mut id = [0; 16];
        self.rng.fill(&mut id).unwrap();
        id
    }
    pub fn owner(&self) -> LogOwner {
        LogOwner::Account(self.account.id)
    }
    /// Creates a vault with a log.
    pub fn vault(&mut self) -> (Id, Id) {
        let (v, l) = (self.id(), self.id());
        let k = self.keys();
        let (g, _) = create_vault(v, l, &self.account, &k.sign, &mut self.rng).unwrap();
        self.api().create_vault(&[g]).unwrap();
        (v, l)
    }
    /// The vault as the server has it.
    pub fn see(&self, id: &Id) -> Vault {
        let log = self.api().vault_log(id, 0).unwrap();
        let mut accounts: BTreeMap<Hash, Account> = BTreeMap::new();
        loop {
            match Vault::replay(&log, &accounts) {
                Err(Error::NeedAccount(a)) => {
                    let log = self.api().account_log(&a, 0).unwrap();
                    accounts.insert(a, Account::replay(&log).unwrap());
                }
                v => return v.unwrap(),
            }
        }
    }
    pub fn epochs(&self, v: &Vault) -> Epochs {
        open_vault(v, &self.account.id, &open_account(&self.account, &self.keys()).unwrap()).unwrap()
    }
    pub fn invite(&mut self, vault: &Id, other: &Account, role: Role) {
        let (v, k) = (self.see(vault), self.keys());
        let key = self.epochs(&v).current().unwrap().clone();
        let e = add_member(&v, &key, other, role, &k.sign, &mut self.rng).unwrap();
        self.append(vault, &v, e).unwrap();
    }
    pub fn append(&self, vault: &Id, seen: &Vault, e: hl_crypto::admin::SignedAdmin) -> Result<()> {
        let cursor = self.api().entries(vault, 0).map(|p| p.cursor).unwrap_or(0);
        self.api().append_vault(vault, seen.head().seq + 1, cursor, &[e])
    }
    pub fn open_log(&mut self, vault: &Id) -> Id {
        let (v, log) = (self.see(vault), self.id());
        self.append(vault, &v, add_log(&v, log, self.owner(), &self.keys().sign)).unwrap();
        log
    }
    /// Seals an event after `before`, whatever it is. Corrections and retractions go where medicines are.
    pub fn seal(&mut self, vault: &Id, log: Id, before: &[Entry], kind: &str, data: Json) -> (Id, Entry) {
        let v = self.see(vault);
        let ring = KeyRing::of_member(vault, &self.epochs(&v));
        let def = type_def(kind);
        let at = Moment::new("2027-01-10T07:00:00Z".parse().unwrap(), "UTC").unwrap();
        let id = self.id();
        let event = Event {
            id,
            schema: 1,
            person: *vault,
            recorded: at.instant.clone(),
            at,
            author: self.author.unwrap_or(self.account.id),
            source: "cli".into(),
            clock: Clock { ms: START * 1000 + before.len() as u64, counter: 0 },
            seen: before.len().checked_sub(1).map(|s| (log, s as u64)).into_iter().chain(self.seen.clone()).collect(),
            refs: None,
            vault_head: None,
            kind: kind.into(),
            data: def.map(|d| data_from_json(d, &data, None).unwrap()).unwrap_or_default(),
            extra: Default::default(),
        };
        let collection = def.and_then(|d| d.collection).unwrap_or("medicines");
        let prev = before.last().map_or([0; 32], |e| header_hash(&e.header));
        let at = Position { log, seq: before.len() as u64, prev };
        let k = self.keys();
        (id, entry::seal(at, ring.current(collection).unwrap(), &k.sign, &event.encode(), &mut self.rng).unwrap())
    }
    pub fn send(&self, vault: &Id, entries: &[Entry]) -> Result<()> {
        self.api().add_entries(vault, self.see(vault).head().seq, entries)
    }
}

pub fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap()
}

/// The status and word of a refusal.
pub fn why<T>(r: Result<T>) -> (u16, String) {
    match r {
        Err(hl_sync::Error::Refused { status, code }) => (status, code),
        Err(e) => panic!("{e}"),
        Ok(_) => (200, String::new()),
    }
}

pub mod database;
