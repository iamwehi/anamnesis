//! The relay to Tinfoil, section 12.2. It adds our API key and counts tokens. The bodies are sealed for an enclave that
//! the device has checked, so nothing here can read them.
use crate::{
    Failure, Request, Server,
    auth::Who,
    storage::{Result, Storage, Tx},
};
use axum::{
    body::Body,
    http::{HeaderMap, HeaderName, HeaderValue, Method, Request as HttpRequest, Response, StatusCode, Uri, header},
};
use bytes::Bytes;
use hl_crypto::Hash;
use http_body_util::{BodyExt, StreamBody};
use hyper_rustls::HttpsConnector;
use hyper_util::{
    client::legacy::{Client, connect::HttpConnector},
    rt::{TokioExecutor, TokioTimer},
};
use std::{sync::Arc, time::Duration};
use tokio::sync::mpsc;

const PATHS: [&str; 2] = ["v1/chat/completions", "v1/responses"];
const ATTESTATION: &str = ".well-known/tinfoil-attestation";
const ROUTER: &str = "router-attestation";
const ROUTER_SERVICE: &str = "atc.tinfoil.sh";
const MAX_ATTESTATION: usize = 16 << 20;
/// Of one account at one time. It also bounds by how much the last requests of a month can pass the cap.
const MAX_OPEN: usize = 4;
/// Longest silence of the enclave.
const SILENCE: Duration = Duration::from_secs(120);
const LONGEST: Duration = Duration::from_secs(15 * 60);

const ENCLAVE_URL: &str = "x-tinfoil-enclave-url";
const MODEL: HeaderName = HeaderName::from_static("x-tinfoil-model");
const MAX_OUTPUT: HeaderName = HeaderName::from_static("x-tinfoil-max-output-tokens");
const COUNT: HeaderName = HeaderName::from_static("x-tinfoil-completion-count");
const ASK_USAGE: HeaderName = HeaderName::from_static("x-tinfoil-request-usage-metrics");
const USAGE: HeaderName = HeaderName::from_static("x-tinfoil-usage-metrics");
const KEY: HeaderName = HeaderName::from_static("ehbp-encapsulated-key");
const NONCE: HeaderName = HeaderName::from_static("ehbp-response-nonce");
const ROUTER_HOST: HeaderName = HeaderName::from_static("tinfoil-router-host");

/// What an account may use. Until there is a merchant of record, everyone has this one.
#[derive(Clone, Copy)]
pub struct Plan {
    pub tokens_per_month: u64,
}

#[derive(Clone)]
pub struct Settings {
    pub api_key: String,
    /// `*` stands for letters, digits and hyphens. Our API key goes to these hosts, so never allow names under
    /// `tinfoil.sh` that Tinfoil's customers can get.
    pub hosts: Vec<String>,
    pub models: Vec<String>,
    pub max_output_tokens: u32,
    pub plan: Plan,
    /// For tests: every request goes to this plain address instead.
    #[doc(hidden)]
    pub instead: Option<std::net::SocketAddr>,
}
impl Settings {
    pub fn new(api_key: String) -> Self {
        Self {
            api_key,
            hosts: vec!["inference.tinfoil.sh".into(), "router-*.tinfoil.sh".into()],
            models: vec!["deepseek-v4-1-flash".into()],
            max_output_tokens: 8192,
            plan: Plan { tokens_per_month: 5_000_000 },
            instead: None,
        }
    }
}

pub(crate) struct Ai {
    settings: Settings,
    client: Client<HttpsConnector<HttpConnector>, Body>,
}

fn unreachable() -> Failure {
    Failure::new(502, "ai_unreachable")
}

impl Ai {
    /// `None` if TLS cannot be set up.
    pub fn new(settings: Settings) -> Option<Self> {
        let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
        let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
        let tls = rustls::ClientConfig::builder_with_provider(provider).with_safe_default_protocol_versions().ok()?;
        let tls = tls.with_root_certificates(roots).with_no_client_auth();
        let mut tcp = HttpConnector::new();
        tcp.enforce_http(false);
        tcp.set_connect_timeout(Some(Duration::from_secs(10)));
        let https = hyper_rustls::HttpsConnectorBuilder::new().with_tls_config(tls).https_or_http().enable_http1();
        let client =
            Client::builder(TokioExecutor::new()).pool_timer(TokioTimer::new()).build(https.wrap_connector(tcp));
        Some(Self { settings, client })
    }

