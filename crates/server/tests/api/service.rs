//! Things that hold for the whole service.
use crate::support::*;
use anamnesis_protocol::*;
use anamnesis_server::{
    AndroidApp,
    test_support::{SoftPasskey, TestServer},
};
use serde_json::{Value, json};
use std::{
    io,
    net::SocketAddr,
    sync::{Arc, Mutex},
};

#[tokio::test(flavor = "multi_thread")]
async fn a_second_instance_finishes_what_the_first_began() {
    let server = TestServer::start().await;
    let first = Http::new(&server);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = Http {
        url: format!("http://{}/v1", listener.local_addr().unwrap()),
        ..first.clone()
    };
    let router = server.second_instance().await;
    tokio::spawn(async move {
        axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .unwrap()
    });

    let start: PasskeyStart = first.post("/passkey/register/start", "", &()).await.ok();
    let (_, credential) = SoftPasskey::register(&start, &server.url);
    let finish = PasskeyFinish {
        ceremony: start.ceremony,
        credential,
    };
    let session: Session = second
        .post("/passkey/register/finish", "", &finish)
        .await
        .ok();
    first
        .post("/passkey/register/finish", "", &finish)
        .await
        .fails(400, "ceremony_expired");
    first
        .get("/account", &session.token)
        .await
        .fails(404, "account_not_set_up");

    let account = Account::create(&server).await;
    let challenge: Challenge = first.post("/auth/challenge", "", &()).await.ok();
    let signature = account
        .device
        .secret
        .sign_challenge(&challenge.challenge)
        .unwrap();
    let login = KeyLogin {
        challenge_id: challenge.challenge_id,
        principal: account.device.id.clone(),
        signature,
    };
    let (a, b) = tokio::join!(
        first.post("/auth/key", "", &login),
        second.post("/auth/key", "", &login)
    );
    assert_eq!([a, b].iter().filter(|r| r.status.is_success()).count(), 1);
    // Pushes through both keep one chain.
    let versions: Vec<_> = (0..20)
        .map(|_| account.version(&account.device, "general", None))
        .collect();
    futures_util::future::join_all(versions.iter().enumerate().map(|(i, v)| {
        if i % 2 == 0 {
            first.push_one(&account.device.token, v)
        } else {
            second.push_one(&account.device.token, v)
        }
    }))
    .await;
    let entries = first.pull(&account.device.token, 0).await.entries;
    assert_eq!(entries.len(), 20);
    check_chain(&entries);
}

