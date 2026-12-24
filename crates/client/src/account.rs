//! Passkeys, connecting agents, and ending access. See `docs/accounts.md`.
use crate::{
    Client,
    client::*,
    db,
    http::*,
    keys::*,
    sync::{LOG_CHANGED, NextState, absorb_state, known_manifest, tampered, verify_state},
    types::*,
};
use anamnesis_crypto::{self as crypto, AccountKey, CollectionKey, PrincipalSecret};
use anamnesis_protocol::{Access, AccountClosing, AccountSetup, AccountState, AccountUpdate, AddPasskey, Grant, Manifest, PairingApproval, PairingCreated, PairingRequest, PairingStatus, PasskeyFinish, PasskeyStart, PrfWrap, PrincipalCert, PrincipalKind, Revocation, Session, SignedCert, SignedRevocation, WrappedKey};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use reqwest::Method;
use rusqlite::params;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::{Duration, Instant}};
use zeroize::{Zeroize, Zeroizing};

const PRF_SALT: &[u8] = b"anamnesis/prf/v1";
/// How often a change is redone when another device changes the account at the same moment.
const TRIES: usize = 5;

/// A pairing request this client made and still waits for. Kept in the secure store.
#[derive(Serialize, Deserialize)]
struct Join {
    pairing: String,
    poll_secret: String,
    expires_at: i64,
    secret: String,
    code: String,
    server_url: String,
    name: String,
}
impl Drop for Join {
    fn drop(&mut self) {
        self.secret.zeroize();
        self.poll_secret.zeroize();
    }
}

#[derive(Deserialize)]
struct Listed {
    pairing: String,
    request: PairingRequest,
}

/// What a change adds to the account.
#[derive(Default)]
struct Change {
    certs: Vec<SignedCert>,
    revocations: Vec<SignedRevocation>,
    wrapped_keys: Vec<WrappedKey>,
    /// All keys after the change.
    ring: Keyring,
}
struct Now<'a> {
    head: &'a (u64, String),
    ring: &'a Keyring,
}
enum Target<'a> {
    Account,
    Pairing(&'a str),
}
type Secret = Zeroizing<Vec<u8>>;

/// The server's passkey sessions end after 5 minutes. One that holds the account lasts that long after each
/// request, up to `HOLDS` in total, and may then only read, sign the others out, or give up.
const FRESH: Duration = Duration::from_secs(5 * 60);
const HOLDS: Duration = Duration::from_secs(60 * 60);
/// A passkey that the user has just used. In memory only.
#[derive(Clone)]
pub(crate) struct Fresh {
    pub session: Session,
    pub passkey: Passkey,
    since: Instant,
    /// When the server last did something for it.
    used: Instant,
}
/// The account key, and how often it was replaced before. Only a passkey tells: whoever has an old account key can
/// sign any account state, but cannot make this.
pub(crate) struct Opened {
    pub key: AccountKey,
    pub generation: u64,
}
/// Its credential ID and PRF output.
#[derive(Clone)]
pub(crate) struct Passkey {
    id: String,
    output: Secret,
}
impl Passkey {
    pub fn wrap(&self, account: &str, generation: u64, key: &AccountKey) -> Result<PrfWrap> {
        crypto::prf_wrap(account, &self.id, &self.output, generation, key).map_err(|_| ClientError::PasskeyUnsuitable)
    }
}
/// A passkey that is being made. Some give their PRF output only when they are used, so the user confirms
/// once more. The server hears of the passkey only after that.
pub(crate) struct Creating {
    ceremony: String,
    rp_id: Option<String>,
    /// What to send, and its ID, while the output is missing.
    made: Option<(Value, String)>,
}

fn unb64(text: &str) -> Option<Vec<u8>> {
    let text: String = text.trim_end_matches('=').chars().map(|c| match c { '+' => '-', '/' => '_', c => c }).collect();
    BASE64_URL_SAFE_NO_PAD.decode(text).ok()
}
pub(crate) fn new_cert(account: &str, principal: String, kind: PrincipalKind, name: &str, keys: &PrincipalSecret) -> PrincipalCert {
    PrincipalCert {
        account: account.into(),
        principal,
        kind,
        name: name.into(),
        sign_public: keys.sign_public(),
        kem_public: keys.kem_public(),
        grants: full_grants(),
        issued_at: now(),
        expires_at: None,
    }
}
pub(crate) fn wrap_account_key(key: &AccountKey, cert: &PrincipalCert) -> Result<WrappedKey> {
    wrap(key, cert, "account", &Zeroizing::new(key.to_bytes()))
}

/// Takes the PRF output out of a credential. It opens the account key, so the server must never see it.
/// Returns what may be sent, the credential's ID, and the output.
fn take_prf(credential_json: &str) -> Result<(Value, String, Option<Secret>)> {
    let bad = || ClientError::Input("the passkey's answer cannot be read".into());
    let mut credential: Value = serde_json::from_str(credential_json).map_err(|_| bad())?;
    let id = credential.get("id").and_then(Value::as_str).ok_or_else(bad)?.to_owned();
    let mut output = None;
    for place in ["clientExtensionResults", "extensions"] {
        let Some(results) = credential.get_mut(place).and_then(Value::as_object_mut) else { continue };
        for secret in ["hmacGetSecret", "hmac_get_secret"] {
            results.remove(secret);
        }
        if let Some(Value::Object(mut found)) = results.get_mut("prf").and_then(Value::as_object_mut).and_then(|prf| prf.remove("results"))
            && let Some(Value::String(mut first)) = found.remove("first")
        {
            output = unb64(&first).filter(|o| o.len() >= 32).map(Zeroizing::new);
            first.zeroize();
        }
    }
    Ok((credential, id, output))
}

fn ask_for_prf() -> Value {
    json!({ "eval": { "first": BASE64_URL_SAFE_NO_PAD.encode(PRF_SALT) } })
}
fn passkey_request(start: PasskeyStart) -> Result<PasskeyRequest> {
    let mut options = start.options;
    if let Some(inner) = options.get_mut("publicKey").map(Value::take) {
        options = inner;
    }
    let map = options.as_object_mut().ok_or_else(|| ClientError::Other("the server's passkey options cannot be read".into()))?;
    let extensions = map.entry("extensions").or_insert_with(|| json!({}));
    // The server is not trusted to send an object here.
    if !extensions.is_object() {
        *extensions = json!({});
    }
    extensions["prf"] = ask_for_prf();
    Ok(PasskeyRequest { ceremony: start.ceremony, options_json: options.to_string() })
}