    fn uri(&self, host: &str, path_and_query: &str) -> Result<Uri> {
        let (scheme, host) = match self.settings.instead {
            Some(address) => ("http", address.to_string()),
            None => ("https", host.to_owned()),
        };
        let uri = Uri::builder().scheme(scheme).authority(host).path_and_query(path_and_query).build();
        uri.map_err(|_| Failure::bad("path"))
    }

    async fn send(&self, request: HttpRequest<Body>) -> Result<Response<hyper::body::Incoming>> {
        let answer = tokio::time::timeout(SILENCE, self.client.request(request)).await;
        let answer = answer.map_err(|_| unreachable())?.map_err(|e| {
            tracing::warn!(connect = e.is_connect(), "the AI service did not answer");
            unreachable()
        })?;
        // Following one would send our key wherever it points.
        if answer.status().is_redirection() { Err(unreachable()) } else { Ok(answer) }
    }
}

fn host_matches(pattern: &str, host: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == host,
        Some((start, end)) => {
            let part = host.strip_prefix(start).and_then(|rest| rest.strip_suffix(end));
            part.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'))
        }
    }
}
/// Only a bare host name that is allowed: no port, no user, no path.
fn allowed(host: &str, hosts: &[String]) -> Result<String> {
    let plain = host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'-'));
    let ours = host.ends_with(".tinfoil.sh") && hosts.iter().any(|p| host_matches(p, host));
    if plain && ours { Ok(host.to_owned()) } else { Err(Failure::bad("enclave")) }
}

/// A header that is there twice counts as missing: we must not check one value while the enclave reads the other.
fn single(headers: &HeaderMap, name: impl header::AsHeaderName) -> Option<&str> {
    let mut values = headers.get_all(name).iter();
    let first = values.next()?;
    if values.next().is_some() { None } else { first.to_str().ok() }
}

/// EHBP: a length of 4 bytes, then so many bytes of ciphertext, and again. Readable text does not look like this.
fn is_sealed(mut body: &[u8]) -> bool {
    /// AES-GCM adds this to every chunk.
    const TAG: usize = 16;
    let mut any = false;
    while let Some((length, rest)) = body.split_first_chunk::<4>() {
        let length = u32::from_be_bytes(*length) as usize;
        if length != 0 && length < TAG || length > rest.len() {
            return false;
        }
        any |= length > 0;
        body = &rest[length..];
    }
    any && body.is_empty()
}

/// `prompt=67,completion=42,total=109,model=…`
fn total_tokens(headers: &HeaderMap) -> Option<u64> {
    let list = headers.get(USAGE)?.to_str().ok()?;
    let mut pairs = list.split(',').filter_map(|p| p.trim().split_once('='));
    pairs.find(|(name, _)| *name == "total")?.1.parse().ok()
}

fn is_nonce(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) struct Allowed {
    pub(crate) account: Hash,
    month: String,
}

impl<S: Storage> Server<S> {
    fn ai(&self) -> Result<&Ai> {
        self.ai.as_ref().ok_or(Failure::new(503, "ai_not_configured"))
    }

    /// The signature covers an empty body: the SDK seals the real one after the headers were made.
    pub(crate) async fn may_use_ai(&self, r: &Request) -> Result<Allowed> {
        let ai = self.ai()?;
        self.check_signature(r)?;
        let mut tx = self.storage.begin().await?;
        let month = i64::try_from(self.now()).ok().and_then(|s| jiff::Timestamp::from_second(s).ok());
        let month = month.unwrap_or_default().strftime("%Y-%m").to_string();
        let found = async {
            let Who::Account(account) = self.who(&mut tx, r).await? else {
                return Err(Failure::new(403, "not_for_apps"));
            };
            Ok((account.id, tx.add_usage(&account.id, &month, 0).await?))
        };
        let found = found.await;
        match &found {
            Ok(_) => tx.commit().await?,
            Err(_) => tx.rollback().await,
        }
        self.store_nonces().await?;
        let (account, used) = found?;
        if used >= ai.settings.plan.tokens_per_month {
            return Err(Failure::new(402, "ai_used_up"));
        }
        Ok(Allowed { account, month })
    }

    async fn count_tokens(&self, who: &Allowed, tokens: u64) {
        let done = async {
            let mut tx = self.storage.begin().await?;
            tx.add_usage(&who.account, &who.month, tokens).await?;
            tx.commit().await
        };
        if done.await.is_err() {
            tracing::error!(tokens, "used tokens were not counted");
        }
    }

