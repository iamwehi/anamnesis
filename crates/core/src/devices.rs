//! Pairing and removing devices, sections 5.1 and 9.3.
use crate::{
    Core, Env, Error, Result,
    backup::Place,
    model::Person,
    sync::{Problem, SENT_ACCOUNT, Session, set_count, stamp, sync},
};
use hl_account::{Account, UnlockerKind, build};
use hl_crypto::{Hash, Secret, admin::SignedAdmin, keys, sha256, sign::SignPk};
use hl_schema::{Id, Read, cbor, id_hex};
use hl_store::SecretStore;
use hl_sync::{Api, Transport, pairing};
use serde::Serialize;
use std::{collections::BTreeSet, path::Path, sync::Mutex};

/// Something that can open the account.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct DeviceInfo {
    /// Public signing key.
    pub id: String,
    /// `device`, `passkey` or `recovery`.
    pub kind: &'static str,
    /// Such as `device-1`. The server can read it.
    pub label: String,
    pub this: bool,
}

impl Core {
    pub fn devices(&self) -> Result<Vec<DeviceInfo>> {
        let mine = self.m.device.sign.public();
        let one = |u: &hl_account::Unlocker| DeviceInfo {
            id: hex::encode(u.sign_pk),
            kind: u.kind.as_str(),
            label: u.label.clone(),
            this: u.sign_pk == mine,
        };
        Ok(self.m.account()?.unlockers.iter().map(one).collect())
    }
    /// By label, or by the beginning of the ID.
    pub fn find_device(&self, name: &str) -> Result<SignPk> {
        let name = name.trim().to_lowercase();
        let account = self.m.account()?;
        let mut found = account
            .unlockers
            .iter()
            .filter(|u| u.label == name || name.len() >= 6 && hex::encode(u.sign_pk).starts_with(&name));
        match (found.next(), found.next()) {
            (Some(u), None) => Ok(u.sign_pk),
            (None, _) => Err(Error::NotFound("a device with this name".into())),
            _ => Err(Error::Ambiguous(name)),
        }
    }
}

/// A new device that waits to be let in.
pub struct Pairing {
    id: Id,
    secret: Secret,
    unlocker: Secret,
}

impl Pairing {
    /// Uploads the public key of this device. Show [`Pairing::code`] next.
    pub fn start(env: &mut Env, transport: &dyn Transport) -> Result<Self> {
        let random = env.random.as_mut();
        let (secret, unlocker) = (Secret::random(random)?, Secret::random(random)?);
        let id = env.bytes()?;
        pairing::start(transport, &id, &keys::unlocker(&unlocker).kem.public())?;
        Ok(Self { id, secret, unlocker })
    }

    /// The content of the QR code. Whoever sees it within five minutes can answer in place of the user's device, so
    /// it is shown on the screen only.
    pub fn code(&self) -> Vec<u8> {
        let k = keys::unlocker(&self.unlocker);
        cbor::encode(&cbor::array([
            cbor::uint(1),
            cbor::bytes(self.id),
            cbor::bytes(self.secret.expose()),
            cbor::bytes(k.sign.public()),
            cbor::bytes(sha256(&k.kem.public())),
        ]))
    }

    /// Asks whether the other device has answered. `None` means not yet.
    pub fn finish(
        &self,
        directory: &Path,
        secrets: &dyn SecretStore,
        env: impl FnOnce() -> Result<Env>,
        transport: &dyn Transport,
        address: &str,
    ) -> Result<Option<Core>> {
        self.finish_in(Place::Disk(directory, secrets), env, transport, address)
    }
    /// For simulations.
    pub fn finish_in_memory(&self, env: Env, transport: &dyn Transport) -> Result<Option<Core>> {
        self.finish_in(Place::Memory, || Ok(env), transport, "memory")
    }

    fn finish_in(
        &self,
        place: Place,
        env: impl FnOnce() -> Result<Env>,
        transport: &dyn Transport,
        address: &str,
    ) -> Result<Option<Core>> {
        // A busy server is no reason to give up: the code would have to be scanned again.
        let busy = |e: &hl_sync::Error| matches!(e, hl_sync::Error::Refused { status, .. } if *status == 429 || *status >= 500);
        let reply = match pairing::get(transport, &self.id) {
            Err(e) if busy(&e) => return Ok(None),
            other => other?.1,
        };
        let Some(reply) = reply else { return Ok(None) };
        let wrong = |_| Error::Refused("the answer is not from the device that scanned the code");
        let key = keys::pairing_key(&self.secret, &self.id);
        let plain = keys::decrypt(&key, &reply, &aad(&self.id)).map_err(wrong)?;
        let v = cbor::decode(&plain)?;
        let [account, seq, hash] = v.as_list()? else { return Err(Error::Damaged("the pairing answer".into())) };
        let (id, seq, hash): (Hash, u64, Hash) = (account.as_fixed()?, seq.as_u64()?, hash.as_fixed()?);

        let env = Mutex::new(env()?);
        let stamp = || {
            let mut env = env.lock().map_err(|_| hl_sync::Error::Random)?;
            let now = env.now().as_second().try_into().unwrap_or(0);
            Ok((now, env.bytes().map_err(|_| hl_sync::Error::Random)?))
        };
        let me = keys::unlocker(&self.unlocker);
        let mine = me.sign.public();
        let log = match Api::new(transport, id, me.sign, &stamp).account_log(&id, 0) {
            Err(e) if busy(&e) => return Ok(None),
            other => other?,
        };
        // The server cannot give us another account, or an old state of this one.
        let reached = usize::try_from(seq).ok().and_then(|s| log.get(s)).is_some_and(|e| e.hash() == hash);
        let account = Account::replay(&log)?;
        if account.id != id || !reached || account.unlocker(&mine).is_none() {
            return Err(Error::Server(Problem::OtherHistory.to_string()));
        }
        let env = env.into_inner().map_err(|_| Error::Refused("the pairing was interrupted"))?;
        Join { place, unlocker: self.unlocker.clone(), id, log: &log, address }.make(env).map(Some)
    }
}

