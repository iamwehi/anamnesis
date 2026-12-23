//! The relay against a local stand-in for Tinfoil.
use crate::support::*;
use anamnesis_protocol::*;
use anamnesis_server::{Secret, test_support::TestServer};
use axum::{
    Router,
    body::{Body, Bytes},
    extract::State,
    http::{HeaderMap, Method, StatusCode, Uri},
    response::Response,
};
use futures_util::{StreamExt, stream};
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

type Seen = Arc<Mutex<Vec<(Method, Uri, HeaderMap, Vec<u8>)>>>;
const KEY: &str = "tk_server_key";

/// Echoes a sealed body in two parts, the second one late. Unsealed answers are chosen by the model header.
async fn upstream(
    State(seen): State<Seen>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    seen.lock()
        .unwrap()
        .push((method, uri.clone(), headers.clone(), body.to_vec()));
    if uri.path().ends_with("attestation") {
        return Response::builder()
            .header("content-type", "application/json")
            .header("tinfoil-router-host", "router-0.tinfoil.sh")
            .header("set-cookie", "a=b")
            .body(Body::from("{\"document\":1}"))
            .unwrap();
    }
    match headers.get("x-tinfoil-model").and_then(|v| v.to_str().ok()) {
        Some("unauthorized") => {
            return Response::builder()
                .status(StatusCode::UNAUTHORIZED)
                .body(Body::empty())
                .unwrap();
        }
        Some("redirect") => {
            return Response::builder()
                .status(302)
                .header("location", "http://127.0.0.1:1/")
                .body(Body::empty())
                .unwrap();
        }
        Some("mismatch") => {
            return Response::builder()
                .status(422)
                .header("content-type", "application/problem+json")
                .body(Body::from("{}"))
                .unwrap();
        }
        _ => {}
    }
    let parts = stream::iter([Bytes::from_static(b"first"), Bytes::from_static(b"second")])
        .enumerate()
        .then(|(i, part)| async move {
            tokio::time::sleep(Duration::from_millis(1500 * i as u64)).await;
            Ok::<_, std::io::Error>(part)
        });
    Response::builder()
        .header("content-type", "text/event-stream")
        .header("ehbp-response-nonce", "ab".repeat(32))
        .header("set-cookie", "a=b")
        .body(Body::from_stream(parts))
        .unwrap()
}

async fn start(change: impl FnOnce(&mut anamnesis_server::Config)) -> (TestServer, Seen) {
    let seen = Seen::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().fallback(upstream).with_state(seen.clone());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let server = TestServer::start_with(|config| {
        config.relay.api_key = Some(Secret::new(KEY));
        config.relay.test_upstream = Some(url.parse().unwrap());
        change(config);
    })
    .await;
    (server, seen)
}

