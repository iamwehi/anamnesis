//! HTTP to our server. Tokens and bodies never reach an error message.
use crate::{ClientError, Result};
use crate::types::Phase;
use anamnesis_protocol::{ApiError, ClosingError};
use reqwest::{Method, StatusCode, Url};
use serde::{Serialize, de::DeserializeOwned};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    base: String,
}

/// https only, except for a server on this machine, or on the host of an Android emulator in debug builds.
pub fn check_url(url: &str) -> Result<String> {
    let bad = |m: &str| ClientError::Input(format!("the server address {m}"));
    let parsed = Url::parse(url.trim()).map_err(|_| bad("is not valid"))?;
    let host = parsed.host_str().unwrap_or_default();
    let ip = host.trim_matches(['[', ']']).parse::<std::net::IpAddr>();
    let local = host == "localhost" || ip.is_ok_and(|ip| ip.is_loopback()) || (cfg!(debug_assertions) && host == "10.0.2.2");
    if !(parsed.scheme() == "https" || (parsed.scheme() == "http" && local)) {
        return Err(bad("must start with https://"));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() || parsed.query().is_some() || parsed.fragment().is_some() {
        return Err(bad("must not contain a password, query or fragment"));
    }
    Ok(parsed.as_str().trim_end_matches('/').to_owned())
}

/// A path on our server. The only place where IDs enter a URL: some come from agents, and one such as
/// "../account" would turn a harmless request into another one.
#[derive(Clone, Copy)]
pub struct Route<'a> {
    before: &'static str,
    id: Option<&'a str>,
    after: &'static str,
    /// What the ID must look like.
    fits: fn(&str) -> bool,
}
impl From<&'static str> for Route<'_> {
    fn from(before: &'static str) -> Self {
        Self { before, id: None, after: "", fits: is_id }
    }
}
impl<'a> Route<'a> {
    pub fn id(before: &'static str, id: &'a str, after: &'static str) -> Self {
        Self { before, id: Some(id), after, fits: is_id }
    }
    /// The server names passkeys by the authenticator's own ID, which is not a UUID.
    pub fn passkey(id: &'a str) -> Self {
        Self { before: "/passkeys/", id: Some(id), after: "", fits: is_credential_id }
    }
    fn text(&self) -> Result<String> {
        match self.id {
            Some(id) if !(self.fits)(id) => Err(ClientError::Integrity("an ID is malformed".into())),
            id => Ok(format!("{}{}{}", self.before, id.unwrap_or_default(), self.after)),
        }
    }
}
/// Base64url of at most 1023 bytes, the limit of WebAuthn, with some room.
fn is_credential_id(id: &str) -> bool {
    (1..=1400).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
/// A lowercase UUID with hyphens, and nothing else.
pub fn is_id(id: &str) -> bool {
    uuid::Uuid::try_parse(id).is_ok_and(|u| u.hyphenated().to_string() == id)
}

pub struct Call<'a> {
    pub method: Method,
    pub route: Route<'a>,
    pub query: &'a [(&'a str, &'a str)],
    pub token: Option<&'a str>,
    pub poll_secret: Option<&'a str>,
}
impl<'a> Call<'a> {
    pub fn new(method: Method, route: impl Into<Route<'a>>) -> Self {
        Self { method, route: route.into(), query: &[], token: None, poll_secret: None }
    }
}
#[derive(Clone)]
pub enum Payload<'a> {
    None,
    Json(&'a serde_json::Value),
    Bytes(&'a [u8]),
}

/// A failed request, and what it says about the whole account.
pub struct Refusal {
    pub error: ClientError,
    pub phase: Option<Phase>,
}
impl From<ClientError> for Refusal {
    fn from(error: ClientError) -> Self {
        Self { error, phase: None }
    }
}
impl From<Refusal> for ClientError {
    fn from(r: Refusal) -> Self {
        r.error
    }
}

enum Answer {
    Done(Vec<u8>),
    Busy,
}

impl Api {
    pub fn new(base: &str) -> Result<Self> {
        let failed = |_| ClientError::Other("TLS could not be set up".into());
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let tls = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(failed)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let http = reqwest::Client::builder()
            .tls_backend_preconfigured(tls)
            // A redirect could send the token elsewhere.
            .redirect(reqwest::redirect::Policy::none())
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .build()
            .map_err(|_| ClientError::Other("the HTTP client could not be set up".into()))?;
        Ok(Self { http, base: check_url(base)? })
    }
    pub async fn bytes(&self, call: Call<'_>, payload: Payload<'_>) -> Result<Vec<u8>> {
        Ok(self.try_bytes(call, payload).await?)
    }
    pub async fn try_bytes(&self, call: Call<'_>, payload: Payload<'_>) -> std::result::Result<Vec<u8>, Refusal> {
        // Another change to the account is running. This one was not looked at yet, so it can be sent again.
        for wait in [200, 400, 800, 1600] {
            match self.once(&call, &payload).await? {
                Answer::Done(body) => return Ok(body),
                Answer::Busy => tokio::time::sleep(Duration::from_millis(wait)).await,
            }
        }
        match self.once(&call, &payload).await? {
            Answer::Done(body) => Ok(body),
            Answer::Busy => Err(ClientError::NotAllowed("the account is busy; try again in a moment".into()).into()),
        }
    }
    async fn once(&self, call: &Call<'_>, payload: &Payload<'_>) -> std::result::Result<Answer, Refusal> {
        let mut req = self.http.request(call.method.clone(), format!("{}/v1{}", self.base, call.route.text()?)).query(call.query);
        if let Some(t) = call.token {
            req = req.bearer_auth(t);
        }
        if let Some(s) = call.poll_secret {
            req = req.header("X-Poll-Secret", s);
        }
        req = match payload {
            Payload::None => req,
            Payload::Json(v) => req.json(v),
            Payload::Bytes(b) => req.header("Content-Type", "application/octet-stream").body(b.to_vec()),
        };
        let reply = req.send().await.map_err(|_| ClientError::Offline)?;
        let status = reply.status();
        let body = reply.bytes().await.map_err(|_| ClientError::Offline)?;
        if status.is_success() {
            return Ok(Answer::Done(body.into()));
        }
        let code = serde_json::from_slice::<ApiError>(&body).map(|e| e.code).unwrap_or_default();
        if status == StatusCode::CONFLICT && code == "account_busy" {
            return Ok(Answer::Busy);
        }
        let message = explain(&code).map_or_else(|| format!("the server refused this (HTTP {})", status.as_u16()), Into::into);
        let phase = match code.as_str() {
            "account_frozen" => Some(Phase::Frozen),
            "account_closing" => serde_json::from_slice::<ClosingError>(&body).ok().map(|e| Phase::Closing { erase_at: e.erase_at }),
            // Only in answer to a sign-in with this device's own key. The last one: the account is gone.
            "principal_revoked" | "principal_expired" | "sign_in_failed" => Some(Phase::AccessEnded),
            _ => None,
        };
        let error = match status {
            StatusCode::UNAUTHORIZED => ClientError::SignedOut,
            StatusCode::NOT_FOUND | StatusCode::GONE => ClientError::NotFound,
            // Trying again would not help.
            StatusCode::CONFLICT if code == "too_many_key_versions" => ClientError::NotAllowed(message),
            StatusCode::CONFLICT => ClientError::Conflict,
            StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE | StatusCode::GATEWAY_TIMEOUT => ClientError::Offline,
            s if s.is_client_error() => ClientError::NotAllowed(message),
            _ => ClientError::Other(message),
        };
        Err(Refusal { error, phase })
    }
    pub async fn json<T: DeserializeOwned>(&self, call: Call<'_>, body: Option<&impl Serialize>) -> Result<T> {
        Ok(self.try_json(call, body).await?)
    }
    pub async fn try_json<T: DeserializeOwned>(&self, call: Call<'_>, body: Option<&impl Serialize>) -> std::result::Result<T, Refusal> {
        let value = body.map(serde_json::to_value).transpose().map_err(|_| ClientError::Other("the request cannot be encoded".into()))?;
        Ok(parse(&self.try_bytes(call, value.as_ref().map_or(Payload::None, Payload::Json)).await?)?)
    }
}
/// Our own words for the server's error codes. Its text is never repeated: an agent could take it for
/// advice from this program, and the server is not trusted.
fn explain(code: &str) -> Option<&'static str> {
    Some(match code {
        "not_allowed" => "this device or agent may not do that",
        "not_granted" | "key_not_granted" => "this collection was not granted",
        "account_frozen" => "the account is frozen until someone with the recovery words continues or lifts it",
        "account_closing" => "the account is being deleted; the recovery words can cancel that",
        "rate_limited" => "too many requests; try again later",
        "storage_full" => "the account's storage is full",
        "too_large" => "it is too large",
        "too_many_principals" => "the account has too many devices and agents; revoke unused ones first",
        "too_many_key_versions" => "this account's keys were replaced too often; no more access can be ended",
        "recovery_fixed" => "the recovery words of an account cannot be changed",
        "recent_sign_in_required" => "first sign in with your passkey again",
        "ceremony_expired" => "this passkey request was used or ran out of time; start again",
        "passkey_refused" => "the passkey could not be registered",
        "passkey_not_discoverable" => "this passkey could not be found again at sign-in; use another one",
        "timeout" => "the request took too long; try again",
        "duplicate_item" => "the change holds something twice",
        "bad_name" => "the server does not accept this name",
        "internal" => "the server failed; try again later",
        _ => return None,
    })
}
pub fn parse<T: DeserializeOwned>(reply: &[u8]) -> Result<T> {
    serde_json::from_slice(if reply.is_empty() { b"null" } else { reply }).map_err(|_| ClientError::Other("the server's answer cannot be read".into()))
}

