//! Sign-up, sign-in, unlocking, joining, approving and revoking.
use crate::{
    Client,
    client::*,
    db,
    http::*,
    keys::*,
    sync::{NextState, absorb_state, known_manifest, recovery_pin, verify_state},
    types::*,
};
use anamnesis_crypto::{self as crypto, AccountKey, CollectionKey, PrincipalSecret};
use anamnesis_protocol::{Access, AccountPhase, AccountSetup, AccountState, AccountStatus, AccountUpdate, Grant, Manifest, PairingApproval, PairingCreated, PairingRequest, PairingStatus, PasskeyFinish, PasskeyStart, PrfWrap, PrincipalCert, PrincipalKind, Revocation, Session, SignedCert, SignedManifest, SignedRevocation, WrappedKey};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use reqwest::Method;
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::time::Duration;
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
    kind: PrincipalKind,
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
    prf_wraps: Vec<PrfWrap>,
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
type PrfOutput = (String, Secret);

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
pub(crate) fn recovery_cert(account: &str, keys: &PrincipalSecret) -> PrincipalCert {
    new_cert(account, recovery_id(&keys.sign_public()), PrincipalKind::Recovery, RECOVERY_NAME, keys)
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
    extensions["prf"] = json!({ "eval": { "first": BASE64_URL_SAFE_NO_PAD.encode(PRF_SALT) } });
    Ok(PasskeyRequest { ceremony: start.ceremony, options_json: options.to_string() })
}

impl Client {
    // ---- passkeys ----

    pub async fn begin_sign_up(&self) -> Result<PasskeyRequest> {
        self.not_a_member()?;
        passkey_request(self.api()?.json(Call::new(Method::POST, "/passkey/register/start"), None::<&()>).await?)
    }
    /// Makes the account. The recovery words exist nowhere else: show them before anything else.
    pub async fn finish_sign_up(&self, ceremony: &str, credential_json: &str) -> Result<NewAccount> {
        self.not_a_member()?;
        let name = self.own_name()?;
        let (credential, credential_id, prf) = take_prf(credential_json)?;
        let api = self.api()?;
        let session: Session = api.json(Call::new(Method::POST, "/passkey/register/finish"), Some(&PasskeyFinish { ceremony: ceremony.into(), credential })).await?;
        let account = session.account.clone();

        let key = AccountKey::generate();
        let sign_public = key.sign_public();
        let secret = PrincipalSecret::generate();
        let (words, recovery) = crypto::new_recovery_key();
        let words = Zeroizing::new(words);
        let ring = Keyring::fresh();
        let device = new_cert(&account, new_id(), PrincipalKind::Device, &name, &secret);
        let spare = recovery_cert(&account, &recovery);

        let mut wrapped_keys = vec![wrap_account_key(&key, &device)?, self_wrap(&recovery, &spare, &key)?];
        wrapped_keys.extend(ring.wrap_for(&key, &device)?);
        wrapped_keys.extend(ring.account_copies(&key, &account)?);
        let certs = vec![key.sign_cert(&device), key.sign_cert(&spare)];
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
        let prf_wraps = prf_wrap(&account, &key, prf.map(|p| (credential_id, p)).as_ref())?;
        let setup = AccountSetup { account_sign_public: sign_public.clone(), certs, wrapped_keys, prf_wraps, manifest };

        let call = |method| Call { token: Some(&session.token), ..Call::new(method, "/account") };
        let mut result: Result<AccountState> = api.json(call(Method::PUT), Some(&setup)).await;
        if matches!(result, Err(ClientError::Offline)) {
            result = api.json(call(Method::PUT), Some(&setup)).await;
        }
        if matches!(result, Err(ClientError::Conflict)) {
            // The first try got through and only its answer was lost.
            result = api.json(call(Method::GET), None::<&()>).await;
        }
        let state = result?;
        let me = Me { account, principal: device.principal, kind: PrincipalKind::Device, account_sign_public: sign_public.clone(), secret, account_key: Some(key), confirmed: true };
        self.become_member(me.clone(), |tx| Ok(absorb_state(tx, &me, &state)?.1))?;
        self.changed();
        Ok(NewAccount { recovery_words: words.to_string(), fingerprint: crypto::account_fingerprint(&sign_public) })
    }

