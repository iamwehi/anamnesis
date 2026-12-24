//! Passkeys, and what only they allow. See `docs/accounts.md`.
use crate::support::*;
use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto::{self as crypto, AccountKey};
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{sync::Arc, time::Duration};

const LATER: Duration = Duration::from_secs(301);

fn needs_passkey<T: std::fmt::Debug>(result: Result<T>) {
    assert!(matches!(result, Err(ClientError::PasskeyNeeded)), "{result:?}");
}
fn is_date_in_a_week(at: i64) -> bool {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
    (6.9..7.1).contains(&((at as f64 - now as f64) / 86_400_000.0))
}

// ---- three kinds of passkeys ----

#[tokio::test(flavor = "multi_thread")]
async fn signing_up_with_each_kind_of_passkey() {
    let server = TestServer::start().await;
    for prf in [Prf::AtCreation, Prf::AtSignIn, Prf::Never] {
        let mut a = Device::new(&server).await;
        let result = try_sign_up(&server, &a, prf).await;
        if prf == Prf::Never {
            // The server has never heard of it, and the next try with another passkey works.
            assert!(matches!(result, Err(ClientError::PasskeyUnsuitable)));
            assert!(a.proxy.sent_to("POST /passkey/register/finish").is_empty() && a.proxy.sent_to("PUT").is_empty());
            assert_eq!(a.state(), State::NoAccount);
            needs_passkey(a.check_sign_out_everywhere_else().await);
            try_sign_up(&server, &a, Prf::AtSignIn).await.unwrap();
            assert_eq!(a.state(), State::Ready);
            continue;
        }
        a.passkey = Some(Arc::new(result.ok().unwrap()));
        a.create(condition("Asthma")).unwrap();
        a.sync().await.unwrap();
        assert_eq!(names_on_new_phone(&server, &a).await, ["Asthma"], "{prf:?}");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn the_second_confirmation() {
    let server = TestServer::start().await;
    let a = Device::new(&server).await;
    let request = a.begin_sign_up().await.unwrap();
    let (passkey, answer) = Passkey::create(&server, &request, Prf::AtSignIn);
    let PasskeyStep::Confirm(again) = a.finish_sign_up(&request.ceremony, &answer).await.unwrap() else { panic!() };
    // A sign-in with exactly this passkey, which asks for the output.
    let options: Value = serde_json::from_str(&again.options_json).unwrap();
    let id = BASE64_URL_SAFE_NO_PAD.encode(&passkey.key.credential_id);
    assert_eq!(options["allowCredentials"], json!([{ "type": "public-key", "id": id }]));
    let first: Value = serde_json::from_str(&request.options_json).unwrap();
    assert_eq!((&options["rpId"], &options["extensions"]["prf"], options["userVerification"].as_str()), (&first["rp"]["id"], &first["extensions"]["prf"], Some("required")));
    assert_ne!(options["challenge"], first["challenge"]);
    assert_eq!(again.ceremony, request.ceremony);
    assert!(a.proxy.sent_to("POST /passkey/register/finish").is_empty(), "nothing exists yet");

    // Another passkey answers. Then the user starts again, and what was abandoned is in nobody's way.
    let stranger = Passkey::create(&server, &request, Prf::AtSignIn).0;
    assert!(matches!(a.finish_sign_up(&again.ceremony, &stranger.sign(&again)).await, Err(ClientError::NotAllowed(_))));
    assert!(matches!(a.finish_sign_up(&again.ceremony, &passkey.sign(&again)).await, Err(ClientError::NotAllowed(_))), "used up");
    // An answer to a request that another one has replaced.
    let old = a.begin_sign_up().await.unwrap();
    let late = Passkey::create(&server, &old, Prf::AtCreation).1;
    a.begin_sign_up().await.unwrap();
    assert!(matches!(a.finish_sign_up(&old.ceremony, &late).await, Err(ClientError::NotAllowed(_))));
    assert!(a.proxy.sent_to("POST /passkey/register/finish").is_empty());
    let left = a.begin_sign_up().await.unwrap();
    try_sign_up(&server, &a, Prf::AtSignIn).await.unwrap();
    assert!(matches!(a.finish_sign_up(&left.ceremony, &answer).await, Err(ClientError::NotAllowed(_))));
    assert_eq!(a.state(), State::Ready);
}

#[tokio::test(flavor = "multi_thread")]
async fn adding_each_kind_of_passkey() {
    let server = TestServer::start().await;
    let mut a = sign_up(&server).await;
    a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();
    let mut made = Vec::new();
    for prf in [Prf::AtCreation, Prf::AtSignIn] {
        made.push(add_passkey(&server, &a, prf).await.unwrap());
    }
    assert!(matches!(add_passkey(&server, &a, Prf::Never).await, Err(ClientError::PasskeyUnsuitable)));
    assert_eq!(a.proxy.sent_to("POST /passkey/add/finish").len(), 2, "the third was never sent");
    // The account changes many times. These passkeys know an old epoch, but the key is the same.
    for _ in 0..3 {
        let agent = connect(&server, &a, "Helper", &GENERAL).await;
        a.end_agent_access(&agent.id()).await.unwrap();
    }
    for passkey in made {
        let b = Device::new(&server).await;
        assert_eq!(sign_in_with(&b, &passkey).await.unwrap(), State::Ready);
        b.sync().await.unwrap();
        assert_eq!(names(&b), ["Asthma"]);
        assert_eq!(sign_in_with(&a, &passkey).await.unwrap(), State::Ready);
    }

    // The same step is good once, and only for 5 minutes after a sign-in.
    let request = a.begin_add_passkey().await.unwrap();
    let (_, answer) = Passkey::create(&server, &request, Prf::AtCreation);
    assert_eq!(a.finish_add_passkey(&request.ceremony, &answer).await.unwrap(), PasskeyStep::Done);
    assert!(matches!(a.finish_add_passkey(&request.ceremony, &answer).await, Err(ClientError::NotAllowed(_))));
    let request = a.begin_add_passkey().await.unwrap();
    server.advance_clock(LATER);
    let (_, answer) = Passkey::create(&server, &request, Prf::AtCreation);
    needs_passkey(a.finish_add_passkey(&request.ceremony, &answer).await);
    needs_passkey(a.begin_add_passkey().await);
    sign_in(&a).await.unwrap();
    a.begin_add_passkey().await.unwrap();
    // The app was closed.
    a.restart();
    needs_passkey(a.begin_add_passkey().await);
    let agent = connect(&server, &a, "Helper", &GENERAL).await;
    assert!(matches!(agent.begin_add_passkey().await, Err(ClientError::NotAllowed(_))));
    assert!(matches!(agent.begin_sign_in().await.map(|_| ()), Ok(()) | Err(_)));
    assert!(matches!(agent.finish_sign_in("x", "{}").await, Err(ClientError::NotAllowed(_))));
    assert!(matches!(Device::new(&server).await.begin_add_passkey().await, Err(ClientError::SignedOut)));
}

// ---- signing in ----

/// The passkey exists, but the account was never set up. The same passkey finishes it.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_up_that_stopped_halfway() {
    let server = TestServer::start().await;
    let a = Device::new(&server).await;
    a.proxy.fail_after("PUT /account", 0);
    let request = a.begin_sign_up().await.unwrap();
    let (passkey, answer) = Passkey::create(&server, &request, Prf::AtCreation);
    assert!(matches!(a.finish_sign_up(&request.ceremony, &answer).await, Err(ClientError::Offline)));
    assert_eq!(a.state(), State::NoAccount);
    let mut b = Device::new(&server).await;
    assert_eq!(sign_in_with(&b, &passkey).await.unwrap(), State::Ready);
    b.create(condition("Asthma")).unwrap();
    b.sync().await.unwrap();
    a.proxy.honest();
    assert_eq!(sign_in_with(&a, &passkey).await.unwrap(), State::Ready);
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Asthma"]);
    b.passkey = Some(Arc::new(passkey));
    assert_eq!(sign_in(&b).await.unwrap(), State::Ready);
}

#[tokio::test(flavor = "multi_thread")]
async fn signing_in_with_the_wrong_passkey() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let other = sign_up(&server).await;
    a.create(condition("Asthma")).unwrap();
    // The records of one person never get into the account of another.
    let updates = a.proxy.sent_to("POST /account/update").len();
    match sign_in_with(&a, other.passkey.as_ref().unwrap()).await {
        Err(ClientError::NotAllowed(m)) => assert!(m.contains("another account"), "{m}"),
        r => panic!("{r:?}"),
    }
    assert_eq!(a.proxy.sent_to("POST /account/update").len(), updates);
    a.sync().await.unwrap();
    other.sync().await.unwrap();
    assert_eq!((names(&a), names(&other)), (vec!["Asthma".to_owned()], vec![]));
    // One that lost its output, for example in another password manager.
    let request = a.begin_sign_in().await.unwrap();
    let bare = a.passkey.as_ref().unwrap().key.login(&start_of(&request)).to_string();
    assert!(matches!(a.finish_sign_in(&request.ceremony, &bare).await, Err(ClientError::PasskeyUnsuitable)));
    // A phone that signs in again stays the same phone.
    let id = a.id();
    sign_in(&a).await.unwrap();
    assert_eq!(a.id(), id);
}

