use crate::support::*;
use anamnesis_protocol::*;
use anamnesis_server::test_support::{SoftPasskey, TestServer};
use serde_json::{Value, json};

async fn start(http: &Http, step: &str) -> PasskeyStart {
    http.post(&format!("/passkey/{step}/start"), "", &())
        .await
        .ok()
}
async fn finish(http: &Http, step: &str, start: &PasskeyStart, credential: Value) -> Reply {
    let body = PasskeyFinish {
        ceremony: start.ceremony.clone(),
        credential,
    };
    http.post(&format!("/passkey/{step}/finish"), "", &body)
        .await
}

#[tokio::test(flavor = "multi_thread")]
async fn sign_up_and_sign_in_without_a_user_name() {
    let server = TestServer::start().await;
    let http = Http::new(&server);
    let options = start(&http, "register").await;
    let selection = &options.options["authenticatorSelection"];
    assert_eq!(
        (&selection["residentKey"], &selection["userVerification"]),
        (&json!("required"), &json!("required"))
    );
    // base64url of "anamnesis/prf/v1"
    assert_eq!(
        options.options["extensions"],
        json!({ "prf": { "eval": { "first": "YW5hbW5lc2lzL3ByZi92MQ" } } })
    );
    let (mut passkey, credential) = SoftPasskey::register(&options, &server.url);
    let session: Session = finish(&http, "register", &options, credential.clone())
        .await
        .ok();
    assert_eq!(session.principal, None);
    http.get("/account", &session.token)
        .await
        .fails(404, "account_not_set_up");
    finish(&http, "register", &options, credential)
        .await
        .fails(400, "ceremony_expired");

    for counter in [0, 5, 6] {
        passkey.counter = counter;
        let options = start(&http, "login").await;
        assert_eq!(options.options["userVerification"], "required");
        assert!(
            options.options["allowCredentials"]
                .as_array()
                .is_none_or(|a| a.is_empty())
        );
        let credential = passkey.login(&options);
        let again: Session = finish(&http, "login", &options, credential.clone())
            .await
            .ok();
        assert_eq!(again.account, session.account);
        finish(&http, "login", &options, credential)
            .await
            .fails(400, "ceremony_expired");
    }
    // A counter that goes back means a copied authenticator.
    let options = start(&http, "login").await;
    finish(&http, "login", &options, passkey.login(&options))
        .await
        .fails(401, "sign_in_failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn weak_or_foreign_credentials_are_refused() {
    let server = TestServer::start().await;
    let http = Http::new(&server);
    let options = start(&http, "register").await;
    let (passkey, credential) = SoftPasskey::register(&options, &server.url);
    finish(&http, "register", &options, credential)
        .await
        .ok::<Session>();

    type Change = fn(&mut SoftPasskey);
    let changes: [Change; 2] = [
        |p| p.user_verified = false,
        |p| p.origin = "https://evil.example".into(),
    ];
    for change in changes {
        let options = start(&http, "register").await;
        let (mut weak, _) = SoftPasskey::register(&options, &server.url);
        change(&mut weak);
        finish(&http, "register", &options, weak.registration(&options))
            .await
            .fails(400, "passkey_refused");
    }
    // The same credential ID for a second account.
    let options = start(&http, "register").await;
    finish(&http, "register", &options, passkey.registration(&options))
        .await
        .fails(400, "passkey_refused");
    // Not discoverable.
    let options = start(&http, "register").await;
    let (_, mut credential) = SoftPasskey::register(&options, &server.url);
    credential["clientExtensionResults"]["credProps"]["rk"] = json!(false);
    finish(&http, "register", &options, credential)
        .await
        .fails(400, "passkey_not_discoverable");

    let mut passkey = passkey;
    for change in changes {
        change(&mut passkey);
        let options = start(&http, "login").await;
        finish(&http, "login", &options, passkey.login(&options))
            .await
            .fails(401, "sign_in_failed");
        (passkey.user_verified, passkey.origin) = (true, server.url.clone());
    }
    let options = start(&http, "login").await;
    let mut credential = passkey.login(&options);
    credential["response"]["signature"] =
        passkey.login(&start(&http, "login").await)["response"]["signature"].clone();
    finish(&http, "login", &options, credential)
        .await
        .fails(401, "sign_in_failed");
    // An unknown passkey, and a registration ceremony used for sign-in.
    let options = start(&http, "register").await;
    let (unknown, _) = SoftPasskey::register(&options, &server.url);
    let login = start(&http, "login").await;
    finish(&http, "login", &login, unknown.login(&login))
        .await
        .fails(401, "sign_in_failed");
    finish(&http, "login", &options, passkey.login(&options))
        .await
        .fails(400, "ceremony_expired");
}

#[tokio::test(flavor = "multi_thread")]
async fn prf_output_is_never_accepted() {
    let server = TestServer::start().await;
    let http = Http::new(&server);
    let options = start(&http, "register").await;
    let (_, mut credential) = SoftPasskey::register(&options, &server.url);
    credential["clientExtensionResults"]["prf"]["results"] = json!({ "first": "c2VjcmV0" });
    let reply = finish(&http, "register", &options, credential.clone()).await;
    reply.fails(400, "prf_output_sent");
    // The ceremony was not used up, so the client can send it again without the secret.
    credential["clientExtensionResults"]["prf"] = json!({ "enabled": true });
    finish(&http, "register", &options, credential)
        .await
        .ok::<Session>();
}

#[tokio::test(flavor = "multi_thread")]
async fn prf_wraps_belong_to_the_accounts_passkey() {
    let server = TestServer::start().await;
    let http = Http::new(&server);
    let options = start(&http, "register").await;
    let (passkey, credential) = SoftPasskey::register(&options, &server.url);
    let session: Session = finish(&http, "register", &options, credential.clone())
        .await
        .ok();
    let credential_id = credential["id"].as_str().unwrap().to_owned();
    assert_eq!(passkey.credential_id.len(), 32);
    // Another account cannot attach a wrap to it.
    let mut stranger = Account::create(&server).await;
    let wrap = PrfWrap {
        credential_id: credential_id.clone(),
        sealed: "A".repeat(97) + "A",
    };
    let mut update = stranger.next_update(vec![], vec![], vec![]);
    update.prf_wraps = vec![wrap.clone()];
    stranger.send(&update).await.fails(400, "unknown_passkey");
    // Move the passkey to that account, as if it had been registered for it.
    sqlx::query("UPDATE passkeys SET account = $1 WHERE account = $2")
        .bind(&stranger.id)
        .bind(&session.account)
        .execute(server.database())
        .await
        .unwrap();
    let state = stranger.apply(update).await;
    assert_eq!(state.prf_wraps, [wrap]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_device_adds_a_second_passkey() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let other = Account::create(&server).await;
    let http = account.http.clone();
    let token = account.device.token.clone();
    let begin = async || {
        http.post("/passkey/add/start", &token, &())
            .await
            .ok::<PasskeyStart>()
    };
    let end = async |token: &str, start: &PasskeyStart, credential: Value| {
        let body = PasskeyFinish {
            ceremony: start.ceremony.clone(),
            credential,
        };
        http.post("/passkey/add/finish", token, &body).await
    };
    let options = begin().await;
    assert_eq!(
        options.options["excludeCredentials"]
            .as_array()
            .map_or(0, Vec::len),
        0
    );
    assert_eq!(
        options.options["authenticatorSelection"]["residentKey"],
        "required"
    );
    assert!(options.options["extensions"]["prf"]["eval"]["first"].is_string());
    let (passkey, credential) = SoftPasskey::register(&options, &server.url);
    // Not by another account, and not as a sign-up. Neither uses it up.
    end(&other.device.token, &options, credential.clone())
        .await
        .fails(400, "ceremony_expired");
    finish(&http, "register", &options, credential.clone())
        .await
        .fails(400, "ceremony_expired");
    let mut leaking = credential.clone();
    leaking["clientExtensionResults"]["prf"]["results"] = json!({ "first": "c2VjcmV0" });
    end(&token, &options, leaking)
        .await
        .fails(400, "prf_output_sent");
    assert_eq!(end(&token, &options, credential.clone()).await.status, 204);
    end(&token, &options, credential.clone())
        .await
        .fails(400, "ceremony_expired");

    // It signs in to the same account, and can carry a PRF wrap.
    let login = start(&http, "login").await;
    let session: Session = finish(&http, "login", &login, passkey.login(&login))
        .await
        .ok();
    assert_eq!((&session.account, session.principal), (&account.id, None));
    let wrap = PrfWrap {
        credential_id: credential["id"].as_str().unwrap().into(),
        sealed: "A".repeat(98),
    };
    let mut update = account.next_update(vec![], vec![], vec![]);
    update.prf_wraps = vec![wrap.clone(), wrap.clone()];
    account.send(&update).await.fails(400, "duplicate_item");
    update.prf_wraps.pop();
    assert_eq!(account.apply(update).await.prf_wraps, [wrap]);

    // The next one is told about it, and the same credential is refused.
    let options = begin().await;
    assert_eq!(
        options.options["excludeCredentials"][0]["id"],
        credential["id"]
    );
    end(&token, &options, passkey.registration(&options))
        .await
        .fails(400, "passkey_refused");
    // A sign-up ceremony does not add a passkey.
    let sign_up = start(&http, "register").await;
    let (_, credential) = SoftPasskey::register(&sign_up, &server.url);
    end(&token, &sign_up, credential)
        .await
        .fails(400, "ceremony_expired");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_device_that_is_still_valid_adds_passkeys() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let grants = vec![grant("general", Access::ReadAndPropose)];
    let agent = account.add(PrincipalKind::Agent, grants).await;
    let second = account.add(PrincipalKind::Device, vec![]).await;
    let http = account.http.clone();
    let options: PasskeyStart = http
        .post("/passkey/add/start", &second.token, &())
        .await
        .ok();
    let (_, credential) = SoftPasskey::register(&options, &server.url);
    let body = PasskeyFinish {
        ceremony: options.ceremony,
        credential,
    };
    for token in [
        &agent.token,
        &account.recovery.token,
        &account.passkey_token,
    ] {
        http.post("/passkey/add/start", token, &())
            .await
            .fails(403, "not_allowed");
        http.post("/passkey/add/finish", token, &body)
            .await
            .fails(403, "not_allowed");
    }
    account.revoke(&second.id).await;
    http.post("/passkey/add/finish", &second.token, &body)
        .await
        .fails(401, "principal_revoked");
    let (passkeys,): (i64,) = sqlx::query_as("SELECT count(*) FROM passkeys")
        .fetch_one(server.database())
        .await
        .unwrap();
    assert_eq!(passkeys, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_has_a_limited_number_of_passkeys() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, token) = (&account.http, &account.device.token);
    let mut last = None;
    // The last two are begun while there is room for one.
    for n in 0..20 {
        let options: PasskeyStart = http.post("/passkey/add/start", token, &()).await.ok();
        if n == 19 {
            last = Some(
                http.post("/passkey/add/start", token, &())
                    .await
                    .ok::<PasskeyStart>(),
            );
        }
        let (_, credential) = SoftPasskey::register(&options, &server.url);
        let body = PasskeyFinish {
            ceremony: options.ceremony,
            credential,
        };
        assert_eq!(
            http.post("/passkey/add/finish", token, &body).await.status,
            204
        );
    }
    let options = last.unwrap();
    let (_, credential) = SoftPasskey::register(&options, &server.url);
    let body = PasskeyFinish {
        ceremony: options.ceremony,
        credential,
    };
    http.post("/passkey/add/finish", token, &body)
        .await
        .fails(409, "too_many_passkeys");
    http.post("/passkey/add/start", token, &())
        .await
        .fails(409, "too_many_passkeys");
}

#[tokio::test(flavor = "multi_thread")]
async fn passkeys_are_listed_and_removed_with_all_they_opened() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let other = Account::create(&server).await;
    let http = account.http.clone();
    let token = account.device.token.clone();
    let add = async |name: Value| {
        let start: PasskeyStart = http.post("/passkey/add/start", &token, &()).await.ok();
        let (passkey, credential) = SoftPasskey::register(&start, &server.url);
        let mut body = json!({ "ceremony": start.ceremony, "credential": credential });
        if !name.is_null() {
            body["name"] = name;
        }
        (
            passkey,
            credential,
            http.post("/passkey/add/finish", &token, &body).await,
        )
    };
    let sign_in = async |passkey: &SoftPasskey| {
        let login = start(&http, "login").await;
        finish(&http, "login", &login, passkey.login(&login)).await
    };
    assert_eq!(http.get("/passkeys", &token).await.body, json!([]));
    let (first, credential, reply) = add(Value::Null).await;
    assert_eq!(reply.status, 204);
    let (second, _, reply) = add(json!("Work phone")).await;
    assert_eq!(reply.status, 204);
    add(json!("a\u{202e}b")).await.2.fails(400, "bad_name");
    let id = credential["id"].as_str().unwrap();
    let list = http.get("/passkeys", &token).await.body;
    assert_eq!(list.as_array().unwrap().len(), 2);
    assert_eq!(
        (&list[0]["id"], &list[0]["name"], &list[0]["last_used_at"]),
        (&json!(id), &json!("Passkey 1"), &Value::Null)
    );
    assert_eq!(list[1]["name"], "Work phone");
    assert!(list[0]["created_at"].as_i64().unwrap() > 1_700_000_000_000);
    assert_eq!(list[0].as_object().unwrap().len(), 4);

    let by_first: Session = sign_in(&first).await.ok();
    let again: Session = sign_in(&first).await.ok();
    let by_second: Session = sign_in(&second).await.ok();
    let list = http.get("/passkeys", &token).await.body;
    assert!(list[0]["last_used_at"].as_i64() >= list[0]["created_at"].as_i64());
    let mut update = account.next_update(vec![], vec![], vec![]);
    update.prf_wraps = vec![PrfWrap {
        credential_id: id.into(),
        sealed: "A".repeat(98),
    }];
    assert_eq!(account.apply(update).await.prf_wraps.len(), 1);

    let path = format!("/passkeys/{id}");
    http.delete(&path, &other.device.token)
        .await
        .fails(404, "not_found");
    http.delete("/passkeys/not*base64", &token)
        .await
        .fails(400, "bad_encoding");
    assert_eq!(http.delete(&path, &token).await.status, 204);
    http.delete(&path, &token).await.fails(404, "not_found");
    for session in [by_first, again] {
        http.get("/account", &session.token)
            .await
            .fails(401, "unauthorized");
    }
    sign_in(&first).await.fails(401, "sign_in_failed");
    let state: AccountState = http.get("/account", &token).await.ok();
    assert!(state.prf_wraps.is_empty());
    http.get("/account", &by_second.token)
        .await
        .ok::<AccountState>();
    // The last one can go too.
    let last = http.get("/passkeys", &token).await.body[0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        http.delete(&format!("/passkeys/{last}"), &token)
            .await
            .status,
        204
    );
    http.get("/account", &by_second.token)
        .await
        .fails(401, "unauthorized");
    http.login(&account.recovery.id, &account.recovery.secret)
        .await
        .ok::<Session>();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_removed_passkey_does_not_finish_what_it_began() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, token) = (&account.http, &account.device.token);
    for _ in 0..10 {
        let options: PasskeyStart = http.post("/passkey/add/start", token, &()).await.ok();
        let (passkey, credential) = SoftPasskey::register(&options, &server.url);
        let path = format!("/passkeys/{}", credential["id"].as_str().unwrap());
        assert_eq!(
            http.post(
                "/passkey/add/finish",
                token,
                &PasskeyFinish {
                    ceremony: options.ceremony,
                    credential
                }
            )
            .await
            .status,
            204
        );
        let login = start(http, "login").await;
        // At the same moment: the sign-in fails, or its session ends with the passkey.
        let (session, removed) = tokio::join!(
            finish(http, "login", &login, passkey.login(&login)),
            http.delete(&path, token)
        );
        assert_eq!(removed.status, 204);
        if session.status.is_success() {
            let session: Session = session.ok();
            http.get("/account", &session.token)
                .await
                .fails(401, "unauthorized");
        } else {
            session.fails(401, "sign_in_failed");
        }
    }
    // A request that passed the session check before the removal is stopped at the account lock.
    let options: PasskeyStart = http.post("/passkey/add/start", token, &()).await.ok();
    let (passkey, credential) = SoftPasskey::register(&options, &server.url);
    let body = PasskeyFinish {
        ceremony: options.ceremony,
        credential,
    };
    http.post("/passkey/add/finish", token, &body).await;
    let login = start(http, "login").await;
    let session: Session = finish(http, "login", &login, passkey.login(&login))
        .await
        .ok();
    let mut lock = server.database().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM accounts WHERE id = $1 FOR UPDATE")
        .bind(&account.id)
        .execute(&mut *lock)
        .await
        .unwrap();
    let delete = tokio::spawn({
        let http = http.clone();
        async move { http.delete("/account", &session.token).await }
    });
    tokio::time::sleep(std::time::Duration::from_millis(500)).await;
    sqlx::query("DELETE FROM passkeys WHERE account = $1")
        .bind(&account.id)
        .execute(&mut *lock)
        .await
        .unwrap();
    lock.commit().await.unwrap();
    delete.await.unwrap().fails(401, "unauthorized");
    http.get("/account", token).await.ok::<AccountState>();
}