    /// Runs to the end even if the client hangs up, because the enclave works and counts all the same.
    pub(crate) async fn ask_ai(
        self: Arc<Self>,
        who: Allowed,
        path: String,
        headers: HeaderMap,
        body: Bytes,
    ) -> Result<Response<Body>> {
        let (ai, headers) = (self.ai()?, &headers);
        if !PATHS.contains(&&*path) {
            return Err(Failure::not_found());
        }
        let origin = single(headers, ENCLAVE_URL).unwrap_or_default();
        let host = origin.strip_prefix("https://").map(|h| h.strip_suffix('/').unwrap_or(h));
        let host = allowed(host.unwrap_or_default(), &ai.settings.hosts)?;
        let model = single(headers, MODEL).filter(|m| ai.settings.models.iter().any(|a| a == m));
        let model = model.ok_or(Failure::bad("model"))?;
        // X25519, or X-Wing.
        let is_key =
            |k: &&str| matches!(k.len(), 64 | 2240) && k.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        let key = single(headers, KEY).filter(is_key).ok_or(Failure::bad("not_sealed"))?;
        if !is_sealed(&body) {
            return Err(Failure::bad("not_sealed"));
        }
        let limit = ai.settings.max_output_tokens;
        let asked = single(headers, MAX_OUTPUT).and_then(|v| v.parse::<u32>().ok()).filter(|n| *n > 0);
        let output = asked.unwrap_or(limit).min(limit);

        // Nothing else goes on: no signature, no address, no cookie.
        let mut up = HttpRequest::builder().method(Method::POST).uri(ai.uri(&host, &format!("/{path}"))?);
        let mut secret = HeaderValue::from_str(&format!("Bearer {}", ai.settings.api_key)).map_err(|_| {
            tracing::error!("the API key of the AI service cannot be sent in a header");
            unreachable()
        })?;
        secret.set_sensitive(true);
        for name in [header::CONTENT_TYPE, header::ACCEPT] {
            if let Some(value) = headers.get(&name) {
                up = up.header(name, value);
            }
        }
        up = up.header(header::AUTHORIZATION, secret).header(KEY, key).header(MODEL, model);
        up = up.header(MAX_OUTPUT, output).header(COUNT, 1).header(ASK_USAGE, "true").header(header::TE, "trailers");
        // If the enclave does not say how much it was, it counts as much as it can have been.
        let most = u64::from(output) + body.len() as u64;
        let request = up.body(Body::from(body)).map_err(|_| Failure::bad("header"))?;

        let open = crate::auth::Open::new(self.clone(), who.account, MAX_OPEN)?;
        let answer = ai.send(request).await?;
        let status = answer.status();
        let sealed = answer.headers().contains_key(NONCE);
        if !sealed && matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN | StatusCode::PAYMENT_REQUIRED)
        {
            // About our key, not about the user.
            tracing::error!(status = status.as_u16(), "the AI service refused our API key");
            return Err(unreachable());
        }
        let mut out = Response::builder().status(status).header(header::CACHE_CONTROL, "no-store");
        // `Trailer` announces them, and without it they would not be sent.
        for name in [NONCE, header::CONTENT_TYPE, header::RETRY_AFTER, header::TRAILER, USAGE] {
            for value in answer.headers().get_all(&name) {
                out = out.header(&name, value);
            }
        }
        // Asks nginx not to collect a streamed answer.
        out = out.header("x-accel-buffering", "no");

