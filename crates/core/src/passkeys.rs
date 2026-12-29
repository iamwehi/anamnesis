//! Section 9.2. The app asks the platform for a passkey; everything else happens here. The PRF output is the unlocker
//! secret, so it is taken out of the platform's answer before anything is sent.
use crate::{
    Core, Env, Error, Result,
    backup::Place,
    devices::{Join, remove_device},
    sync::{Problem, Session, lock, rejoin, set_server, stamp},
};
use hl_account::{
    Account, UnlockerKind,
    build::{self, NewUnlocker},
};
use hl_crypto::{Hash, Secret, admin::SignedAdmin, keys, request, sha256, sign::SignPk};
use hl_schema::base64url;
use hl_store::{Backup, RecoveryFile, SecretStore, Tx};
use hl_sync::{Api, Transport, passkeys};
use serde_json::{Value as Json, json};
use std::{collections::BTreeSet, path::Path, sync::Mutex};
use zeroize::{Zeroize, Zeroizing};

const NO_PRF: &str = "this password manager cannot unlock encrypted data; use another one";

/// Not registered with the server yet: the request to send.
fn pending_meta(credential: &[u8]) -> String {
    format!("passkey/pending/{}", hex::encode(credential))
}
/// Which password manager holds it, if it said so.
/// The server said that it knows this one.
fn registered_meta(credential: &[u8]) -> String {
    format!("passkey/registered/{}", hex::encode(credential))
}
fn provider_meta(credential: &[u8]) -> String {
    format!("passkey/provider/{}", hex::encode(credential))
}

/// What to give to the platform.
#[derive(Debug, Clone)]
pub struct PasskeyRequest {
    pub ceremony: String,
    /// The `publicKey` object of WebAuthn, in JSON.
    pub options: String,
}

impl PasskeyRequest {
    fn read(answer: &Json) -> Result<Self> {
        let wrong = || Error::Server("the server sent no passkey request".into());
        let ceremony = answer["ceremony"].as_str().ok_or_else(wrong)?.to_owned();
        let mut options = answer["options"].clone();
        // Never trusted to the server: with another input, the output would be useless on the next phone.
        options.as_object_mut().ok_or_else(wrong)?.insert("extensions".into(), prf_input());
        Ok(Self { ceremony, options: options.to_string() })
    }

    /// For providers that return no PRF output at creation: a login with the new passkey, only to get it.
    pub fn ask_again(&self, credential: &str, env: &mut Env) -> Result<String> {
        let options: Json = serde_json::from_str(&self.options).map_err(|_| Error::usage("not a passkey request"))?;
        let credential: Json = serde_json::from_str(credential).map_err(|_| malformed())?;
        let challenge: [u8; 32] = env.bytes()?;
        Ok(json!({
            "challenge": base64url::encode(&challenge),
            "rpId": options["rp"]["id"],
            "allowCredentials": [{"type": "public-key", "id": credential["id"]}],
            "userVerification": "required",
            "extensions": prf_input(),
        })
        .to_string())
    }
}

/// A login without the server, only to open a backup with a passkey. If the server can be reached, use
/// [`sign_in_options`] instead: then one answer opens the backup and connects this device again. `domain` is that of the passkeys.
pub fn passkey_for_backup(domain: &str, env: &mut Env) -> Result<String> {
    let challenge: [u8; 32] = env.bytes()?;
    Ok(json!({
        "challenge": base64url::encode(&challenge),
        "rpId": domain,
        "allowCredentials": [],
        "userVerification": "required",
        "extensions": prf_input(),
    })
    .to_string())
}
/// What opens the backup, from the answer of the platform. Never store it.
pub fn opener_from_passkey(backup: &Backup, credential: Zeroizing<String>) -> Result<RecoveryFile> {
    let secret = read_answer(&credential)?.secret.ok_or(Error::Refused(NO_PRF))?;
    let account = Account::replay(&backup.account_log)?.id;
    Ok(RecoveryFile { account, secret })
}

