//! Deleting an account, and keeping it after all.
use crate::{blobs::objects, support::*};
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use serde_json::json;
use std::time::Duration;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

async fn left_of(server: &TestServer, account: &str) -> i64 {
    let mut left = 0;
    for table in [
        "accounts",
        "passkeys",
        "principals",
        "sessions",
        "wrapped_keys",
        "account_keys",
        "log",
        "records",
        "blobs",
        "ceremonies",
        "usage",
    ] {
        let column = if table == "accounts" { "id" } else { "account" };
        let sql = sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table} WHERE {column} = $1"));
        let (count,): (i64,) = sqlx::query_as(sql)
            .bind(account)
            .fetch_one(server.database())
            .await
            .unwrap();
        left += count;
    }
    left
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_closes_at_once_and_erases_after_seven_days() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let bystander = Account::create(&server).await;
    let http = account.http.clone();
    for owner in [&account, &bystander] {
        let version = owner.version(&owner.device, "general", None);
        http.push_one(&owner.device.token, &version).await;
        put(&http, &owner.device.token, "b1", "general", vec![7; 100])
            .await
            .ok::<()>();
    }
    http.post("/passkey/add/start", &account.passkey_token, &())
        .await
        .ok::<PasskeyStart>();
    // A device alone cannot, and a hold does not get in the way of its own session.
    http.delete("/account", &account.device.token)
        .await
        .fails(403, "passkey_needed");
    let held = http
        .post("/account/hold", &account.passkey_token, &())
        .await;
    assert_eq!(held.status, 204);
    let closing: AccountClosing = http.delete("/account", &account.passkey_token).await.ok();
    let expected = json!({ "code": "account_closing", "erase_at": closing.erase_at });
    for reply in [
        http.get("/account", &account.device.token).await,
        http.get("/account", &account.passkey_token).await,
        http.get("/versions", &account.passkey_token).await,
        http.post("/account/hold", &account.passkey_token, &())
            .await,
        http.post("/passkey/add/start", &account.passkey_token, &())
            .await,
        http.login(&account.device.id, &account.device.secret).await,
    ] {
        reply.fails(423, "account_closing");
        assert_eq!(
            json!({ "code": reply.body["code"], "erase_at": reply.body["erase_at"] }),
            expected
        );
    }
    http.delete("/account/deletion", &account.device.token)
        .await
        .fails(403, "passkey_needed");
    // Asking again does not move the date.
    server.advance_clock(DAY);
    let again = server.passkey_login(&account.id).await.token;
    assert_eq!(
        http.delete("/account", &again).await.ok::<AccountClosing>(),
        closing
    );

    server.advance_clock(6 * DAY - Duration::from_secs(60));
    server.clean_up().await;
    let last = server.passkey_login(&account.id).await.token;
    http.get("/account", &last)
        .await
        .fails(423, "account_closing");
    assert_eq!(objects(&server), 2);

    // Several instances at once.
    server.advance_clock(Duration::from_secs(120));
    tokio::join!(server.clean_up(), server.clean_up(), server.clean_up());
    server.clean_up().await;
    http.login(&account.device.id, &account.device.secret)
        .await
        .fails(401, "sign_in_failed");
    assert_eq!(left_of(&server, &account.id).await, 0);
    assert_eq!(objects(&server), 1);
    http.login(&bystander.device.id, &bystander.device.secret)
        .await
        .ok::<Session>();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_passkey_keeps_the_account_and_everything_goes_on() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let http = account.http.clone();
    http.delete("/account", &account.passkey_token)
        .await
        .ok::<AccountClosing>();
    server.advance_clock(8 * DAY);
    let token = server.passkey_login(&account.id).await.token;

    // The job meets someone who is keeping the account just now: it leaves it alone.
    let mut keeping = server.database().begin().await.unwrap();
    sqlx::query("UPDATE accounts SET erase_at = NULL WHERE id = $1")
        .bind(&account.id)
        .execute(&mut *keeping)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), server.clean_up())
        .await
        .expect("the job does not wait");
    keeping.rollback().await.unwrap();

    for _ in 0..2 {
        let kept = http.delete("/account/deletion", &token).await;
        assert_eq!(kept.status, 204, "safe to repeat");
    }
    server.clean_up().await;
    http.get("/account", &token).await.ok::<AccountState>();
    http.login(&account.device.id, &account.device.secret)
        .await
        .ok::<Session>();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_that_was_never_set_up_goes_at_once() {
    let server = TestServer::start().await;
    let http = Http::new(&server);
    let session = server.passkey_session().await;
    let gone = http.delete("/account", &session.token).await;
    assert_eq!(gone.status, 204);
    assert_eq!(left_of(&server, &session.account).await, 0);
    http.get("/account", &session.token)
        .await
        .fails(401, "unauthorized");
}