impl Client {
    // ---- passkeys ----

    pub async fn begin_sign_up(&self) -> Result<PasskeyRequest> {
        self.no_records()?;
        let start = self.api()?.json(Call::new(Method::POST, "/passkey/register/start"), None::<&()>).await?;
        self.create_passkey(start)
    }
    /// `Confirm`: show the platform's **sign-in** sheet with that request, and call this again with its answer.
    /// `PasskeyUnsuitable`: this passkey cannot protect the records, and nothing was made.
    pub async fn finish_sign_up(&self, ceremony: &str, credential_json: &str) -> Result<PasskeyStep> {
        self.no_records()?;
        let (credential, passkey) = match self.created(ceremony, credential_json)? {
            Ok(done) => done,
            Err(again) => return Ok(PasskeyStep::Confirm(again)),
        };
        let finish = PasskeyFinish { ceremony: ceremony.into(), credential };
        let session: Session = self.api()?.json(Call::new(Method::POST, "/passkey/register/finish"), Some(&finish)).await?;
        let fresh = self.remember(session, passkey);
        let _one = self.online.lock().await;
        self.set_up(&fresh).await?;
        self.changed();
        Ok(PasskeyStep::Done)
    }
    fn create_passkey(&self, start: PasskeyStart) -> Result<PasskeyRequest> {
        let request = passkey_request(start)?;
        let options: Value = serde_json::from_str(&request.options_json).unwrap_or_default();
        let rp_id = options["rp"]["id"].as_str().map(Into::into);
        *lock(&self.creating) = Some(Creating { ceremony: request.ceremony.clone(), rp_id, made: None });
        Ok(request)
    }
    /// What to send to the server and the passkey's output, or else the request that gets the output.
    fn created(&self, ceremony: &str, credential_json: &str) -> Result<std::result::Result<(Value, Passkey), PasskeyRequest>> {
        let (credential, id, output) = take_prf(credential_json)?;
        let mut creating = lock(&self.creating);
        let Some(mut now) = creating.take().filter(|c| c.ceremony == ceremony) else {
            return Err(ClientError::NotAllowed("this passkey request was used or replaced; start again".into()));
        };
        match (now.made.take(), output) {
            (Some((_, made)), _) if made != id => Err(ClientError::NotAllowed("this is another passkey; start again".into())),
            (Some((made, id)), Some(output)) => Ok(Ok((made, Passkey { id, output }))),
            (None, Some(output)) => Ok(Ok((credential, Passkey { id, output }))),
            (Some(_), None) => Err(ClientError::PasskeyUnsuitable),
            (None, None) => {
                // Nobody checks this signature, only the output counts. So the challenge can be our own.
                let options = json!({
                    "challenge": BASE64_URL_SAFE_NO_PAD.encode(*random_32()?),
                    "rpId": now.rp_id,
                    "allowCredentials": [{ "type": "public-key", "id": id }],
                    "userVerification": "required",
                    "timeout": 300_000,
                    "extensions": { "prf": ask_for_prf() },
                });
                now.made = Some((credential, id));
                *creating = Some(now);
                Ok(Err(PasskeyRequest { ceremony: ceremony.into(), options_json: options.to_string() }))
            }
        }
    }
    /// The first account state, for a passkey that has none yet.
    async fn set_up(&self, fresh: &Fresh) -> Result<()> {
        let account = &fresh.session.account;
        let key = AccountKey::generate();
        let sign_public = key.sign_public();
        let secret = PrincipalSecret::generate();
        let ring = Keyring::fresh();
        let device = new_cert(account, new_id(), PrincipalKind::Device, "", &secret);
        let mut wrapped_keys = vec![wrap_account_key(&key, &device)?];
        wrapped_keys.extend(ring.wrap_for(&key, &device)?);
        wrapped_keys.extend(ring.account_copies(&key, account)?);
        let certs = vec![key.sign_cert(&device)];
        let manifest = key.sign_manifest_v1(&Manifest {
            account: account.clone(),
            epoch: 1,
            certs: crypto::cert_hashes(&certs),
            revocations: vec![],
            keys: ring.ids(),
            previous: None,
            log_seq: 0,
            log_hash: db::EMPTY_LOG.into(),
            issued_at: now(),
        });
        let prf_wrap = fresh.passkey.wrap(account, 1, &key)?;
        let setup = AccountSetup { account_sign_public: sign_public.clone(), certs, wrapped_keys, prf_wrap, manifest };

        let mut result: Result<AccountState> = self.protected(fresh, Method::PUT, "/account", Some(&setup)).await;
        if matches!(result, Err(ClientError::Offline)) {
            result = self.protected(fresh, Method::PUT, "/account", Some(&setup)).await;
        }
        if matches!(result, Err(ClientError::Conflict)) {
            // The first try got through and only its answer was lost.
            result = self.protected(fresh, Method::GET, "/account", None::<&()>).await;
        }
        let state = result?;
        let me = Me { account: account.clone(), principal: device.principal, kind: PrincipalKind::Device, account_sign_public: sign_public, secret, account_key: Some(key), confirmed: true };
        self.join(me, &state, 1, false)
    }

