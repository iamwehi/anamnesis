//! Who may call what.
use crate::support::*;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use reqwest::Method;
use serde_json::{Value, json};

struct Route {
    method: Method,
    path: String,
    body: Value,
    /// Kinds that may call it, of "passkey", "device" and "agent".
    allowed: &'static [&'static str],
}

#[tokio::test(flavor = "multi_thread")]
async fn every_route_checks_the_kind_of_caller() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let grants = || vec![grant("general", Access::ReadAndPropose)];
    let agent = account.add(PrincipalKind::Agent, grants()).await;
    let revoked = account.add(PrincipalKind::Agent, grants()).await;
    account.revoke(&revoked.id).await;
    let expired = account.add(PrincipalKind::Agent, grants()).await;
    sqlx::query("UPDATE principals SET expires_at = 1 WHERE id = $1")
        .bind(&expired.id)
        .execute(server.database())
        .await
        .unwrap();
    let old = server.passkey_login(&account.id).await;
    sqlx::query("UPDATE sessions SET expires_at = 1 WHERE principal IS NULL AND account = $1 AND token_hash = sha256(convert_to($2, 'UTF8'))")
        .bind(&account.id).bind(&old.token).execute(server.database()).await.unwrap();

    let update = account.next_update(vec![], vec![], vec![]);
    let setup = json!({ "account_sign_public": account.key.sign_public(), "certs": [], "wrapped_keys": [], "prf_wrap": { "credential_id": "", "sealed": "" }, "manifest": update.manifest });
    let approval = json!({ "account_sign_public": account.key.sign_public(), "cert": account.certs[0], "wrapped_keys": [], "manifest": update.manifest });
    let tombstone = account.tombstone(
        &account.device,
        &account.version(&account.device, "general", None),
    );
    let mut stale = update.clone();
    stale.manifest = account.current.clone().unwrap();
    let route = |method: Method, path: &str, body: Value, allowed| Route {
        method,
        path: path.into(),
        body,
        allowed,
    };
    let none = Value::Null;
    let routes = [
        route(Method::PUT, "/account", setup, &["passkey"]),
        route(
            Method::GET,
            "/account",
            none.clone(),
            &["passkey", "device", "agent"],
        ),
        route(
            Method::POST,
            "/account/update",
            json!(stale),
            &["passkey", "device"],
        ),
        route(
            Method::POST,
            "/versions",
            json!({ "versions": [] }),
            &["device", "agent"],
        ),
        route(
            Method::GET,
            "/versions?after=0",
            none.clone(),
            &["passkey", "device", "agent"],
        ),
        route(Method::POST, "/tombstones", json!(tombstone), &["device"]),
        route(
            Method::PUT,
            "/blobs/x?collection=general&key_version=1",
            json!("data"),
            &["device"],
        ),
        route(
            Method::GET,
            "/blobs/x?collection=general",
            none.clone(),
            &["passkey", "device", "agent"],
        ),
        route(
            Method::DELETE,
            "/blobs/x?collection=general",
            none.clone(),
            &["device"],
        ),
        route(
            Method::GET,
            "/pairings?prefix=ABCDEF",
            none.clone(),
            &["device"],
        ),
        route(Method::POST, "/pairings/x/approve", approval, &["device"]),
        route(
            Method::POST,
            "/pairings/x/decline",
            none.clone(),
            &["device"],
        ),
        route(
            Method::POST,
            "/tinfoil/proxy/v1/chat/completions",
            none.clone(),
            &["device"],
        ),
        route(
            Method::POST,
            "/passkey/add/start",
            none.clone(),
            &["passkey"],
        ),
        route(
            Method::POST,
            "/passkey/add/finish",
            json!({ "ceremony": "x", "credential": {}, "prf_wrap": { "credential_id": "", "sealed": "" } }),
            &["passkey"],
        ),
        route(Method::GET, "/blobs", Value::Null, &["passkey", "device"]),
        route(
            Method::GET,
            "/blobs/deleted",
            Value::Null,
            &["passkey", "device"],
        ),
        route(
            Method::POST,
            "/blobs/y/restore",
            Value::Null,
            &["passkey", "device"],
        ),
        // Nothing to undo yet, so this changes nothing.
        route(
            Method::DELETE,
            "/account/deletion",
            Value::Null,
            &["passkey"],
        ),
        route(
            Method::POST,
            "/account/sign-out-others",
            Value::Null,
            &["passkey"],
        ),
        route(Method::POST, "/account/hold", Value::Null, &["passkey"]),
        route(Method::DELETE, "/account/hold", Value::Null, &["passkey"]),
        route(
            Method::POST,
            "/account/key-copies",
            json!({ "wrapped_keys": [] }),
            &["device"],
        ),
        // Last, because it closes the account.
        route(Method::DELETE, "/account", none, &["passkey"]),
    ];
    let callers = [
        ("agent", agent.token.as_str()),
        ("passkey", account.passkey_token.as_str()),
        ("device", account.device.token.as_str()),
    ];
    let strangers = [
        ("", "unauthorized"),
        ("not-a-token", "unauthorized"),
        (old.token.as_str(), "unauthorized"),
        (revoked.token.as_str(), "principal_revoked"),
        (expired.token.as_str(), "principal_expired"),
    ];
    for Route {
        method,
        path,
        body,
        allowed,
    } in routes
    {
        let call = async |token: &str| {
            account
                .http
                .send(
                    method.clone(),
                    &path,
                    token,
                    (!body.is_null()).then_some(&body),
                )
                .await
        };
        for (token, code) in strangers {
            let reply = call(token).await;
            assert_eq!(
                (reply.status.as_u16(), reply.body["code"].as_str()),
                (401, Some(code)),
                "{method} {path}"
            );
        }
        for (kind, token) in callers.iter().filter(|(kind, _)| !allowed.contains(kind)) {
            let reply = call(token).await;
            let code = match allowed {
                ["passkey"] => "passkey_needed",
                _ if *kind == "agent" && allowed.contains(&"passkey") => "passkey_needed",
                _ => "not_allowed",
            };
            assert_eq!(
                (reply.status.as_u16(), reply.body["code"].as_str()),
                (403, Some(code)),
                "{kind} {method} {path}"
            );
        }
        for (kind, token) in callers.iter().filter(|(kind, _)| allowed.contains(kind)) {
            let reply = call(token).await;
            assert!(
                !matches!(reply.status.as_u16(), 401 | 403 | 405 | 500),
                "{kind} {method} {path}: {reply:?}"
            );
        }
        if path == "/account/hold" {
            // Or the next refusals would all be "busy".
            let token = &account.passkey_token;
            assert_eq!(account.http.delete(&path, token).await.status, 204);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn key_login_is_single_use_and_uniform() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, device) = (&account.http, &account.device);
    let challenge: Challenge = http.post("/auth/challenge", "", &()).await.ok();
    let signature = device.secret.sign_challenge(&challenge.challenge).unwrap();
    let login = KeyLogin {
        challenge_id: challenge.challenge_id.clone(),
        principal: device.id.clone(),
        signature,
    };
    http.post("/auth/key", "", &login).await.ok::<Session>();
    http.post("/auth/key", "", &login)
        .await
        .fails(401, "sign_in_failed");
    // A wrong try uses up the challenge.
    let challenge: Challenge = http.post("/auth/challenge", "", &()).await.ok();
    let signature = device.secret.sign_challenge(&challenge.challenge).unwrap();
    let good = KeyLogin {
        challenge_id: challenge.challenge_id,
        principal: device.id.clone(),
        signature,
    };
    let wrong = KeyLogin {
        principal: id(),
        ..good.clone()
    };
    http.post("/auth/key", "", &wrong)
        .await
        .fails(401, "sign_in_failed");
    http.post("/auth/key", "", &good)
        .await
        .fails(401, "sign_in_failed");
    // An expired one.
    let challenge: Challenge = http.post("/auth/challenge", "", &()).await.ok();
    sqlx::query("UPDATE challenges SET expires_at = 1")
        .execute(server.database())
        .await
        .unwrap();
    let signature = device.secret.sign_challenge(&challenge.challenge).unwrap();
    let late = KeyLogin {
        challenge_id: challenge.challenge_id,
        principal: device.id.clone(),
        signature,
    };
    http.post("/auth/key", "", &late)
        .await
        .fails(401, "sign_in_failed");
    // Unknown and reserved names.
    for name in ["account", "nobody"] {
        http.login(name, &device.secret)
            .await
            .fails(401, "sign_in_failed");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_session_ends_no_later_than_its_cert_and_is_stored_hashed() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let agent = Principal::new();
    let soon = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
        + 60_000;
    let mut body = cert(
        &account.id,
        &agent,
        PrincipalKind::Agent,
        vec![grant("general", Access::Read)],
    );
    body.expires_at = Some(soon);
    let keys = account.wraps_for(&agent, &["general"]);
    account
        .send(&account.next_update(vec![account.key.sign_cert(&body)], vec![], keys))
        .await
        .ok::<AccountState>();
    let session: Session = account.http.login(&agent.id, &agent.secret).await.ok();
    assert_eq!(session.expires_at, soon);
    let (stored,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM sessions WHERE token_hash = sha256(convert_to($1, 'UTF8'))",
    )
    .bind(&session.token)
    .fetch_one(server.database())
    .await
    .unwrap();
    assert_eq!(stored, 1);
}
