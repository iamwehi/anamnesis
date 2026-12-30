//! HTTP and WebSocket on top of `Server::handle`.
use crate::{Kind, MAX_BLOB, MAX_BODY, Request, Response, Server, Signature, auth::Who, storage::*};
use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, State, WebSocketUpgrade, ws::Message},
    http::{HeaderMap, HeaderValue, Response as HttpResponse, StatusCode, header},
    response::IntoResponse,
};
use bytes::{Bytes, BytesMut};
use futures_util::{StreamExt, stream::BoxStream};
use hl_crypto::Hash;
use hl_schema::cbor;
use std::{
    collections::HashMap,
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex, PoisonError},
    time::Duration,
};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, broadcast::error::RecvError};

/// For the bodies of all requests at one time, in KiB. While they grow, they can take twice as much.
const MEMORY: usize = 256 * 1024;
/// Of that, for bodies up to `SMALL`: large ones must not stop what matters most.
const FOR_SMALL: usize = 64 * 1024;
const SMALL: usize = 64;
/// One address, or one account, holds at most this much.
const EACH: usize = 64 * 1024;
/// Memory is taken in steps of this size, as the data arrives. What is only announced takes none.
const STEP: usize = 16;
/// Longest time in which nothing moves.
const STALLED: Duration = Duration::from_secs(20);

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Holder {
    Address(IpAddr),
    Account(Hash),
}
struct Memory {
    small: Arc<Semaphore>,
    large: Arc<Semaphore>,
    holders: Mutex<HashMap<Holder, usize>>,
}
impl Memory {
    fn new() -> Self {
        let pool = |size| Arc::new(Semaphore::new(size));
        Self { small: pool(FOR_SMALL), large: pool(MEMORY - FOR_SMALL), holders: Mutex::default() }
    }
}
/// The memory of one body, given back when dropped.
struct Held {
    memory: Arc<Memory>,
    holder: Holder,
    size: usize,
    permits: Vec<OwnedSemaphorePermit>,
}
impl Held {
    async fn grow(&mut self, bytes: usize) -> std::result::Result<(), StatusCode> {
        let wanted = (bytes / 1024 + 1).next_multiple_of(STEP);
        let Some(more) = wanted.checked_sub(self.size).filter(|m| *m > 0) else { return Ok(()) };
        {
            let mut holders = self.memory.holders.lock().unwrap_or_else(PoisonError::into_inner);
            let n = holders.entry(self.holder).or_default();
            if *n + more > EACH {
                return Err(StatusCode::TOO_MANY_REQUESTS);
            }
            *n += more;
            self.size = wanted;
        }
        let pool = if wanted <= SMALL { &self.memory.small } else { &self.memory.large };
        let permit = tokio::time::timeout(Duration::from_secs(10), pool.clone().acquire_many_owned(more as u32));
        self.permits.push(permit.await.ok().and_then(|p| p.ok()).ok_or(StatusCode::SERVICE_UNAVAILABLE)?);
        Ok(())
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        let mut holders = self.memory.holders.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(n) = holders.get_mut(&self.holder) {
            *n = n.saturating_sub(self.size);
            if *n == 0 {
                holders.remove(&self.holder);
            }
        }
    }
}

pub struct Http<S> {
    pub server: Arc<Server<S>>,
    /// The number of proxies in front of the server. Each adds one address to `X-Forwarded-For`.
    pub proxies: usize,
    memory: Arc<Memory>,
}
impl<S> Http<S> {
    pub fn new(server: Arc<Server<S>>, proxies: usize) -> Self {
        Self { server, proxies, memory: Arc::new(Memory::new()) }
    }
}
impl<S> Clone for Http<S> {
    fn clone(&self) -> Self {
        Self { server: self.server.clone(), proxies: self.proxies, memory: self.memory.clone() }
    }
}

fn signature(headers: &HeaderMap) -> Option<Signature> {
    fn bytes<const N: usize>(h: &HeaderMap, name: &str) -> Option<[u8; N]> {
        let mut out = [0; N];
        hex::decode_to_slice(h.get(name)?.to_str().ok()?, &mut out).ok()?;
        Some(out)
    }
    Some(Signature {
        account: bytes(headers, "hl-account")?,
        key: bytes(headers, "hl-key")?,
        time: headers.get("hl-time")?.to_str().ok()?.parse().ok()?,
        nonce: bytes(headers, "hl-nonce")?,
        signature: bytes(headers, "hl-signature")?,
    })
}