fn prf_input() -> Json {
    json!({"prf": {"eval": {"first": base64url::encode(&sha256(b"hl/v1/prf"))}}})
}
fn malformed() -> Error {
    Error::usage("the platform's answer is not a passkey")
}

/// The platform's answer, taken apart.
struct Answer {
    /// Without any PRF output.
    credential: Json,
    id: Vec<u8>,
    secret: Option<Secret>,
}

fn wipe(v: &mut Json) {
    match v {
        Json::String(s) => s.zeroize(),
        Json::Array(list) => list.iter_mut().for_each(wipe),
        Json::Object(map) => map.values_mut().for_each(wipe),
        _ => {}
    }
}

fn read_answer(text: &str) -> Result<Answer> {
    let mut credential: Json = serde_json::from_str(text).map_err(|_| malformed())?;
    let mut secret = None;
    for name in ["clientExtensionResults", "extensions"] {
        let Some(mut results) = credential.get_mut(name).map(Json::take) else { continue };
        if let Some(first) = results.pointer("/prf/results/first").and_then(Json::as_str) {
            let bytes = Zeroizing::new(base64url::decode(first).ok_or_else(malformed)?);
            secret = Some(Secret::from_slice(&bytes).map_err(|_| Error::Refused(NO_PRF))?);
        }
        // Only what the server looks at goes on.
        credential[name] = json!({});
        if let Some(props) = results.get("credProps") {
            credential[name]["credProps"] = props.clone();
        }
        wipe(&mut results);
    }
    let id = credential["rawId"].as_str().or(credential["id"].as_str()).and_then(base64url::decode);
    let id = id.filter(|id| (1..=1023).contains(&id.len())).ok_or_else(malformed)?;
    Ok(Answer { credential, id, secret })
}

/// Which password manager made the passkey: bytes 37 to 52 of the authenticator data. All zero means it does not say.
fn provider(credential: &Json) -> Option<[u8; 16]> {
    let object = base64url::decode(credential.pointer("/response/attestationObject")?.as_str()?)?;
    let object: ciborium::Value = ciborium::from_reader(&object[..]).ok()?;
    let (_, data) = object.as_map()?.iter().find(|(k, _)| k.as_text() == Some("authData"))?;
    let id: [u8; 16] = data.as_bytes()?.get(37..53)?.try_into().ok()?;
    (id != [0; 16]).then_some(id)
}

/// A new passkey whose PRF output is known.
pub struct NewPasskey {
    ceremony: String,
    credential: Json,
    id: Vec<u8>,
    secret: Secret,
}

impl NewPasskey {
    /// `credential` is the platform's answer in the JSON form of WebAuthn. `None` means it has no PRF output:
    /// use [`PasskeyRequest::ask_again`] and pass that answer as `again`. Capability flags are not looked at.
    pub fn read(
        request: &PasskeyRequest,
        credential: Zeroizing<String>,
        again: Option<Zeroizing<String>>,
    ) -> Result<Option<Self>> {
        let created = read_answer(&credential)?;
        let secret = match (created.secret, again) {
            (Some(s), _) => s,
            (None, None) => return Ok(None),
            (None, Some(again)) => {
                let again = read_answer(&again)?;
                if again.id != created.id {
                    return Err(Error::Refused("this is another passkey than the new one"));
                }
                again.secret.ok_or(Error::Refused(NO_PRF))?
            }
        };
        let ceremony = request.ceremony.clone();
        Ok(Some(Self { ceremony, credential: created.credential, id: created.id, secret }))
    }
    fn unlocker(&self) -> NewUnlocker {
        let credential_id = Some(self.id.clone());
        NewUnlocker { credential_id, ..NewUnlocker::of(UnlockerKind::Passkey, &keys::unlocker(&self.secret)) }
    }
    /// Kept until the server has it. Holds nothing secret.
    fn remember(&self, tx: &Tx, account: &Hash) -> Result<()> {
        let proof = request::prove_passkey(&keys::unlocker(&self.secret).sign, account);
        let body = json!({"ceremony": self.ceremony, "credential": self.credential, "proof": hex::encode(proof)});
        tx.set_meta(&pending_meta(&self.id), body.to_string().as_bytes())?;
        if let Some(p) = provider(&self.credential) {
            tx.set_meta(&provider_meta(&self.id), &p)?;
        }
        Ok(())
    }
}

