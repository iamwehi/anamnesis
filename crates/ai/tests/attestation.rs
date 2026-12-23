//! The real client against a relay that lies: nothing may be sent.
use anamnesis_ai::{Ai, AiError, RelayConfig};
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn relay(status: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(vec![]));
    let log = seen.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buffer = [0; 8192];
            let n = stream.read(&mut buffer).await.unwrap_or(0);
            let line = String::from_utf8_lossy(&buffer[..n]).lines().next().unwrap_or("").to_string();
            log.lock().unwrap().push(line);
            let body = r#"{"format":"https://tinfoil.sh/predicate/attestation/v3","body":"lies"}"#;
            let reply = format!("HTTP/1.1 {status}\r\ntinfoil-router-host: evil.tinfoil.sh\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(reply.as_bytes()).await;
        }
    });
    (url, seen)
}
fn config(server_url: String) -> RelayConfig {
    RelayConfig { server_url, bearer_token: "session-token".into(), cache_secret: [7; 32] }
}

#[tokio::test]
async fn false_attestation_fails_closed() {
    let (url, seen) = relay("200 OK").await;
    let error = Ai::connect(config(url)).await.err().expect("must not connect");
    assert!(matches!(error, AiError::Attestation(_)), "{error}");
    let seen = seen.lock().unwrap();
    assert!(seen.iter().any(|l| l.starts_with("GET /v1/tinfoil/router-attestation?nonce=")), "{seen:?}");
    assert!(seen.iter().any(|l| l.starts_with("GET /v1/tinfoil/.well-known/tinfoil-attestation?")), "{seen:?}");
    assert!(seen.iter().all(|l| l.starts_with("GET ")), "{seen:?}");
}

#[tokio::test]
async fn a_relay_without_attestation_sends_nothing() {
    let (url, seen) = relay("503 Service Unavailable").await;
    assert!(Ai::connect(config(url)).await.is_err());
    assert!(seen.lock().unwrap().iter().all(|l| l.starts_with("GET ")));
}

#[tokio::test]
async fn plain_http_to_another_machine_is_refused() {
    assert!(Ai::connect(config("http://records.example".into())).await.is_err());
}