    pub async fn begin_sign_in(&self) -> Result<PasskeyRequest> {
        passkey_request(self.api()?.json(Call::new(Method::POST, "/passkey/login/start"), None::<&()>).await?)
    }
    /// Lets this device in: a new one, one whose access has ended, or one that belongs already. After that,
    /// and also after `OthersMustSignOut`, the calls that need a fresh passkey work for 5 minutes.
    pub async fn finish_sign_in(&self, ceremony: &str, credential_json: &str) -> Result<State> {
        if self.member().is_some_and(|me| me.is_agent()) {
            return Err(ClientError::NotAllowed("only a device can do this".into()));
        }
        let (credential, id, output) = take_prf(credential_json)?;
        let finish = PasskeyFinish { ceremony: ceremony.into(), credential };
        let session: Session = self.api()?.json(Call::new(Method::POST, "/passkey/login/finish"), Some(&finish)).await?;
        if self.member().is_some_and(|me| me.account != session.account) {
            return Err(ClientError::NotAllowed("that passkey is for another account; sign out first".into()));
        }
        let fresh = self.remember(session, Passkey { id, output: output.ok_or(ClientError::PasskeyUnsuitable)? });
        let _one = self.online.lock().await;
        self.enter(&fresh).await?;
        self.changed();
        Ok(self.state())
    }
    /// Nothing changes while the account is closing: the phase says so.
    async fn enter(&self, fresh: &Fresh) -> Result<()> {
        let state: AccountState = match self.protected(fresh, Method::GET, "/account", None::<&()>).await {
            Err(ClientError::NotFound) if self.member().is_none() => return self.set_up(fresh).await,
            Err(_) if matches!(self.phase(), Phase::Closing { .. }) => return Ok(()),
            r => r?,
        };
        let opened = self.unlock(fresh, &state)?;
        let sign_public = opened.key.sign_public();
        if let Some(me) = self.member().filter(|me| me.account_sign_public == sign_public) {
            // The same key: nobody has signed the others out since. A log that has changed can only be left that way.
            if self.phase() == Phase::LogChanged {
                return self.restored();
            }
            let known = self.with_db(|db| known_manifest(db))?;
            match verify_state(&state, &me.account, &sign_public, known.as_ref()) {
                Err(ClientError::Integrity(m)) if LOG_CHANGED.contains(&m.as_str()) => return self.restored(),
                r => r?,
            };
            if !principals(&state, &sign_public)?.1.contains_key(&me.principal) {
                return self.set_phase(Phase::Open);
            }
        }
        self.enrol(fresh, opened, state).await
    }
    /// The server shows an older copy of the account than this phone has seen. Whoever has lost the access since then
    /// has it again, so only signing everyone else out leads on.
    fn restored<T>(&self) -> Result<T> {
        self.set_phase(Phase::LogChanged)?;
        Err(ClientError::ServerRestored)
    }
    /// Opens the account key. A phone that knows the account takes another key only when the passkey itself says
    /// that it is newer: the server could show an old one, which a thief may have.
    fn unlock(&self, fresh: &Fresh, state: &AccountState) -> Result<Opened> {
        let opened = self.open_key(fresh, state)?;
        if self.is_older(&opened)? { self.restored() } else { Ok(opened) }
    }
    /// Another key than this phone's, which came before it or beside it.
    pub(crate) fn is_older(&self, opened: &Opened) -> Result<bool> {
        let Some(me) = self.member() else { return Ok(false) };
        Ok(me.account_sign_public != opened.key.sign_public() && opened.generation <= self.with_db(|db| generation(db))?)
    }
    pub(crate) fn open_key(&self, fresh: &Fresh, state: &AccountState) -> Result<Opened> {
        let wrap = state.prf_wrap.as_ref().filter(|w| w.credential_id == fresh.passkey.id).ok_or_else(|| tampered("the account key for this passkey is missing"))?;
        let (generation, key) = crypto::prf_unwrap(&fresh.session.account, &fresh.passkey.output, wrap).map_err(|_| tampered("the account key for this passkey cannot be opened"))?;
        Ok(Opened { key, generation })
    }
    fn remember(&self, session: Session, passkey: Passkey) -> Fresh {
        let now = Instant::now();
        let fresh = Fresh { session, passkey, since: now, used: now };
        *lock(&self.fresh) = Some(fresh.clone());
        fresh
    }
    pub(crate) fn fresh(&self) -> Result<Fresh> {
        self.holding().ok().filter(|f| f.since.elapsed() < FRESH).ok_or(ClientError::PasskeyNeeded)
    }
    /// The same, or one that lasts longer because it holds the account.
    pub(crate) fn holding(&self) -> Result<Fresh> {
        let mut fresh = lock(&self.fresh);
        *fresh = fresh.take().filter(|f| f.used.elapsed() < FRESH && f.since.elapsed() < HOLDS);
        fresh.clone().ok_or(ClientError::PasskeyNeeded)
    }
    /// A request with the session of a passkey.
    pub(crate) async fn protected<T: DeserializeOwned>(&self, fresh: &Fresh, method: Method, route: impl Into<Route<'_>>, body: Option<&impl Serialize>) -> Result<T> {
        self.protected_get(fresh, method, route, &[], body).await
    }
    pub(crate) async fn protected_get<T: DeserializeOwned>(&self, fresh: &Fresh, method: Method, route: impl Into<Route<'_>>, query: &[(&str, &str)], body: Option<&impl Serialize>) -> Result<T> {
        let call = Call { token: Some(&fresh.session.token), query, ..Call::new(method, route) };
        let sent = Instant::now();
        let answer = self.api()?.try_json(call, body).await;
        if answer.is_ok()
            && let Some(fresh) = lock(&self.fresh).as_mut().filter(|f| f.session.token == fresh.session.token)
        {
            fresh.used = sent;
        }
        answer.or_else(|refused| {
            if let Some(phase @ Phase::Closing { .. }) = refused.phase {
                self.set_phase(phase)?;
            }
            Err(match refused.error {
                ClientError::SignedOut => {
                    *lock(&self.fresh) = None;
                    ClientError::PasskeyNeeded
                }
                e => e,
            })
        })
    }

    /// For another kind of phone, or a spare. Needs a fresh passkey.
    pub async fn begin_add_passkey(&self) -> Result<PasskeyRequest> {
        self.me()?.device_key()?;
        let start = self.protected(&self.fresh()?, Method::POST, "/passkey/add/start", None::<&()>).await.map_err(no_room)?;
        self.create_passkey(start)
    }
    /// Like `finish_sign_up`. The passkey is stored together with its way to the account key, or not at all.
    pub async fn finish_add_passkey(&self, ceremony: &str, credential_json: &str) -> Result<PasskeyStep> {
        self.me()?.device_key()?;
        let fresh = self.fresh()?;
        let (credential, passkey) = match self.created(ceremony, credential_json)? {
            Ok(done) => done,
            Err(again) => return Ok(PasskeyStep::Confirm(again)),
        };
        let _one = self.online.lock().await;
        // The key as it is now: another phone may have replaced the one that this phone has.
        let state: AccountState = self.protected(&fresh, Method::GET, "/account", None::<&()>).await?;
        let Opened { key, generation } = self.unlock(&fresh, &state)?;
        let prf_wrap = passkey.wrap(&fresh.session.account, generation, &key)?;
        let add = AddPasskey { ceremony: ceremony.into(), credential, prf_wrap };
        self.protected::<serde::de::IgnoredAny>(&fresh, Method::POST, "/passkey/add/finish", Some(&add)).await.map_err(no_room)?;
        Ok(PasskeyStep::Done)
    }

