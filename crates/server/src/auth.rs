//! Request signatures, repeated requests and rate limits. All of it lives in memory.
use crate::{
    Failure, Request, Server, Signature,
    storage::{Result, Storage, Tx},
};
use hl_account::{Account, LogOwner, UnlockerKind};
use hl_crypto::{Hash, request, sign::SignPk};
use hl_schema::cbor;
use std::{
    collections::HashMap,
    net::IpAddr,
    sync::{Arc, Mutex, PoisonError},
};

/// Accepted difference between the clocks, in seconds.
const WINDOW: u64 = 5 * 60;
/// Two for each device.
const MAX_STREAMS: usize = 2 * crate::MAX_DEVICES;

#[derive(Default)]
struct Seen {
    /// The last time at which each nonce would still be accepted.
    nonces: HashMap<(SignPk, [u8; 16]), u64>,
    minute: u64,
    accounts: HashMap<Hash, u32>,
    addresses: HashMap<IpAddr, u32>,
    /// Signed requests that were refused.
    refused: HashMap<IpAddr, u32>,
    /// Keys that signed something valid, and when.
    known: HashMap<SignPk, u64>,
    /// Accepted from a clock that is ahead, and not stored yet: key, nonce and until when it counts.
    ahead: Vec<(SignPk, [u8; 16], u64)>,
    streams: HashMap<Hash, usize>,
    questions: HashMap<Hash, usize>,
}
pub struct Guard {
    /// Nonces from before a restart are not known, so older requests are refused. The client signs again.
    started: u64,
    seen: Mutex<Seen>,
}

impl Guard {
    pub fn new(now: u64) -> Self {
        Self { started: now, seen: Mutex::default() }
    }
    fn with<T>(&self, now: u64, f: impl FnOnce(&mut Seen) -> T) -> T {
        let mut seen = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.minute != now / 60 {
            seen.minute = now / 60;
            seen.accounts.clear();
            seen.addresses.clear();
            seen.refused.clear();
            seen.known.retain(|_, last| *last + 3600 >= now);
            seen.nonces.retain(|_, until| *until >= now);
        }
        f(&mut seen)
    }
    /// The nonce counts only after the signature was checked: nobody can use up another's.
    fn first_time(&self, s: &Signature, now: u64) -> bool {
        self.with(now, |seen| {
            seen.known.insert(s.key, now);
            let first = seen.nonces.insert((s.key, s.nonce), s.time + WINDOW).is_none();
            if first && s.time > now {
                seen.ahead.push((s.key, s.nonce, s.time + WINDOW));
            }
            first
        })
    }
}

/// Counts one open stream of an account until it is dropped.
pub(crate) struct Stream<'a>(&'a Guard, Hash);
impl Drop for Stream<'_> {
    fn drop(&mut self) {
        let mut seen = self.0.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = seen.streams.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                seen.streams.remove(&self.1);
            }
        }
    }
}

/// Counts one open question to the AI service until it is dropped. It outlives the request.
pub(crate) struct Open<S>(Arc<Server<S>>, Hash);
impl<S> Open<S> {
    pub fn new(server: Arc<Server<S>>, account: Hash, most: usize) -> Result<Self> {
        {
            let mut seen = server.guard.seen.lock().unwrap_or_else(PoisonError::into_inner);
            let n = seen.questions.entry(account).or_default();
            if *n >= most {
                return Err(Failure::new(429, "too_many_requests"));
            }
            *n += 1;
        }
        Ok(Self(server, account))
    }
}
impl<S> Drop for Open<S> {
    fn drop(&mut self) {
        let mut seen = self.0.guard.seen.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = seen.questions.get_mut(&self.1) {
            *n -= 1;
            if *n == 0 {
                seen.questions.remove(&self.1);
            }
        }
    }
}

/// One household usually has a whole IPv6 network of 64 bits. An IPv4 address can come in the clothes of IPv6.
pub(crate) fn household(ip: IpAddr) -> IpAddr {
    match ip.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6((u128::from(v6) >> 64 << 64).into()),
        v4 => v4,
    }
}

fn count<K: std::hash::Hash + Eq>(map: &mut HashMap<K, u32>, key: K, limit: u32) -> Result<()> {
    let n = map.entry(key).or_default();
    *n += 1;
    if *n > limit { Err(Failure::new(429, "too_many_requests")) } else { Ok(()) }
}

/// Who sent a request.
#[derive(Clone)]
pub enum Who {
    Account(Arc<Account>),
    App(Hash),
}
impl Who {
    pub fn id(&self) -> Hash {
        match self {
            Who::Account(a) => a.id,
            Who::App(id) => *id,
        }
    }
    pub fn owner(&self) -> LogOwner {
        match self {
            Who::Account(a) => LogOwner::Account(a.id),
            Who::App(id) => LogOwner::App(*id),
        }
    }
}