/// Every way in which the server can give a phone the wrong key for a passkey.
#[tokio::test(flavor = "multi_thread")]
async fn false_wraps() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let stranger = sign_up(&server).await;
    let passkey = a.passkey.clone().unwrap();
    let other = watch(&stranger.proxy, "GET /account");
    sign_in(&stranger).await.unwrap();
    let theirs = other.lock().unwrap()[0]["prf_wrap"].clone();
    let real = watch(&a.proxy, "GET /account");
    sign_in(&a).await.unwrap();
    let real = real.lock().unwrap()[0].clone();
    let id = real["prf_wrap"]["credential_id"].as_str().unwrap().to_owned();
    let account = real["account"].as_str().unwrap().to_owned();
    // Someone who knows the output, such as nobody but this test, wraps a key of their own.
    let own = |account: &str| crypto::prf_wrap(account, &id, &passkey.output, 1, &AccountKey::generate()).unwrap();

    let renamed = json!({ "credential_id": id, "sealed": theirs["sealed"] });
    let elsewhere = serde_json::to_value(own(theirs["account"].as_str().unwrap_or("x"))).unwrap();
    let cases = [
        ("none", Value::Null, "is missing"),
        ("of another passkey", theirs, "is missing"),
        ("of another account under this name", renamed, "cannot be opened"),
        ("made for another account", elsewhere, "cannot be opened"),
        ("damaged", json!({ "credential_id": id, "sealed": "AAAA" }), "cannot be opened"),
        ("another key", serde_json::to_value(own(&account)).unwrap(), "another account"),
    ];
    for (name, wrap, why) in cases {
        let c = phone_of(&server, &a).await;
        c.proxy.lie(move |route, value| {
            if route == "GET /account" {
                value["prf_wrap"] = wrap.clone();
            }
        });
        match sign_in(&c).await {
            Err(ClientError::Integrity(m)) if m.contains(why) => {}
            r => panic!("{name}: {r:?}"),
        }
        assert_eq!((c.state(), c.proxy.sent_to("POST /account/update").len()), (State::NoAccount, 0), "{name}");
    }
}

