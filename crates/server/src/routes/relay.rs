//! Tinfoil relay: forwards sealed EHBP bodies with our API key. It cannot read them.
//! See https://docs.tinfoil.sh/guides/proxy-server.md and https://docs.tinfoil.sh/resources/ehbp.md
use crate::{
    auth::Caller,
    error::{AppError, AppResult},
    gate::{Lane, Slot},
    rate::count_use,
    state::AppState,
    util::{ApiQuery, DAY},
};
use axum::{
    body::{Body, Bytes},
    extract::{Path, RawQuery, State},
    http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header},
    response::Response,
};
use futures_util::{Stream, StreamExt, stream};
use serde::Deserialize;
use std::io;
use url::Url;

const ALLOWED_PATHS: [&str; 3] = ["v1/chat/completions", "v1/responses", CONVERT_FILE];
const CONVERT_FILE: &str = "v1/convert/file";
const ATTESTATION_SERVICE: &str = "https://atc.tinfoil.sh/router-attestation";
const ENCLAVE_URL: &str = "x-tinfoil-enclave-url";
const ENCAPSULATED_KEY: &str = "ehbp-encapsulated-key";
const RESPONSE_NONCE: HeaderName = HeaderName::from_static("ehbp-response-nonce");
const ROUTER_HOST: HeaderName = HeaderName::from_static("tinfoil-router-host");
/// AES-GCM adds a tag of this size to every chunk.
const TAG: u32 = 16;
const MAX_ATTESTATION: usize = 16 * 1024 * 1024;

fn bad_gateway() -> AppError {
    AppError::new(
        StatusCode::BAD_GATEWAY,
        "ai_unreachable",
        "the AI service could not be reached",
    )
}

/// `*` in a pattern stands for letters, digits and hyphens, so it cannot cross a dot.
fn host_matches(pattern: &str, host: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == host,
        Some((start, end)) => host
            .strip_prefix(start)
            .and_then(|rest| rest.strip_suffix(end))
            .is_some_and(|part| {
                !part.is_empty() && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
            }),
    }
}

/// Accepts only `https://<allowed host>` on the default port, and returns the host.
fn allowed_enclave(origin: &str, allowed: &[String]) -> AppResult<String> {
    let refused = || AppError::bad_request("bad_enclave", "the enclave host is not allowed");
    let url = Url::parse(origin).map_err(|_| refused())?;
    let host = url.domain().ok_or_else(refused)?;
    // Comparing with the rebuilt origin rules out user names, ports, paths and odd spellings.
    if origin.trim_end_matches('/') != format!("https://{host}")
        || !allowed.iter().any(|p| host_matches(p, host))
    {
        return Err(refused());
    }
    Ok(host.to_owned())
}

fn upstream_url(_state: &AppState, url: &str) -> AppResult<Url> {
    let url = Url::parse(url).map_err(|_| AppError::internal())?;
    #[cfg(feature = "test-support")]
    if let Some(test) = &_state.config.relay.test_upstream {
        let mut replaced = test.clone();
        replaced.set_path(url.path());
        replaced.set_query(url.query());
        return Ok(replaced);
    }
    Ok(url)
}

