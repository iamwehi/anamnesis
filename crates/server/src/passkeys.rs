//! Section 9.2. A passkey proves here only that its owner is present; its PRF output, which opens the account key,
//! never reaches the server. Ceremonies and tickets live in memory, like nonces.
use crate::{
    Failure, Kind, Request, Response, Server,
    storage::{PasskeyRow, Result, Storage, Tx},
};
use hl_account::{Account, UnlockerKind};
use hl_crypto::{Hash, request, sha256};
use hl_schema::{Read, base64url, cbor};
use serde_json::{Value as Json, json};
use std::{
    collections::HashMap,
    sync::{Mutex, PoisonError},
};
use webauthn_rs::{
    Webauthn, WebauthnBuilder,
    prelude::{
        DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential, RegisterPublicKeyCredential,
        Url, Uuid,
    },
};

/// A phone may ask twice for a fingerprint, and a new account is made in between.
const REGISTRATION: u64 = 3600;
const SIGN_IN: u64 = 5 * 60;
/// More are refused until old ones expire, so that nobody fills the memory.
const MAX: usize = 20_000;

/// The domain that passkeys belong to. It can never change after launch.
#[derive(Clone, Debug)]
pub struct RelyingParty {
    pub id: String,
    /// `https://…`, and `android:apk-key-hash:…` for Android apps.
    pub origins: Vec<String>,
    /// `TEAMID.bundle` of each iOS app.
    pub apple_apps: Vec<String>,
    /// Package name and SHA-256 fingerprints of its certificates.
    pub android_app: Option<(String, Vec<[u8; 32]>)>,
}

impl RelyingParty {
    /// For development and tests.
    pub fn localhost() -> Self {
        let origins = vec!["http://localhost".into()];
        Self { id: "localhost".into(), origins, apple_apps: vec![], android_app: None }
    }
    pub fn is_valid(&self) -> bool {
        self.webauthn().is_some()
    }
    pub(crate) fn webauthn(&self) -> Option<Webauthn> {
        let android = self.android_app.iter().flat_map(|(_, certificates)| certificates);
        let android = android.map(|c| format!("android:apk-key-hash:{}", base64url::encode(c)));
        let mut origins = self.origins.iter().cloned().chain(android).map(|o| Url::parse(&o));
        let first = origins.next()?.ok()?;
        let mut builder = WebauthnBuilder::new(&self.id, &first).ok()?.rp_name("Health vault");
        // A development server may listen anywhere on this machine.
        builder = builder.allow_any_port(self.id == "localhost");
        for origin in origins {
            builder = builder.append_allowed_origin(&origin.ok()?);
        }
        builder.build().ok()
    }
    /// The files by which Apple and Android know that the app belongs to the domain.
    pub(crate) fn association(&self, path: &str) -> Option<Json> {
        match path {
            "/.well-known/apple-app-site-association" if !self.apple_apps.is_empty() => {
                Some(json!({"webcredentials": {"apps": self.apple_apps}}))
            }
            "/.well-known/assetlinks.json" => {
                let (package, certificates) = self.android_app.as_ref()?;
                let colons = |c: &[u8; 32]| c.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(":");
                Some(json!([{
                    "relation": ["delegate_permission/common.get_login_creds"],
                    "target": {
                        "namespace": "android_app",
                        "package_name": package,
                        "sha256_cert_fingerprints": certificates.iter().map(colons).collect::<Vec<_>>(),
                    },
                }]))
            }
            _ => None,
        }
    }
}

enum Ceremony {
    Register { state: Box<PasskeyRegistration>, user: [u8; 32] },
    SignIn(Box<DiscoverableAuthentication>),
}

#[derive(Default)]
struct Open {
    ceremonies: HashMap<[u8; 16], (u64, Ceremony)>,
    /// By hash: which passkey of which account signed in, and until when the ticket is good.
    tickets: HashMap<Hash, (u64, Hash, Vec<u8>)>,
}
#[derive(Default)]
pub(crate) struct Ceremonies(Mutex<Open>);