/// Asks the server for a request for a new passkey: for this account, or for one that does not exist yet.
pub fn passkey_options(core: Option<&Mutex<Core>>, transport: &dyn Transport) -> Result<PasskeyRequest> {
    let answer = match core {
        None => passkeys::options(transport)?,
        Some(core) => {
            let stamp = stamp(core);
            Session::new(core, transport, &stamp).api.passkey_options()?
        }
    };
    PasskeyRequest::read(&answer)
}

/// Adds a passkey to the account. After no answer, the next sync tries again; a passkey that the server refuses is
/// removed again, because nobody could sign in with it.
pub fn add_passkey(core: &Mutex<Core>, transport: &dyn Transport, new: &NewPasskey) -> Result<()> {
    let unlocker = keys::unlocker(&new.secret).sign.public();
    let result = {
        let stamp = stamp(core);
        let s = Session::new(core, transport, &stamp);
        s.lock().change(|m, tx| new.remember(tx, &m.me))?;
        s.change_account(|m| {
            let account = m.account()?.clone();
            if account.unlocker(&unlocker).is_some() {
                return Ok(None);
            }
            let key = m.account_keys.current()?;
            let random = m.env.random.as_mut();
            Ok(Some(build::add_unlocker(&account, key, new.unlocker(), &m.device.sign, random)?))
        })?;
        s.upload_passkeys()?
    };
    match result.into_iter().find(|(id, _)| *id == new.id) {
        None => Ok(()),
        Some((_, why)) => {
            remove_device(core, transport, &unlocker)?;
            Err(why)
        }
    }
}

impl Session<'_> {
    /// Registers passkeys that the server does not have yet. Returns the ones it refuses.
    /// Remembers which passkeys the server knows. Only those can sign in.
    pub(crate) fn note_registered(&self) -> Result<()> {
        if !self.lock().m.account()?.unlockers.iter().any(|u| u.kind == UnlockerKind::Passkey) {
            return Ok(());
        }
        let known = self.api.passkeys()?;
        self.lock().change(|_, tx| {
            for (name, _) in tx.metas("passkey/registered/")? {
                tx.delete_meta(&name)?;
            }
            known.iter().try_for_each(|id| Ok(tx.set_meta(&registered_meta(id), &[])?))
        })
    }

    pub(crate) fn upload_passkeys(&self) -> Result<Vec<(Vec<u8>, Error)>> {
        let waiting = self.lock().db.read(|tx| tx.metas("passkey/pending/"))?;
        let mut refused = Vec::new();
        for (name, body) in waiting {
            let id = name.rsplit('/').next().and_then(|h| hex::decode(h).ok()).unwrap_or_default();
            let known = |u: &hl_account::Unlocker| u.credential_id.as_deref() == Some(&id);
            let done = if self.lock().m.account()?.unlockers.iter().any(known) {
                match self.api.add_passkey(&body) {
                    Ok(()) => true,
                    Err(hl_sync::Error::Offline) => return Err(Error::Offline),
                    Err(e) => {
                        refused.push((id.clone(), e.into()));
                        false
                    }
                }
            } else {
                // Removed since, or never added.
                true
            };
            if done {
                self.lock().change(|m, tx| {
                    if m.account()?.unlockers.iter().any(known) {
                        tx.set_meta(&registered_meta(&id), &[])?;
                    }
                    Ok(tx.delete_meta(&name)?)
                })?;
            }
        }
        Ok(refused)
    }
}

pub fn sign_in_options(transport: &dyn Transport) -> Result<PasskeyRequest> {
    PasskeyRequest::read(&passkeys::sign_in_options(transport)?)
}