/// A new database for an account that exists and that this device is part of now.
pub(crate) struct Join<'a> {
    pub place: Place<'a>,
    pub unlocker: Secret,
    pub id: Hash,
    pub log: &'a [SignedAdmin],
    pub address: &'a str,
}
impl Join<'_> {
    pub fn make(self, env: Env) -> Result<Core> {
        let Self { place, unlocker, id, log, address } = self;
        Core::make(place, Some(unlocker), env, |tx, _, _| {
            log.iter().enumerate().try_for_each(|(i, e)| tx.add_account_entry(&id, i as u64, e))?;
            set_count(tx, SENT_ACCOUNT, log.len())?;
            tx.set_meta("server", address.as_bytes())?;
            Ok(tx.set_meta("account", &id)?)
        })
    }
}

fn aad(pairing: &Id) -> Vec<u8> {
    cbor::encode(&cbor::array([cbor::bytes(pairing)]))
}

/// Lets in the device whose code was scanned. Ask for biometrics or the device PIN before calling this.
pub fn approve_pairing(core: &Mutex<Core>, transport: &dyn Transport, code: &[u8]) -> Result<()> {
    let wrong = || Error::usage("this is not the code of a new device");
    let v = cbor::decode(code).map_err(|_| wrong())?;
    let [version, id, secret, sign_pk, kem_hash] = v.as_list().map_err(|_| wrong())? else { return Err(wrong()) };
    if version.as_u64().map_err(|_| wrong())? != 1 {
        return Err(Error::NewerVersion);
    }
    let (id, sign_pk): (Id, SignPk) = (id.as_fixed()?, sign_pk.as_fixed()?);
    let secret = Secret::from_slice(secret.as_blob()?)?;
    let kem_pk = pairing::get(transport, &id)?.0;
    if sha256(&kem_pk) != kem_hash.as_fixed::<32>()? {
        return Err(Error::Refused("the server sent another key than the one in the code"));
    }

    let stamp = stamp(core);
    let s = Session::new(core, transport, &stamp);
    s.change_account(|m| {
        let account = m.account()?.clone();
        if account.unlocker(&sign_pk).is_some() {
            return Ok(None);
        }
        let new =
            build::NewUnlocker { kind: UnlockerKind::Device, kem_pk: kem_pk.clone(), sign_pk, credential_id: None };
        let key = m.account_keys.current()?;
        Ok(Some(build::add_unlocker(&account, key, new, &m.device.sign, m.env.random.as_mut())?))
    })?;
    let reply = {
        let mut core = s.lock();
        let m = &mut core.m;
        let account = m.account()?;
        let plain = cbor::encode(&cbor::array([
            cbor::bytes(account.id),
            cbor::uint(account.head.seq),
            cbor::bytes(account.head.hash),
        ]));
        keys::encrypt(&keys::pairing_key(&secret, &id), &plain, &aad(&id), m.env.random.as_mut())?
    };
    match s.api.reply_pairing(&id, &reply) {
        // It works once: someone else has answered, and the new device will find out who.
        Err(e) if e.is_conflict() => {
            // Unless it was us, and only the answer was lost.
            let me = s.lock().m.me;
            let stored = pairing::get(transport, &id)?.1.unwrap_or_default();
            let plain = keys::decrypt(&keys::pairing_key(&secret, &id), &stored, &aad(&id)).ok();
            let ours = plain.and_then(|p| cbor::decode(&p).ok());
            let ours = ours.is_some_and(|v| v.as_list().is_ok_and(|l| l.first() == Some(&cbor::bytes(me))));
            if ours { Ok(()) } else { Err(Error::Refused("this code was already used")) }
        }
        other => Ok(other?),
    }
}

/// Removes a device, passkey or recovery file, and changes the account key and the key of every record.
pub fn remove_device(core: &Mutex<Core>, transport: &dyn Transport, device: &SignPk) -> Result<()> {
    let stamp = stamp(core);
    let s = Session::new(core, transport, &stamp);
    s.change_account(|m| {
        let account = m.account()?.clone();
        if *device == m.device.sign.public() {
            return Err(Error::Refused("a device cannot remove itself; use another one"));
        }
        if account.unlocker(device).is_none() {
            return Ok(None);
        }
        let key = m.account_keys.current()?;
        let remove = BTreeSet::from([*device]);
        Ok(Some(build::rotate_account(&account, key, &remove, &m.device.sign, m.env.random.as_mut())?.0))
    })?;
    let report = sync(core, transport)?;
    // The device is locked out of a record only once its key has changed.
    let core = s.lock();
    let epoch = core.m.account()?.epoch;
    let old = |p: &&Person| p.vault.member(&core.m.me).is_some_and(|m| m.account_epoch < epoch);
    let Some(p) = core.m.vaults.values().find(old) else { return Ok(()) };
    let id = id_hex(&p.vault.id);
    let failed = report.failed.iter().find(|(f, _)| *f == id).map(|(_, why)| why.clone());
    let problem = report.problems.iter().find(|(p, _)| p.as_ref() == Some(&id)).map(|(_, why)| why.to_string());
    let why = failed.or(problem).unwrap_or_else(|| "it was not synced".into());
    Err(Error::Server(format!(
        "the device was removed from the account, but the record of {} still uses the old key, which that device \
         has; sync again ({why})",
        p.name()
    )))
}