fn sealed() -> Vec<u8> {
    let mut body = 40u32.to_be_bytes().to_vec();
    body.extend([7; 40]);
    body
}
fn request(account: &Account, path: &str) -> reqwest::RequestBuilder {
    account
        .http
        .client
        .post(format!("{}/tinfoil/proxy/{path}", account.http.url))
        .bearer_auth(&account.device.token)
        .header("x-tinfoil-enclave-url", "https://inference.tinfoil.sh")
        .header("ehbp-encapsulated-key", "0a".repeat(32))
        .body(sealed())
}
async fn code(request: reqwest::RequestBuilder) -> (u16, String) {
    let response = request.send().await.unwrap();
    let status = response.status().as_u16();
    (
        status,
        response
            .json::<ApiError>()
            .await
            .map(|e| e.code)
            .unwrap_or_default(),
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sealed_request_passes_with_our_key_and_streams_back() {
    let (server, seen) = start(|_| {}).await;
    let account = Account::create(&server).await;
    let started = std::time::Instant::now();
    let mut response = request(&account, "v1/chat/completions")
        .header("cookie", "session=secret")
        .header("content-type", "application/json")
        .header("accept", "text/event-stream")
        .header("x-forwarded-for", "203.0.113.5")
        .header("x-tinfoil-model", "m")
        .header("x-other", "y")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.headers()["ehbp-response-nonce"], "ab".repeat(32));
    assert_eq!(response.headers()["content-type"], "text/event-stream");
    assert!(!response.headers().contains_key("set-cookie"));
    assert_eq!(response.chunk().await.unwrap().unwrap(), "first");
    assert!(
        started.elapsed() < Duration::from_millis(1400),
        "the first part was held back"
    );
    assert_eq!(response.chunk().await.unwrap().unwrap(), "second");

    let seen = seen.lock().unwrap();
    let (method, uri, headers, body) = &seen[0];
    assert_eq!(
        (method, uri.to_string().as_str(), body),
        (&Method::POST, "/v1/chat/completions", &sealed())
    );
    assert_eq!(headers["authorization"], format!("Bearer {KEY}"));
    assert_eq!(headers["ehbp-encapsulated-key"], "0a".repeat(32));
    assert_eq!(headers["x-tinfoil-model"], "m");
    let mut names: Vec<_> = headers.keys().map(|k| k.as_str()).collect();
    names.sort_unstable();
    names.retain(|n| !["host", "user-agent", "transfer-encoding", "content-length"].contains(n));
    assert_eq!(
        names,
        [
            "accept",
            "authorization",
            "content-type",
            "ehbp-encapsulated-key",
            "x-tinfoil-model"
        ]
    );
    assert!(!format!("{headers:?}").contains(&account.device.token));
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_fixed_scan_option_may_be_in_the_query() {
    let (server, seen) = start(|_| {}).await;
    let account = Account::create(&server).await;
    assert_eq!(
        request(&account, "v1/convert/file?mode=images")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert_eq!(
        request(&account, "v1/convert/file")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    let uris: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.1.to_string())
        .collect();
    assert_eq!(uris, ["/v1/convert/file?mode=images", "/v1/convert/file"]);
    for bad in [
        "v1/convert/file?mode=text",
        "v1/convert/file?mode=images&x=1",
        "v1/convert/file?mode=images&mode=images",
        "v1/convert/file?mode=image%73",
        "v1/chat/completions?mode=images",
        "v1/responses?x=1",
    ] {
        assert_eq!(
            code(request(&account, bad)).await,
            (400, "bad_query".into()),
            "{bad}"
        );
    }
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_else_reaches_the_upstream() {
    let (server, seen) = start(|_| {}).await;
    let account = Account::create(&server).await;
    let path = "v1/chat/completions";
    for bad in [
        "https://evil.example",
        "http://inference.tinfoil.sh",
        "https://127.0.0.1",
        "https://inference.tinfoil.sh@evil.example",
        "",
    ] {
        // As a second value, and as the only one.
        assert_eq!(
            code(request(&account, path).header("x-tinfoil-enclave-url", bad)).await,
            (400, "bad_enclave".into()),
            "{bad}"
        );
        let replaced = account
            .http
            .client
            .post(format!("{}/tinfoil/proxy/{path}", account.http.url))
            .bearer_auth(&account.device.token)
            .header("x-tinfoil-enclave-url", bad)
            .header("ehbp-encapsulated-key", "0a".repeat(32))
            .body(sealed());
        assert_eq!(code(replaced).await, (400, "bad_enclave".into()), "{bad}");
    }
    for bad in [
        "v1/models",
        "v1/embeddings",
        "v1/chat/completions/",
        "v1/chat/../models",
        "v1%2Fmodels",
    ] {
        assert_eq!(code(request(&account, bad)).await.0, 404, "{bad}");
    }
    // Not sealed: plain JSON, no body, no key, a short or truncated frame.
    for body in [
        &b"{\"model\":\"x\",\"messages\":[]}"[..],
        b"",
        &[0, 0, 0, 0],
        &[0, 0, 0, 2, 1, 1],
    ] {
        assert_eq!(
            code(request(&account, path).body(body.to_vec())).await,
            (400, "not_sealed".into()),
            "{body:?}"
        );
    }
    let no_key = account
        .http
        .client
        .post(format!("{}/tinfoil/proxy/{path}", account.http.url))
        .bearer_auth(&account.device.token)
        .header("x-tinfoil-enclave-url", "https://inference.tinfoil.sh")
        .body(sealed());
    assert_eq!(code(no_key).await, (400, "not_sealed".into()));
    assert!(seen.lock().unwrap().is_empty());
    // A frame that breaks off is only seen at its end: the upstream request is aborted.
    assert_eq!(
        code(request(&account, path).body(sealed()[..30].to_vec())).await,
        (502, "ai_unreachable".into())
    );
    assert!(seen.lock().unwrap().is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn upstream_failures_do_not_look_like_ours() {
    let (server, _) = start(|_| {}).await;
    let account = Account::create(&server).await;
    let with = |model| request(&account, "v1/responses").header("x-tinfoil-model", model);
    assert_eq!(
        code(with("unauthorized")).await,
        (502, "ai_unreachable".into())
    );
    assert_eq!(code(with("redirect")).await, (502, "ai_unreachable".into()));
    // The client must see this one, to fetch the enclave's new key.
    let response = with("mismatch").send().await.unwrap();
    assert_eq!(
        (
            response.status().as_u16(),
            &response.headers()["content-type"]
        ),
        (422, &"application/problem+json".parse().unwrap())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn quotas_and_output_limits() {
    let (server, seen) =
        start(|c| (c.relay.daily_requests, c.relay.max_output_tokens) = (3, Some(32_000))).await;
    let account = Account::create(&server).await;
    for asked in [None, Some("100"), Some("999999")] {
        let mut request = request(&account, "v1/responses");
        if let Some(asked) = asked {
            request = request.header("x-tinfoil-max-output-tokens", asked);
        }
        assert_eq!(request.send().await.unwrap().status(), 200);
    }
    let response = request(&account, "v1/responses").send().await.unwrap();
    assert_eq!(response.status(), 429);
    assert!(
        response.headers()["retry-after"]
            .to_str()
            .unwrap()
            .parse::<u64>()
            .unwrap()
            <= 86_400
    );
    let limits: Vec<_> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|s| {
            s.2["x-tinfoil-max-output-tokens"]
                .to_str()
                .unwrap()
                .to_owned()
        })
        .collect();
    assert_eq!(limits, ["32000", "100", "32000"]);
    // Another account has its own quota.
    let other = Account::create(&server).await;
    assert_eq!(
        request(&other, "v1/responses")
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn without_a_key_only_the_relay_is_off() {
    let (server, seen) = start(|c| c.relay.api_key = None).await;
    let account = Account::create(&server).await;
    assert_eq!(
        code(request(&account, "v1/responses")).await,
        (503, "ai_not_configured".into())
    );
    assert!(seen.lock().unwrap().is_empty());
    assert_eq!(
        account
            .http
            .get("/versions", &account.device.token)
            .await
            .status,
        200
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn attestation_is_relayed_unchanged() {
    let (server, seen) = start(|_| {}).await;
    let http = Http::new(&server);
    let nonce = "0f".repeat(32);
    let url = format!("{}/tinfoil", http.url);
    let get = async |path: String| {
        http.client
            .get(format!("{url}{path}"))
            .send()
            .await
            .unwrap()
    };
    let response = get(format!(
        "/router-attestation?nonce={nonce}&exclude=a.example,b.example%3A8443"
    ))
    .await;
    assert_eq!(
        response.headers()["tinfoil-router-host"],
        "router-0.tinfoil.sh"
    );
    assert!(!response.headers().contains_key("set-cookie"));
    assert_eq!(response.text().await.unwrap(), "{\"document\":1}");
    let response = get(format!(
        "/.well-known/tinfoil-attestation?nonce={nonce}&enclave=router-0.tinfoil.sh"
    ))
    .await;
    assert_eq!(response.status(), 200);
    for bad in [
        format!("/.well-known/tinfoil-attestation?nonce={nonce}&enclave=evil.example"),
        format!(
            "/.well-known/tinfoil-attestation?nonce={nonce}&enclave=evil.example%2F.tinfoil.sh"
        ),
        "/.well-known/tinfoil-attestation?nonce=1%262&enclave=router-0.tinfoil.sh".into(),
        format!("/router-attestation?nonce={nonce}&exclude=a%26b"),
        "/router-attestation".into(),
    ] {
        assert_eq!(get(bad.clone()).await.status(), 400, "{bad}");
    }
    let uris: Vec<String> = seen
        .lock()
        .unwrap()
        .iter()
        .map(|s| s.1.to_string())
        .collect();
    assert_eq!(
        uris,
        [
            format!("/router-attestation?nonce={nonce}&exclude=a.example%2Cb.example%3A8443"),
            format!("/.well-known/tinfoil-attestation?nonce={nonce}"),
        ]
    );
}