/// The key is the right one, but the state is an old one or a forged one.
#[tokio::test(flavor = "multi_thread")]
async fn a_false_state_under_the_same_key() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let seen = watch(&a.proxy, "GET /account");
    sign_in(&a).await.unwrap();
    let old = seen.lock().unwrap()[0].clone();
    a.proxy.honest();
    connect(&server, &a, "Agent", &GENERAL).await;
    a.sync().await.unwrap();
    for ended in [false, true] {
        if ended {
            for route in ["GET /account", "POST /auth/key"] {
                a.proxy.change_answer(route, 401, json!({ "code": "principal_revoked", "message": "" }));
            }
            assert!(a.sync().await.is_err());
            assert_eq!(a.phase(), Phase::AccessEnded);
            a.proxy.honest();
        }
        let served = old.clone();
        a.proxy.lie(move |route, value| {
            if route == "GET /account" {
                *value = served.clone();
            }
        });
        let result = sign_in(&a).await;
        // It may have been restored from a copy that is older than this phone.
        assert_restored(result);
        assert_eq!(a.phase(), Phase::LogChanged);
        assert!(a.proxy.sent_to("POST /account/update").iter().all(|r| !r.contains("\"kind\":\"device\"")));
        a.proxy.honest();
    }
    // It was not: the next sync finds everything as it was, and nothing has to be done.
    a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();
    assert_eq!(a.phase(), Phase::Open);
    sign_in(&a).await.unwrap();

    // The log says it, too.
    serve_log(&a.proxy, vec![]);
    assert_tampering(a.sync().await, "lost records");
    assert_restored(sign_in(&a).await);
    a.proxy.honest();
    a.sync().await.unwrap();
    assert_eq!((names(&a), a.phase()), (vec!["Asthma".to_owned()], Phase::Open));
}