    /// Adds this device to an account whose key was just opened.
    async fn enrol(&self, fresh: &Fresh, opened: Opened, mut state: AccountState) -> Result<()> {
        let account = &fresh.session.account;
        let key = &opened.key;
        let sign_public = key.sign_public();
        let known = match self.member() {
            Some(me) if me.account_sign_public == sign_public => self.with_db(|db| known_manifest(db))?,
            _ => None,
        };
        for _ in 0..TRIES {
            let manifest = verify_state(&state, account, &sign_public, known.as_ref())?;
            let ring = self.good_keys(key, &state, &manifest);
            if !ring.missing(&manifest).is_empty() {
                return Err(ClientError::OthersMustSignOut("some of the account's encryption keys on the server are damaged, perhaps by a stolen phone".into()));
            }
            let secret = PrincipalSecret::generate();
            let cert = new_cert(account, new_id(), PrincipalKind::Device, "", &secret);
            let signed = key.sign_cert(&cert);
            let mut wrapped_keys = vec![wrap_account_key(key, &cert)?];
            wrapped_keys.extend(ring.wrap_for(key, &cert)?);
            let next = NextState {
                current: &state.manifest,
                manifest: &manifest,
                certs: state.certs.iter().cloned().chain([signed.clone()]).collect(),
                revocations: state.revocations.clone(),
                ring: &ring,
                // This device has not read the log yet, so it repeats the last signed head.
                head: (manifest.log_seq, manifest.log_hash.clone()),
            };
            let update = AccountUpdate { certs: vec![signed], revocations: vec![], wrapped_keys, manifest: next.sign(key) };
            match self.protected::<AccountState>(fresh, Method::POST, "/account/update", Some(&update)).await {
                Ok(after) => {
                    let me = Me { account: account.clone(), principal: cert.principal, kind: PrincipalKind::Device, account_sign_public: sign_public, secret, account_key: Some(key.clone()), confirmed: true };
                    return self.join(me, &after, opened.generation, false);
                }
                Err(ClientError::Conflict) => {
                    state = self.protected(fresh, Method::GET, "/account", None::<&()>).await?;
                }
                Err(e) => return Err(e),
            }
        }
        Err(busy())
    }
    /// This phone becomes the device `me`, which `state` lets in. `ended_all`: it has just signed everyone else out.
    pub(crate) fn join(&self, me: Me, state: &AccountState, generation: u64, ended_all: bool) -> Result<()> {
        self.become_member(me.clone(), ended_all, |tx| {
            let ring = absorb_state(tx, &me, state)?.1;
            db::set_meta(tx, "generation", Some(&generation.to_string()))?;
            Ok(ring)
        })
    }
    /// Every key of the manifest that this phone can find: in the account copies, in its own set, or sealed to it since
    /// its last sync. A thief can store a false copy, or the server hold one back.
    pub(crate) fn good_keys(&self, key: &AccountKey, state: &AccountState, manifest: &Manifest) -> Keyring {
        let mut sources = vec![Keyring::open_account_copies(key, &state.account, &state.wrapped_keys, manifest)];
        if let Some(me) = self.member() {
            sources.push(read(&self.ring));
            let mine = state.wrapped_keys.iter().filter(|w| w.principal == me.principal);
            sources.push(Keyring::open(&state.account, &key.sign_public(), &me.secret, mine));
        }
        let mut good = Keyring::default();
        for (collection, ids) in &manifest.keys {
            for (version, id) in (1..).zip(ids) {
                if let Some(key) = sources.iter().filter_map(|s| s.get(collection, version)).find(|k| Some(k.key_id()) == *id) {
                    good.add(collection, version, key.clone());
                }
            }
        }
        good
    }

    /// A new account would take the place of the records here, also when this device lost its access.
    fn no_records(&self) -> Result<()> {
        if self.member().is_some() { Err(ClientError::NotAllowed("this device still holds the records of an account; sign out first".into())) } else { Ok(()) }
    }
    fn not_a_member(&self) -> Result<()> {
        if self.member().is_some() && !self.may_rejoin() { Err(ClientError::NotAllowed("this device already belongs to an account; sign out first".into())) } else { Ok(()) }
    }
    /// The old membership is of no more use, but its records and unsent changes are.
    pub(crate) fn may_rejoin(&self) -> bool {
        self.member().is_some() && matches!(self.phase(), Phase::AccessEnded | Phase::LogChanged)
    }

    // ---- connecting an agent ----