impl Ceremonies {
    fn with<T>(&self, now: u64, f: impl FnOnce(&mut Open) -> T) -> T {
        let mut open = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if open.ceremonies.len() + open.tickets.len() >= MAX {
            open.ceremonies.retain(|_, (until, _)| *until > now);
            open.tickets.retain(|_, (until, ..)| *until > now);
        }
        f(&mut open)
    }
    fn begin(&self, now: u64, until: u64, ceremony: Ceremony) -> Result<[u8; 16]> {
        let id = random()?;
        self.with(now, |open| {
            if open.ceremonies.len() >= MAX {
                return Err(Failure::new(503, "busy"));
            }
            open.ceremonies.insert(id, (until, ceremony));
            Ok(id)
        })
    }
    /// Each works once, whatever comes of it.
    fn take(&self, now: u64, id: &[u8; 16]) -> Result<Ceremony> {
        let found = self.with(now, |open| open.ceremonies.remove(id)).filter(|(until, _)| *until > now);
        found.map(|(_, c)| c).ok_or(Failure::bad("ceremony_expired"))
    }
    fn valid(&self, now: u64, ticket: &[u8], account: &Hash, credential: &[u8]) -> bool {
        self.with(now, |open| {
            let t = open.tickets.get(&sha256(ticket));
            t.is_some_and(|(until, a, c)| *until > now && a == account && c == credential)
        })
    }
    pub(crate) fn spend(&self, now: u64, ticket: &[u8]) {
        self.with(now, |open| open.tickets.remove(&sha256(ticket)));
    }
}

fn random<const N: usize>() -> Result<[u8; N]> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|_| Failure::storage("no random numbers"))?;
    Ok(out)
}

fn json(value: &Json) -> Response {
    Response { status: 200, kind: Kind::Json, body: value.to_string().into() }
}

/// What the platform's passkey call takes, with the PRF extension of section 9.2.
fn options(ceremony: [u8; 16], challenge: impl serde::Serialize, change: impl FnOnce(&mut Json)) -> Result<Response> {
    let mut all = serde_json::to_value(challenge).map_err(|_| Failure::storage("passkey options"))?;
    let mut options = all.get_mut("publicKey").map(Json::take).ok_or_else(|| Failure::storage("passkey options"))?;
    options["extensions"] = json!({"prf": {"eval": {"first": base64url::encode(&sha256(b"hl/v1/prf"))}}});
    change(&mut options);
    Ok(json(&json!({"ceremony": hex::encode(ceremony), "options": options})))
}

fn body(r: &Request) -> Result<([u8; 16], Json, Json)> {
    let mut v: Json = serde_json::from_slice(&r.body).map_err(|_| Failure::bad("malformed"))?;
    let id = v["ceremony"].as_str().ok_or(Failure::bad("malformed"))?;
    let id = crate::api::fixed(id)?;
    let credential = v["credential"].take();
    // The PRF output opens the account. A client that sends it has a mistake that must be noticed at once.
    let results = ["clientExtensionResults", "extensions"].into_iter().filter_map(|k| credential.get(k));
    let outputs = ["/prf/results", "/hmacGetSecret", "/hmac_get_secret"];
    if results.into_iter().any(|r| outputs.iter().any(|p| r.pointer(p).is_some_and(|v| !v.is_null()))) {
        return Err(Failure::bad("prf_output_sent"));
    }
    Ok((id, credential, v))
}

/// Drops what a provider says about its maker. Nobody asked for it, and a broken certificate in it, as Samsung Pass
/// sends, would make the check fail. The key is then as trusted as one without attestation, which is always accepted.
fn without_attestation(credential: &mut Json) {
    use ciborium::Value as Cbor;
    let Some(Json::String(object)) = credential.pointer_mut("/response/attestationObject") else { return };
    let read = base64url::decode(object).and_then(|b| ciborium::from_reader::<Cbor, _>(&b[..]).ok());
    // What cannot be read is refused by the check that follows.
    let Some(Cbor::Map(mut fields)) = read else { return };
    for (name, value) in &mut fields {
        match name.as_text() {
            Some("fmt") => *value = Cbor::Text("none".into()),
            Some("attStmt") => *value = Cbor::Map(vec![]),
            _ => {}
        }
    }
    let mut out = Vec::new();
    if ciborium::into_writer(&Cbor::Map(fields), &mut out).is_ok() {
        *object = base64url::encode(&out);
    }
}
/// The passkey as it is stored, without a model or certificates of the phone.
fn stored(passkey: &Passkey, proof: &str) -> Result<String> {
    let wrong = || Failure::storage("a passkey");
    let mut value = serde_json::to_value(passkey).map_err(|_| wrong())?;
    let fields = value.get_mut("cred").and_then(Json::as_object_mut).ok_or_else(wrong)?;
    fields.insert("attestation".into(), json!({"data": "None", "metadata": "None"}));
    fields.insert("attestation_format".into(), "none".into());
    fields.insert("transports".into(), Json::Null);
    Ok(json!({"passkey": value, "proof": proof}).to_string())
}