/// The thief has the first account key, and the server helps: it shows a phone the account as it was. The
/// old wrap is genuine, so only its number tells.
#[tokio::test(flavor = "multi_thread")]
async fn an_old_wrap_for_a_phone_that_knows_the_new_key() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    let seen = watch(&b.proxy, "GET /account");
    sign_in(&b).await.unwrap();
    let old = seen.lock().unwrap()[0].clone();
    sign_out_others(&a).await;
    assert!(b.sync().await.is_err());
    // In between: this phone knows only the old key. The new one is accepted, with the same account ID.
    b.proxy.honest();
    sign_in(&b).await.unwrap();
    b.sync().await.unwrap();
    assert_eq!(b.fingerprint(), a.fingerprint());
    b.create(condition("Secret")).unwrap();

    for phone in [&a, &b] {
        for ended in [false, true] {
            // Also when the server says that the access has ended.
            if ended {
                for route in ["GET /account", "POST /auth/key"] {
                    phone.proxy.change_answer(route, 401, json!({ "code": "principal_revoked", "message": "" }));
                }
                assert!(phone.sync().await.is_err());
                assert_eq!(phone.phase(), Phase::AccessEnded);
                phone.proxy.honest();
            }
            let served = old.clone();
            phone.proxy.lie(move |route, value| {
                if route == "GET /account" {
                    *value = served.clone();
                }
            });
            let before = phone.proxy.sent_to("POST /account/update").len();
            assert_restored(sign_in(phone).await);
            assert_restored(add_passkey(&server, phone, Prf::AtCreation).await.map(|_| ()));
            assert_eq!(phone.proxy.sent_to("POST /account/update").len(), before);
            phone.proxy.honest();
        }
        phone.sync().await.unwrap();
        sign_in(phone).await.unwrap();
    }
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Secret"]);
}

/// Another key counts only with a higher generation. The number of the account state says nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_new_key_needs_a_higher_generation() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    a.sync().await.unwrap();
    let seen = watch(&a.proxy, "GET /account");
    sign_in(&a).await.unwrap();
    let real: AccountState = serde_json::from_value(seen.lock().unwrap()[0].clone()).unwrap();
    let passkey = a.passkey.clone().unwrap();
    let id = real.prf_wrap.as_ref().unwrap().credential_id.clone();
    let key = AccountKey::generate();
    // (generation, epoch of the state). This phone knows generation 1.
    for (wrap, state) in [(1, 1), (1, 1000), (2, 1), (2, 1000), (9, 2)] {
        let mut manifest: Manifest = serde_json::from_str(&real.manifest.manifest).unwrap();
        (manifest.epoch, manifest.certs, manifest.previous) = (state, vec![], (state > 1).then(|| EMPTY.into()));
        let served = AccountState {
            account_sign_public: key.sign_public(),
            certs: vec![],
            manifest: key.sign_manifest_v1(&manifest),
            prf_wrap: Some(crypto::prf_wrap(&real.account, &id, &passkey.output, wrap, &key).unwrap()),
            ..real.clone()
        };
        a.proxy.lie(move |route, value| {
            if route == "GET /account" {
                *value = serde_json::to_value(&served).unwrap();
            }
        });
        let sent = a.proxy.sent_to("POST /account/update").len();
        let result = sign_in(&a).await;
        if wrap > 1 {
            // Good for this phone. The server refuses what it signs, because it knows no such state.
            assert!(matches!(result, Err(ClientError::NotAllowed(_))), "{result:?}");
            assert!(a.proxy.sent_to("POST /account/update").len() > sent);
        } else {
            assert_restored(result);
        }
    }
}

// ---- a thief with an unlocked phone ----

