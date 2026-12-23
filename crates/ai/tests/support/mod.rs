//! A stand-in for our server's relay, for runs with a real key: same routes, no sign-in.
//! Follows <https://docs.tinfoil.sh/guides/proxy-server>. Not for production.
use axum::body::{Body, Bytes};
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use tinfoil::reqwest;

pub const TOKEN: &str = "local-test-token";

#[derive(Clone)]
struct Relay {
    http: reqwest::Client,
    api_key: String,
}

/// Starts the relay on a local port and returns its URL.
pub async fn start(api_key: String) -> String {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let relay = Relay { http: reqwest::Client::new(), api_key };
    let app = axum::Router::new()
        .route("/v1/tinfoil/.well-known/tinfoil-attestation", get(attestation))
        .route("/v1/tinfoil/router-attestation", get(router))
        .route("/v1/tinfoil/proxy/{*path}", post(proxy))
        .layer(axum::extract::DefaultBodyLimit::max(64 * 1024 * 1024))
        .with_state(relay);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a local port");
    let url = format!("http://{}", listener.local_addr().expect("an address"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    url
}

fn tinfoil_host(host: &str) -> bool {
    host.ends_with(".tinfoil.sh") && host.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
}
async fn forward(request: reqwest::RequestBuilder) -> Result<Response, StatusCode> {
    let answer = request.send().await.map_err(|_| StatusCode::BAD_GATEWAY)?;
    let mut response = Response::builder().status(answer.status());
    for name in ["content-type", "tinfoil-router-host", "ehbp-response-nonce"] {
        if let Some(value) = answer.headers().get(name) {
            response = response.header(name, value);
        }
    }
    let body = answer.bytes().await.map_err(|_| StatusCode::BAD_GATEWAY)?;
    response.body(Body::from(body)).map_err(|_| StatusCode::BAD_GATEWAY)
}
async fn router(State(relay): State<Relay>, request: Request) -> Result<Response, StatusCode> {
    forward(relay.http.get(format!("https://atc.tinfoil.sh/router-attestation?{}", request.uri().query().unwrap_or("")))).await
}
async fn attestation(State(relay): State<Relay>, request: Request) -> Result<Response, StatusCode> {
    let query = request.uri().query().unwrap_or("");
    let field = |name: &str| query.split('&').find_map(|p| p.strip_prefix(name)).unwrap_or("");
    let (host, nonce) = (field("enclave="), field("nonce="));
    if !tinfoil_host(host) {
        return Err(StatusCode::BAD_REQUEST);
    }
    forward(relay.http.get(format!("https://{host}/.well-known/tinfoil-attestation?nonce={nonce}"))).await
}
async fn proxy(State(relay): State<Relay>, uri: axum::http::Uri, headers: HeaderMap, body: Bytes) -> Result<Response, StatusCode> {
    let text = |name: &str| headers.get(name).and_then(|v| v.to_str().ok()).unwrap_or("");
    let host = text("x-tinfoil-enclave-url").trim_start_matches("https://").trim_end_matches('/');
    if text("authorization") != format!("Bearer {TOKEN}") {
        return Err(StatusCode::UNAUTHORIZED);
    }
    if !tinfoil_host(host) || text("ehbp-encapsulated-key").is_empty() {
        return Err(StatusCode::BAD_REQUEST);
    }
    let path = uri.path_and_query().map_or("", |p| p.as_str()).trim_start_matches("/v1/tinfoil/proxy/");
    let mut request = relay.http.post(format!("https://{host}/{path}")).bearer_auth(&relay.api_key).body(body);
    for name in ["content-type", "ehbp-encapsulated-key", "x-tinfoil-model", "x-tinfoil-max-output-tokens", "x-tinfoil-completion-count"] {
        if let Some(value) = headers.get(name) {
            request = request.header(name, value);
        }
    }
    forward(request).await
}
