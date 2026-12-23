use crate::support::*;
use anamnesis_crypto::*;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;

fn request(new: &Principal, kind: PrincipalKind) -> PairingRequest {
    let (sign_public, kem_public) = (new.secret.sign_public(), new.secret.kem_public());
    let code_prefix = pairing_prefix(&pairing_code(kind, &sign_public, &kem_public)).unwrap();
    PairingRequest {
        code_prefix,
        kind,
        name: "My agent".into(),
        sign_public,
        kem_public,
    }
}
async fn poll(http: &Http, pairing: &str, secret: &str) -> Reply {
    let response = http
        .client
        .get(format!("{}/pairings/{pairing}", http.url))
        .header("x-poll-secret", secret)
        .send()
        .await
        .unwrap();
    Reply {
        status: response.status(),
        body: response.json().await.unwrap(),
    }
}
fn approval(account: &Account, body: &PrincipalCert, keys: Vec<WrappedKey>) -> PairingApproval {
    let cert = account.key.sign_cert(body);
    let update = account.next_update(vec![cert.clone()], vec![], vec![]);
    PairingApproval {
        account_sign_public: account.key.sign_public(),
        cert,
        wrapped_keys: keys,
        manifest: update.manifest,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn an_agent_pairs_and_signs_in() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, token) = (&account.http, &account.device.token);
    let agent = Principal::new();
    let sent = request(&agent, PrincipalKind::Agent);
    let created: PairingCreated = http.post("/pairings", "", &sent).await.ok();
    assert_eq!(
        poll(http, &created.pairing, &created.poll_secret)
            .await
            .ok::<PairingStatus>(),
        PairingStatus::Waiting
    );
    poll(http, &created.pairing, "wrong")
        .await
        .fails(404, "not_found");
    poll(http, "wrong", &created.poll_secret)
        .await
        .fails(404, "not_found");

    let found = http
        .get(&format!("/pairings?prefix={}", sent.code_prefix), token)
        .await;
    assert_eq!(found.body[0]["pairing"], created.pairing);
    assert_eq!(
        serde_json::from_value::<PairingRequest>(found.body[0]["request"].clone()).unwrap(),
        sent
    );
    for bad in ["ABC", "ABCDE-", "ABCDEFG", "%25%25%25%25%25%25"] {
        http.get(&format!("/pairings?prefix={bad}"), token)
            .await
            .fails(400, "bad_code");
    }

    let path = format!("/pairings/{}/approve", created.pairing);
    let body = cert(
        &account.id,
        &agent,
        PrincipalKind::Agent,
        vec![grant("general", Access::Read)],
    );
    let keys = account.wraps_for(&agent, &["general"]);
    let good = approval(&account, &body, keys);
    // Other keys, another kind, other recipients, another account, a reserved ID, a stale epoch.
    let other = PrincipalCert {
        principal: agent.id.clone(),
        ..cert(
            &account.id,
            &Principal::new(),
            PrincipalKind::Agent,
            body.grants.clone(),
        )
    };
    http.post(&path, token, &approval(&account, &other, vec![]))
        .await
        .fails(400, "wrong_keys");
    let recovery = PrincipalCert {
        kind: PrincipalKind::Recovery,
        grants: vec![],
        ..body.clone()
    };
    http.post(&path, token, &approval(&account, &recovery, vec![]))
        .await
        .fails(403, "recovery_fixed");
    let device = PrincipalCert {
        kind: PrincipalKind::Device,
        ..body.clone()
    };
    http.post(&path, token, &approval(&account, &device, vec![]))
        .await
        .fails(400, "wrong_keys");
    let keys_for_other = vec![fake_key(&account.device.id, "collection:general:1")];
    http.post(&path, token, &approval(&account, &body, keys_for_other))
        .await
        .fails(400, "wrong_principal");
    let foreign = PairingApproval {
        account_sign_public: AccountKey::generate().sign_public(),
        ..good.clone()
    };
    http.post(&path, token, &foreign)
        .await
        .fails(400, "wrong_account");
    let reserved = PrincipalCert {
        principal: "account".into(),
        ..body.clone()
    };
    http.post(&path, token, &approval(&account, &reserved, vec![]))
        .await
        .fails(400, "bad_cert");
    let stale = PairingApproval {
        manifest: account.current.clone().unwrap(),
        ..good.clone()
    };
    http.post(&path, token, &stale)
        .await
        .fails(409, "stale_epoch");
    http.login(&agent.id, &agent.secret)
        .await
        .fails(401, "sign_in_failed");

    assert_eq!(http.post(&path, token, &good).await.status, 204);
    // The same answer again is fine, another one is not.
    assert_eq!(http.post(&path, token, &good).await.status, 204);
    http.post(&path, token, &approval(&account, &body, vec![]))
        .await
        .fails(409, "pairing_closed");
    http.post(
        &format!("/pairings/{}/decline", created.pairing),
        token,
        &(),
    )
    .await
    .fails(409, "pairing_closed");
    let status: PairingStatus = poll(http, &created.pairing, &created.poll_secret)
        .await
        .ok();
    assert_eq!(
        status,
        PairingStatus::Approved {
            approval: good.clone()
        }
    );
    assert_eq!(
        http.get(&format!("/pairings?prefix={}", sent.code_prefix), token)
            .await
            .body,
        serde_json::json!([])
    );

    let session: Session = http.login(&agent.id, &agent.secret).await.ok();
    let state: AccountState = http.get("/account", &session.token).await.ok();
    assert_eq!(
        (&state.wrapped_keys, &state.manifest),
        (&good.wrapped_keys, &good.manifest)
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn bad_requests_declines_and_expiry() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let http = &account.http;
    let new = Principal::new();
    let good = request(&new, PrincipalKind::Device);
    let lower = PairingRequest {
        code_prefix: good.code_prefix.to_lowercase() + "x",
        ..good.clone()
    };
    http.post("/pairings", "", &lower)
        .await
        .fails(400, "bad_code");
    let hyphen = PairingRequest {
        code_prefix: format!("{}-{}", &good.code_prefix[..4], &good.code_prefix[4..]),
        ..good.clone()
    };
    http.post("/pairings", "", &hyphen)
        .await
        .fails(400, "bad_code");
    // The kind is part of the code.
    http.post(
        "/pairings",
        "",
        &PairingRequest {
            kind: PrincipalKind::Agent,
            ..good.clone()
        },
    )
    .await
    .fails(400, "bad_code");
    http.post("/pairings", "", &request(&new, PrincipalKind::Recovery))
        .await
        .fails(400, "bad_kind");
    http.post(
        "/pairings",
        "",
        &PairingRequest {
            name: "a\u{1b}[31m".into(),
            ..good.clone()
        },
    )
    .await
    .fails(400, "bad_name");

    let declined: PairingCreated = http.post("/pairings", "", &good).await.ok();
    let expired: PairingCreated = http.post("/pairings", "", &good).await.ok();
    let reply = http
        .post(
            &format!("/pairings/{}/decline", declined.pairing),
            &account.device.token,
            &(),
        )
        .await;
    assert_eq!(reply.status, 204);
    assert_eq!(
        poll(http, &declined.pairing, &declined.poll_secret)
            .await
            .ok::<PairingStatus>(),
        PairingStatus::Declined
    );
    sqlx::query("UPDATE pairings SET expires_at = expires_at - 600000 WHERE id = $1")
        .bind(&expired.pairing)
        .execute(server.database())
        .await
        .unwrap();
    assert_eq!(
        poll(http, &expired.pairing, &expired.poll_secret)
            .await
            .ok::<PairingStatus>(),
        PairingStatus::Expired
    );
    let body = cert(&account.id, &new, PrincipalKind::Device, vec![]);
    for pairing in [&declined.pairing, &expired.pairing] {
        let reply = http
            .post(
                &format!("/pairings/{pairing}/approve"),
                &account.device.token,
                &approval(&account, &body, vec![]),
            )
            .await;
        reply.fails(409, "pairing_closed");
    }
    assert_eq!(
        http.get(
            &format!("/pairings?prefix={}", good.code_prefix),
            &account.device.token
        )
        .await
        .body,
        serde_json::json!([])
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn lookups_are_limited_per_account() {
    let server = TestServer::start_with(|c| c.limits.pairing_lookup_per_day = 3).await;
    let account = Account::create(&server).await;
    let other = Account::create(&server).await;
    for _ in 0..3 {
        assert_eq!(
            account
                .http
                .get("/pairings?prefix=ABCDEF", &account.device.token)
                .await
                .status,
            200
        );
    }
    account
        .http
        .get("/pairings?prefix=ABCDEF", &account.device.token)
        .await
        .fails(429, "rate_limited");
    assert_eq!(
        account
            .http
            .get("/pairings?prefix=ABCDEF", &other.device.token)
            .await
            .status,
        200
    );
}