    pub async fn begin_sign_in(&self) -> Result<PasskeyRequest> {
        passkey_request(self.api()?.json(Call::new(Method::POST, "/passkey/login/start"), None::<&()>).await?)
    }
    /// `Ready` when the passkey gave a PRF result that opens the account; otherwise `SignedInLocked`.
    pub async fn finish_sign_in(&self, ceremony: &str, credential_json: &str) -> Result<State> {
        let (credential, credential_id, prf) = take_prf(credential_json)?;
        if self.may_rejoin() {
            return Err(ClientError::NotAllowed("scan this device again, or use the recovery words".into()));
        }
        let api = self.api()?;
        let session: Session = self.heard(api.try_json(Call::new(Method::POST, "/passkey/login/finish"), Some(&PasskeyFinish { ceremony: ceremony.into(), credential })).await)?;
        let prf = prf.map(|p| (credential_id, p));
        if let Some(me) = self.member() {
            if me.account != session.account {
                return Err(ClientError::NotAllowed("that passkey is for another account; sign out first".into()));
            }
            if let Some(prf) = prf.filter(|_| me.confirmed) {
                self.add_prf(&me, &prf).await?;
            }
            return Ok(self.state());
        }
        let state: AccountState = match api.json(Call { token: Some(&session.token), ..Call::new(Method::GET, "/account") }, None::<&()>).await {
            Err(ClientError::NotFound) => return Err(ClientError::NotAllowed("sign-up was not finished with this passkey; sign up again".into())),
            r => r?,
        };
        self.save_session(&session)?;
        let key = prf.as_ref().and_then(|(id, output)| {
            let wrap = state.prf_wraps.iter().find(|w| w.credential_id == *id)?;
            crypto::prf_unwrap(&session.account, output, wrap).ok()
        });
        *lock(&self.prf) = prf;
        if let Some(key) = key {
            self.enrol(&session, key, state, None).await?;
        }
        self.changed();
        Ok(self.state())
    }
    /// Lets this passkey open the account next time.
    pub async fn begin_add_passkey(&self) -> Result<PasskeyRequest> {
        self.me()?.device_key()?;
        passkey_request(self.authed(Method::POST, "/passkey/add/start", &[], None::<&()>).await.map_err(no_room)?)
    }
    /// Adds a passkey to this account. True when it can also open the account on a new device; when
    /// false, that still happens at the first sign-in with it here that gives a PRF result.
    pub async fn finish_add_passkey(&self, ceremony: &str, credential_json: &str) -> Result<bool> {
        let me = self.me()?;
        me.device_key()?;
        let (credential, credential_id, prf) = take_prf(credential_json)?;
        let finish = PasskeyFinish { ceremony: ceremony.into(), credential };
        self.authed::<serde::de::IgnoredAny>(Method::POST, "/passkey/add/finish", &[], Some(&finish)).await.map_err(no_room)?;
        let Some(prf) = prf else { return Ok(false) };
        match self.add_prf(&me, &(credential_id, prf)).await {
            Ok(()) => Ok(true),
            // The passkey was added all the same, so this is not a failure to repeat.
            Err(ClientError::Offline) => Ok(false),
            Err(e) => Err(e),
        }
    }
    pub async fn passkeys(&self) -> Result<Vec<PasskeyInfo>> {
        let me = self.me()?;
        me.device_key()?;
        let _one = self.online.lock().await;
        let (state, _) = self.refresh_account(&me).await?;
        let all: Vec<anamnesis_protocol::PasskeyInfo> = self.authed(Method::GET, "/passkeys", &[], None::<&()>).await?;
        let unlocks = |id: &str| state.prf_wraps.iter().any(|w| w.credential_id == id);
        Ok(all.into_iter().map(|p| PasskeyInfo { unlocks: unlocks(&p.id), name: shown_name(&p.name), id: p.id, created_at: p.created_at, last_used_at: p.last_used_at }).collect())
    }
    /// Ends the sign-ins of this passkey and removes its copy of the account key. The last one may go
    /// too: the devices and the recovery words still open the account.
    pub async fn remove_passkey(&self, id: &str) -> Result<()> {
        self.me()?.device_key()?;
        self.authed_bytes(Method::DELETE, Route::passkey(id), &[], Payload::None).await?;
        Ok(())
    }
    async fn add_prf(&self, me: &Me, prf: &PrfOutput) -> Result<()> {
        let _one = self.online.lock().await;
        let (state, _) = self.refresh_account(me).await?;
        if state.prf_wraps.iter().any(|w| w.credential_id == prf.0) {
            return Ok(());
        }
        let key = me.device_key()?;
        self.change_account(me, Target::Account, |at| Ok(Change { prf_wraps: prf_wrap(&me.account, key, Some(prf))?, ring: at.ring.clone(), ..Default::default() })).await
    }

