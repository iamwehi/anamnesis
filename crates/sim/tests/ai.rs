//! The relay to the AI service: what goes on, what does not, and what is counted.
mod kit;
use axum::{
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, Request as HttpRequest, Response},
};
use bytes::Bytes;
use hl_server::{Config, Server, ai, http, memory::Memory, push::LocalSink};
use http_body_util::{BodyExt, StreamBody};
use hyper::body::Frame;
use hyper_util::{client::legacy::Client, rt::TokioExecutor};
use kit::*;
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex, atomic::AtomicU64},
    time::Duration,
};

type Heard = Arc<Mutex<Vec<(String, HeaderMap, Bytes)>>>;

/// Takes down what it hears, and answers in parts with the count at the end, as Tinfoil does while streaming.
async fn enclave(State(heard): State<Heard>, request: HttpRequest<Body>) -> Response<Body> {
    let (parts, body) = request.into_parts();
    let body = body.collect().await.unwrap().to_bytes();
    let path = parts.uri.path_and_query().unwrap().to_string();
    heard.lock().unwrap().push((path.clone(), parts.headers, body));
    if path.starts_with("/router-attestation") {
        return Response::builder().header("tinfoil-router-host", "router-3.tinfoil.sh").body("{}".into()).unwrap();
    }
    let trailers = HeaderMap::from_iter([(
        "x-tinfoil-usage-metrics".parse().unwrap(),
        HeaderValue::from_static("prompt=30,completion=30,total=60,model=m"),
    )]);
    let data = |b: &'static [u8]| Ok::<_, std::io::Error>(Frame::data(Bytes::from_static(b)));
    let parts = [data(b"sealed-1"), data(b"sealed-2"), Ok(Frame::trailers(trailers))];
    Response::builder()
        .header("ehbp-response-nonce", "ab".repeat(32))
        .header("trailer", "x-tinfoil-usage-metrics")
        .header("set-cookie", "track=1")
        .body(Body::new(StreamBody::new(futures_util::stream::iter(parts))))
        .unwrap()
}