fn address(headers: &HeaderMap, peer: IpAddr, proxies: usize) -> IpAddr {
    let Some(skip) = proxies.checked_sub(1) else { return peer };
    let list = headers.get_all("x-forwarded-for").iter().filter_map(|v| v.to_str().ok());
    let all: Vec<&str> = list.flat_map(|v| v.split(',')).map(str::trim).collect();
    // Only the last ones were written by our proxies. Everything before them can be made up.
    all.iter().rev().nth(skip).and_then(|a| a.parse().ok()).unwrap_or(peer)
}

fn name(kind: Kind) -> &'static str {
    match kind {
        Kind::Cbor => "application/cbor",
        Kind::Json => "application/json",
        Kind::Bytes => "application/octet-stream",
    }
}
fn answer(r: Response) -> HttpResponse<Body> {
    let status = StatusCode::from_u16(r.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let headers = [
        (header::CONTENT_TYPE, name(r.kind)),
        (header::CACHE_CONTROL, "no-store"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
    ];
    (status, headers, r.body).into_response()
}

/// Sends a large answer. Whoever asks and then does not read must not keep it in memory.
fn send(
    status: StatusCode,
    kind: &'static str,
    size: u64,
    mut parts: BoxStream<'static, std::io::Result<Bytes>>,
    held: Option<Held>,
) -> HttpResponse<Body> {
    let (to, mut from) = tokio::sync::mpsc::channel(1);
    tokio::spawn(async move {
        let _held = held;
        let begin = tokio::time::Instant::now();
        let mut sent = 0;
        while let Some(part) = parts.next().await {
            // An answer that was cut off does not look complete: its length was announced.
            let Ok(part) = part else { break };
            let length = part.len();
            let slow = sent < (begin.elapsed().as_secs() as usize).saturating_sub(STALLED.as_secs() as usize) * 1024;
            if slow || !matches!(tokio::time::timeout(STALLED, to.send(Ok(part))).await, Ok(Ok(()))) {
                let _ = to.try_send(Err(std::io::Error::other("nobody reads the answer")));
                break;
            }
            sent += length;
        }
    });
    let body = Body::from_stream(futures_util::stream::poll_fn(move |cx| from.poll_recv(cx)));
    let headers = [
        (header::CONTENT_TYPE, HeaderValue::from_static(kind)),
        (header::CACHE_CONTROL, HeaderValue::from_static("no-store")),
        (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        (header::CONTENT_LENGTH, HeaderValue::from(size)),
    ];
    (status, headers, body).into_response()
}

/// A slow connection may take long. One that stands still may not, nor one that sends just enough to keep a place.
async fn read(
    memory: &Arc<Memory>,
    holder: Holder,
    body: Body,
    limit: usize,
) -> std::result::Result<(Bytes, Held), StatusCode> {
    let mut parts = body.into_data_stream();
    let mut out = BytesMut::new();
    let mut held = Held { memory: memory.clone(), holder, size: 0, permits: vec![] };
    let begin = tokio::time::Instant::now();
    let all = async {
        loop {
            let next = tokio::time::timeout(STALLED, parts.next()).await;
            match next.map_err(|_| StatusCode::REQUEST_TIMEOUT)? {
                None => return Ok(()),
                Some(Ok(part)) if out.len() + part.len() <= limit => {
                    held.grow(out.len() + part.len()).await?;
                    out.extend_from_slice(&part);
                }
                Some(Ok(_)) => return Err(StatusCode::PAYLOAD_TOO_LARGE),
                Some(Err(_)) => return Err(StatusCode::BAD_REQUEST),
            }
            // At least 1 KiB a second, after the first moments.
            if out.len() < (begin.elapsed().as_secs() as usize).saturating_sub(20) * 1024 {
                return Err(StatusCode::REQUEST_TIMEOUT);
            }
        }
    };
    let longest = Duration::from_secs(if limit > MAX_BODY { 30 * 60 } else { 2 * 60 });
    tokio::time::timeout(longest, all).await.unwrap_or(Err(StatusCode::REQUEST_TIMEOUT))?;
    Ok((out.freeze(), held))
}

/// SHA-256 of the body, so that the signature can be checked before a large one is read.
fn body_hash(headers: &HeaderMap) -> Option<Hash> {
    let mut out = [0; 32];
    hex::decode_to_slice(headers.get("hl-body")?.to_str().ok()?, &mut out).ok()?;
    Some(out)
}

async fn any<S: Storage>(
    State(http): State<Http<S>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: axum::extract::Request,
) -> HttpResponse<Body> {
    let (parts, body) = request.into_parts();
    let path = parts.uri.path_and_query().map_or("/", |p| p.as_str()).to_owned();
    let ip = address(&parts.headers, peer.ip(), http.proxies);
    let mut holder = Holder::Address(crate::auth::household(ip));
    let ip = Some(ip);
    let method = parts.method.as_str().into();
    let mut request = Request { method, path, signature: signature(&parts.headers), body: Bytes::new(), ip };
    let mut limit = MAX_BODY;
    if parts.method == "PUT" && request.path.contains("/blobs/") {
        // Nobody but a device gets 27 MB of memory.
        match http.server.check_sender(&request, body_hash(&parts.headers)).await {
            Ok(account) => holder = Holder::Account(account),
            Err(e) => {
                if e.status == 401 && e.code != "clock" {
                    http.server.note_refused(&request);
                }
                return answer(e.response());
            }
        }
        limit = MAX_BLOB;
    }
    let length = parts.headers.get(header::CONTENT_LENGTH).and_then(|l| l.to_str().ok()?.parse::<usize>().ok());
    if length.is_some_and(|l| l > limit) {
        return StatusCode::PAYLOAD_TOO_LARGE.into_response();
    }
    // Held until the answer: the body lives that long.
    let memory = match read(&http.memory, holder, body, limit).await {
        Ok((body, memory)) => {
            request.body = body;
            memory
        }
        Err(status) => return status.into_response(),
    };
    // On its own task: a client that hangs up must not stop a transaction halfway.
    let pool = http.memory.clone();
    let work = async move {
        if request.method == "GET" && request.path.contains("/blobs/") {
            let file = http.server.download(&request).await;
            return match http.server.after(&request, file).await {
                Ok((size, parts)) => send(StatusCode::OK, "application/octet-stream", size, parts, None),
                Err(e) => answer(e.response()),
            };
        }
        let account = request.signature.map(|s| s.account);
        let response = http.server.handle(request).await;
        drop(memory);
        // Whoever gets something this large has an account, whose signature was checked.
        let Some(account) = account.filter(|_| response.status == 200 && response.body.len() > SMALL * 1024) else {
            return answer(response);
        };
        let mut held = Held { memory: pool, holder: Holder::Account(account), size: 0, permits: vec![] };
        if let Err(status) = held.grow(response.body.len()).await {
            return status.into_response();
        }
        let mut rest = response.body;
        let size = rest.len() as u64;
        let parts =
            std::iter::from_fn(move || (!rest.is_empty()).then(|| Ok(rest.split_to(rest.len().min(64 * 1024)))));
        send(StatusCode::OK, name(response.kind), size, futures_util::stream::iter(parts).boxed(), Some(held))
    };
    tokio::spawn(work).await.unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response())
}

async fn stream<S: Storage>(
    State(http): State<Http<S>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    uri: axum::http::Uri,
    upgrade: WebSocketUpgrade,
) -> HttpResponse<Body> {
    let path = uri.path_and_query().map_or("/", |p| p.as_str()).to_owned();
    let ip = Some(address(&headers, peer.ip(), http.proxies));
    // Before anything else: what changes from now on must not be lost.
    let mut hints = http.server.hints.subscribe();
    let request = Request { method: "GET".into(), path, signature: signature(&headers), body: Bytes::new(), ip };
    let who = match http.server.identify(&request).await {
        Ok(who) => who,
        Err(e) => {
            if e.status == 401 && e.code != "clock" {
                http.server.note_refused(&request);
            }
            return answer(e.response());
        }
    };
    let key = request.signature.map(|s| s.key);
    upgrade.max_message_size(1024).on_upgrade(async move |mut socket| {
        let Ok(_open) = http.server.open_stream(who.id()) else { return };
        // Also notices a device that was removed while it was connected.
        let mut every = tokio::time::interval(Duration::from_secs(50));
        loop {
            let message = tokio::select! {
                hint = hints.recv() => match hint {
                    Ok(h) if h.accounts.contains(&who.id()) => {
                        let hint = cbor::map([("vault", cbor::bytes(h.vault)), ("cursor", cbor::uint(h.cursor))]);
                        Message::Binary(cbor::encode(&hint).into())
                    }
                    Ok(_) => continue,
                    // Too slow to hear everything: the client connects again and syncs.
                    Err(RecvError::Lagged(_) | RecvError::Closed) => break,
                },
                _ = every.tick() => {
                    let valid = match key {
                        Some(key) => http.server.is_current(&who, &key).await,
                        None => false,
                    };
                    if !valid {
                        break;
                    }
                    Message::Ping(Bytes::new())
                }
                received = socket.recv() => match received {
                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                    Some(Ok(_)) => continue,
                },
            };
            if socket.send(message).await.is_err() {
                break;
            }
        }
    })
}

async fn ai<S: Storage>(
    State(http): State<Http<S>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    request: axum::extract::Request,
) -> HttpResponse<Body> {
    let (parts, body) = request.into_parts();
    let ip = Some(address(&parts.headers, peer.ip(), http.proxies));
    let whole = parts.uri.path_and_query().map_or("/", |p| p.as_str()).to_owned();
    let path = parts.uri.path().strip_prefix("/v1/ai/").unwrap_or_default().to_owned();
    let method = parts.method.as_str().into();
    let request = Request { method, path: whole, signature: signature(&parts.headers), body: Bytes::new(), ip };
    let server = http.server.clone();
    let result = if parts.method == "GET" {
        server.attestation(&request, &path, parts.uri.query().unwrap_or_default()).await
    } else if parts.method != "POST" || parts.uri.query().is_some() {
        Err(crate::Failure::not_found())
    } else {
        match server.may_use_ai(&request).await {
            Err(e) => {
                if e.status == 401 && e.code != "clock" {
                    server.note_refused(&request);
                }
                Err(e)
            }
            Ok(who) => match read(&http.memory, Holder::Account(who.account), body, MAX_BODY).await {
                Ok((body, _memory)) => match tokio::spawn(server.ask_ai(who, path, parts.headers, body)).await {
                    Ok(result) => result,
                    Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
                },
                Err(status) => return status.into_response(),
            },
        }
    };
    result.unwrap_or_else(|e| answer(e.response()))
}

/// Payments. Until there is a merchant of record, every account has the plan of the settings, and nobody can change it.
async fn billing() -> HttpResponse<Body> {
    answer(crate::Failure::new(503, "billing_not_configured").response())
}

impl<S: Storage> Server<S> {
    async fn identify(&self, r: &Request) -> Result<Who> {
        self.check_signature(r)?;
        let mut tx = self.storage.begin_read().await?;
        let who = self.who(&mut tx, r).await;
        tx.rollback().await;
        self.store_nonces().await?;
        who
    }
    async fn is_current(&self, who: &Who, key: &[u8; 32]) -> bool {
        let Ok(mut tx) = self.storage.begin_read().await else { return false };
        let valid = match who {
            Who::Account(a) => match self.account(&mut tx, &a.id).await {
                Ok(Some(now)) => now.unlocker(key).is_some() && !tx.is_deleted(&a.id).await.unwrap_or(true),
                _ => false,
            },
            Who::App(id) => tx.app_key(id).await.is_ok_and(|k| k.as_ref() == Some(key)),
        };
        tx.rollback().await;
        valid
    }
}

async fn association<S: Storage>(State(http): State<Http<S>>, uri: axum::http::Uri) -> HttpResponse<Body> {
    match http.server.config.relying_party.association(uri.path()) {
        Some(json) => axum::Json(json).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

pub fn router<S: Storage>(http: Http<S>) -> Router {
    Router::new()
        .route("/health", axum::routing::get(|| async { "ok" }))
        .route("/.well-known/{file}", axum::routing::get(association::<S>))
        .route("/v1/stream", axum::routing::get(stream::<S>))
        .route("/v1/ai/{*path}", axum::routing::any(ai::<S>))
        .route("/v1/billing/webhook", axum::routing::post(billing))
        .fallback(any::<S>)
        .with_state(http)
}

pub async fn serve<S: Storage>(
    http: Http<S>,
    listener: tokio::net::TcpListener,
    stop: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    let server = http.server.clone();
    let ticker = tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(10));
        loop {
            every.tick().await;
            server.tick().await;
        }
    });
    let server = http.server.clone();
    let sweeper = tokio::spawn(async move {
        let mut every = tokio::time::interval(Duration::from_secs(6 * 3600));
        loop {
            every.tick().await;
            match server.sweep().await {
                Ok(0) | Err(_) => {}
                Ok(removed) => tracing::info!(removed, "blobs without a row"),
            }
        }
    });
    let service = router(http).into_make_service_with_connect_info::<SocketAddr>();
    let result = axum::serve(listener, service).with_graceful_shutdown(stop).await;
    ticker.abort();
    sweeper.abort();
    result
}