pub async fn proxy(
    State(state): State<AppState>,
    caller: Caller,
    Path(path): Path<String>,
    RawQuery(query): RawQuery,
    headers: HeaderMap,
    body: Body,
) -> AppResult<Response> {
    caller.device()?;
    let config = &state.config.relay;
    let Some(api_key) = &config.api_key else {
        return Err(AppError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "ai_not_configured",
            "this server has no AI service",
        ));
    };
    if !ALLOWED_PATHS.contains(&path.as_str()) {
        return Err(AppError::not_found());
    }
    // The query is not sealed, so only the one fixed option that the apps use may pass.
    let query = match query.as_deref() {
        None => "",
        Some("mode=images") if path == CONVERT_FILE => "?mode=images",
        Some(_) => {
            return Err(AppError::bad_request(
                "bad_query",
                "this query is not allowed here",
            ));
        }
    };
    // A header that is there twice counts as missing: we must not check one value and mean the other.
    let text = |name: &str| {
        let mut values = headers.get_all(name).iter();
        let first = values.next()?;
        values
            .next()
            .is_none()
            .then(|| first.to_str().ok())
            .flatten()
    };
    let host = allowed_enclave(text(ENCLAVE_URL).unwrap_or_default(), &config.allowed_hosts)?;
    let not_sealed =
        || AppError::bad_request("not_sealed", "the request body must be sealed with EHBP");
    // X25519, or MLKEM768-X25519 (1120 bytes), in lowercase hex.
    let encapsulated_key = text(ENCAPSULATED_KEY)
        .filter(|v| {
            matches!(v.len(), 64 | 2240)
                && v.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
        .ok_or_else(not_sealed)?;
    if text("content-length")
        .and_then(|v| v.parse::<u64>().ok())
        .is_some_and(|n| n > config.max_body_bytes)
    {
        return Err(AppError::too_large());
    }
    // Kept until the answer has been passed on.
    let slot = caller.wait(Lane::Relay).await?;
    let body = sealed_body(body, config.max_body_bytes)
        .await
        .ok_or_else(not_sealed)?;
    count_use(&state, &caller, "relay_day", DAY, config.daily_requests).await?;

    // Only these headers go upstream; the session token, cookies and client address do not.
    let mut upstream = HeaderMap::new();
    for name in [
        header::CONTENT_TYPE,
        header::ACCEPT,
        HeaderName::from_static("x-tinfoil-model"),
    ] {
        if let Some(value) = headers.get(&name) {
            upstream.insert(name, value.clone());
        }
    }
    let encapsulated_key = HeaderValue::from_str(encapsulated_key).map_err(|_| not_sealed())?;
    upstream.insert(HeaderName::from_static(ENCAPSULATED_KEY), encapsulated_key);
    let mut authorization = HeaderValue::from_str(&format!("Bearer {}", api_key.expose()))
        .map_err(|_| {
            tracing::error!("TINFOIL_API_KEY holds characters that a header cannot carry");
            AppError::internal()
        })?;
    authorization.set_sensitive(true);
    upstream.insert(header::AUTHORIZATION, authorization);
    const MAX_TOKENS: &str = "x-tinfoil-max-output-tokens";
    let asked = text(MAX_TOKENS)
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|n| *n > 0);
    if let Some(limit) = config.max_output_tokens {
        upstream.insert(
            HeaderName::from_static(MAX_TOKENS),
            asked.unwrap_or(limit).min(limit).into(),
        );
        upstream.insert(
            HeaderName::from_static("x-tinfoil-completion-count"),
            1u32.into(),
        );
    } else if let Some(asked) = asked {
        upstream.insert(HeaderName::from_static(MAX_TOKENS), asked.into());
    }

    let url = upstream_url(&state, &format!("https://{host}/{path}{query}"))?;
    let answer = state
        .http
        .post(url)
        .headers(upstream)
        .body(reqwest::Body::wrap_stream(body))
        .send()
        .await
        .map_err(|error| {
            tracing::warn!(
                timeout = error.is_timeout(),
                connect = error.is_connect(),
                "AI relay request failed"
            );
            bad_gateway()
        })?;
    let status = answer.status();
    let sealed = answer.headers().contains_key(RESPONSE_NONCE);
    if !sealed && matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        // Our API key, not the user's session.
        tracing::error!(
            status = status.as_u16(),
            "the AI service refused our API key"
        );
        return Err(bad_gateway());
    }
    if status.is_redirection() {
        return Err(bad_gateway());
    }
    let mut response = pass_through(
        answer,
        [RESPONSE_NONCE, header::CONTENT_TYPE, header::RETRY_AFTER],
        Some(slot),
    )?;
    // Asks nginx not to collect a streamed answer.
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(response)
}