#[test]
fn relay() {
    let runtime = runtime();
    let heard = Heard::default();
    let bind = || runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let (theirs, ours) = (bind(), bind());
    let app = axum::Router::new().fallback(enclave).with_state(heard.clone());
    let instead: SocketAddr = theirs.local_addr().unwrap();
    runtime.spawn(async { axum::serve(theirs, app).await.unwrap() });
    let settings = ai::Settings {
        instead: Some(instead),
        plan: ai::Plan { tokens_per_month: 100 },
        max_output_tokens: 1000,
        ..ai::Settings::new("our-key".into())
    };
    let config = Config { ai: Some(settings), ..Config::default() };
    let blobs = Arc::new(object_store::memory::InMemory::new());
    let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), config);
    let url = format!("http://{}", ours.local_addr().unwrap());
    runtime.spawn(http::serve(http::Http::new(Arc::new(server), 0), ours, std::future::pending()));

    let t = hl_sync::Http::new(&url).unwrap();
    let clock = Arc::new(AtomicU64::new(jiff::Timestamp::now().as_second() as u64));
    let device = Raw::joined(&t, &clock);
    let client = Client::builder(TokioExecutor::new()).build_http::<Body>();
    let mut sealed = vec![0, 0, 0, 20];
    sealed.extend([7; 20]);

    const CHAT: &str = "/v1/ai/v1/chat/completions";
    let send = |path: &str, signed: bool, changes: &[(&str, &str)], body: &[u8]| {
        let mut headers = HeaderMap::new();
        let usual = [
            ("x-tinfoil-enclave-url", "https://inference.tinfoil.sh"),
            ("x-tinfoil-model", "deepseek-v4-1-flash"),
            ("x-tinfoil-max-output-tokens", "999999"),
            ("x-tinfoil-completion-count", "50"),
            ("ehbp-encapsulated-key", &"cd".repeat(32)),
            ("authorization", "Bearer from-the-client"),
            ("cookie", "a=b"),
            ("te", "trailers"),
        ];
        for (name, value) in usual.iter().chain(changes) {
            headers.insert(name.parse::<axum::http::HeaderName>().unwrap(), value.parse().unwrap());
        }
        if signed {
            let s = device.api().sign("POST", path.into(), vec![]).unwrap().signature.unwrap();
            for (name, value) in hl_sync::signature_headers(&s) {
                headers.insert(name, value.parse().unwrap());
            }
        }
        let mut request = HttpRequest::post(format!("{url}{path}")).body(Body::from(body.to_vec())).unwrap();
        request.headers_mut().extend(headers);
        runtime.block_on(async {
            let answer = client.request(request).await.unwrap();
            let (parts, body) = answer.into_parts();
            let body = body.collect().await.unwrap();
            let trailers = body.trailers().cloned();
            (parts.status.as_u16(), parts.headers, body.to_bytes(), trailers)
        })
    };
    let heard_now = || heard.lock().unwrap().len();

    // Refused here, so our key goes nowhere.
    assert_eq!(send(CHAT, false, &[], &sealed).0, 401);
    assert_eq!(send(CHAT, true, &[], b"{\"messages\":\"readable\"}").0, 400);
    assert_eq!(send(CHAT, true, &[("ehbp-encapsulated-key", "x")], &sealed).0, 400);
    assert_eq!(send(CHAT, true, &[("x-tinfoil-model", "other")], &sealed).0, 400);
    for host in ["https://evil.example", "http://inference.tinfoil.sh", "https://customer.tinfoil.sh"] {
        assert_eq!(send(CHAT, true, &[("x-tinfoil-enclave-url", host)], &sealed).0, 400, "{host}");
    }
    assert_eq!(send("/v1/ai/v1/files", true, &[], &sealed).0, 404);
    assert_eq!(send("/v1/ai/v1/chat/completions?x=1", true, &[], &sealed).0, 404);
    assert_eq!(heard_now(), 0);

    let (status, headers, body, trailers) = send(CHAT, true, &[], &sealed);
    assert_eq!((status, &body[..]), (200, &b"sealed-1sealed-2"[..]));
    assert_eq!(headers["ehbp-response-nonce"], "ab".repeat(32).as_str());
    assert!(!headers.contains_key("set-cookie"));
    assert!(trailers.unwrap().contains_key("x-tinfoil-usage-metrics"));
    {
        let heard = heard.lock().unwrap();
        let (path, headers, body) = &heard[0];
        assert_eq!((path.as_str(), &body[..]), ("/v1/chat/completions", &sealed[..]));
        assert_eq!(headers["authorization"], "Bearer our-key");
        assert_eq!(headers["x-tinfoil-max-output-tokens"], "1000");
        assert_eq!(headers["x-tinfoil-completion-count"], "1");
        assert_eq!(headers["x-tinfoil-request-usage-metrics"], "true");
        assert_eq!(headers["ehbp-encapsulated-key"], "cd".repeat(32).as_str());
        for name in headers.keys().map(|n| n.as_str()) {
            assert!(!name.starts_with("hl-") && name != "cookie" && name != "x-forwarded-for", "{name}");
        }
    }

    // 60 of 100 are used, so one more is allowed, and then none.
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(send(CHAT, true, &[], &sealed).0, 200);
    std::thread::sleep(Duration::from_millis(200));
    let (status, _, body, _) = send(CHAT, true, &[], &sealed);
    assert_eq!(status, 402);
    assert!(String::from_utf8_lossy(&body).contains("ai_used_up"));

    // Attestation documents need no account, and lead only to Tinfoil.
    let get = |path: String| {
        let request = HttpRequest::get(format!("{url}/v1/ai/{path}")).body(Body::empty()).unwrap();
        let answer = runtime.block_on(client.request(request)).unwrap();
        (answer.status().as_u16(), answer.headers().get("tinfoil-router-host").cloned())
    };
    let nonce = "ef".repeat(32);
    let (status, host) = get(format!("router-attestation?nonce={nonce}&exclude=router-1.tinfoil.sh"));
    assert_eq!((status, host.unwrap().to_str().unwrap()), (200, "router-3.tinfoil.sh"));
    assert_eq!(get(format!(".well-known/tinfoil-attestation?nonce={nonce}&enclave=router-3.tinfoil.sh")).0, 200);
    let last = heard.lock().unwrap().last().unwrap().clone();
    assert_eq!(last.0, format!("/.well-known/tinfoil-attestation?nonce={nonce}"));
    assert!(!last.1.contains_key("authorization"), "only questions carry our key");
    let before = heard_now();
    assert_eq!(get(format!(".well-known/tinfoil-attestation?nonce={nonce}&enclave=evil.example")).0, 400);
    assert_eq!(get("router-attestation?nonce=1".into()).0, 400);
    assert_eq!(get(format!("other?nonce={nonce}")).0, 404);
    assert_eq!(heard_now(), before);

    // Nobody can give themselves a plan.
    let hook = HttpRequest::post(format!("{url}/v1/billing/webhook")).body(Body::from("{}")).unwrap();
    assert_eq!(runtime.block_on(client.request(hook)).unwrap().status(), 503);
}