    /// A session of the recovery key, the only one that works while the account is frozen or closing.
    pub(crate) async fn recovery_login(&self, recovery: &PrincipalSecret) -> Result<Session> {
        let session = self.key_login(&recovery_id(&recovery.sign_public()), recovery).await.map_err(|r| match r.error {
            ClientError::SignedOut => wrong_words(),
            e => e,
        })?;
        if self.member().is_some_and(|me| me.account != session.account) {
            return Err(ClientError::NotAllowed("these recovery words belong to another account".into()));
        }
        Ok(session)
    }
    fn require_open(&self, status: &AccountStatus) -> Result<()> {
        let (phase, why) = match (status.state, status.erase_at) {
            (AccountPhase::Active, _) => return Ok(()),
            (AccountPhase::Closing, Some(erase_at)) => (Phase::Closing { erase_at }, "the account is being deleted; cancel that first"),
            _ => (Phase::Frozen, "the account is frozen; continue with replacing the keys, or lift the freeze"),
        };
        self.set_phase(phase)?;
        Err(ClientError::NotAllowed(why.into()))
    }
    /// Works after a passkey sign-in and, when the passkey is lost, without one.
    pub async fn unlock_with_recovery(&self, words: &str) -> Result<()> {
        self.not_a_member()?;
        let recovery = recovery_from(words)?;
        let id = recovery_id(&recovery.sign_public());
        let session = match self.session()?.filter(|s| s.principal.is_none() && s.expires_at > now() + 60_000) {
            Some(s) => s,
            None => self.recovery_login(&recovery).await?,
        };
        let status: AccountStatus = self.api()?.json(Call { token: Some(&session.token), ..Call::new(Method::GET, "/account/status") }, None::<&()>).await?;
        self.require_open(&status)?;
        let state: AccountState = self.api()?.json(Call { token: Some(&session.token), ..Call::new(Method::GET, "/account") }, None::<&()>).await?;
        let sealed = state.wrapped_keys.iter().find(|w| w.principal == id && w.purpose == "account").ok_or_else(wrong_words)?;
        let key = recovery.self_unwrap_key(&session.account, sealed).map_err(|_| wrong_words())?;
        self.enrol(&session, AccountKey::from_bytes(key), state, Some(recovery_pin(&recovery_cert(&session.account, &recovery)))).await?;
        self.changed();
        Ok(())
    }