impl<S: Storage> Server<S> {
    /// Checks the signature by the key that the request names, but not whose key it is. Needs no database.
    pub(crate) fn check_signature(&self, r: &Request) -> Result<Signature> {
        let s = self.check_time(r)?;
        let message =
            request::Request { method: &r.method, path: &r.path, body: &r.body, time: s.time, nonce: s.nonce };
        message.verify(&s.key, &s.signature).map_err(|_| Failure::new(401, "signature"))?;
        Ok(s)
    }
    fn check_time(&self, r: &Request) -> Result<Signature> {
        let s = r.signature.ok_or(Failure::new(401, "not_signed"))?;
        let now = self.now();
        // Someone who keeps sending what is refused has to wait. Devices at the same address that are known do not.
        let limit = self.config.anonymous_per_minute;
        let blocked = r.ip.is_some_and(|ip| {
            self.guard.with(now, |seen| {
                seen.refused.get(&household(ip)).is_some_and(|n| *n >= limit) && !seen.known.contains_key(&s.key)
            })
        });
        if blocked {
            return Err(Failure::new(429, "too_many_requests"));
        }
        if s.time.abs_diff(now) > WINDOW || s.time < self.guard.started {
            return Err(Failure::new(401, "clock").with("time", cbor::uint(now)));
        }
        Ok(s)
    }
    /// Before a large body is read: whether it can come from a device at all.
    /// `hash` is what the body will have to match.
    pub(crate) async fn check_sender(&self, r: &Request, hash: Option<Hash>) -> Result<Hash> {
        let s = self.check_time(r)?;
        let hash = hash.ok_or(Failure::new(401, "no_body_hash"))?;
        let message = request::Request { method: &r.method, path: &r.path, body: &[], time: s.time, nonce: s.nonce };
        message.verify_before_body(&hash, &s.key, &s.signature).map_err(|_| Failure::new(401, "signature"))?;
        let mut tx = self.storage.begin_read().await?;
        let account = self.account(&mut tx, &s.account).await;
        tx.rollback().await;
        match account? {
            // A passkey sends no files.
            Some(a) if a.unlocker(&s.key).is_some_and(|u| u.kind == UnlockerKind::Device) => Ok(s.account),
            _ => Err(Failure::new(401, "not_a_device")),
        }
    }
    pub(crate) fn note_refused(&self, r: &Request) {
        if let Some(ip) = r.ip.filter(|_| r.signature.is_some()) {
            self.guard.with(self.now(), |seen| *seen.refused.entry(household(ip)).or_default() += 1);
        }
    }

    /// Nonces are kept in memory. One from a clock that is ahead would still be good after a restart, so it is also
    /// stored, whatever became of the request.
    pub(crate) async fn store_nonces(&self) -> Result<()> {
        let list = self.guard.with(self.now(), |seen| std::mem::take(&mut seen.ahead));
        if list.is_empty() {
            return Ok(());
        }
        let mut tx = self.storage.begin().await?;
        for (key, nonce, until) in list {
            tx.add_nonce(&key, &nonce, until).await?;
        }
        tx.commit().await
    }

    /// Call it once it is known whose key it is.
    pub(crate) async fn check_nonce(&self, tx: &mut S::Tx, s: &Signature) -> Result<()> {
        let after_restart = s.time <= self.guard.started + WINDOW;
        if !self.guard.first_time(s, self.now()) || after_restart && tx.has_nonce(&s.key, &s.nonce).await? {
            return Err(Failure::new(401, "repeated"));
        }
        Ok(())
    }

    /// The signature was checked before.
    pub(crate) async fn who(&self, tx: &mut S::Tx, r: &Request) -> Result<Who> {
        let s = r.signature.ok_or(Failure::new(401, "not_signed"))?;
        let who = match self.account(tx, &s.account).await? {
            Some(a) if a.unlocker(&s.key).is_some() && !tx.is_deleted(&s.account).await? => Who::Account(a),
            Some(_) => return Err(Failure::new(401, "not_a_device")),
            None if tx.app_key(&s.account).await? == Some(s.key) => Who::App(s.account),
            None => return Err(Failure::new(401, "not_a_device")),
        };
        // Here, so that no route can forget it.
        if let Who::Account(account) = &who {
            self.check_ticket(account, r)?;
        }
        self.check_nonce(tx, &s).await?;
        let limit = self.config.requests_per_minute;
        self.guard.with(self.now(), |seen| count(&mut seen.accounts, s.account, limit))?;
        Ok(who)
    }

    pub(crate) fn open_stream(&self, account: Hash) -> Result<Stream<'_>> {
        self.guard.with(self.now(), |seen| {
            let n = seen.streams.entry(account).or_default();
            if *n >= MAX_STREAMS {
                return Err(Failure::new(429, "too_many_streams"));
            }
            *n += 1;
            Ok(Stream(&self.guard, account))
        })
    }

    /// Limits requests that come without an account.
    pub(crate) fn anonymous(&self, r: &Request) -> Result<()> {
        self.limit_address(r, self.config.anonymous_per_minute)
    }
    /// The same for a device that waits for an answer.
    pub(crate) fn anonymous_poll(&self, r: &Request) -> Result<()> {
        self.limit_address(r, self.config.anonymous_per_minute.saturating_mul(4))
    }
    fn limit_address(&self, r: &Request, limit: u32) -> Result<()> {
        let Some(ip) = r.ip else { return Ok(()) };
        self.guard.with(self.now(), |seen| count(&mut seen.addresses, household(ip), limit))
    }
}