/// Status, body stream and the named headers, unchanged.
fn pass_through<const N: usize>(
    answer: reqwest::Response,
    names: [HeaderName; N],
    slot: Option<Slot>,
) -> AppResult<Response> {
    let mut response = Response::builder().status(answer.status());
    for name in names {
        for value in answer.headers().get_all(&name) {
            response = response.header(&name, value);
        }
    }
    let stream = answer.bytes_stream().inspect(move |_| {
        let _held = &slot;
    });
    response
        .body(Body::from_stream(stream))
        .map_err(|_| AppError::internal())
}

/// Follows the EHBP framing: a 4-byte big-endian length, then that many bytes of ciphertext.
#[derive(Default)]
struct FrameCheck {
    header: [u8; 4],
    header_filled: usize,
    left_in_chunk: u64,
    /// The header of a chunk with data was seen.
    has_chunk: bool,
    total: u64,
}
impl FrameCheck {
    fn feed(&mut self, mut data: &[u8], max_body: u64) -> Result<(), ()> {
        self.total += data.len() as u64;
        if self.total > max_body {
            return Err(());
        }
        while !data.is_empty() {
            if self.left_in_chunk > 0 {
                let take = usize::try_from(self.left_in_chunk)
                    .unwrap_or(usize::MAX)
                    .min(data.len());
                data = &data[take..];
                self.left_in_chunk -= take as u64;
                continue;
            }
            self.header[self.header_filled] = data[0];
            self.header_filled += 1;
            data = &data[1..];
            if self.header_filled == 4 {
                self.header_filled = 0;
                let length = u32::from_be_bytes(self.header);
                // Text such as JSON reads as a length of over 500 MB. An empty chunk is allowed.
                if (length != 0 && length < TAG) || u64::from(length) > max_body {
                    return Err(());
                }
                self.left_in_chunk = u64::from(length);
                self.has_chunk |= length > 0;
            }
        }
        Ok(())
    }
    fn complete(&self) -> bool {
        self.has_chunk && self.header_filled == 0 && self.left_in_chunk == 0
    }
}

/// Reads until the first chunk header has passed, then streams the rest and keeps checking.
/// A later violation breaks off the upstream request. None if the body is not sealed.
async fn sealed_body(
    body: Body,
    max_body: u64,
) -> Option<impl Stream<Item = io::Result<Bytes>> + Send + 'static> {
    let mut incoming = body.into_data_stream();
    let mut check = FrameCheck::default();
    let mut start = Vec::new();
    while !check.has_chunk {
        let data = incoming.next().await?.ok()?;
        check.feed(&data, max_body).ok()?;
        start.push(Ok(data));
    }
    let broken = |message| {
        Some((
            Err(io::Error::new(io::ErrorKind::InvalidData, message)),
            None,
        ))
    };
    let rest = stream::unfold(Some((incoming, check)), move |state| async move {
        let (mut incoming, mut check) = state?;
        match incoming.next().await {
            Some(Ok(data)) if check.feed(&data, max_body).is_ok() => {
                Some((Ok(data), Some((incoming, check))))
            }
            Some(_) => broken("the body is not sealed or could not be read"),
            None if check.complete() => None,
            None => broken("the body ended early"),
        }
    });
    Some(stream::iter(start).chain(rest))
}

fn check_nonce(nonce: &str) -> AppResult<()> {
    if nonce.len() == 64 && nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "bad_nonce",
            "the nonce must be 64 hex characters",
        ))
    }
}

#[derive(Deserialize)]
pub struct AttestationQuery {
    nonce: String,
    enclave: String,
}
pub async fn attestation(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<AttestationQuery>,
) -> AppResult<Response> {
    check_nonce(&query.nonce)?;
    let host = allowed_enclave(
        &format!("https://{}", query.enclave),
        &state.config.relay.allowed_hosts,
    )?;
    relay_get(
        &state,
        &format!(
            "https://{host}/.well-known/tinfoil-attestation?nonce={}",
            query.nonce
        ),
    )
    .await
}