    /// Adds this device to an account whose key was just unlocked.
    /// `recovery`: the recovery key, when the user has just typed it.
    pub(crate) async fn enrol(&self, session: &Session, key: AccountKey, mut state: AccountState, mut recovery: Option<String>) -> Result<()> {
        let name = self.own_name()?;
        let api = self.api()?;
        let account = &session.account;
        let sign_public = key.sign_public();
        let mut known: Option<SignedManifest> = None;
        for _ in 0..TRIES {
            let manifest = verify_state(&state, account, &sign_public, known.as_ref(), &mut recovery)?;
            let ring = Keyring::open_account_copies(&key, account, &state.wrapped_keys);
            ring.check(&manifest, |_| true)?;

            let secret = PrincipalSecret::generate();
            let cert = new_cert(account, new_id(), PrincipalKind::Device, &name, &secret);
            let signed = key.sign_cert(&cert);
            let mut wrapped_keys = vec![wrap_account_key(&key, &cert)?];
            wrapped_keys.extend(ring.wrap_for(&key, &cert)?);
            let next = NextState {
                current: &state.manifest,
                manifest: &manifest,
                certs: state.certs.iter().cloned().chain([signed.clone()]).collect(),
                revocations: state.revocations.clone(),
                ring: &ring,
                // This device has not read the log yet, so it repeats the last signed head.
                head: (manifest.log_seq, manifest.log_hash.clone()),
            };
            let prf_wraps = prf_wrap(account, &key, lock(&self.prf).as_ref())?;
            let update = AccountUpdate { certs: vec![signed], revocations: vec![], wrapped_keys, prf_wraps, manifest: next.sign(&key) };
            let call = |method, route: &'static str| Call { token: Some(&session.token), ..Call::new(method, route) };
            match api.json::<AccountState>(call(Method::POST, "/account/update"), Some(&update)).await {
                Ok(after) => {
                    verify_state(&after, account, &sign_public, Some(&state.manifest), &mut recovery)?;
                    let me = Me { account: account.clone(), principal: cert.principal, kind: PrincipalKind::Device, account_sign_public: sign_public, secret, account_key: Some(key), confirmed: true };
                    self.become_member(me.clone(), |tx| Ok(absorb_state(tx, &me, &after)?.1))?;
                    *lock(&self.prf) = None;
                    return Ok(());
                }
                Err(ClientError::Conflict) => {
                    known = Some(state.manifest);
                    state = api.json(call(Method::GET, "/account"), None::<&()>).await?;
                }
                Err(e) => return Err(e),
            }
        }
        Err(busy())
    }

    fn not_a_member(&self) -> Result<()> {
        if self.member().is_some() && !self.may_rejoin() { Err(ClientError::NotAllowed("this device already belongs to an account; sign out first".into())) } else { Ok(()) }
    }
    /// The old membership is of no more use, but its records and unsent changes are.
    pub(crate) fn may_rejoin(&self) -> bool {
        self.member().is_some() && matches!(self.phase(), Phase::AccessEnded | Phase::LogChanged)
    }

    // ---- joining an account ----

