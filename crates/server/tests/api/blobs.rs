pub use crate::support::put;
use crate::support::*;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn get(http: &Http, token: &str, blob: &str, collection: &str) -> (u16, Vec<u8>) {
    let url = format!("{}/blobs/{blob}?collection={collection}", http.url);
    let response = http
        .client
        .get(url)
        .bearer_auth(token)
        .send()
        .await
        .unwrap();
    (
        response.status().as_u16(),
        response.bytes().await.unwrap().to_vec(),
    )
}
pub fn objects(server: &TestServer) -> usize {
    std::fs::read_dir(server.blob_dir()).unwrap().count()
}

#[tokio::test(flavor = "multi_thread")]
async fn blobs_are_stored_once_and_hidden_when_deleted() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, token) = (&account.http, &account.device.token);
    // More than one 8 MiB part.
    let data: Vec<u8> = (0..20_000_000u32).map(|i| (i % 251) as u8).collect();
    assert_eq!(
        put(http, token, "scan", "general", data.clone())
            .await
            .status,
        204
    );
    assert_eq!(
        put(http, token, "scan", "general", data.clone())
            .await
            .status,
        204
    );
    assert_eq!(objects(&server), 1);
    put(http, token, "scan", "general", vec![1])
        .await
        .fails(409, "blob_exists");
    put(http, token, "scan", "sensitive", data.clone())
        .await
        .fails(409, "blob_exists");
    put(http, token, "empty", "general", vec![])
        .await
        .fails(400, "empty_body");
    let (status, read) = get(http, token, "scan", "general").await;
    assert!(status == 200 && read == data);
    assert_eq!(get(http, token, "scan", "sensitive").await.0, 404);
    assert_eq!(
        http.delete("/blobs/scan?collection=general", token)
            .await
            .status,
        204
    );
    assert_eq!(get(http, token, "scan", "general").await.0, 404);
    assert_eq!(objects(&server), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn agents_only_read_granted_blobs_and_accounts_are_apart() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let other = Account::create(&server).await;
    let agent = account
        .add(
            PrincipalKind::Agent,
            vec![grant("general", Access::ReadAndPropose)],
        )
        .await;
    let (http, token) = (&account.http, &account.device.token);
    put(http, token, "open", "general", vec![1; 50])
        .await
        .ok::<()>();
    put(http, token, "hidden", "sensitive", vec![2; 50])
        .await
        .ok::<()>();
    assert_eq!(
        get(http, &agent.token, "open", "general").await,
        (200, vec![1; 50])
    );
    assert_eq!(get(http, &agent.token, "hidden", "sensitive").await.0, 403);
    assert_eq!(get(http, &agent.token, "hidden", "general").await.0, 404);
    assert_eq!(
        get(http, &other.device.token, "open", "general").await.0,
        404
    );
    // The same ID in another account is another blob.
    put(http, &other.device.token, "open", "general", vec![9; 50])
        .await
        .ok::<()>();
    http.delete("/blobs/open?collection=general", &other.device.token)
        .await;
    assert_eq!(
        get(http, token, "open", "general").await,
        (200, vec![1; 50])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_blob_leaves_nothing_behind() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let url = format!(
        "{}/blobs/big?collection=general&key_version=1",
        account.http.url
    );
    let data = vec![0; (64 << 20) + 1];
    // The server may answer and close before everything is sent.
    if let Ok(response) = account
        .http
        .client
        .put(url)
        .bearer_auth(&account.device.token)
        .body(data)
        .send()
        .await
    {
        assert_eq!(response.status(), 413);
    }
    assert_eq!(
        get(&account.http, &account.device.token, "big", "general")
            .await
            .0,
        404
    );
    server.clean_up().await;
    assert_eq!(objects(&server), 0);
}

/// Sends the head of an upload and the first byte, then stops.
async fn stalled_upload(account: &Account, blob: &str, size: usize) -> tokio::net::TcpStream {
    let host = account
        .http
        .url
        .strip_prefix("http://")
        .unwrap()
        .split('/')
        .next()
        .unwrap();
    let mut socket = tokio::net::TcpStream::connect(host).await.unwrap();
    let head = format!(
        "PUT /v1/blobs/{blob}?collection=general&key_version=1 HTTP/1.1\r\nhost: {host}\r\nauthorization: Bearer {}\r\ncontent-length: {size}\r\n\r\nx",
        account.device.token
    );
    socket.write_all(head.as_bytes()).await.unwrap();
    socket
}
async fn reservations(server: &TestServer) -> i64 {
    sqlx::query_as::<_, (i64,)>("SELECT count(*) FROM blob_garbage WHERE size IS NOT NULL")
        .fetch_one(server.database())
        .await
        .unwrap()
        .0
}

#[tokio::test(flavor = "multi_thread")]
async fn the_quota_is_checked_before_the_upload_and_counts_those_under_way() {
    let server = TestServer::start_with(|c| c.account_storage_bytes = 10_000).await;
    let account = Account::create(&server).await;
    let (http, token) = (&account.http, &account.device.token);
    // The answer comes although the body never does.
    let mut socket = stalled_upload(&account, "big", 10_001).await;
    let mut answer = [0; 12];
    tokio::time::timeout(Duration::from_secs(5), socket.read_exact(&mut answer))
        .await
        .expect("an early answer")
        .unwrap();
    assert_eq!(&answer, b"HTTP/1.1 507");
    assert_eq!(objects(&server), 0);

    let _open = [
        stalled_upload(&account, "one", 4_000).await,
        stalled_upload(&account, "two", 4_000).await,
    ];
    while reservations(&server).await < 2 {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    put(http, token, "three", "general", vec![1; 2_001])
        .await
        .fails(507, "storage_full");
    put(http, token, "three", "general", vec![1; 1_000])
        .await
        .ok::<()>();
    // An upload that never ended stops counting after a while.
    sqlx::query("UPDATE blob_garbage SET delete_after = 1")
        .execute(server.database())
        .await
        .unwrap();
    put(http, token, "four", "general", vec![1; 9_000])
        .await
        .ok::<()>();
    put(http, token, "five", "general", vec![1; 1])
        .await
        .fails(507, "storage_full");
    // A repeated upload is not new data.
    put(http, token, "four", "general", vec![1; 9_000])
        .await
        .ok::<()>();

    let chunks = futures_util::stream::iter([Ok::<_, std::io::Error>("data")]);
    let request = http
        .client
        .put(format!(
            "{}/blobs/six?collection=general&key_version=1",
            http.url
        ))
        .bearer_auth(token);
    let response = request
        .body(reqwest::Body::wrap_stream(chunks))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 411);
}