#[tokio::test(flavor = "multi_thread")]
async fn files_for_the_apps() {
    let server = TestServer::start().await;
    let get = async |server: &TestServer, path: &str| {
        let response = reqwest::get(format!("{}/.well-known/{path}", server.url))
            .await
            .unwrap();
        (
            response.status().as_u16(),
            response.json::<Value>().await.unwrap(),
        )
    };
    assert_eq!(get(&server, "assetlinks.json").await.0, 404);
    assert_eq!(get(&server, "apple-app-site-association").await.0, 404);
    let server = TestServer::start_with(|c| {
        c.android = Some(AndroidApp {
            package: "org.example.app".into(),
            cert_sha256: vec![[0xab; 32]],
        });
        c.apple_app_ids = vec!["TEAM.org.example.app".into()];
    })
    .await;
    let (status, links) = get(&server, "assetlinks.json").await;
    assert_eq!(
        (status, &links[0]["target"]["package_name"]),
        (200, &json!("org.example.app"))
    );
    assert_eq!(
        links[0]["target"]["sha256_cert_fingerprints"][0],
        ["AB"; 32].join(":")
    );
    assert_eq!(
        get(&server, "apple-app-site-association").await,
        (
            200,
            json!({ "webcredentials": { "apps": ["TEAM.org.example.app"] } })
        )
    );

    // The Android app signs in from its own origin: base64url of the certificate's hash.
    let http = Http::new(&server);
    let origin = |byte: &str| format!("android:apk-key-hash:{byte}");
    for (origin, good) in [
        (origin("q6urq6urq6urq6urq6urq6urq6urq6urq6urq6urq6s"), true),
        (origin(&"A".repeat(43)), false),
    ] {
        let start: PasskeyStart = http.post("/passkey/register/start", "", &()).await.ok();
        let (_, credential) = SoftPasskey::register(&start, &origin);
        let reply = http
            .post(
                "/passkey/register/finish",
                "",
                &PasskeyFinish {
                    ceremony: start.ceremony,
                    credential,
                },
            )
            .await;
        assert_eq!(reply.status.is_success(), good, "{origin} {reply:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn errors_and_headers() {
    let server = TestServer::start().await;
    let http = Http::new(&server);
    let health = reqwest::get(format!("{}/healthz", server.url))
        .await
        .unwrap();
    assert_eq!(health.status(), 200);
    assert_eq!(health.headers()["x-content-type-options"], "nosniff");
    assert_eq!(health.headers()["cache-control"], "no-store");
    http.get("/nothing", "").await.fails(404, "not_found");
    http.get("/auth/key", "")
        .await
        .fails(405, "method_not_allowed");
    // The answer does not repeat what was sent.
    let reply = http
        .post(
            "/auth/key",
            "",
            &json!({ "challenge_id": "secret-value", "principal": 7 }),
        )
        .await;
    reply.fails(400, "bad_json");
    assert!(!reply.body.to_string().contains("secret-value"));
    let long = json!({ "challenge_id": "x".repeat(70_000) });
    http.post("/auth/key", "", &long)
        .await
        .fails(413, "too_large");
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_in_routes_are_rate_limited() {
    let server = TestServer::start_with(|c| c.limits.sign_in = 5).await;
    let http = Http::new(&server);
    for _ in 0..5 {
        http.post("/auth/challenge", "", &())
            .await
            .ok::<Challenge>();
    }
    http.post("/auth/challenge", "", &())
        .await
        .fails(429, "rate_limited");
    // One allowance for all of them, and none of it for other routes.
    http.post("/passkey/login/start", "", &())
        .await
        .fails(429, "rate_limited");
    assert_eq!(
        reqwest::get(format!("{}/healthz", server.url))
            .await
            .unwrap()
            .status(),
        200
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn clean_up_removes_only_what_is_over() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let abandoned = server.passkey_session().await;
    let fresh = server.passkey_session().await;
    account
        .http
        .post("/auth/challenge", "", &())
        .await
        .ok::<Challenge>();
    account
        .http
        .post("/passkey/login/start", "", &())
        .await
        .ok::<PasskeyStart>();
    for sql in [
        "UPDATE challenges SET expires_at = 1",
        "UPDATE ceremonies SET expires_at = 1",
    ] {
        sqlx::query(sql).execute(server.database()).await.unwrap();
    }
    for id in [&abandoned.account, &account.id] {
        sqlx::query("UPDATE accounts SET created_at = 1 WHERE id = $1")
            .bind(id)
            .execute(server.database())
            .await
            .unwrap();
    }
    server.clean_up().await;
    account
        .http
        .get("/account", &abandoned.token)
        .await
        .fails(401, "unauthorized");
    account
        .http
        .get("/account", &fresh.token)
        .await
        .fails(404, "account_not_set_up");
    account
        .http
        .get("/account", &account.device.token)
        .await
        .ok::<AccountState>();
    let (left,): (i64,) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM challenges) + (SELECT count(*) FROM ceremonies)",
    )
    .fetch_one(server.database())
    .await
    .unwrap();
    assert_eq!(left, 0);
}

#[derive(Clone, Default)]
struct Buffer(Arc<Mutex<Vec<u8>>>);
impl io::Write for Buffer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().extend(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn logs_hold_no_ids_tokens_or_queries() {
    let buffer = Buffer::default();
    let writer = buffer.clone();
    // For the whole test program, at the most detailed level that the server offers.
    tracing_subscriber::fmt()
        .json()
        .with_env_filter("off,anamnesis_server=trace")
        .with_writer(move || writer.clone())
        .init();
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let version = account.version(&account.device, "general", None);
    account.http.push_one(&account.device.token, &version).await;
    crate::blobs::put(
        &account.http,
        &account.device.token,
        "blob-in-path",
        "general",
        vec![1],
    )
    .await;
    account
        .http
        .get("/pairings?prefix=QUERY1", &account.device.token)
        .await;
    let log = String::from_utf8(buffer.0.lock().unwrap().clone()).unwrap();
    assert!(
        log.contains("\"route\":\"/v1/blobs/{id}\"") && log.contains("\"status\":200"),
        "{log}"
    );
    for secret in [
        &account.id,
        &account.device.id,
        &account.device.token,
        &version.record,
        &version.ciphertext,
    ] {
        assert!(!log.contains(secret.as_str()));
    }
    for secret in ["blob-in-path", "QUERY1", "127.0.0.1", "?"] {
        assert!(!log.contains(secret), "{secret}");
    }
}