    /// For agents. Creates a key and a pairing request. Returns the code (XXXX-XXXX-XXXX-XXXX) to show the user.
    pub async fn begin_connect(&self) -> Result<String> {
        self.request_pairing(PrincipalKind::Agent).await
    }
    /// The same for a new device. The code is also the text of the QR code.
    pub async fn begin_join(&self) -> Result<String> {
        self.request_pairing(PrincipalKind::Device).await
    }
    async fn request_pairing(&self, kind: PrincipalKind) -> Result<String> {
        self.not_a_member()?;
        let secret = PrincipalSecret::generate();
        let code = crypto::pairing_code(kind, &secret.sign_public(), &secret.kem_public());
        let code_prefix = crypto::pairing_prefix(&code).ok_or_else(|| ClientError::Other("the pairing code could not be made".into()))?;
        let request = PairingRequest { code_prefix, kind, name: self.own_name()?, sign_public: secret.sign_public(), kem_public: secret.kem_public() };
        let made: PairingCreated = self.api()?.json(Call::new(Method::POST, "/pairings"), Some(&request)).await?;
        let join = Join {
            pairing: made.pairing,
            poll_secret: made.poll_secret,
            expires_at: made.expires_at,
            kind,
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
        self.become_member(me, |tx| {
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
    /// The six words of an approval that waits for `confirm_join`: of a new device, or of one that joins again.
    pub fn join_to_confirm(&self) -> Option<String> {
        let words = |key: &str| Some(crypto::account_fingerprint(key));
        match self.member() {
            Some(me) if !me.confirmed && !me.is_agent() => words(&me.account_sign_public),
            // An agent must ask the user, who reads them elsewhere.
            Some(me) if me.is_agent() => None,
            Some(_) => self.approval().ok()?.and_then(|(_, a)| words(&a.account_sign_public)),
            None => None,
        }
    }
    /// Six words that name the account, the same on every device. Agents never get them from here:
    /// the user must read them on the approving device.
    pub fn fingerprint(&self) -> Option<String> {
        self.member().filter(|m| !m.is_agent()).map(|m| crypto::account_fingerprint(&m.account_sign_public))
    }
    /// The user says that `fingerprint` is the same on the approving device. To refuse, call `disconnect`.
    pub async fn confirm_join(&self) -> Result<()> {
        self.join_again().await?;
        let me = self.member().ok_or(ClientError::SignedOut)?;
        me.device_key()?;
        self.confirmed().await
    }
    /// Turns an approval that the user has just confirmed into the membership of this device.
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
    /// Erases every local record and key. The server keeps this device or agent until another device revokes it.
    pub async fn disconnect(&self) -> Result<()> {
        let _one = self.online.lock().await;
        self.erase()
    }
    /// Closes the account for everyone at once; the server erases it on the date returned, in 7 days.
    /// This device keeps its records. Until then only the recovery words can cancel it. Also works
    /// right after a sign-in with only a passkey (`SignedInLocked`), for a user who lost everything else.
    pub async fn delete_account(&self) -> Result<i64> {
        if self.member().is_some() {
            self.me()?.device_key()?;
        }
        let _one = self.online.lock().await;
        let only_passkey = self.member().is_none() && self.session()?.is_some();
        let answer = match self.authed_bytes(Method::DELETE, "/account", &[], Payload::None).await {
            Err(ClientError::NotAllowed(_) | ClientError::SignedOut) if only_passkey && self.phase() == Phase::Open => {
                return Err(ClientError::NotAllowed("first sign in with your passkey again".into()));
            }
            // A second try gets the same date.
            Err(e) => match self.phase() {
                Phase::Closing { erase_at } => return Ok(erase_at),
                _ => return Err(e),
            },
            Ok(answer) => answer,
        };
        // An account that was never set up is gone at once, without a date.
        let erase_at = if answer.is_empty() { None } else { parse::<AccountStatus>(&answer)?.erase_at };
        let Some(erase_at) = erase_at else { return Ok(now()) };
        self.set_phase(Phase::Closing { erase_at })?;
        Ok(erase_at)
    }
    /// Erases the account on the server at once, and then this device if it belongs to it.
    pub async fn delete_account_now(&self, words: &str) -> Result<()> {
        let recovery = recovery_from(words)?;
        let _one = self.online.lock().await;
        let session = self.recovery_login(&recovery).await?;
        let call = Call { token: Some(&session.token), query: &[("now", "true")], ..Call::new(Method::DELETE, "/account") };
        self.api()?.bytes(call, Payload::None).await?;
        self.erase()
    }
    /// Opens the account again. After a theft, replace the keys instead: the thief still has them.
    pub async fn cancel_deletion(&self, words: &str) -> Result<()> {
        let recovery = recovery_from(words)?;
        let _one = self.online.lock().await;
        let session = self.recovery_login(&recovery).await?;
        self.api()?.bytes(Call { token: Some(&session.token), ..Call::new(Method::DELETE, "/account/deletion") }, Payload::None).await?;
        self.set_phase(Phase::Open)
    }

    // ---- approving and revoking ----

    /// Accepts QR text or a typed code. Fails unless the keys behind it give exactly this code.
    pub async fn preview_pairing(&self, code: &str) -> Result<PairingPreview> {
        self.me()?.device_key()?;
        let typed = crypto::normalize_pairing_code(code).ok_or_else(|| ClientError::Input("a code has 16 letters and digits; check it".into()))?;
        let prefix = crypto::pairing_prefix(&typed).ok_or_else(|| ClientError::Input("check the code".into()))?;
        let found: Vec<Listed> = self.authed(Method::GET, "/pairings", &[("prefix", &prefix)], None::<&()>).await?;
        if found.is_empty() {
            return Err(ClientError::Pairing("was not found; it may have run out of time".into()));
        }
        let fits = |r: &PairingRequest| r.kind != PrincipalKind::Recovery && crypto::pairing_code_matches(&typed, r.kind, &r.sign_public, &r.kem_public);
        let Some(Listed { pairing, request }) = found.into_iter().find(|l| fits(&l.request)) else {
            return Err(ClientError::NotAllowed("the keys behind this request do not match the code".into()));
        };
        let preview = PairingPreview {
            pairing: pairing.clone(),
            is_agent: request.kind == PrincipalKind::Agent,
            name: shown_name(&request.name),
            code: crypto::pairing_code(request.kind, &request.sign_public, &request.kem_public),
        };
        lock(&self.previews).insert(pairing, request);
        Ok(preview)
    }
    /// `grants` and `expires_at` apply to agents only.
    pub async fn approve_pairing(&self, pairing: &str, grants: &[AgentGrant], expires_at: Option<i64>) -> Result<()> {
        let me = self.me()?;
        let key = me.device_key()?;
        // Exactly the keys that matched the code. The request is not fetched again.
        let request = lock(&self.previews).get(pairing).cloned().ok_or_else(|| ClientError::NotAllowed("check the code again first".into()))?;
        let agent = request.kind == PrincipalKind::Agent;
        let grants = if agent {
            let access = |g: &AgentGrant| if g.can_propose { Access::ReadAndPropose } else { Access::Read };
            grants.iter().map(|g| Grant { collection: db::word(g.collection), access: access(g) }).collect()
        } else {
            full_grants()
        };
        let mut names: Vec<_> = grants.iter().map(|g| &g.collection).collect();
        names.sort();
        names.dedup();
        if names.len() != grants.len() || grants.is_empty() {
            return Err(ClientError::Input("choose at least one collection, and each only once".into()));
        }
        let expires_at = expires_at.filter(|_| agent);
        if expires_at.is_some_and(|at| at <= now()) {
            return Err(ClientError::Input("the end of access must be in the future".into()));
        }
        let name = shown_name(&request.name);
        let _one = self.online.lock().await;
        self.change_account(&me, Target::Pairing(pairing), |at| {
            let cert = PrincipalCert {
                account: me.account.clone(),
                principal: new_id(),
                kind: request.kind,
                name: name.clone(),
                sign_public: request.sign_public.clone(),
                kem_public: request.kem_public.clone(),
                grants: grants.clone(),
                issued_at: now(),
                expires_at,
            };
            let mut wrapped_keys = at.ring.wrap_for(key, &cert)?;
            if !agent {
                wrapped_keys.push(wrap_account_key(key, &cert)?);
            }
            Ok(Change { certs: vec![key.sign_cert(&cert)], wrapped_keys, ring: at.ring.clone(), ..Default::default() })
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

    /// Ends the access of a device or agent and replaces every key it could read. What it already
    /// read cannot be taken back.
    pub async fn revoke(&self, principal: &str) -> Result<()> {
        let me = self.me()?;
        if principal == me.principal {
            return Err(ClientError::NotAllowed("to remove this device, sign out, or revoke it from another device".into()));
        }
        let _one = self.online.lock().await;
        self.replace(&me, |c| c.principal == principal && c.kind != PrincipalKind::Recovery).await?;
        self.changed();
        // Waiting versions are sealed again under the new keys.
        match self.sync_locked(&me).await {
            Err(ClientError::Offline) => Ok(()),
            r => r,
        }
    }
    /// Deprecated: always fails. The recovery key is fixed when the account is made, because whoever
    /// steals a device could otherwise replace it and lock the user out.
    pub async fn replace_recovery_key(&self) -> Result<NewAccount> {
        self.me()?.device_key()?;
        Err(ClientError::NotAllowed("the recovery words of an account cannot be changed; keep the ones you wrote down".into()))
    }
    pub(crate) async fn replace(&self, me: &Me, target: impl Fn(&PrincipalCert) -> bool) -> Result<()> {
        let key = me.device_key()?;
        self.change_account(me, Target::Account, |at| {
            let mut change = Change { ring: at.ring.clone(), ..Default::default() };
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
                return if all.iter().any(&target) { Ok(change) } else { Err(ClientError::NotFound) };
            }
            let mut fresh = Keyring::default();
            for collection in COLLECTIONS.iter().filter(|c| gone.iter().any(|g| db::may_read(g, c))) {
                let version = at.ring.latest(collection).map_or(1, |(v, _)| v + 1);
                let new = CollectionKey::generate();
                fresh.add(collection, version, new.clone());
                change.ring.add(collection, version, new);
            }
            for g in &gone {
                let r = Revocation { account: me.account.clone(), principal: g.principal.clone(), revoked_at: now(), log_seq: at.head.0, log_hash: at.head.1.clone() };
                change.revocations.push(key.sign_revocation(&r));
            }
            // The recovery key opens the account key, and with it the account copies.
            for c in stay.iter().filter(|c| c.kind != PrincipalKind::Recovery && c.expires_at.is_none_or(|e| e > now())) {
                change.wrapped_keys.extend(fresh.wrap_for(key, c)?);
            }
            change.wrapped_keys.extend(fresh.account_copies(key, &me.account)?);
            Ok(change)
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
            if change.certs.is_empty() && change.revocations.is_empty() && change.wrapped_keys.is_empty() && change.prf_wraps.is_empty() {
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
            let sent = match target {
                Target::Account => {
                    let update = AccountUpdate { certs: change.certs, revocations: change.revocations, wrapped_keys: change.wrapped_keys, prf_wraps: change.prf_wraps, manifest: signed };
                    self.authed::<AccountState>(Method::POST, "/account/update", &[], Some(&update)).await.map(Some)
                }
                Target::Pairing(id) => {
                    let cert = change.certs.into_iter().next().ok_or_else(|| ClientError::Other("nothing to approve".into()))?;
                    let approval = PairingApproval { account_sign_public: me.account_sign_public.clone(), cert, wrapped_keys: change.wrapped_keys, manifest: signed };
                    self.authed::<Option<Value>>(Method::POST, Route::id("/pairings/", id, "/approve"), &[], Some(&approval)).await.map(|_| None)
                }
            };
            match sent {
                Ok(Some(after)) => return self.absorb(me, &after).map(|_| ()),
                Ok(None) => return self.refresh_account(me).await.map(|_| ()),
                Err(ClientError::Conflict) => {}
                Err(e) => return Err(e),
            }
        }
        Err(busy())
    }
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
        if cert.sign_public != secret.sign_public() || cert.kem_public != secret.kem_public() || cert.kind != join.kind {
            return Err(bad("the certificate is for other keys"));
        }
        if cert.account != manifest.account || cert.principal == crypto::ACCOUNT_PRINCIPAL || !manifest.certs.contains(&crypto::cert_hash(&approval.cert)) {
            return Err(bad("the certificate does not fit the account"));
        }
        let mine = || approval.wrapped_keys.iter().filter(|w| w.principal == cert.principal);
        let ring = Keyring::open(&cert.account, sign_public, &secret, mine());
        ring.check(&manifest, |c| db::may_read(&cert, c))?;
        let account_key = match cert.kind {
            PrincipalKind::Device => {
                let sealed = mine().find(|w| w.purpose == "account").ok_or_else(|| bad("the account key is missing"))?;
                let key = secret.unwrap_signed_key(&cert.account, sign_public, sealed).map_err(|_| bad("the account key cannot be opened"))?;
                let key = AccountKey::from_bytes(key);
                if key.sign_public() != *sign_public {
                    return Err(bad("the account key is another one"));
                }
                Some(key)
            }
            _ => None,
        };
        let me = Me { account: cert.account.clone(), principal: cert.principal.clone(), kind: cert.kind, account_sign_public: sign_public.clone(), secret, account_key, confirmed: false };
        Ok(Self { me, ring, manifest })
    }
}
fn no_room(e: ClientError) -> ClientError {
    match e {
        ClientError::Conflict => ClientError::NotAllowed("the account has too many passkeys, or it has this one already".into()),
        e => e,
    }
}
pub(crate) fn wrong_words() -> ClientError {
    ClientError::NotAllowed("this recovery key does not open the account".into())
}
pub(crate) fn recovery_from(words: &str) -> Result<PrincipalSecret> {
    crypto::recovery_from_words(words).map_err(|_| ClientError::Input("these are not 24 valid recovery words; check the spelling and the order".into()))
}
fn busy() -> ClientError {
    ClientError::Other("the account keeps changing, or this was already answered; try again".into())
}
pub(crate) fn self_wrap(secret: &PrincipalSecret, cert: &PrincipalCert, key: &AccountKey) -> Result<WrappedKey> {
    secret.self_wrap_key(&cert.account, &cert.principal, "account", &Zeroizing::new(key.to_bytes())).map_err(|_| ClientError::Integrity("a key cannot be sealed".into()))
}
fn prf_wrap(account: &str, key: &AccountKey, prf: Option<&PrfOutput>) -> Result<Vec<PrfWrap>> {
    let wrap = prf.map(|(id, output)| crypto::prf_wrap(account, id, output, key)).transpose();
    Ok(wrap.map_err(|_| ClientError::Integrity("the account key cannot be sealed".into()))?.into_iter().collect())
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
}