impl<S: Storage> Server<S> {
    fn webauthn(&self) -> Result<&Webauthn> {
        self.webauthn.as_ref().ok_or(Failure::new(404, "no_passkeys"))
    }

    /// For a new account this comes before the account exists, so it needs none.
    pub(crate) async fn passkey_options(&self, tx: &mut S::Tx, r: &Request) -> Result<Response> {
        self.anonymous(r)?;
        let mut existing = Vec::new();
        if r.signature.is_some() {
            let who = self.who(tx, r).await?.id();
            existing = tx.passkeys_of(&who).await?;
        }
        let existing = existing.into_iter().map(|p| p.credential_id).collect();
        let user: [u8; 32] = random()?;
        let (challenge, state) = self
            .webauthn()?
            .start_passkey_registration(Uuid::from_bytes(random()?), "Health vault", "Health vault", Some(existing))
            .map_err(|_| Failure::storage("starting a passkey"))?;
        let now = self.now();
        let id = self.ceremonies.begin(now, now + REGISTRATION, Ceremony::Register { state: state.into(), user })?;
        options(id, challenge, |o| {
            o["user"]["id"] = base64url::encode(&user).into();
            o["authenticatorSelection"] =
                json!({"residentKey": "required", "requireResidentKey": true, "userVerification": "required"});
        })
    }

    /// Only for a passkey that already is an unlocker of the account: what can sign in can also open.
    pub(crate) async fn add_passkey(&self, tx: &mut S::Tx, account: &Account, r: &Request) -> Result<Response> {
        let (id, mut credential, rest) = body(r)?;
        let proof = crate::api::fixed(rest["proof"].as_str().unwrap_or_default())?;
        // The answer to an earlier try was lost.
        if let Some(known) = credential["rawId"].as_str().and_then(base64url::decode)
            && tx.passkey(&known).await?.is_some_and(|p| p.account == account.id)
        {
            return Ok(Response::ok());
        }
        let Ceremony::Register { state, user } = self.ceremonies.take(self.now(), &id)? else {
            return Err(Failure::bad("ceremony_expired"));
        };
        without_attestation(&mut credential);
        let refused = || Failure::bad("passkey_refused");
        let credential: RegisterPublicKeyCredential = serde_json::from_value(credential).map_err(|_| refused())?;
        if credential.extensions.cred_props.as_ref().and_then(|p| p.rk) == Some(false) {
            return Err(Failure::bad("passkey_not_discoverable"));
        }
        let passkey = self.webauthn()?.finish_passkey_registration(&credential, &state).map_err(|_| refused())?;
        let credential_id = passkey.cred_id().to_vec();
        tx.lock_account(&account.id).await?;
        let now = self.account(tx, &account.id).await?.ok_or(Failure::not_found())?;
        let unlocker = now.unlockers.iter().find(|u| u.credential_id.as_ref() == Some(&credential_id));
        let unlocker = unlocker.ok_or(Failure::conflict("not_an_unlocker"))?;
        request::check_passkey(&unlocker.sign_pk, &account.id, &proof).map_err(|_| Failure::bad("proof"))?;
        if tx.passkey(&credential_id).await?.is_some() {
            return Err(Failure::conflict("exists"));
        }
        let data = stored(&passkey, &hex::encode(proof))?;
        tx.add_passkey(&PasskeyRow { credential_id, account: account.id, user_id: user.to_vec(), data }).await?;
        Ok(Response::ok())
    }

