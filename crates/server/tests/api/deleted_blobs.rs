//! Files that a device deleted: kept, listed and restored.
use crate::{blobs::objects, support::*};
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use serde_json::{Value, json};
use std::time::Duration;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

async fn put_for(account: &Account, blob: &str, record: &str, data: Vec<u8>) -> Reply {
    let collection = format!("general&record={record}");
    let (http, token) = (&account.http, &account.device.token);
    put(http, token, blob, &collection, data).await
}
async fn delete(account: &Account, blob: &str) -> Reply {
    let path = format!("/blobs/{blob}?collection=general");
    account.http.delete(&path, &account.device.token).await
}
async fn read(account: &Account, blob: &str) -> Option<Vec<u8>> {
    let url = format!("{}/blobs/{blob}?collection=general", account.http.url);
    let request = account.http.client.get(url);
    let reply = request.bearer_auth(&account.device.token).send().await;
    let reply = reply.unwrap();
    match reply.status().as_u16() {
        200 => Some(reply.bytes().await.unwrap().to_vec()),
        404 => None,
        other => panic!("{other}"),
    }
}
async fn restore(account: &Account, blob: &str) -> Reply {
    let path = format!("/blobs/{blob}/restore");
    let token = &account.passkey_token;
    account.http.post(&path, token, &()).await
}
async fn listed(account: &Account, path: &str) -> Vec<Value> {
    let reply: Value = account.http.get(path, &account.passkey_token).await.ok();
    assert_eq!(reply["has_more"], false);
    reply["blobs"].as_array().unwrap().clone()
}
async fn deleted(account: &Account) -> Vec<Value> {
    listed(account, "/blobs/deleted").await
}
async fn sign_in(server: &TestServer, account: &mut Account) {
    let device = &mut account.device;
    let session = account.http.login(&device.id, &device.secret).await;
    device.token = session.ok::<Session>().token;
    account.passkey_token = server.passkey_login(&account.id).await.token;
}
async fn stored(server: &TestServer, account: &Account) -> i64 {
    let (bytes,): (i64,) = sqlx::query_as("SELECT stored_bytes FROM accounts WHERE id = $1")
        .bind(&account.id)
        .fetch_one(server.database())
        .await
        .unwrap();
    bytes
}