#[derive(Deserialize)]
pub struct RouterQuery {
    nonce: String,
    exclude: Option<String>,
}
pub async fn router_attestation(
    State(state): State<AppState>,
    ApiQuery(query): ApiQuery<RouterQuery>,
) -> AppResult<Response> {
    check_nonce(&query.nonce)?;
    let mut url = Url::parse(ATTESTATION_SERVICE).map_err(|_| AppError::internal())?;
    url.query_pairs_mut().append_pair("nonce", &query.nonce);
    if let Some(exclude) = query.exclude {
        if exclude.len() > 4096
            || !exclude
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b','))
        {
            return Err(AppError::bad_request(
                "bad_query",
                "the excluded hosts are malformed",
            ));
        }
        url.query_pairs_mut().append_pair("exclude", &exclude);
    }
    relay_get(&state, url.as_str()).await
}

async fn relay_get(state: &AppState, url: &str) -> AppResult<Response> {
    let url = upstream_url(state, url)?;
    let answer = state
        .http
        .get(url)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .map_err(|_| bad_gateway())?;
    if answer.status().is_redirection() {
        return Err(bad_gateway());
    }
    let mut seen = 0usize;
    let status = answer.status();
    let mut response = Response::builder().status(status);
    for name in [header::CONTENT_TYPE, ROUTER_HOST] {
        for value in answer.headers().get_all(&name) {
            response = response.header(&name, value);
        }
    }
    let limited = answer.bytes_stream().map(move |chunk| {
        let chunk = chunk.map_err(io::Error::other)?;
        seen += chunk.len();
        if seen > MAX_ATTESTATION {
            Err(io::Error::other("the document is too large"))
        } else {
            Ok(chunk)
        }
    });
    response
        .body(Body::from_stream(limited))
        .map_err(|_| AppError::internal())
}

#[cfg(test)]
mod tests {
    use super::*;
    const MAX: u64 = 1024;

    #[test]
    fn only_exact_https_origins_of_allowed_hosts_pass() {
        let allowed = crate::config::RelayConfig::default().allowed_hosts;
        assert_eq!(
            allowed_enclave("https://inference.tinfoil.sh", &allowed).unwrap(),
            "inference.tinfoil.sh"
        );
        assert_eq!(
            allowed_enclave("https://router-0.tinfoil.sh", &allowed).unwrap(),
            "router-0.tinfoil.sh"
        );
        for bad in [
            "",
            "http://inference.tinfoil.sh",
            "https://inference.tinfoil.sh:8443",
            "https://inference.tinfoil.sh/v1",
            "https://inference.tinfoil.sh?x",
            "https://inference.tinfoil.sh#x",
            "https://user@inference.tinfoil.sh",
            "https://inference.tinfoil.sh@evil.example",
            "https://inference.tinfoil.sh.evil.example",
            "https://evil.tinfoil.sh",
            "https://router-.tinfoil.sh",
            "https://router-0.evil.tinfoil.sh",
            "https://router-0.evil.example/.tinfoil.sh",
            "https://127.0.0.1",
            "https://[::1]",
            "https://169.254.169.254",
            "https://localhost",
            "file:///etc/passwd",
            "https:inference.tinfoil.sh",
            " https://inference.tinfoil.sh",
        ] {
            assert!(allowed_enclave(bad, &allowed).is_err(), "{bad}");
        }
    }

    fn check(parts: &[&[u8]]) -> Result<bool, ()> {
        let mut check = FrameCheck::default();
        for part in parts {
            check.feed(part, MAX)?;
        }
        Ok(check.complete())
    }

    #[test]
    fn framing() {
        let mut sealed = vec![0, 0, 0, 0, 0, 0, 0, 17];
        sealed.extend([9; 17]);
        assert_eq!(check(&[&sealed]), Ok(true));
        let bytes: Vec<&[u8]> = sealed.chunks(1).collect();
        assert_eq!(check(&bytes), Ok(true));
        assert_eq!(check(&[&sealed, &sealed]), Ok(true));
        assert_eq!(check(&[&sealed[..20]]), Ok(false));
        assert_eq!(check(&[&[0, 0, 0, 0]]), Ok(false));
        assert!(check(&[b"{\"model\":\"x\"}"]).is_err());
        assert!(check(&[&[0, 0, 0, 3, 1, 2, 3]]).is_err());
        assert!(check(&[&[1; 2000]]).is_err());
    }
}
