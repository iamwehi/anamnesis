//! One hostile account must not slow down the others. A program of its own, so that other tests do
//! not disturb the timing.
#[allow(dead_code)]
#[path = "../api/support.rs"]
mod support;

use anamnesis_protocol::*;
use anamnesis_server::{Secret, test_support::TestServer};
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use support::*;

/// One test at a time.
static TURN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// What an app does in one sync, and the health check. Returns the time of the slowest request.
async fn sync(server: &TestServer, victim: &Account, after: &mut u64) -> Duration {
    let (http, token) = (&victim.http, &victim.device.token);
    let mut slowest = Duration::ZERO;
    let mut start = Instant::now();
    let mut lap = || {
        slowest = slowest.max(start.elapsed());
        start = Instant::now();
    };
    http.get("/account", token).await.ok::<AccountState>();
    lap();
    let version = victim.version(&victim.device, "general", None);
    lap();
    assert!(matches!(
        http.push_one(token, &version).await,
        PushOutcome::Accepted { .. }
    ));
    lap();
    *after = http.pull(token, *after).await.entries.last().unwrap().seq;
    lap();
    put(http, token, &id(), "general", vec![1; 1000])
        .await
        .ok::<()>();
    lap();
    assert_eq!(
        reqwest::get(format!("{}/healthz", server.url))
            .await
            .unwrap()
            .status(),
        200
    );
    lap();
    slowest
}

/// The worst that can happen: every write of the hostile account waits for its row lock for ever.
#[tokio::test(flavor = "multi_thread")]
async fn requests_that_hang_hold_up_only_their_own_account() {
    let _turn = TURN.lock().await;
    let server = TestServer::start_with(|c| {
        c.database_connections = 6;
        c.relay.api_key = Some(Secret::new("key"));
        // Accepts connections and never answers.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        c.relay.test_upstream = Some(
            format!("http://{}", silent.local_addr().unwrap())
                .parse()
                .unwrap(),
        );
        std::mem::forget(silent);
    })
    .await;
    let hostile = Account::create(&server).await;
    let victim = Account::create(&server).await;
    let version = hostile.version(&hostile.device, "general", None);
    hostile.http.push_one(&hostile.device.token, &version).await;

    let mut lock = server.database().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM accounts WHERE id = $1 FOR UPDATE")
        .bind(&hostile.id)
        .execute(&mut *lock)
        .await
        .unwrap();

    let update = json!(hostile.next_update(vec![], vec![], vec![]));
    let approval = json!({ "account_sign_public": hostile.key.sign_public(), "cert": hostile.certs[0], "wrapped_keys": [], "manifest": hostile.current });
    let routes = [
        (Method::POST, "/account/update", update),
        (Method::POST, "/pairings/x/approve", approval),
        (
            Method::POST,
            "/versions",
            json!({ "versions": [hostile.version(&hostile.device, "general", None)] }),
        ),
        (
            Method::POST,
            "/tombstones",
            json!(hostile.tombstone(&hostile.device, &version)),
        ),
        (
            Method::PUT,
            "/blobs/x?collection=general&key_version=1",
            json!("data"),
        ),
        (Method::DELETE, "/blobs/x?collection=general", Value::Null),
        (Method::GET, "/versions", Value::Null),
        (Method::GET, "/account", Value::Null),
        (Method::DELETE, "/account", Value::Null),
    ];
    let mut tasks = tokio::task::JoinSet::new();
    let refused = Arc::new(AtomicUsize::new(0));
    // Together fewer than the limit of open requests, so that all of them get in.
    for (method, path, body) in routes {
        for _ in 0..6 {
            let (http, token, refused) = (
                hostile.http.clone(),
                if method == Method::DELETE && path == "/account" {
                    hostile.passkey_token.clone()
                } else {
                    hostile.device.token.clone()
                },
                refused.clone(),
            );
            let (method, body) = (method.clone(), body.clone());
            tasks.spawn(async move {
                let reply = http
                    .send(method, path, &token, (!body.is_null()).then_some(&body))
                    .await;
                if reply.body["code"] == "account_busy" {
                    refused.fetch_add(1, Ordering::Relaxed);
                }
                (path, reply.status.as_u16())
            });
        }
    }
    for _ in 0..8 {
        let request = hostile
            .http
            .client
            .post(format!("{}/tinfoil/proxy/v1/responses", hostile.http.url))
            .bearer_auth(&hostile.device.token)
            .header("x-tinfoil-enclave-url", "https://inference.tinfoil.sh")
            .header("ehbp-encapsulated-key", "0a".repeat(32))
            .body([&[0, 0, 0, 20][..], &[1; 20]].concat());
        tasks.spawn(async move {
            let _ = request.timeout(Duration::from_secs(8)).send().await;
            ("relay", 0)
        });
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    // Of 12 changes at once, one waits for the lock and the others were turned away at once.
    assert_eq!(refused.load(Ordering::Relaxed), 11);

    let mut after = 0;
    for _ in 0..20 {
        let slowest = sync(&server, &victim, &mut after).await;
        assert!(slowest < Duration::from_secs(1), "{slowest:?}");
    }
    lock.rollback().await.unwrap();
    while let Some(done) = tasks.join_next().await {
        let (path, status) = done.unwrap();
        assert!(status < 500, "{path} {status}");
    }
}