#[cfg(test)]
mod tests {
    use super::{Route, check_url, is_id};
    #[test]
    fn only_ids_enter_a_path() {
        let id = "0f8fad5b-d9cb-469f-a165-70867728950e";
        assert_eq!(Route::id("/pairings/", id, "/approve").text().unwrap(), format!("/pairings/{id}/approve"));
        let upper = id.to_uppercase();
        let braces = format!("{{{id}}}");
        for bad in ["", "..", "../account", "%2e%2e%2faccount", "a", "account", "?x", "#", &upper, &braces, &id.replace('-', ""), &format!("{id}/.."), &format!("{id}\n")] {
            assert!(!is_id(bad) && Route::id("/blobs/", bad, "").text().is_err(), "{bad}");
        }
    }
    #[test]
    fn only_credential_ids_enter_the_passkey_path() {
        assert_eq!(Route::passkey("Ab_-9").text().unwrap(), "/passkeys/Ab_-9");
        for bad in ["", ".", "..", "a/b", "a?b", "a#b", "a%2f", "a=", "a b", "ä", &"a".repeat(1401)] {
            assert!(Route::passkey(bad).text().is_err(), "{bad}");
        }
    }
    #[test]
    fn only_https_or_this_machine() {
        for ok in ["https://a.example", "https://a.example:8443/base/", "http://localhost:8080", "http://127.0.0.1:1", "http://[::1]:1"] {
            assert!(check_url(ok).is_ok(), "{ok}");
        }
        for bad in ["http://a.example", "http://127.0.0.1.evil.example", "http://localhost.evil.example", "ftp://localhost", "https://u:p@a.example", "http://192.168.1.2", "nonsense", ""] {
            assert!(check_url(bad).is_err(), "{bad}");
        }
        assert_eq!(check_url("http://10.0.2.2:8080").is_ok(), cfg!(debug_assertions));
        assert_eq!(check_url("https://a.example/").unwrap(), "https://a.example");
    }
}