        let in_header = total_tokens(answer.headers());
        let (send, mut receive) = mpsc::channel::<std::io::Result<hyper::body::Frame<Bytes>>>(16);
        let server = self.clone();
        // On its own task, and to the end even if the client hangs up: only the end says how much was used.
        tokio::spawn(async move {
            let _open = open;
            let mut answer = answer.into_body();
            let mut used = in_header;
            let mut whole = false;
            let mut listening = true;
            let pass_on = async {
                loop {
                    let frame = match tokio::time::timeout(SILENCE, answer.frame()).await {
                        Ok(Some(Ok(frame))) => frame,
                        Ok(None) => {
                            whole = true;
                            break;
                        }
                        Ok(Some(Err(_))) | Err(_) => break,
                    };
                    used = frame.trailers_ref().and_then(total_tokens).or(used);
                    if listening {
                        let sent = tokio::time::timeout(SILENCE, send.send(Ok(frame))).await;
                        listening = matches!(sent, Ok(Ok(())));
                    }
                }
            };
            let _ = tokio::time::timeout(LONGEST, pass_on).await;
            if !whole {
                // An answer that was cut off must not look complete.
                let error = Err(std::io::Error::other("the answer was cut off"));
                let _ = tokio::time::timeout(SILENCE, send.send(error)).await;
            }
            drop(send);
            // A refusal that does not come from the enclave costs nothing.
            let tokens = used.unwrap_or(if status.is_success() { most } else { 0 });
            if tokens > 0 {
                server.count_tokens(&who, tokens).await;
            }
        });
        let stream = futures_util::stream::poll_fn(move |cx| receive.poll_recv(cx));
        out.body(Body::new(StreamBody::new(stream))).map_err(|_| unreachable())
    }

    /// Attestation documents. The device checks them; going through us, Tinfoil does not see its address. The SDK sends
    /// no signature with these, so they are limited by address.
    pub(crate) async fn attestation(&self, r: &Request, path: &str, query: &str) -> Result<Response<Body>> {
        let ai = self.ai()?;
        self.anonymous_poll(r)?;
        let mut fields = std::collections::BTreeMap::new();
        for (name, value) in query.split('&').filter_map(|p| p.split_once('=')) {
            let value = value.replace("%3A", ":").replace("%2C", ",");
            if !matches!(name, "nonce" | "enclave" | "exclude") || fields.insert(name, value).is_some() {
                return Err(Failure::bad("query"));
            }
        }
        let nonce = fields.get("nonce").filter(|n| is_nonce(n)).ok_or(Failure::bad("nonce"))?;
        let uri = match path {
            ATTESTATION => {
                let host = allowed(fields.get("enclave").map_or("", String::as_str), &ai.settings.hosts)?;
                ai.uri(&host, &format!("/{ATTESTATION}?nonce={nonce}"))?
            }
            ROUTER => {
                let mut target = format!("/{ROUTER}?nonce={nonce}");
                if let Some(hosts) = fields.get("exclude") {
                    let is_host = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b',');
                    if hosts.len() > 4096 || !hosts.bytes().all(is_host) {
                        return Err(Failure::bad("query"));
                    }
                    target += &format!("&exclude={hosts}");
                }
                ai.uri(ROUTER_SERVICE, &target)?
            }
            _ => return Err(Failure::not_found()),
        };
        let request = HttpRequest::get(uri).body(Body::empty()).map_err(|_| Failure::bad("query"))?;
        let answer = ai.send(request).await?;
        let mut out = Response::builder().status(answer.status());
        for name in [header::CONTENT_TYPE, ROUTER_HOST] {
            if let Some(value) = answer.headers().get(&name) {
                out = out.header(name, value);
            }
        }
        let limited = http_body_util::Limited::new(answer.into_body(), MAX_ATTESTATION).collect();
        let body = tokio::time::timeout(Duration::from_secs(30), limited).await;
        let body = body.ok().and_then(|b| b.ok()).ok_or_else(unreachable)?.to_bytes();
        out.body(Body::from(body)).map_err(|_| unreachable())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts() {
        let hosts = Settings::new(String::new()).hosts;
        for good in ["inference.tinfoil.sh", "router-0.tinfoil.sh"] {
            assert!(allowed(good, &hosts).is_ok(), "{good}");
        }
        let bad = "|tinfoil.sh|evil.tinfoil.sh|router-.tinfoil.sh|router-0.evil.tinfoil.sh|INFERENCE.tinfoil.sh|\
                   inference.tinfoil.sh:8443|inference.tinfoil.sh/v1|user@inference.tinfoil.sh|127.0.0.1|[::1]|\
                   inference.tinfoil.sh.evil.example|router-0?.tinfoil.sh|router-0#.tinfoil.sh|inference.tinfoil.sh.";
        for bad in bad.split('|') {
            assert!(allowed(bad, &hosts).is_err(), "{bad}");
        }
        // A mistake in the settings does not send the key elsewhere.
        assert!(allowed("example.org", &["example.org".into()]).is_err());
    }

    #[test]
    fn framing() {
        let mut sealed = vec![0, 0, 0, 0, 0, 0, 0, 17];
        sealed.extend([9; 17]);
        assert!(is_sealed(&sealed));
        assert!(is_sealed(&[&sealed[..], &sealed].concat()));
        let bad: [&[u8]; 6] = [&[], &[0; 4], &sealed[..20], b"{\"model\":\"x\"}", &[0, 0, 0, 3, 1, 2, 3], &[1; 2000]];
        assert!(bad.iter().all(|b| !is_sealed(b)));
    }

    #[test]
    fn metrics() {
        let of = |t: &'static str| total_tokens(&HeaderMap::from_iter([(USAGE, HeaderValue::from_static(t))]));
        assert_eq!(of("prompt=67,completion=42,cached_prompt_tokens=3,total=109,model=x,cost_usd=0.1"), Some(109));
        assert_eq!((of("total=-1"), of("total=x"), of("prompt=1"), of("")), (None, None, None, None));
    }
}