/// A thief deletes the only scan. The owner gets it back, on any of their phones.
#[tokio::test(flavor = "multi_thread")]
async fn the_owner_restores_what_a_thief_deleted() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    assert_eq!(
        put_for(&account, "scan", "doc", vec![7; 50]).await.status,
        204
    );
    assert_eq!(
        put_for(&account, "other", "doc", vec![8; 9]).await.status,
        204
    );
    for _ in 0..2 {
        assert_eq!(delete(&account, "scan").await.status, 204);
    }
    assert_eq!(read(&account, "scan").await, None);
    assert_eq!(stored(&server, &account).await, 9);
    // The thief cannot put anything else in its place, nor claim it for another document.
    put_for(&account, "scan", "junk", vec![9; 50])
        .await
        .fails(409, "blob_exists");

    let found = deleted(&account).await.remove(0);
    let until = &found["erase_at"];
    let expected = json!({ "id": "scan", "collection": "general", "size": 50, "record": "doc", "key_version": 1, "erase_at": until });
    assert_eq!(found, expected);
    assert_eq!(
        listed(&account, "/blobs").await,
        [
            json!({ "id": "other", "collection": "general", "size": 9, "record": "doc", "key_version": 1 })
        ]
    );
    for _ in 0..2 {
        assert_eq!(
            restore(&account, "scan").await.status,
            204,
            "safe to repeat"
        );
    }
    restore(&account, "unknown").await.fails(404, "not_found");
    assert!(deleted(&account).await.is_empty());
    assert_eq!(stored(&server, &account).await, 59);

    assert_eq!(read(&account, "scan").await, Some(vec![7; 50]));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_that_still_has_the_file_can_upload_it_again() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    put_for(&account, "scan", "doc", vec![7; 50]).await;
    delete(&account, "scan").await;
    assert_eq!(
        put_for(&account, "scan", "junk", vec![7; 50]).await.status,
        204
    );
    assert_eq!(read(&account, "scan").await, Some(vec![7; 50]));
    assert_eq!(stored(&server, &account).await, 50);
    assert_eq!(objects(&server), 1);
    // It still belongs to its own document.
    delete(&account, "scan").await;
    assert_eq!(deleted(&account).await[0]["record"], "doc");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deleted_file_is_erased_after_thirty_days() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    for blob in ["a", "b"] {
        put_for(&account, blob, "doc", vec![1; 5]).await;
        delete(&account, blob).await;
    }
    server.advance_clock(29 * DAY);
    server.clean_up().await;
    assert_eq!(objects(&server), 2);
    sign_in(&server, &mut account).await;
    // By a device this time.
    let token = &account.device.token;
    let restored = account.http.post("/blobs/a/restore", token, &()).await;
    assert_eq!(restored.status, 204);
    server.advance_clock(2 * DAY);
    tokio::join!(server.clean_up(), server.clean_up());
    server.clean_up().await;
    sign_in(&server, &mut account).await;
    assert_eq!(objects(&server), 1);
    assert!(deleted(&account).await.is_empty());
    assert_eq!(listed(&account, "/blobs").await[0]["id"], "a");
    restore(&account, "b").await.fails(404, "not_found");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_tombstone_erases_the_files_of_its_own_document_only() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, token) = (&account.http, &account.device.token);
    let [doc, junk] = [(); 2].map(|()| account.version(&account.device, "general", None));
    http.push(token, vec![doc.clone(), junk.clone()]).await;
    for (blob, record) in [
        ("live", &doc.record),
        ("kept", &doc.record),
        ("scan", &junk.record),
    ] {
        put_for(&account, blob, record, vec![1; 10]).await;
    }
    put(http, token, "unnamed", "general", vec![1; 10]).await;
    for blob in ["kept", "unnamed"] {
        delete(&account, blob).await;
    }
    let before = stored(&server, &account).await;
    let version = account.tombstone(&account.device, &doc);
    http.post("/tombstones", token, &version)
        .await
        .ok::<LogEntry>();
    assert_eq!(objects(&server), 2);
    assert_eq!(read(&account, "live").await, None);
    assert_eq!(read(&account, "scan").await, Some(vec![1; 10]));
    let kept = deleted(&account).await;
    assert_eq!((kept.len(), &kept[0]["id"]), (1, &json!("unnamed")));
    let after = stored(&server, &account).await;
    let ciphertext = doc.ciphertext.len() as i64 * 3 / 4;
    assert_eq!(before - after, 10 + ciphertext);
    // A late upload does not bring a file of that document back.
    put_for(&account, "late", &doc.record, vec![1; 10])
        .await
        .fails(409, "record_deleted");
    server.clean_up().await;
    assert_eq!(objects(&server), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn kept_files_neither_fill_the_quota_nor_push_each_other_out() {
    let server = TestServer::start_with(|c| c.account_storage_bytes = 100).await;
    let account = Account::create(&server).await;
    put_for(&account, "scan", "doc", vec![7; 30]).await;
    // The thief deletes the scan and then as much junk as it can.
    delete(&account, "scan").await;
    put_for(&account, "junk", "junk", vec![1; 70]).await;
    assert_eq!(delete(&account, "junk").await.status, 204);
    // The owner's uploads still have the whole quota.
    assert_eq!(
        put_for(&account, "new", "doc", vec![2; 100]).await.status,
        204
    );
    // No more is kept, and what cannot be kept stays where it is.
    delete(&account, "new").await.fails(409, "too_many_deleted");
    assert_eq!(read(&account, "new").await, Some(vec![2; 100]));
    assert_eq!(stored(&server, &account).await, 100);
    server.clean_up().await;
    // A full quota does not stop the owner.
    assert_eq!(restore(&account, "scan").await.status, 204);
    assert_eq!(read(&account, "scan").await, Some(vec![7; 30]));
    put_for(&account, "more", "doc", vec![3])
        .await
        .fails(507, "storage_full");
}

#[tokio::test(flavor = "multi_thread")]
async fn both_lists_come_in_pages_and_an_erased_account_leaves_nothing() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let other = Account::create(&server).await;
    put_for(&other, "theirs", "doc", vec![1]).await;
    delete(&other, "theirs").await;
    for n in 0..5 {
        put_for(&account, &format!("live{n}"), "doc", vec![1]).await;
        put_for(&account, &format!("gone{n}"), "doc", vec![1]).await;
        delete(&account, &format!("gone{n}")).await;
    }
    let token = &account.passkey_token;
    for (path, name) in [("/blobs", "live"), ("/blobs/deleted", "gone")] {
        let (mut after, mut found, mut pages) = (String::new(), vec![], 0);
        loop {
            let url = format!("{path}?limit=2&after={after}");
            let page: Value = account.http.get(&url, token).await.ok();
            let ids = page["blobs"].as_array().unwrap().iter();
            found.extend(ids.map(|b| b["id"].as_str().unwrap().to_owned()));
            after = found.last().unwrap().clone();
            pages += 1;
            if page["has_more"] == false {
                break;
            }
        }
        let all: Vec<_> = (0..5).map(|n| format!("{name}{n}")).collect();
        assert_eq!((found, pages), (all, 3));
    }
    account
        .http
        .delete("/account", token)
        .await
        .ok::<AccountClosing>();
    server.advance_clock(8 * DAY);
    server.clean_up().await;
    assert_eq!(objects(&server), 1, "only the other account's");
}