#[tokio::test(flavor = "multi_thread")]
async fn a_thief_without_the_passkey() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let mut stolen = join(&server, &a).await;
    a.create(condition("Old")).unwrap();
    a.sync().await.unwrap();
    stolen.sync().await.unwrap();
    stolen.restart();
    // In the app.
    let before = stolen.proxy.sent.lock().unwrap().len();
    needs_passkey(stolen.begin_add_passkey().await);
    needs_passkey(stolen.check_sign_out_everywhere_else().await);
    needs_passkey(stolen.sign_out_everywhere_else().await);
    needs_passkey(stolen.delete_account().await);
    needs_passkey(stolen.keep_account().await);
    assert_eq!(stolen.proxy.sent.lock().unwrap().len(), before);
    // With the phone's keys and a program of their own.
    let thief = Rogue::new(&server, &stolen).await;
    let refused = async |method: &str, path: &str, body: Option<Value>| {
        let answer = thief.call(method, path, body).await;
        assert_eq!(answer["code"], "passkey_needed", "{method} {path}: {answer}");
    };
    refused("POST", "/passkey/add/start", None).await;
    refused("POST", "/account/hold", None).await;
    refused("DELETE", "/account/hold", None).await;
    refused("DELETE", "/account", None).await;
    refused("DELETE", "/account/deletion", None).await;
    // Another phone, signed with the account key that they hold.
    let key = crate::stolen::account_key(&stolen);
    let keys = crypto::PrincipalSecret::generate();
    let cert = PrincipalCert {
        account: thief.account.clone(),
        principal: id(),
        kind: PrincipalKind::Device,
        name: String::new(),
        sign_public: keys.sign_public(),
        kem_public: keys.kem_public(),
        grants: vec![],
        issued_at: 0,
        expires_at: None,
    };
    let next = crate::stolen::next_state(&key, &thief.state, vec![key.sign_cert(&cert)], vec![]);
    let update = AccountUpdate { certs: vec![key.sign_cert(&cert)], revocations: vec![], wrapped_keys: vec![], manifest: next.manifest };
    refused("POST", "/account/update", Some(serde_json::to_value(update).unwrap())).await;

    // An agent of theirs is all they can add, and it goes too.
    let agent = connect(&server, &stolen, "Spy", &GENERAL).await;
    sign_out_others(&a).await;
    a.create(condition("New")).unwrap();
    a.sync().await.unwrap();
    for spy in [&stolen, &agent] {
        assert!(matches!(spy.sync().await, Err(ClientError::SignedOut)));
        assert_eq!((spy.phase(), names(spy)), (Phase::AccessEnded, vec!["Old".to_owned()]));
    }
    let record = thief.record(condition("Planted"), None, RecordState::Confirmed);
    let sealed = thief.seal(&record, seen_nothing());
    for (method, path, body) in [("GET", "/account", None), ("GET", "/versions?after=0", None), ("POST", "/versions", Some(json!({ "versions": [sealed] })))] {
        assert_eq!(thief.call(method, path, body).await["code"], "unauthorized", "{path}");
    }
    // Even with everything that the server has, their keys open nothing new.
    let now = Rogue::new(&server, &a).await;
    assert!(now.state.wrapped_keys.iter().all(|w| w.principal != thief.principal));
    assert!(now.state.wrapped_keys.iter().all(|w| key.unwrap_collection_key(&thief.account, w).is_err()));
    let last = sealed_of(now.log().await.last().unwrap()).clone();
    assert!(thief.keys.values().all(|k| crypto::open_version(&last, k, &now.secret.sign_public()).is_err()));
}

// ---- deleting the account ----

#[tokio::test(flavor = "multi_thread")]
async fn deleting_and_keeping_the_account() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let mut b = join(&server, &a).await;
    a.create(condition("Asthma")).unwrap();
    a.sync().await.unwrap();
    b.sync().await.unwrap();
    server.advance_clock(LATER);
    needs_passkey(a.delete_account().await);
    assert_eq!(a.phase(), Phase::Open);
    sign_in(&a).await.unwrap();
    let date = a.delete_account().await.unwrap();
    assert!(is_date_in_a_week(date - 301_000), "{date}");
    assert_eq!(a.delete_account().await.unwrap(), date, "asking again does not move it");
    // Both keep their records and know the date, also after a restart.
    let sync = b.sync().await;
    assert!(matches!(&sync, Err(ClientError::NotAllowed(m)) if m.contains("being deleted")), "{sync:?}");
    b.restart();
    for device in [&a, &b] {
        assert_eq!((device.phase(), device.state()), (Phase::Closing { erase_at: date }, State::Ready));
        assert_eq!(names(device), ["Asthma"]);
    }
    // A new phone learns only that, and can keep the account.
    let c = phone_of(&server, &a).await;
    assert_eq!(sign_in(&c).await.unwrap(), State::NoAccount);
    assert_eq!(c.phase(), Phase::Closing { erase_at: date });
    assert!(c.sign_out_everywhere_else().await.is_err());
    c.keep_account().await.unwrap();
    assert_eq!((c.phase(), c.state()), (Phase::Open, State::Ready));
    c.sync().await.unwrap();
    assert_eq!(names(&c), ["Asthma"]);
    assert_eq!(b.phase(), Phase::Closing { erase_at: date }, "B has not heard");
    b.sync().await.unwrap();
    assert_eq!(b.phase(), Phase::Open);

    // The second time nobody keeps it.
    a.delete_account().await.unwrap();
    server.advance_clock(Duration::from_secs(7 * 86_400 + 60));
    server.clean_up().await;
    assert!(matches!(a.sync().await, Err(ClientError::SignedOut)));
    assert_eq!((a.phase(), names(&a)), (Phase::AccessEnded, vec!["Asthma".to_owned()]));
    assert!(sign_in(&phone_of(&server, &a).await).await.is_err());
}

