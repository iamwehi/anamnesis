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

/// As Samsung Pass may do: a "packed" attestation although none was asked for, with a certificate that
/// cannot be read.
#[tokio::test(flavor = "multi_thread")]
async fn an_attestation_nobody_asked_for_is_ignored() {
    use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as B64};
    use serde_cbor_2::Value as Cbor;
    let server = TestServer::start().await;
    let http = Http::new(&server);
    let options = start(&http, "register").await;
    let (passkey, mut credential) = SoftPasskey::register(&options, &server.url);
    let object = &mut credential["response"]["attestationObject"];
    let bytes = B64.decode(object.as_str().unwrap()).unwrap();
    let Cbor::Map(mut fields) = serde_cbor_2::from_slice(&bytes).unwrap() else {
        panic!()
    };
    let text = |t: &str| Cbor::Text(t.into());
    let statement = [
        (text("alg"), Cbor::Integer(-7)),
        (text("sig"), Cbor::Bytes(vec![1; 70])),
        (text("x5c"), Cbor::Array(vec![Cbor::Bytes(vec![0x30, 1])])),
    ];
    fields.insert(text("fmt"), text("packed"));
    fields.insert(text("attStmt"), Cbor::Map(statement.into()));
    *object = json!(B64.encode(serde_cbor_2::to_vec(&Cbor::Map(fields)).unwrap()));
    let session: Session = finish(&http, "register", &options, credential).await.ok();

    let options = start(&http, "login").await;
    let again: Session = finish(&http, "login", &options, passkey.login(&options))
        .await
        .ok();
    assert_eq!(again.account, session.account);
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

/// The body for `/passkey/add/finish`, as an honest app makes it.
fn adding(account: &Account, start: &PasskeyStart, credential: Value) -> AddPasskey {
    AddPasskey {
        ceremony: start.ceremony.clone(),
        prf_wrap: prf(
            &account.id,
            credential["id"].as_str().unwrap(),
            1,
            &account.key,
        ),
        credential,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_second_passkey_opens_the_same_account() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let other = Account::create(&server).await;
    let http = account.http.clone();
    let token = account.passkey_token.clone();
    let begin = async || {
        http.post("/passkey/add/start", &token, &())
            .await
            .ok::<PasskeyStart>()
    };
    let end =
        async |token: &str, body: &AddPasskey| http.post("/passkey/add/finish", token, body).await;
    let options = begin().await;
    assert_eq!(
        options.options["excludeCredentials"][0]["id"],
        account.credential_id
    );
    assert_eq!(
        options.options["authenticatorSelection"]["residentKey"],
        "required"
    );
    assert!(options.options["extensions"]["prf"]["eval"]["first"].is_string());
    let (passkey, credential) = SoftPasskey::register(&options, &server.url);
    let good = adding(&account, &options, credential.clone());
    // Not by another account, and not as a sign-up. Neither uses it up.
    end(&other.passkey_token, &good)
        .await
        .fails(400, "ceremony_expired");
    finish(&http, "register", &options, credential.clone())
        .await
        .fails(400, "ceremony_expired");
    let mut leaking = good.clone();
    leaking.credential["clientExtensionResults"]["prf"]["results"] = json!({ "first": "c2VjcmV0" });
    end(&token, &leaking).await.fails(400, "prf_output_sent");
    assert_eq!(end(&token, &good).await.status, 204);
    end(&token, &good).await.fails(400, "ceremony_expired");

    // It signs in to the same account, and gets its own way to the account key.
    let login = start(&http, "login").await;
    let session: Session = finish(&http, "login", &login, passkey.login(&login))
        .await
        .ok();
    assert_eq!((&session.account, session.principal), (&account.id, None));
    let state: AccountState = http.get("/account", &session.token).await.ok();
    assert_eq!((state.prf_wrap, state.passkeys), (Some(good.prf_wrap), 2));

    // The same credential is refused, and a sign-up ceremony does not add a passkey.
    let options = begin().await;
    let again = adding(&account, &options, passkey.registration(&options));
    end(&token, &again).await.fails(400, "passkey_refused");
    let sign_up = start(&http, "register").await;
    let (_, credential) = SoftPasskey::register(&sign_up, &server.url);
    end(&token, &adding(&account, &sign_up, credential))
        .await
        .fails(400, "ceremony_expired");
}

/// Without its PRF wrap a passkey would sign in and open nothing.
#[tokio::test(flavor = "multi_thread")]
async fn no_passkey_is_added_without_its_prf_wrap() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, token) = (&account.http, &account.passkey_token);
    type Change = fn(&mut Value);
    let changes: [(Change, &str); 4] = [
        (
            |b| drop(b.as_object_mut().unwrap().remove("prf_wrap")),
            "bad_json",
        ),
        (|b| b["prf_wrap"]["sealed"] = json!(""), "bad_length"),
        (
            |b| b["prf_wrap"]["credential_id"] = json!("AAAA"),
            "wrong_passkey",
        ),
        (|b| b["prf_wrap"] = Value::Null, "bad_json"),
    ];
    for (change, code) in changes {
        let start: PasskeyStart = http.post("/passkey/add/start", token, &()).await.ok();
        let (passkey, credential) = SoftPasskey::register(&start, &server.url);
        let mut body = json!(adding(&account, &start, credential));
        change(&mut body);
        http.post("/passkey/add/finish", token, &body)
            .await
            .fails(400, code);
        let login = self::start(http, "login").await;
        finish(http, "login", &login, passkey.login(&login))
            .await
            .fails(401, "sign_in_failed");
    }
    let state: AccountState = http.get("/account", token).await.ok();
    assert_eq!(state.passkeys, 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_account_has_a_limited_number_of_passkeys() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, token) = (&account.http, &account.passkey_token);
    let begin = async || {
        http.post("/passkey/add/start", token, &())
            .await
            .ok::<PasskeyStart>()
    };
    let end = async |start: PasskeyStart| {
        let (_, credential) = SoftPasskey::register(&start, &server.url);
        let body = adding(&account, &start, credential);
        http.post("/passkey/add/finish", token, &body).await
    };
    for _ in 0..18 {
        assert_eq!(end(begin().await).await.status, 204);
    }
    // Two are begun while there is room for one.
    let (one, two) = (begin().await, begin().await);
    assert_eq!(end(one).await.status, 204);
    end(two).await.fails(409, "too_many_passkeys");
    http.post("/passkey/add/start", token, &())
        .await
        .fails(409, "too_many_passkeys");
}