/// The finding of the security review: many large account updates at once, with everything else.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_hostile_account_does_not_slow_down_a_sync() {
    let _turn = TURN.lock().await;
    let server = TestServer::start().await;
    let hostile = Arc::new(Account::create(&server).await);
    let victim = Account::create(&server).await;
    // As much work as an update can cause. It is refused only at the very end, so it can be sent again.
    let copies = (0..2000)
        .map(|n| fake_key("account", &format!("collection:general:{}", n + 2)))
        .collect();
    let update = hostile.next_update(vec![], vec![], copies);
    let requests = Arc::new([
        ("/account/update", json!(update)),
        (
            "/versions",
            json!({ "versions": (0..100).map(|_| hostile.version(&hostile.device, "general", None)).collect::<Vec<_>>() }),
        ),
    ]);
    let stop = Arc::new(AtomicBool::new(false));
    let mut tasks = tokio::task::JoinSet::new();
    for n in 0..60 {
        let (hostile, requests, stop) = (hostile.clone(), requests.clone(), stop.clone());
        tasks.spawn(async move {
            let mut codes = std::collections::BTreeMap::<String, usize>::new();
            while !stop.load(Ordering::Relaxed) {
                let token = &hostile.device.token;
                let reply = match requests.get(n % 4) {
                    Some((path, body)) => hostile.http.post(path, token, body).await,
                    None => {
                        hostile
                            .http
                            .get(if n % 4 == 2 { "/versions" } else { "/account" }, token)
                            .await
                    }
                };
                assert!(reply.status.as_u16() < 500, "{reply:?}");
                *codes
                    .entry(reply.body["code"].as_str().unwrap_or("ok").into())
                    .or_default() += 1;
            }
            codes
        });
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    let mut after = 0;
    let mut times = Vec::new();
    for _ in 0..30 {
        times.push(sync(&server, &victim, &mut after).await);
    }
    stop.store(true, Ordering::Relaxed);
    let mut codes = std::collections::BTreeMap::<String, usize>::new();
    while let Some(done) = tasks.join_next().await {
        for (code, count) in done.unwrap() {
            *codes.entry(code).or_default() += count;
        }
    }
    times.sort_unstable();
    println!(
        "slowest request of each sync: median {:?}, worst {:?}; hostile answers: {codes:?}",
        times[15], times[29]
    );
    // The attack was real: updates got as far as the last check, and pushes were stored.
    assert!(
        codes["bad_manifest"] > 0 && codes["ok"] > 0 && codes["account_busy"] > 0,
        "{codes:?}"
    );
    assert!(
        times[15] < Duration::from_millis(500) && times[29] < Duration::from_secs(2),
        "{times:?}"
    );
}