    /// Creates a key and a pairing request. Returns the code (XXXX-XXXX-XXXX-XXXX) to show the user.
    pub async fn begin_connect(&self) -> Result<String> {
        self.not_a_member()?;
        let secret = PrincipalSecret::generate();
        let code = crypto::pairing_code(&secret.sign_public(), &secret.kem_public());
        let code_prefix = crypto::pairing_prefix(&code).ok_or_else(|| ClientError::Other("the pairing code could not be made".into()))?;
        let request = PairingRequest { code_prefix, name: self.own_name()?, sign_public: secret.sign_public(), kem_public: secret.kem_public() };
        let made: PairingCreated = self.api()?.json(Call::new(Method::POST, "/pairings"), Some(&request)).await?;
        let join = Join {
            pairing: made.pairing,
            poll_secret: made.poll_secret,
            expires_at: made.expires_at,
            secret: BASE64_URL_SAFE_NO_PAD.encode(Zeroizing::new(secret.to_bytes())),
            code: code.clone(),
            server_url: self.server_url().ok_or_else(|| ClientError::Input("no server address was given".into()))?,
            name: self.own_name()?,
        };
        let json = Zeroizing::new(serde_json::to_vec(&join).map_err(|_| ClientError::Other("the pairing request cannot be stored".into()))?);
        if self.member().is_some() {
            self.with_db(|db| db::set_meta(db, "approval", None))?;
        }
        self.set_secret("join", &json)?;
        Ok(code)
    }
    fn pending(&self) -> Result<Option<Join>> {
        let Some(stored) = self.secret("join")? else { return Ok(None) };
        // One that cannot be read is as good as none.
        Ok(serde_json::from_slice(&stored).ok())
    }
    /// The code of a request that still waits, also after a restart: show it and call `wait_for_approval`.
    pub fn pending_join(&self) -> Result<Option<String>> {
        let join = self.pending()?.filter(|j| j.expires_at > now() && self.not_a_member().is_ok());
        if join.is_some() && self.approval()?.is_some() {
            return Ok(None);
        }
        Ok(join.map(|j| j.code.clone()))
    }
    /// Server address and name given when the request was made.
    pub(crate) fn pending_config(&self) -> Result<Option<(String, String)>> {
        Ok(self.pending()?.map(|j| (j.server_url.clone(), j.name.clone())))
    }
    /// Waits for the user's answer, up to the 10-minute limit; works after a restart.
    /// The connection stays unusable until it is confirmed.
    /// `cancel_join` ends the wait.
    pub async fn wait_for_approval(&self) -> Result<()> {
        let cancelled = self.cancelled.notified();
        tokio::pin!(cancelled);
        // Listens from here on, so a cancellation cannot fall between the check and the wait.
        cancelled.as_mut().enable();
        tokio::select! {
            biased;
            () = cancelled => Err(ClientError::Pairing("was cancelled".into())),
            result = self.poll_approval() => result,
        }
    }
    /// Forgets the pending request, and makes `wait_for_approval` return. Also undoes an approval that
    /// arrived at the same moment and is not confirmed. The server drops the request within 10 minutes.
    pub fn cancel_join(&self) -> Result<()> {
        {
            let _one = lock(&self.joining);
            self.remove_secret("join")?;
            if self.member().is_some() {
                self.with_db(|db| db::set_meta(db, "approval", None))?;
            }
        }
        self.cancelled.notify_waiters();
        if self.member().is_some_and(|m| !m.confirmed) { self.erase() } else { Ok(()) }
    }
    async fn poll_approval(&self) -> Result<()> {
        let join = self.pending()?.ok_or_else(|| ClientError::Pairing("was never made".into()))?;
        if self.server_url().as_ref() != Some(&join.server_url) {
            return Err(ClientError::Pairing("was made on another server; start again".into()));
        }
        let over = |why: &str| {
            self.remove_secret("join")?;
            Err(ClientError::Pairing(why.into()))
        };
        if self.approval()?.is_some() {
            return Ok(());
        }
        loop {
            let call = Call { poll_secret: Some(&join.poll_secret), ..Call::new(Method::GET, Route::id("/pairings/", &join.pairing, "")) };
            match self.api()?.json::<PairingStatus>(call, None::<&()>).await {
                Ok(PairingStatus::Approved { approval }) => {
                    {
                        let _one = lock(&self.joining);
                        if self.pending()?.is_none_or(|now| now.pairing != join.pairing) {
                            return Err(ClientError::Pairing("was cancelled".into()));
                        }
                        let approved = Approved::check(&join, &approval)?;
                        match self.member() {
                            None => {
                                self.adopt(approved, &approval)?;
                                self.remove_secret("join")?;
                            }
                            // The records here belong to one account. They never move to another one.
                            Some(me) if me.account != approved.me.account => {
                                self.remove_secret("join")?;
                                return Err(ClientError::NotAllowed("this is another account; to use it here, first sign out and erase this device".into()));
                            }
                            // Nothing changes before the user has compared the six words.
                            Some(_) => {
                                let text = serde_json::to_string(&approval).map_err(|_| ClientError::Other("the approval cannot be stored".into()))?;
                                self.with_db(|db| db::set_meta(db, "approval", Some(&text)))?;
                            }
                        }
                    }
                    self.changed();
                    return Ok(());
                }
                Ok(PairingStatus::Declined) => return over("was declined"),
                Ok(PairingStatus::Expired) | Err(ClientError::NotFound) => return over("ran out of time"),
                Ok(PairingStatus::Waiting) | Err(ClientError::Offline) if now() < join.expires_at => tokio::time::sleep(Duration::from_millis(1500)).await,
                Ok(PairingStatus::Waiting) => return over("ran out of time"),
                Err(e) => return Err(e),
            }
        }
    }
    fn adopt(&self, approved: Approved, approval: &PairingApproval) -> Result<()> {
        let Approved { me, ring, manifest } = approved;
        let text = serde_json::to_string(&approval.manifest).map_err(|_| ClientError::Other("the account state cannot be stored".into()))?;
        let principal = me.principal.clone();
        self.become_member(me, false, |tx| {
            tx.execute("INSERT INTO certs (principal, cert) VALUES (?1, ?2)", params![principal, approval.cert.cert])?;
            for w in approval.wrapped_keys.iter().filter(|w| w.principal == principal && w.purpose != "account") {
                tx.execute("INSERT OR IGNORE INTO wraps (purpose, sealed) VALUES (?1, ?2)", params![w.purpose, w.sealed])?;
            }
            tx.execute("INSERT INTO manifests (epoch, hash) VALUES (?1, ?2)", params![manifest.epoch, crypto::manifest_hash(&approval.manifest)])?;
            db::set_meta(tx, "manifest", Some(&text))?;
            Ok(ring)
        })
    }
    /// An approval to join again that waits for the user to compare the words.
    pub(crate) fn has_approval(&self) -> bool {
        self.approval().is_ok_and(|a| a.is_some())
    }
    fn approval(&self) -> Result<Option<(Join, PairingApproval)>> {
        if self.member().is_none() {
            return Ok(None);
        }
        let Some(text) = self.with_db(|db| db::meta(db, "approval"))? else { return Ok(None) };
        Ok(self.pending()?.zip(serde_json::from_str(&text).ok()))
    }
    /// Six words that name the account. The user reads them on the phone and types them into the agent, which
    /// never gets them from here.
    pub fn fingerprint(&self) -> Option<String> {
        self.member().filter(|m| !m.is_agent()).map(|m| crypto::account_fingerprint(&m.account_sign_public))
    }
    /// Turns an approval that the user has just confirmed into the membership of this agent.
    async fn join_again(&self) -> Result<()> {
        let _online = self.online.lock().await;
        let _one = lock(&self.joining);
        let Some((join, approval)) = self.approval()? else { return Ok(()) };
        let mut approved = Approved::check(&join, &approval)?;
        approved.me.confirmed = true;
        self.adopt(approved, &approval)?;
        self.remove_secret("join")
    }
    /// Compares the six words the user read on the approving device. `Input`: a typing slip, try again.
    /// `Pairing`: they do not match, and the connection was erased. When they match, syncs.
    pub async fn confirm_connection(&self, words: &str) -> Result<Status> {
        let me = self.member().ok_or(ClientError::SignedOut)?;
        let typed: Vec<String> = words.split(|c: char| !c.is_alphabetic()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
        if typed.len() != 6 {
            return Err(ClientError::Input(format!("type the six words that the approving device shows; this is {}", typed.len())));
        }
        if let Some(n) = typed.iter().position(|w| bip39::Language::English.find_word(w).is_none()) {
            return Err(ClientError::Input(format!("word {} is not in the word list; check its spelling", n + 1)));
        }
        let again = self.approval()?;
        let key = again.as_ref().map_or(&me.account_sign_public, |(_, approval)| &approval.account_sign_public);
        let right = typed.join(" ") == crypto::account_fingerprint(key);
        if again.is_some() {
            if !right {
                // The old membership, and what it has not sent, stays.
                self.cancel_join()?;
                return Err(ClientError::Pairing("was cancelled, because the words do not match: this may not be the user's account".into()));
            }
            self.join_again().await?;
        } else if !right {
            self.disconnect().await?;
            return Err(ClientError::Pairing("was erased, because the words do not match: this may not be the user's account".into()));
        }
        self.confirmed().await?;
        self.status()
    }
    async fn confirmed(&self) -> Result<()> {
        self.mark_confirmed()?;
        self.changed();
        match self.sync().await {
            Ok(_) | Err(ClientError::Offline) => Ok(()),
            Err(e) => Err(e),
        }
    }
    /// For agents. Erases every local record and key. The server keeps the agent until the user ends its access.
    pub async fn disconnect(&self) -> Result<()> {
        let _one = self.online.lock().await;
        self.erase()
    }
    /// Sends what is waiting, ends the access of this device and erases it. When the first two are not possible,
    /// nothing is erased, unless the user agreed to `lose_unsent`.
    pub async fn sign_out(&self, lose_unsent: bool) -> Result<()> {
        let _one = self.online.lock().await;
        if let Some(me) = self.member() {
            me.device_key()?;
            let ended = self.end_own_access(&me).await;
            if !lose_unsent {
                ended?;
            }
        }
        self.erase()
    }
    async fn end_own_access(&self, me: &Me) -> Result<()> {
        let sent = self.sync_locked(me).await;
        let status = self.sync_status();
        if status.waiting > 0 || status.conflicts > 0 {
            sent?;
            return Err(ClientError::NotAllowed("some changes are only on this phone".into()));
        }
        // Its access is over already, and everything had been sent.
        if self.phase() == Phase::AccessEnded {
            return Ok(());
        }
        sent?;
        self.replace(me, |c| c.principal == me.principal).await
    }
    /// Closes the account for everyone at once; the server erases it on the date returned, in 7 days. The
    /// records on this device stay. Needs a fresh passkey.
    pub async fn delete_account(&self) -> Result<i64> {
        let fresh = self.fresh()?;
        let _one = self.online.lock().await;
        // A second try gets the same date.
        let AccountClosing { erase_at } = self.protected(&fresh, Method::DELETE, "/account", None::<&()>).await?;
        self.set_phase(Phase::Closing { erase_at })?;
        Ok(erase_at)
    }
    /// Ends the deletion and lets this device in. Needs a fresh passkey.
    pub async fn keep_account(&self) -> Result<()> {
        let fresh = self.fresh()?;
        let _one = self.online.lock().await;
        self.protected::<serde::de::IgnoredAny>(&fresh, Method::DELETE, "/account/deletion", None::<&()>).await?;
        self.set_phase(Phase::Open)?;
        self.enter(&fresh).await?;
        self.changed();
        Ok(())
    }

    // ---- agents of the user ----

    /// Accepts QR text or a typed code. Fails unless the keys behind it give exactly this code.
    pub async fn preview_pairing(&self, code: &str) -> Result<PairingPreview> {
        self.me()?.device_key()?;
        let typed = crypto::normalize_pairing_code(code).ok_or_else(|| ClientError::Input("a code has 16 letters and digits; check it".into()))?;
        let prefix = crypto::pairing_prefix(&typed).ok_or_else(|| ClientError::Input("check the code".into()))?;
        let found: Vec<Listed> = self.authed(Method::GET, "/pairings", &[("prefix", &prefix)], None::<&()>).await?;
        if found.is_empty() {
            return Err(ClientError::Pairing("was not found; it may have run out of time".into()));
        }
        let fits = |r: &PairingRequest| crypto::pairing_code_matches(&typed, &r.sign_public, &r.kem_public);
        let Some(Listed { pairing, request }) = found.into_iter().find(|l| fits(&l.request)) else {
            return Err(ClientError::NotAllowed("the keys behind this request do not match the code".into()));
        };
        let preview = PairingPreview {
            pairing: pairing.clone(),
            name: shown_name(&request.name),
            code: crypto::pairing_code(&request.sign_public, &request.kem_public),
        };
        lock(&self.previews).insert(pairing, request);
        Ok(preview)
    }
    pub async fn approve_pairing(&self, pairing: &str, grants: &[AgentGrant], expires_at: Option<i64>) -> Result<()> {
        let me = self.me()?;
        let key = me.device_key()?;
        // Exactly the keys that matched the code. The request is not fetched again.
        let request = lock(&self.previews).get(pairing).cloned().ok_or_else(|| ClientError::NotAllowed("check the code again first".into()))?;
        let access = |g: &AgentGrant| if g.can_propose { Access::ReadAndPropose } else { Access::Read };
        let grants: Vec<Grant> = grants.iter().map(|g| Grant { collection: db::word(g.collection), access: access(g) }).collect();
        let mut names: Vec<_> = grants.iter().map(|g| &g.collection).collect();
        names.sort();
        names.dedup();
        if names.len() != grants.len() || grants.is_empty() {
            return Err(ClientError::Input("choose at least one collection, and each only once".into()));
        }
        if expires_at.is_some_and(|at| at <= now()) {
            return Err(ClientError::Input("the end of access must be in the future".into()));
        }
        let name = shown_name(&request.name);
        let _one = self.online.lock().await;
        self.change_account(&me, Target::Pairing(pairing), |at| {
            let cert = PrincipalCert {
                account: me.account.clone(),
                principal: new_id(),
                kind: PrincipalKind::Agent,
                name: name.clone(),
                sign_public: request.sign_public.clone(),
                kem_public: request.kem_public.clone(),
                grants: grants.clone(),
                issued_at: now(),
                expires_at,
            };
            Ok(Change { certs: vec![key.sign_cert(&cert)], wrapped_keys: at.ring.wrap_for(key, &cert)?, ring: at.ring.clone(), ..Default::default() })
        })
        .await?;
        lock(&self.previews).remove(pairing);
        self.changed();
        Ok(())
    }
    pub async fn decline_pairing(&self, pairing: &str) -> Result<()> {
        self.me()?.device_key()?;
        self.authed_bytes(Method::POST, Route::id("/pairings/", pairing, "/decline"), &[], Payload::None).await?;
        lock(&self.previews).remove(pairing);
        Ok(())
    }

    /// Ends the access of an agent and replaces every key it could read. What it already read cannot be
    /// taken back.
    pub async fn end_agent_access(&self, agent: &str) -> Result<()> {
        let me = self.me()?;
        let _one = self.online.lock().await;
        self.replace(&me, |c| c.principal == agent && c.kind == PrincipalKind::Agent).await?;
        self.changed();
        // Waiting versions are sealed again under the new keys.
        match self.sync_locked(&me).await {
            Err(ClientError::Offline) => Ok(()),
            r => r,
        }
    }
    pub(crate) async fn replace(&self, me: &Me, target: impl Fn(&PrincipalCert) -> bool) -> Result<()> {
        let key = me.device_key()?;
        self.change_account(me, Target::Account, |at| {
            let (all, valid) = self.with_db(|db| {
                let all = db::certs(db)?;
                let mut valid = Vec::new();
                for c in &all {
                    if db::revoked_after(db, &c.principal)?.is_none() {
                        valid.push(c.clone());
                    }
                }
                Ok((all, valid))
            })?;
            let (gone, stay): (Vec<_>, Vec<_>) = valid.into_iter().partition(&target);
            if gone.is_empty() {
                // Already revoked, by an earlier try or another device.
                return if all.iter().any(&target) { Ok(Change { ring: at.ring.clone(), ..Default::default() }) } else { Err(ClientError::NotFound) };
            }
            let leaves = gone.iter().any(|g| g.principal == me.principal);
            if leaves && self.with_db(|db| db::meta(db, "bad_copies"))?.is_some() {
                return Err(ClientError::NotAllowed("a new phone could not open some of the account's encryption keys, and this one can".into()));
            }
            end_access(key, &me.account, &gone, at.head, &stay, at.ring)
        })
        .await
    }

    /// Verifies the current state, builds the next one on it and sends it. When another device was
    /// faster, all of it is done again with new keys. The caller holds `online`.
    async fn change_account(&self, me: &Me, target: Target<'_>, build: impl Fn(&Now) -> Result<Change>) -> Result<()> {
        let key = me.device_key()?;
        for _ in 0..TRIES {
            let (state, manifest) = self.refresh_account(me).await?;
            // Also checks that the log holds what the current state says.
            self.pull(me).await?;
            // The log can lead to a newer state than the one just loaded. Signing on top of the old one
            // would make a second state with a number that exists already.
            if self.with_db(|db| known_manifest(db))?.as_ref() != Some(&state.manifest) {
                continue;
            }
            let head = self.with_db(|db| db::head(db))?;
            let ring = read(&self.ring);
            let change = build(&Now { head: &head, ring: &ring })?;
            if change.certs.is_empty() && change.revocations.is_empty() && change.wrapped_keys.is_empty() {
                return Ok(());
            }
            let next = NextState {
                current: &state.manifest,
                manifest: &manifest,
                certs: state.certs.iter().chain(&change.certs).cloned().collect(),
                revocations: state.revocations.iter().chain(&change.revocations).cloned().collect(),
                ring: &change.ring,
                head,
            };
            let signed = next.sign(key);
            let leaves = change.revocations.iter().filter_map(|r| crypto::verify_revocation(&me.account_sign_public, r).ok()).any(|r| r.principal == me.principal);
            let sent = match target {
                Target::Account => {
                    let update = AccountUpdate { certs: change.certs, revocations: change.revocations, wrapped_keys: change.wrapped_keys, manifest: signed };
                    self.authed::<AccountState>(Method::POST, "/account/update", &[], Some(&update)).await.map(Some)
                }
                Target::Pairing(id) => {
                    let cert = change.certs.into_iter().next().ok_or_else(|| ClientError::Other("nothing to approve".into()))?;
                    let approval = PairingApproval { account_sign_public: me.account_sign_public.clone(), cert, wrapped_keys: change.wrapped_keys, manifest: signed };
                    self.authed::<Option<Value>>(Method::POST, Route::id("/pairings/", id, "/approve"), &[], Some(&approval)).await.map(|_| None)
                }
            };
            match sent {
                // This device has no more keys.
                Ok(_) if leaves => return Ok(()),
                Ok(Some(after)) => return self.absorb(me, &after).map(|_| ()),
                Ok(None) => return self.refresh_account(me).await.map(|_| ()),
                Err(ClientError::Conflict) => {}
                Err(e) => return Err(e),
            }
        }
        Err(busy())
    }
}

/// Revokes `gone` from a log position on, and replaces every key that they could read for those who `stay`.
fn end_access(key: &AccountKey, account: &str, gone: &[PrincipalCert], (log_seq, log_hash): &(u64, String), stay: &[PrincipalCert], ring: &Keyring) -> Result<Change> {
    let mut change = Change { ring: ring.clone(), ..Default::default() };
    let mut fresh = Keyring::default();
    for collection in COLLECTIONS.iter().filter(|c| gone.iter().any(|g| db::may_read(g, c))) {
        let version = ring.latest(collection).map_or(1, |(v, _)| v + 1);
        let new = CollectionKey::generate();
        fresh.add(collection, version, new.clone());
        change.ring.add(collection, version, new);
    }
    for g in gone {
        let r = Revocation { account: account.into(), principal: g.principal.clone(), revoked_at: now(), log_seq: *log_seq, log_hash: log_hash.clone() };
        change.revocations.push(key.sign_revocation(&r));
    }
    for c in stay.iter().filter(|c| c.expires_at.is_none_or(|e| e > now())) {
        change.wrapped_keys.extend(fresh.wrap_for(key, c)?);
    }
    change.wrapped_keys.extend(fresh.account_copies(key, account)?);
    Ok(change)
}
/// Everyone in a verified account state, and where the access of some of them ended.
pub(crate) fn principals(state: &AccountState, sign_public: &str) -> Result<(Vec<PrincipalCert>, BTreeMap<String, Revocation>)> {
    let malformed = |_| tampered("the account state is malformed");
    let certs = state.certs.iter().map(|c| crypto::verify_cert(sign_public, c)).collect::<std::result::Result<_, _>>().map_err(malformed)?;
    let mut revocations = BTreeMap::new();
    for r in &state.revocations {
        let r = crypto::verify_revocation(sign_public, r).map_err(malformed)?;
        revocations.insert(r.principal.clone(), r);
    }
    Ok((certs, revocations))
}
/// The highest generation of the account key that this phone has opened.
pub(crate) fn generation(db: &rusqlite::Connection) -> Result<u64> {
    Ok(db::meta_i64(db, "generation")?.and_then(|g| u64::try_from(g).ok()).unwrap_or(0))
}
/// An approval that fits together.
struct Approved {
    me: Me,
    ring: Keyring,
    manifest: Manifest,
}
impl Approved {
    /// Everything in the approval comes through the server. It must fit together and belong to our
    /// own keys. That it is the right account, only the user can tell, by the six words.
    fn check(join: &Join, approval: &PairingApproval) -> Result<Self> {
        let bad = |m: &str| ClientError::Integrity(format!("the approval is not genuine: {m}"));
        let secret = unb64(&join.secret).map(Zeroizing::new).and_then(|s| <[u8; 64]>::try_from(s.as_slice()).ok()).map(PrincipalSecret::from_bytes);
        let secret = secret.ok_or_else(|| ClientError::Pairing("cannot be read; start again".into()))?;
        let sign_public = &approval.account_sign_public;
        let manifest = crypto::verify_signed_manifest(sign_public, &approval.manifest).map_err(|_| bad("the account state is not signed"))?;
        let cert = crypto::verify_cert(sign_public, &approval.cert).map_err(|_| bad("the certificate is not signed"))?;
        if cert.sign_public != secret.sign_public() || cert.kem_public != secret.kem_public() || cert.kind != PrincipalKind::Agent {
            return Err(bad("the certificate is for other keys"));
        }
        if cert.account != manifest.account || cert.principal == crypto::ACCOUNT_PRINCIPAL || !manifest.certs.contains(&crypto::cert_hash(&approval.cert)) {
            return Err(bad("the certificate does not fit the account"));
        }
        let mine = || approval.wrapped_keys.iter().filter(|w| w.principal == cert.principal);
        let ring = Keyring::open(&cert.account, sign_public, &secret, mine());
        ring.check(&manifest, |c| db::may_read(&cert, c))?;
        let me = Me { account: cert.account.clone(), principal: cert.principal.clone(), kind: cert.kind, account_sign_public: sign_public.clone(), secret, account_key: None, confirmed: false };
        Ok(Self { me, ring, manifest })
    }
}
fn no_room(e: ClientError) -> ClientError {
    match e {
        ClientError::Conflict => ClientError::NotAllowed("the account has too many passkeys, or it has this one already".into()),
        e => e,
    }
}
fn busy() -> ClientError {
    ClientError::Other("the account keeps changing, or this was already answered; try again".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_prf_output_never_reaches_the_server() {
        let secret = BASE64_URL_SAFE_NO_PAD.encode([7; 32]);
        for place in ["clientExtensionResults", "extensions"] {
            let json = json!({ "id": "abc", place: { "prf": { "enabled": true, "results": { "first": secret, "second": secret } }, "hmacGetSecret": { "output1": secret } } });
            let (sent, id, output) = take_prf(&json.to_string()).unwrap();
            assert_eq!(id, "abc");
            assert_eq!(output.unwrap().as_slice(), [7; 32]);
            assert!(!sent.to_string().contains(&secret));
            assert_eq!(sent[place]["prf"]["enabled"], true);
        }
        assert!(take_prf(r#"{"id":"a"}"#).unwrap().2.is_none());
    }

    #[test]
    fn passkey_options_ask_for_prf() {
        let inner = json!({ "challenge": "x", "extensions": { "credProps": true } });
        for options in [inner.clone(), json!({ "publicKey": inner })] {
            let request = passkey_request(PasskeyStart { ceremony: "c".into(), options }).unwrap();
            let value: Value = serde_json::from_str(&request.options_json).unwrap();
            assert_eq!(value["challenge"], "x");
            assert_eq!(value["extensions"]["credProps"], true);
            assert_eq!(value["extensions"]["prf"]["eval"]["first"], "YW5hbW5lc2lzL3ByZi92MQ");
        }
        for extensions in [json!("x"), json!(null), json!([1]), json!(7)] {
            let request = passkey_request(PasskeyStart { ceremony: "c".into(), options: json!({ "extensions": extensions }) }).unwrap();
            assert!(request.options_json.contains("YW5hbW5lc2lzL3ByZi92MQ"));
        }
        for options in [json!("x"), json!(null), json!({ "publicKey": 1 }), json!([])] {
            assert!(passkey_request(PasskeyStart { ceremony: "c".into(), options }).is_err());
        }
    }

    #[test]
    fn a_passkey_is_fresh_for_five_minutes() {
        let dir = tempfile::tempdir().unwrap();
        let config = crate::Config { data_dir: dir.path().into(), server_url: Some("https://x.example".into()), name: None };
        let client = Client::open(config, std::sync::Arc::new(crate::MemorySecureStore::default())).unwrap();
        assert!(matches!(client.fresh(), Err(ClientError::PasskeyNeeded)));
        let session = Session { token: "t".into(), account: "a".into(), principal: None, expires_at: i64::MAX };
        let mut fresh = client.remember(session, Passkey { id: "p".into(), output: Zeroizing::new(vec![7; 32]) });
        assert!(client.fresh().is_ok());
        // Whatever the server said about its session.
        fresh.since = Instant::now().checked_sub(FRESH).unwrap();
        *lock(&client.fresh) = Some(fresh.clone());
        assert!(matches!(client.fresh(), Err(ClientError::PasskeyNeeded)));
        assert!(client.holding().is_ok(), "a hold lasts as long as it is used");
        let long = Instant::now().checked_sub(HOLDS).unwrap();
        for (since, used) in [(fresh.since, fresh.since), (long, fresh.used)] {
            *lock(&client.fresh) = Some(Fresh { since, used, ..fresh.clone() });
            assert!(matches!(client.holding(), Err(ClientError::PasskeyNeeded)));
        }
        assert!(lock(&client.fresh).is_none(), "the output is not kept any longer");
    }
}