    pub(crate) fn signin_options(&self, r: &Request) -> Result<Response> {
        self.anonymous(r)?;
        let started = self.webauthn()?.start_discoverable_authentication();
        let (challenge, state) = started.map_err(|_| Failure::storage("starting a sign-in"))?;
        let now = self.now();
        let id = self.ceremonies.begin(now, now + SIGN_IN, Ceremony::SignIn(state.into()))?;
        options(id, challenge, |o| o["userVerification"] = "required".into())
    }

    /// Answers with the account log, and a ticket for adding one device to it.
    pub(crate) async fn signin(&self, tx: &mut S::Tx, r: &Request) -> Result<Response> {
        self.anonymous(r)?;
        let (id, credential, _) = body(r)?;
        // One answer for an unknown passkey and a bad signature.
        let refused = || Failure::new(401, "sign_in_failed");
        let Ceremony::SignIn(state) = self.ceremonies.take(self.now(), &id)? else {
            return Err(Failure::bad("ceremony_expired"));
        };
        let credential: PublicKeyCredential = serde_json::from_value(credential).map_err(|_| refused())?;
        let row = tx.passkey(credential.get_credential_id()).await?.ok_or_else(refused)?;
        // Providers may leave out the user ID only if the passkey was asked for by name.
        if credential.get_user_unique_id() != Some(&row.user_id[..]) {
            return Err(refused());
        }
        let wrong = |_| Failure::storage("a passkey");
        let data: Json = serde_json::from_str(&row.data).map_err(wrong)?;
        let mut passkey: Passkey = serde_json::from_value(data["passkey"].clone()).map_err(wrong)?;
        let proof = data["proof"].as_str().unwrap_or_default();
        let result = self.webauthn()?.finish_discoverable_authentication_v2(&credential, *state, &passkey);
        let result = result.map_err(|_| refused())?;
        if !result.user_verified() || tx.is_deleted(&row.account).await? {
            return Err(refused());
        }
        passkey.update_credential(&result);
        tx.set_passkey_data(&row.credential_id, &stored(&passkey, proof)?).await?;
        let log = tx.account_log(&row.account, 0).await?.ok_or_else(refused)?;
        let ticket: [u8; 32] = random()?;
        let now = self.now();
        self.ceremonies.with(now, |open| {
            open.tickets.insert(sha256(&ticket), (now + SIGN_IN, row.account, row.credential_id.clone()))
        });
        Ok(Response::cbor(&cbor::map([
            ("account", cbor::bytes(row.account)),
            ("log", crate::api::log_value(&log)),
            ("proof", cbor::bytes(crate::api::fixed::<64>(proof)?)),
            ("ticket", cbor::bytes(ticket)),
        ])))
    }

    /// The key of a passkey is as good as the PRF output it comes from. So it is accepted for one thing only, adding a
    /// device, and only right after the passkey itself was used. Returns the ticket to spend.
    pub(crate) fn check_ticket(&self, account: &Account, r: &Request) -> Result<Option<Vec<u8>>> {
        let signer = r.signature.and_then(|s| account.unlocker(&s.key));
        let Some(u) = signer.filter(|u| u.kind == UnlockerKind::Passkey) else { return Ok(None) };
        let ticket = cbor::decode(&r.body).ok().and_then(|b| Some(b.get("ticket")?.as_bytes()?.clone()));
        let credential = u.credential_id.as_deref().unwrap_or_default();
        let fits = |t: &Vec<u8>| self.ceremonies.valid(self.now(), t, &account.id, credential);
        let adds = || {
            let (_, entries) = crate::api::admin_entries(&r.body).ok()?;
            let [entry] = &entries[..] else { return None };
            let entry = entry.open().ok()?;
            let kind = entry.payload.get("unlocker")?.get("kind")?.as_text()?;
            Some(entry.operation == "add_unlocker" && kind == UnlockerKind::Device.as_str())
        };
        let adds = r.method == "POST" && r.path == "/v1/account/log" && adds() == Some(true);
        match ticket.filter(fits) {
            Some(t) if adds => Ok(Some(t)),
            _ => Err(Failure::new(401, "ticket")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_prf_input_is_the_vector_of_the_specification() {
        assert_eq!(
            hex::encode(sha256(b"hl/v1/prf")),
            "3c8bbeeae800a81086a318584bf2b515c2c1151db0086657e3773fdc3f68f115"
        );
    }
}