struct SignedIn {
    log: Vec<SignedAdmin>,
    account: Account,
    secret: Secret,
    ticket: [u8; 32],
}
fn signed_in(transport: &dyn Transport, request: &PasskeyRequest, credential: &str) -> Result<SignedIn> {
    let answer = read_answer(credential)?;
    let secret = answer.secret.ok_or(Error::Refused(NO_PRF))?;
    let body = json!({"ceremony": request.ceremony, "credential": answer.credential}).to_string();
    let session = passkeys::sign_in(transport, body.as_bytes())?;
    let account = Account::replay(&session.log)?;
    // The server knows the public keys of this passkey, so it could show an account of its own that it can read.
    // Only the owner of the passkey can have signed which account is theirs.
    let passkey: SignPk = keys::unlocker(&secret).sign.public();
    let proven = request::check_passkey(&passkey, &account.id, &session.proof).is_ok();
    if account.id != session.account || !proven || account.unlocker(&passkey).is_none() {
        return Err(Error::Server(Problem::OtherHistory.to_string()));
    }
    Ok(SignedIn { log: session.log, account, secret, ticket: session.ticket })
}

/// After a restore with a passkey: the server takes this device back. `request` is from [`sign_in_options`].
pub fn connect_with_passkey(
    core: &Mutex<Core>,
    transport: &dyn Transport,
    address: &str,
    request: &PasskeyRequest,
    credential: Zeroizing<String>,
) -> Result<()> {
    let found = signed_in(transport, request, &credential)?;
    let me = lock(core).account_id();
    if found.account.id != me {
        return Err(Error::Refused("this passkey belongs to another account"));
    }
    let stamp = stamp(core);
    let api = Api::new(transport, me, keys::unlocker(&found.secret).sign, &stamp);
    let append = |seq, entry: &SignedAdmin| api.append_account_with(seq, entry, &found.ticket);
    rejoin(core, &keys::unlocker(&found.secret), || Ok(found.log.clone()), append)?;
    set_server(core, address)
}

impl Core {
    /// A new account that this device and a passkey can open. The first sync registers the passkey, so sync at once:
    /// `address` is the server that gave the request, and it does not wait for long.
    pub fn create_with_passkey(
        directory: &Path,
        secrets: &dyn SecretStore,
        env: Env,
        address: &str,
        passkey: &NewPasskey,
    ) -> Result<Self> {
        Self::create_with_passkey_in(Place::Disk(directory, secrets), env, address, passkey)
    }
    /// For simulations.
    pub fn create_with_passkey_in_memory(env: Env, address: &str, passkey: &NewPasskey) -> Result<Self> {
        Self::create_with_passkey_in(Place::Memory, env, address, passkey)
    }
    fn create_with_passkey_in(place: Place, env: Env, address: &str, passkey: &NewPasskey) -> Result<Self> {
        Self::make(place, None, env, |tx, secret, env| {
            let device = keys::unlocker(&secret.unlocker);
            let first = vec![NewUnlocker::of(UnlockerKind::Device, &device), passkey.unlocker()];
            let (genesis, _) = build::create_account(first, &device.sign, env.random.as_mut())?;
            let account = Account::replay(std::slice::from_ref(&genesis))?;
            tx.add_account_entry(&account.id, 0, &genesis)?;
            passkey.remember(tx, &account.id)?;
            tx.set_meta("server", address.as_bytes())?;
            Ok(tx.set_meta("account", &account.id)?)
        })
    }

    /// A new phone with a synced passkey: one prompt opens the account and lets this device in.
    pub fn sign_in(
        directory: &Path,
        secrets: &dyn SecretStore,
        env: Env,
        transport: &dyn Transport,
        address: &str,
        request: &PasskeyRequest,
        credential: Zeroizing<String>,
    ) -> Result<Self> {
        if hl_store::database_path(directory).exists() {
            return Err(Error::Refused("a health record already exists here"));
        }
        Self::sign_in_to(Place::Disk(directory, secrets), env, transport, address, request, &credential)
    }
    /// For simulations.
    pub fn sign_in_in_memory(
        env: Env,
        transport: &dyn Transport,
        request: &PasskeyRequest,
        credential: Zeroizing<String>,
    ) -> Result<Self> {
        Self::sign_in_to(Place::Memory, env, transport, "memory", request, &credential)
    }