/// The server did it, and its answer was lost.
#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_whose_answer_was_lost() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    a.proxy.lose_answer("DELETE /account");
    assert!(matches!(a.delete_account().await, Err(ClientError::Offline)));
    assert!(is_date_in_a_week(a.delete_account().await.unwrap()));
    sign_in(&a).await.unwrap();
    a.keep_account().await.unwrap();
    assert_eq!(a.sync().await.unwrap().problem, None);
}

// ---- signing out ----

#[tokio::test(flavor = "multi_thread")]
async fn signing_out_loses_nothing_unasked() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let b = join(&server, &a).await;
    b.create(condition("Written offline")).unwrap();
    b.offline(true);
    assert!(matches!(b.sign_out(false).await, Err(ClientError::Offline)));
    assert_eq!((b.state(), names(&b)), (State::Ready, vec!["Written offline".to_owned()]));
    b.offline(false);
    let of_b = Rogue::new(&server, &b).await;
    b.sign_out(false).await.unwrap();
    assert_eq!((b.state(), b.phase()), (State::NoAccount, Phase::Open));
    assert!(b.database().is_empty());
    for name in ["principal", "account_key", "session", "db_key"] {
        assert_eq!(b.secure.get(name).unwrap(), None, "{name} was left behind");
    }
    // It was sent first, the access is over, and only new keys are used from now on.
    assert_eq!(of_b.call("GET", "/account", None).await["code"], "principal_revoked");
    a.create(condition("After")).unwrap();
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["After", "Written offline"]);
    assert_eq!(sealed_of(Rogue::new(&server, &a).await.log().await.last().unwrap()).key_version, 2);

    // The same phone can come back.
    let b = join(&server, &a).await;
    let one = a.list(RecordKind::Condition).unwrap().remove(0).envelope;
    a.update(&one.id, &one.version_id, condition("From A")).unwrap();
    a.sync().await.unwrap();
    b.update(&one.id, &one.version_id, condition("From B")).unwrap();
    // A conflict is on this phone only.
    assert!(matches!(b.sign_out(false).await, Err(ClientError::NotAllowed(_))));
    assert_eq!((b.state(), b.conflicts().unwrap().len()), (State::Ready, 1));
    b.sign_out(true).await.unwrap();
    assert_eq!(b.state(), State::NoAccount);
    // Without a network it erases the phone, when the user says so.
    let c = join(&server, &a).await;
    c.offline(true);
    c.sign_out(true).await.unwrap();
    assert!(c.database().is_empty());
}

/// Its access was ended elsewhere.
#[tokio::test(flavor = "multi_thread")]
async fn signing_out_after_the_access_ended() {
    let server = TestServer::start().await;
    let a = sign_up(&server).await;
    let (b, c) = (join(&server, &a).await, join(&server, &a).await);
    c.offline(true);
    c.create(condition("Only here")).unwrap();
    c.offline(false);
    sign_out_others(&a).await;
    b.sign_out(false).await.unwrap();
    assert_eq!(b.state(), State::NoAccount);
    assert!(matches!(c.sign_out(false).await, Err(ClientError::SignedOut)));
    assert_eq!(names(&c), ["Only here"]);
    sign_in(&c).await.unwrap();
    c.sign_out(false).await.unwrap();
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Only here"]);
}
