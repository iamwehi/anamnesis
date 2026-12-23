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
    /// Kinds that may call it, of "passkey", "device", "agent" and "recovery".
    allowed: &'static [&'static str],
}

#[tokio::test(flavor = "multi_thread")]
async fn every_route_checks_the_kind_of_caller() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let grants = || vec![grant("general", Access::ReadAndPropose)];
    let agent = account.add(PrincipalKind::Agent, grants()).await;
    let revoked = account.add(PrincipalKind::Device, vec![]).await;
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
    let setup = json!({ "account_sign_public": account.key.sign_public(), "certs": [], "wrapped_keys": [], "prf_wraps": [], "manifest": update.manifest });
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
            &["passkey", "device", "agent", "recovery"],
        ),
        route(
            Method::POST,
            "/account/update",
            json!(stale),
            &["passkey", "device", "recovery"],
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
            &["device", "agent", "recovery"],
        ),
        route(Method::POST, "/tombstones", json!(tombstone), &["device"]),
        route(
            Method::PUT,
            "/blobs/x?collection=general",
            json!("data"),
            &["device"],
        ),
        route(
            Method::GET,
            "/blobs/x?collection=general",
            none.clone(),
            &["device", "agent"],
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
            &["device"],
        ),
        route(
            Method::POST,
            "/passkey/add/finish",
            json!({ "ceremony": "x", "credential": {} }),
            &["device"],
        ),
        route(Method::GET, "/passkeys", Value::Null, &["device"]),
        route(Method::DELETE, "/passkeys/AAAA", Value::Null, &["device"]),
        route(
            Method::GET,
            "/account/status",
            Value::Null,
            &["passkey", "device", "agent", "recovery"],
        ),
        // Nothing to undo yet, so these change nothing.
        route(
            Method::DELETE,
            "/account/deletion",
            Value::Null,
            &["recovery"],
        ),
        route(
            Method::DELETE,
            "/account/freeze",
            Value::Null,
            &["recovery"],
        ),
        route(
            Method::POST,
            "/account/replace-key",
            Value::Null,
            &["recovery"],
        ),
        // These would end the sessions, so only the refusals are tried here.
        route(Method::POST, "/account/freeze", Value::Null, &["recovery"]),
        route(
            Method::DELETE,
            "/account?now=true",
            Value::Null,
            &["recovery"],
        ),
        // Last, because it closes the account.
        route(
            Method::DELETE,
            "/account",
            none,
            &["recovery", "device", "passkey"],
        ),
    ];
    let callers = [
        ("agent", agent.token.as_str()),
        ("passkey", account.passkey_token.as_str()),
        ("recovery", account.recovery.token.as_str()),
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
        // Those who may not first: an allowed DELETE /account ends the other sessions.
        for (kind, token) in callers.iter().filter(|(kind, _)| !allowed.contains(kind)) {
            let reply = call(token).await;
            assert_eq!(
                (reply.status.as_u16(), reply.body["code"].as_str()),
                (403, Some("not_allowed")),
                "{kind} {method} {path}"
            );
        }
        if path == "/account?now=true" || (method == Method::POST && path == "/account/freeze") {
            continue;
        }
        let ends = method == Method::DELETE && path == "/account";
        for (kind, token) in callers.iter().filter(|(kind, _)| allowed.contains(kind)) {
            let reply = call(token).await;
            assert!(
                !matches!(reply.status.as_u16(), 401 | 403 | 405 | 500),
                "{kind} {method} {path}: {reply:?}"
            );
            if ends {
                break;
            }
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
        principal: account.recovery.id.clone(),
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