    fn sign_in_to(
        place: Place,
        env: Env,
        transport: &dyn Transport,
        address: &str,
        request: &PasskeyRequest,
        credential: &str,
    ) -> Result<Self> {
        let SignedIn { mut log, mut account, secret, ticket } = signed_in(transport, request, credential)?;
        let opener = keys::unlocker(&secret);
        let id = account.id;
        let account_keys = build::open_account(&account, &opener)?;

        let env = Mutex::new(env);
        let stamp = || {
            let mut env = env.lock().map_err(|_| hl_sync::Error::Random)?;
            let now = env.now().as_second().try_into().unwrap_or(0);
            Ok((now, env.bytes().map_err(|_| hl_sync::Error::Random)?))
        };
        let (secret, entry) = {
            let mut env = env.lock().map_err(|_| Error::Refused("the sign-in was interrupted"))?;
            let random = env.random.as_mut();
            let secret = Secret::random(random)?;
            let new = NewUnlocker::of(UnlockerKind::Device, &keys::unlocker(&secret));
            let entry = build::add_unlocker(&account, account_keys.current()?, new, &opener.sign, random)?;
            (secret, entry)
        };
        let seq = account.head.seq + 1;
        let sent = Api::new(transport, id, opener.sign, &stamp).append_account_with(seq, &entry, &ticket);
        if let Err(e) = sent {
            // Perhaps only the answer was lost. Then the new device is in the log, and may read it.
            let me = keys::unlocker(&secret).sign;
            let now = Api::new(transport, id, me, &stamp).account_log(&id, seq).unwrap_or_default();
            if now.first() != Some(&entry) {
                return Err(match e {
                    e if e.is_conflict() => Error::Server("the account changed just now; sign in again".into()),
                    e => e.into(),
                });
            }
        }
        account.apply(&entry)?;
        log.push(entry);
        let env = env.into_inner().map_err(|_| Error::Refused("the sign-in was interrupted"))?;
        Join { place, unlocker: secret, id, log: &log, address }.make(env)
    }

    /// Passkeys that the server does not know yet: they cannot sign in on another device.
    pub fn unsent_passkeys(&mut self) -> Result<usize> {
        self.db.read(|tx| Ok(tx.metas("passkey/pending/")?.len()))
    }

    /// Section 9.1: whether two things open the account that are not lost together. Passkeys count once the server
    /// knows them, and two of them only if they are known to be in different password managers.
    pub fn is_backed_up(&mut self) -> Result<bool> {
        let account = self.m.account()?.clone();
        let count = |kind| account.unlockers.iter().filter(|u| u.kind == kind).count();
        if count(UnlockerKind::Recovery) > 0 {
            return Ok(true);
        }
        // A device that never came back after pairing opens nothing: its key was lost. One that signed something is there.
        let signed = |tx: &hl_store::Tx, key: &hl_crypto::sign::SignPk| -> Result<bool> {
            let in_vaults = self.m.vaults.values().any(|p| p.vault.logs.values().any(|l| l.sign_pk == *key));
            Ok(in_vaults || tx.account_log(&account.id)?.iter().any(|e| e.signer == *key))
        };
        self.db.read(|tx| {
            let mut devices = 0;
            for d in account.unlockers.iter().filter(|u| u.kind == UnlockerKind::Device) {
                devices += usize::from(d.sign_pk == self.m.device.sign.public() || signed(tx, &d.sign_pk)?);
            }
            let mut usable = 0;
            let mut providers = BTreeSet::new();
            for id in account.unlockers.iter().filter(|u| u.kind == UnlockerKind::Passkey) {
                let id = id.credential_id.as_deref().unwrap_or_default();
                if tx.meta(&registered_meta(id))?.is_some() {
                    usable += 1;
                    providers.extend(tx.meta(&provider_meta(id))?);
                }
            }
            Ok(usable > 0 && devices > 1 || providers.len() > 1)
        })
    }
}