/// Every connection is taken, for longer than a request waits for one.
#[tokio::test(flavor = "multi_thread")]
async fn a_busy_database_is_reported_as_busy() {
    let server = TestServer::start_with(|c| c.database_connections = 1).await;
    let mut account = Account::create(&server).await;
    let challenge: Challenge = account.http.post("/auth/challenge", "", &()).await.ok();
    let login = KeyLogin {
        principal: account.device.id.clone(),
        signature: account
            .device
            .secret
            .sign_challenge(&challenge.challenge)
            .unwrap(),
        challenge_id: challenge.challenge_id,
    };
    let held = server.database().acquire().await.unwrap();
    let passkey = &account.passkey_token;
    let update = account.next_update(vec![], vec![], vec![]);
    let (http, token) = (&account.http, &account.device.token);
    let replies = tokio::join!(
        http.get("/account", token),
        http.post("/auth/key", "", &login),
        http.post("/account/hold", passkey, &()),
        http.post("/account/update", token, &update),
    );
    for reply in [&replies.0, &replies.1, &replies.2, &replies.3] {
        reply.fails(503, "busy");
    }
    let request = http.client.get(format!("{}/account", http.url));
    let reply = request.bearer_auth(token).send().await.unwrap();
    assert_eq!(
        (reply.status().as_u16(), &reply.headers()["retry-after"]),
        (503, &"5".parse().unwrap())
    );
    drop(held);
    // Nothing was committed, so the same update still fits.
    account.apply(update).await;
}

/// With a single connection every request waits for the others, and none fails for it.
#[tokio::test(flavor = "multi_thread")]
async fn a_tiny_pool_is_slow_but_never_an_internal_error() {
    let server = TestServer::start_with(|c| c.database_connections = 1).await;
    let mut tasks = tokio::task::JoinSet::new();
    for _ in 0..6 {
        let account = Account::create(&server).await;
        tasks.spawn(async move {
            for _ in 0..5 {
                let http = &account.http;
                let passkey = &account.passkey_token;
                let (login, held, pulled, read) = tokio::join!(
                    http.login(&account.device.id, &account.device.secret),
                    http.post("/account/hold", passkey, &()),
                    http.get("/versions", &account.device.token),
                    http.get("/account", passkey),
                );
                for reply in [login, held, pulled, read] {
                    let status = reply.status.as_u16();
                    assert!(matches!(status, 200 | 204 | 503), "{reply:?}");
                }
                http.delete("/account/hold", passkey).await;
            }
        });
    }
    let clean = async {
        for _ in 0..20 {
            server.clean_up().await;
        }
    };
    let (_, results) = tokio::join!(clean, tasks.join_all());
    assert_eq!(results.len(), 6);
}

/// The list of files that stay must have a largest size.
#[tokio::test(flavor = "multi_thread")]
async fn an_account_has_at_most_fifty_thousand_live_files() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let fill = |from: i32, to: i32| {
        sqlx::query(
            "INSERT INTO blobs (account, id, collection, size, sha256, object_key, key_version)
             SELECT $1, 'f' || n, 'general', 1, '', 'none', 1 FROM generate_series($2, $3) n",
        )
        .bind(&account.id)
        .bind(from)
        .bind(to)
        .execute(server.database())
    };
    fill(1, 49_999).await.unwrap();
    assert_eq!(put_for(&account, "last", "doc", vec![1]).await.status, 204);
    put_for(&account, "more", "doc", vec![1])
        .await
        .fails(507, "storage_full");
    // Safe to repeat, and a deletion makes room.
    assert_eq!(put_for(&account, "last", "doc", vec![1]).await.status, 204);
    assert_eq!(delete(&account, "f7").await.status, 204);
    assert_eq!(put_for(&account, "more", "doc", vec![1]).await.status, 204);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_file_names_the_version_of_its_key() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    account.rotate("general").await;
    let (http, token) = (&account.http, &account.device.token);
    // The helper says version 1.
    assert_eq!(
        put(http, token, "first", "general", vec![1]).await.status,
        204
    );
    for (query, code) in [
        ("collection=general&key_version=3", Some("bad_key_version")),
        ("collection=general&key_version=0", Some("bad_key_version")),
        (
            "collection=wearable_raw&key_version=1",
            Some("bad_key_version"),
        ),
        ("collection=general&key_version=2", None),
    ] {
        let url = format!("{}/blobs/new?{query}", http.url);
        let request = http.client.put(url).bearer_auth(token).body(vec![2]);
        let reply = request.send().await.unwrap();
        assert_eq!(reply.status().is_success(), code.is_none(), "{query}");
        if let Some(code) = code {
            assert_eq!(reply.json::<Value>().await.unwrap()["code"], code);
        }
    }
    let versions: Vec<_> = listed(&account, "/blobs")
        .await
        .iter()
        .map(|b| b["key_version"].clone())
        .collect();
    assert_eq!(versions, [json!(1), json!(2)]);
}
