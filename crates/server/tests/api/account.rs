use crate::support::*;
use anamnesis_crypto::*;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use futures_util::future::join_all;

fn sorted(keys: &[WrappedKey]) -> Vec<String> {
    let mut keys: Vec<_> = keys.iter().map(|k| format!("{k:?}")).collect();
    keys.sort();
    keys
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_happens_once_and_is_served_back() {
    let server = TestServer::start().await;
    let (account, setup) = Account::prepare(&server).await;
    account
        .http
        .get("/account", &account.passkey_token)
        .await
        .fails(404, "account_not_set_up");
    let state: AccountState = account.set_up(&setup).await.ok();
    assert_eq!(
        (state.certs, state.revocations),
        (setup.certs.clone(), vec![])
    );
    assert_eq!(state.manifest, setup.manifest);
    assert_eq!(sorted(&state.wrapped_keys), sorted(&setup.wrapped_keys));
    account.set_up(&setup).await.fails(409, "already_set_up");
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_refuses_what_clients_would_refuse() {
    let server = TestServer::start().await;
    let (account, good) = Account::prepare(&server).await;
    let try_with = async |change: &dyn Fn(&mut AccountSetup), status, code: &str| {
        let mut setup = good.clone();
        change(&mut setup);
        account.set_up(&setup).await.fails(status, code);
    };
    let sign = |change: &dyn Fn(&mut Manifest)| {
        let mut body = account.next_manifest();
        change(&mut body);
        account.key.sign_manifest_v1(&body)
    };
    // Signed by someone else.
    let other = AccountKey::generate();
    try_with(
        &|s| s.manifest = other.sign_manifest_v1(&account.next_manifest()),
        400,
        "bad_manifest",
    )
    .await;
    try_with(
        &|s| s.account_sign_public = other.sign_public(),
        400,
        "bad_manifest",
    )
    .await;
    try_with(&|s| s.manifest.manifest.push(' '), 400, "bad_manifest").await;
    // Signed, but not the state after this set-up.
    let extra_key = CollectionKey::generate().key_id();
    try_with(
        &|s| s.manifest = sign(&|m| m.account = id()),
        400,
        "bad_manifest",
    )
    .await;
    try_with(
        &|s| s.manifest = sign(&|m| (m.epoch, m.previous) = (2, Some(wrong_hash()))),
        409,
        "stale_epoch",
    )
    .await;
    try_with(
        &|s| s.manifest = sign(&|m| drop(m.certs.pop())),
        400,
        "bad_manifest",
    )
    .await;
    try_with(
        &|s| s.manifest = sign(&|m| m.revocations.push(wrong_hash())),
        400,
        "bad_manifest",
    )
    .await;
    try_with(
        &|s| s.manifest = sign(&|m| drop(m.keys.remove("general"))),
        400,
        "bad_manifest",
    )
    .await;
    try_with(
        &|s| s.manifest = sign(&|m| m.keys.get_mut("general").unwrap().push(extra_key.clone())),
        400,
        "bad_manifest",
    )
    .await;
    try_with(
        &|s| s.manifest = sign(&|m| (m.log_seq, m.log_hash) = (1, wrong_hash())),
        400,
        "bad_manifest",
    )
    .await;
    // Collection keys need their account copy.
    try_with(
        &|s| s.wrapped_keys.retain(|k| k.principal != ACCOUNT_PRINCIPAL),
        400,
        "no_account_copy",
    )
    .await;
    try_with(
        &|s| {
            s.wrapped_keys
                .retain(|k| k.purpose != "collection:general:1")
        },
        400,
        "bad_manifest",
    )
    .await;
    try_with(
        &|s| s.wrapped_keys.push(fake_key("account", "account")),
        400,
        "bad_purpose",
    )
    .await;
    try_with(
        &|s| s.wrapped_keys.push(fake_key("nobody", "account")),
        400,
        "unknown_principal",
    )
    .await;
    let wrap = PrfWrap {
        credential_id: "AAAA".into(),
        sealed: "A".repeat(100),
    };
    try_with(&|s| s.prf_wraps.push(wrap.clone()), 400, "unknown_passkey").await;
    // Certificates.
    let device = |change: &dyn Fn(&mut PrincipalCert)| {
        let mut body = cert(&account.id, &account.device, PrincipalKind::Device, vec![]);
        change(&mut body);
        body
    };
    try_with(
        &|s| {
            s.certs[0] = account
                .key
                .sign_cert(&device(&|c| c.principal = "account".into()))
        },
        400,
        "bad_cert",
    )
    .await;
    try_with(
        &|s| {
            s.certs[0] = account
                .key
                .sign_cert(&device(&|c| c.kind = PrincipalKind::Agent))
        },
        400,
        "bad_cert",
    )
    .await;
    try_with(
        &|s| s.certs[0] = account.key.sign_cert(&device(&|c| c.account = id())),
        400,
        "bad_cert",
    )
    .await;
    try_with(
        &|s| s.certs[0] = account.key.sign_cert(&device(&|c| c.expires_at = Some(1))),
        400,
        "bad_cert",
    )
    .await;
    try_with(
        &|s| s.certs[0] = other.sign_cert(&device(&|_| {})),
        400,
        "bad_cert",
    )
    .await;
    // Nothing of the above was kept.
    account.set_up(&good).await.ok::<AccountState>();
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_needs_a_device() {
    let server = TestServer::start().await;
    let (mut account, mut setup) = Account::prepare(&server).await;
    account.certs.remove(0);
    setup.certs.remove(0);
    setup
        .wrapped_keys
        .retain(|k| k.principal != account.device.id);
    setup.manifest = account.key.sign_manifest_v1(&account.next_manifest());
    account.set_up(&setup).await.fails(400, "no_device");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_update_must_follow_the_current_manifest() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let update = account.next_update(vec![], vec![], vec![]);
    let with = |change: &dyn Fn(&mut Manifest)| {
        let mut body = account.next_manifest();
        change(&mut body);
        AccountUpdate {
            manifest: account.key.sign_manifest_v1(&body),
            ..update.clone()
        }
    };
    account
        .send(&with(&|m| m.epoch = 3))
        .await
        .fails(409, "stale_epoch");
    account
        .send(&with(&|m| (m.epoch, m.previous) = (1, None)))
        .await
        .fails(409, "stale_epoch");
    let unchanged = AccountUpdate {
        manifest: account.current.clone().unwrap(),
        ..update.clone()
    };
    account.send(&unchanged).await.fails(409, "stale_epoch");
    account
        .send(&with(&|m| m.previous = Some(wrong_hash())))
        .await
        .fails(400, "bad_manifest");
    // Another key in the place of an old one.
    let key_id = CollectionKey::generate().key_id();
    account
        .send(&with(&|m| {
            m.keys.get_mut("general").unwrap()[0] = key_id.clone()
        }))
        .await
        .fails(400, "bad_manifest");
    let state = account.apply(update.clone()).await;
    assert_eq!(state.manifest, update.manifest);
    account.send(&update).await.fails(409, "stale_epoch");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stale_update_stores_nothing() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let device = Principal::new();
    let signed = account
        .key
        .sign_cert(&cert(&account.id, &device, PrincipalKind::Device, vec![]));
    let mut keys = account.wraps_for(&device, &["general"]);
    keys.push(fake_key(ACCOUNT_PRINCIPAL, "collection:wearable_raw:1"));
    let stale = account.next_update(
        vec![signed],
        vec![account.revocation(&account.device.id)],
        keys,
    );
    account
        .apply(account.next_update(vec![], vec![], vec![]))
        .await;
    let before: AccountState = account
        .http
        .get("/account", &account.device.token)
        .await
        .ok();
    account.send(&stale).await.fails(409, "stale_epoch");
    assert_eq!(
        account
            .http
            .get("/account", &account.device.token)
            .await
            .ok::<AccountState>(),
        before
    );
    account
        .http
        .login(&device.id, &device.secret)
        .await
        .fails(401, "sign_in_failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn of_updates_at_once_one_wins_and_nothing_mixes() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let mut updates = Vec::new();
    for _ in 0..8 {
        // Each adds a device and rotates the same collection.
        account
            .keys
            .get_mut("general")
            .unwrap()
            .push(CollectionKey::generate());
        let device = Principal::new();
        let signed =
            account
                .key
                .sign_cert(&cert(&account.id, &device, PrincipalKind::Device, vec![]));
        let mut keys = account.wraps_for(&device, &["general"]);
        keys.push(account.copy("general"));
        updates.push(account.next_update(vec![signed], vec![], keys));
        account.keys.get_mut("general").unwrap().pop();
    }
    let replies = join_all(updates.iter().map(|u| account.send(u))).await;
    let winners: Vec<_> = replies
        .iter()
        .zip(&updates)
        .filter(|(r, _)| r.status.is_success())
        .map(|(_, u)| u)
        .collect();
    assert_eq!(winners.len(), 1);
    for reply in replies.iter().filter(|r| !r.status.is_success()) {
        let code = reply.body["code"].as_str().unwrap();
        assert!(["stale_epoch", "account_busy"].contains(&code), "{reply:?}");
        assert_eq!(reply.status, 409);
    }
    let state: AccountState = account
        .http
        .get("/account", &account.device.token)
        .await
        .ok();
    assert_eq!(state.manifest, winners[0].manifest);
    assert_eq!(state.certs.len(), 3);
    let new: Vec<_> = state
        .wrapped_keys
        .into_iter()
        .filter(|k| k.purpose == "collection:general:2")
        .collect();
    assert_eq!(sorted(&new), sorted(&winners[0].wrapped_keys));
}

#[tokio::test(flavor = "multi_thread")]
async fn rotation_needs_account_copies_and_keeps_old_versions() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    account
        .keys
        .get_mut("general")
        .unwrap()
        .push(CollectionKey::generate());
    let device_keys = account.wraps_for(&account.device, &["general"]);
    account
        .send(&account.next_update(vec![], vec![], device_keys))
        .await
        .fails(400, "no_account_copy");
    account
        .send(&account.next_update(vec![], vec![], vec![]))
        .await
        .fails(400, "bad_manifest");
    account.keys.get_mut("general").unwrap().pop();
    // A copy that the manifest does not list.
    let unlisted = fake_key(ACCOUNT_PRINCIPAL, "collection:general:2");
    account
        .send(&account.next_update(vec![], vec![], vec![unlisted]))
        .await
        .fails(400, "bad_manifest");

    let state = account.rotate("general").await;
    for purpose in ["collection:general:1", "collection:general:2"] {
        let holders: Vec<_> = state
            .wrapped_keys
            .iter()
            .filter(|k| k.purpose == purpose)
            .map(|k| &k.principal)
            .collect();
        assert!(
            holders.len() == 2
                && holders.contains(&&account.device.id)
                && holders.contains(&&"account".to_owned())
        );
    }
    // A stored key cannot be replaced.
    for key in [
        fake_key(ACCOUNT_PRINCIPAL, "collection:general:2"),
        fake_key(&account.device.id, "collection:general:1"),
    ] {
        account
            .send(&account.next_update(vec![], vec![], vec![key]))
            .await
            .fails(409, "key_exists");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn log_positions_must_be_in_the_log() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let agent = account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    let version = account.version(&account.device, "general", None);
    account.http.push_one(&account.device.token, &version).await;
    let head = account
        .http
        .pull(&account.device.token, 0)
        .await
        .entries
        .remove(0)
        .hash;
    let update = |revoked_at: (u64, &str), manifest_at: (u64, &str)| {
        let revocation = account.key.sign_revocation(&Revocation {
            account: account.id.clone(),
            principal: agent.id.clone(),
            revoked_at: 1,
            log_seq: revoked_at.0,
            log_hash: revoked_at.1.into(),
        });
        let mut body = account.next_manifest();
        body.revocations = revocation_hashes(std::slice::from_ref(&revocation));
        (body.log_seq, body.log_hash) = (manifest_at.0, manifest_at.1.into());
        let manifest = account.key.sign_manifest_v1(&body);
        AccountUpdate {
            certs: vec![],
            revocations: vec![revocation],
            wrapped_keys: vec![],
            prf_wraps: vec![],
            manifest,
        }
    };
    for bad in [
        (0, head.as_str()),
        (2, head.as_str()),
        (1, wrong_hash().as_str()),
    ] {
        account
            .send(&update(bad, (1, &head)))
            .await
            .fails(400, "bad_revocation");
        account
            .send(&update((1, &head), bad))
            .await
            .fails(400, "bad_manifest");
    }
    let good = update((1, &head), (1, &head));
    let state = account.apply(good.clone()).await;
    assert_eq!(state.revocations, good.revocations);
    // The revoked principal's cert stays, its keys go.
    assert_eq!(state.certs.len(), 3);
    assert!(state.wrapped_keys.iter().all(|k| k.principal != agent.id));
    // Later manifests still have to list that cert.
    let removed = account.certs.pop().unwrap();
    account
        .send(&account.next_update(vec![], vec![], vec![]))
        .await
        .fails(400, "bad_manifest");
    account.certs.push(removed);
    account
        .apply(account.next_update(vec![], vec![], vec![]))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn each_kind_sees_its_own_keys() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let agent = account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    let state: AccountState = account.http.get("/account", &agent.token).await.ok();
    assert_eq!(
        (&state.certs, Some(&state.manifest)),
        (&account.certs, account.current.as_ref())
    );
    assert_eq!(state.wrapped_keys.len(), 1);
    assert_eq!(
        (
            &state.wrapped_keys[0].principal,
            state.wrapped_keys[0].purpose.as_str()
        ),
        (&agent.id, "collection:general:1")
    );
    for token in [
        &account.passkey_token,
        &account.recovery.token,
        &account.device.token,
    ] {
        let state: AccountState = account.http.get("/account", token).await.ok();
        let copies: Vec<_> = state
            .wrapped_keys
            .iter()
            .filter(|k| k.principal == ACCOUNT_PRINCIPAL)
            .collect();
        assert_eq!(copies.len(), 2);
        for copy in copies {
            account
                .key
                .unwrap_collection_key(&account.id, copy)
                .unwrap();
        }
    }
    // An agent never gets the account key or a collection it was not granted.
    for purpose in ["account", "collection:sensitive:1"] {
        let update = account.next_update(vec![], vec![], vec![fake_key(&agent.id, purpose)]);
        account.send(&update).await.fails(400, "key_not_granted");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_passkey_session_can_only_add_a_device() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let token = server.passkey_login(&account.id).await.token;
    let send =
        async |update: AccountUpdate| account.http.post("/account/update", &token, &update).await;
    send(account.next_update(vec![], vec![], vec![]))
        .await
        .fails(403, "device_cert_required");
    // An old cert is no proof.
    let mut again = account.next_update(vec![], vec![], vec![]);
    again.certs.push(account.certs[0].clone());
    send(again).await.fails(403, "device_cert_required");
    let agent = cert(
        &account.id,
        &Principal::new(),
        PrincipalKind::Agent,
        vec![grant("general", Access::Read)],
    );
    send(account.next_update(vec![account.key.sign_cert(&agent)], vec![], vec![]))
        .await
        .fails(403, "device_cert_required");
    let device = Principal::new();
    let body = cert(&account.id, &device, PrincipalKind::Device, vec![]);
    let forged = AccountKey::generate().sign_cert(&body);
    send(account.next_update(vec![forged], vec![], vec![]))
        .await
        .fails(400, "bad_cert");
    send(account.next_update(vec![account.key.sign_cert(&body)], vec![], vec![]))
        .await
        .ok::<AccountState>();
    account
        .http
        .login(&device.id, &device.secret)
        .await
        .ok::<Session>();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_principal_id_belongs_to_one_cert() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let other = Account::create(&server).await;
    let taken = other.key.sign_cert(&cert(
        &other.id,
        &account.device,
        PrincipalKind::Device,
        vec![],
    ));
    other
        .send(&other.next_update(vec![taken], vec![], vec![]))
        .await
        .fails(409, "principal_exists");
    let agent = account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    let wider = account.key.sign_cert(&cert(
        &account.id,
        &agent,
        PrincipalKind::Agent,
        vec![grant("sensitive", Access::Read)],
    ));
    account
        .send(&account.next_update(vec![wider], vec![], vec![]))
        .await
        .fails(409, "principal_exists");
}

#[tokio::test(flavor = "multi_thread")]
async fn deleting_the_account_removes_everything() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let bystander = Account::create(&server).await;
    let version = account.version(&account.device, "general", None);
    account.http.push_one(&account.device.token, &version).await;
    crate::blobs::put(
        &account.http,
        &account.device.token,
        "b1",
        "general",
        vec![7; 100],
    )
    .await
    .ok::<()>();
    crate::blobs::put(
        &bystander.http,
        &bystander.device.token,
        "b1",
        "general",
        vec![8; 100],
    )
    .await
    .ok::<()>();
    assert_eq!(crate::blobs::objects(&server), 2);
    assert_eq!(
        account
            .http
            .delete("/account?now=true", &account.recovery.token)
            .await
            .status,
        204
    );
    assert_eq!(crate::blobs::objects(&server), 1);
    account
        .http
        .get("/account", &account.device.token)
        .await
        .fails(401, "unauthorized");
    account
        .http
        .login(&account.device.id, &account.device.secret)
        .await
        .fails(401, "sign_in_failed");
    for table in [
        "accounts",
        "principals",
        "wrapped_keys",
        "account_keys",
        "log",
        "records",
        "blobs",
        "sessions",
    ] {
        let column = if table == "accounts" { "id" } else { "account" };
        let sql = sqlx::AssertSqlSafe(format!("SELECT count(*) FROM {table} WHERE {column} = $1"));
        let (count,): (i64,) = sqlx::query_as(sql)
            .bind(&account.id)
            .fetch_one(server.database())
            .await
            .unwrap();
        assert_eq!(count, 0, "{table}");
    }
    bystander
        .http
        .get("/account", &bystander.device.token)
        .await
        .ok::<AccountState>();
}

#[tokio::test(flavor = "multi_thread")]
async fn updates_have_no_duplicates_and_a_size_limit() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let with_keys = |keys| account.next_update(vec![], vec![], keys);
    // Also when both are the same, or already stored.
    let copy = account.copy("general");
    account
        .send(&with_keys(vec![copy.clone(), copy.clone()]))
        .await
        .fails(400, "duplicate_item");
    let id = &account.device.id;
    let two = vec![
        fake_key(id, "collection:general:1"),
        fake_key(id, "collection:general:1"),
    ];
    account
        .send(&with_keys(two))
        .await
        .fails(400, "duplicate_item");
    let agent = Principal::new();
    let cert = account
        .key
        .sign_cert(&cert(&account.id, &agent, PrincipalKind::Device, vec![]));
    let twice = account.next_update(vec![cert.clone(), cert], vec![], vec![]);
    account.send(&twice).await.fails(400, "duplicate_item");
    let revocation = account.revocation(&account.device.id);
    let twice = account.next_update(vec![], vec![revocation.clone(), revocation], vec![]);
    account.send(&twice).await.fails(400, "duplicate_item");

    // The largest honest update passes: a device that gets every old version.
    let versions = 1000;
    let mut keys = Vec::new();
    for version in 2..=versions {
        account
            .keys
            .get_mut("general")
            .unwrap()
            .push(CollectionKey::generate());
        keys.push(fake_key(
            ACCOUNT_PRINCIPAL,
            &format!("collection:general:{version}"),
        ));
        keys.push(fake_key(
            &account.device.id,
            &format!("collection:general:{version}"),
        ));
    }
    let state = account
        .apply(account.next_update(vec![], vec![], keys))
        .await;
    assert_eq!(
        state
            .wrapped_keys
            .iter()
            .filter(|k| k.purpose.starts_with("collection:general:"))
            .count(),
        2 * versions
    );
    let too_many = (0..3101)
        .map(|n| fake_key(ACCOUNT_PRINCIPAL, &format!("collection:general:{}", n + 1)))
        .collect();
    account
        .send(&account.next_update(vec![], vec![], too_many))
        .await
        .fails(400, "too_many_items");

    // One key version more.
    let keys = account.keys.get_mut("general").unwrap();
    keys.push(CollectionKey::generate());
    let copy = fake_key(ACCOUNT_PRINCIPAL, "collection:general:1001");
    let update = account.next_update(vec![], vec![], vec![copy]);
    account
        .send(&update)
        .await
        .fails(409, "too_many_key_versions");
}

#[tokio::test(flavor = "multi_thread")]
async fn many_certs_and_revocations_in_one_update() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let devices: Vec<_> = (0..20).map(|_| Principal::new()).collect();
    let certs = devices
        .iter()
        .map(|d| {
            account
                .key
                .sign_cert(&cert(&account.id, d, PrincipalKind::Device, vec![]))
        })
        .collect();
    let keys = devices
        .iter()
        .flat_map(|d| account.wraps_for(d, &["general"]))
        .collect();
    let update = account.next_update(certs, vec![], keys);
    let state = account.apply(update.clone()).await;
    // In the order in which they were sent.
    assert_eq!(state.certs[2..], update.certs);
    // One unknown principal, and nothing of the update is kept.
    let mut revocations: Vec<_> = devices.iter().map(|d| account.revocation(&d.id)).collect();
    let mut bad = revocations.clone();
    bad.push(account.revocation("nobody"));
    account
        .send(&account.next_update(vec![], bad, vec![]))
        .await
        .fails(400, "bad_revocation");
    let last = revocations.pop().unwrap();
    let state = account
        .apply(account.next_update(vec![], revocations, vec![]))
        .await;
    assert_eq!(state.revocations.len(), 19);
    let left: Vec<_> = state
        .wrapped_keys
        .iter()
        .filter(|k| devices.iter().any(|d| d.id == k.principal))
        .collect();
    assert_eq!((left.len(), &left[0].principal), (1, &devices[19].id));
    account
        .apply(account.next_update(vec![], vec![last], vec![]))
        .await;
}

#[tokio::test(flavor = "multi_thread")]
async fn account_changes_are_rate_limited_per_account() {
    let server = TestServer::start_with(|c| c.limits.account_changes = 3).await;
    let mut account = Account::create(&server).await;
    let other = Account::create(&server).await;
    // Set-up was the first.
    account
        .apply(account.next_update(vec![], vec![], vec![]))
        .await;
    account
        .apply(account.next_update(vec![], vec![], vec![]))
        .await;
    let next = account.next_update(vec![], vec![], vec![]);
    account.send(&next).await.fails(429, "rate_limited");
    account
        .http
        .post("/passkey/add/start", &account.device.token, &())
        .await
        .fails(429, "rate_limited");
    other
        .send(&other.next_update(vec![], vec![], vec![]))
        .await
        .ok::<AccountState>();
    // Everything else goes on.
    account
        .http
        .get("/account", &account.device.token)
        .await
        .ok::<AccountState>();
}

#[tokio::test(flavor = "multi_thread")]
async fn names_with_hidden_characters_are_refused() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    for name in ["Cla\u{200b}ude", "\u{202e}edualC", "Claude\u{2066}", "a\nb"] {
        let mut body = cert(
            &account.id,
            &Principal::new(),
            PrincipalKind::Device,
            vec![],
        );
        body.name = name.into();
        let update = account.next_update(vec![account.key.sign_cert(&body)], vec![], vec![]);
        account.send(&update).await.fails(400, "bad_name");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_passkey_alone_deletes_the_account_only_right_after_sign_in() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let other = Account::create(&server).await;
    let token = server.passkey_login(&account.id).await.token;
    let started = async |minutes_ago: i64| {
        sqlx::query("UPDATE sessions SET created_at = (extract(epoch FROM now()) * 1000)::bigint - $2 WHERE token_hash = sha256(convert_to($1, 'UTF8'))")
            .bind(&token).bind(minutes_ago * 60_000).execute(server.database()).await.unwrap();
    };
    for minutes in [5, 59] {
        started(minutes).await;
        account
            .http
            .delete("/account", &token)
            .await
            .fails(403, "recent_sign_in_required");
    }
    account
        .http
        .get("/account", &token)
        .await
        .ok::<AccountState>();
    started(4).await;
    let status: AccountStatus = account.http.delete("/account", &token).await.ok();
    assert_eq!(status.state, AccountPhase::Closing);
    account
        .http
        .get("/account", &account.device.token)
        .await
        .fails(423, "account_closing");
    // An account that was never set up holds nothing and goes at once.
    let empty = server.passkey_session().await.token;
    assert_eq!(account.http.delete("/account", &empty).await.status, 204);
    account
        .http
        .get("/account", &empty)
        .await
        .fails(401, "unauthorized");
    other
        .http
        .get("/account", &other.device.token)
        .await
        .ok::<AccountState>();
}

#[tokio::test(flavor = "multi_thread")]
async fn setup_needs_exactly_one_recovery_key() {
    let server = TestServer::start().await;
    let (mut account, mut setup) = Account::prepare(&server).await;
    let second = cert(
        &account.id,
        &Principal::new(),
        PrincipalKind::Recovery,
        vec![],
    );
    let first = account.certs.pop().unwrap();
    let recovery = account.recovery.id.clone();
    let mut without = setup.clone();
    without.certs.pop();
    without.wrapped_keys.retain(|k| k.principal != recovery);
    without.manifest = account.key.sign_manifest_v1(&account.next_manifest());
    account
        .set_up(&without)
        .await
        .fails(400, "one_recovery_required");
    account
        .certs
        .extend([first, account.key.sign_cert(&second)]);
    setup.certs = account.certs.clone();
    setup.manifest = account.key.sign_manifest_v1(&account.next_manifest());
    account
        .set_up(&setup)
        .await
        .fails(400, "one_recovery_required");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thief_with_the_account_key_cannot_touch_the_recovery_key() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let http = &account.http;
    let before: AccountState = http.get("/account", &account.recovery.token).await.ok();
    let thief = Principal::new();
    let added = account
        .key
        .sign_cert(&cert(&account.id, &thief, PrincipalKind::Recovery, vec![]));
    let device = account.key.sign_cert(&cert(
        &account.id,
        &Principal::new(),
        PrincipalKind::Device,
        vec![],
    ));
    let revoked = account.revocation(&account.recovery.id);
    let updates = [
        account.next_update(vec![], vec![revoked.clone()], vec![]),
        account.next_update(vec![added.clone()], vec![], vec![]),
        account.next_update(vec![added.clone()], vec![revoked.clone()], vec![]),
        // Hidden among honest changes.
        account.next_update(vec![device.clone(), added.clone()], vec![], vec![]),
        account.next_update(vec![device.clone()], vec![revoked], vec![]),
        // Even the same one again.
        account.next_update(vec![device, account.certs[1].clone()], vec![], vec![]),
    ];
    let passkey = server.passkey_login(&account.id).await.token;
    for token in [&account.device.token, &account.recovery.token, &passkey] {
        for update in &updates {
            http.post("/account/update", token, update)
                .await
                .fails(403, "recovery_fixed");
        }
    }
    assert_eq!(
        http.get("/account", &account.recovery.token)
            .await
            .ok::<AccountState>(),
        before
    );
    http.login(&account.recovery.id, &account.recovery.secret)
        .await
        .ok::<Session>();
    http.login(&thief.id, &thief.secret)
        .await
        .fails(401, "sign_in_failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revocation_cannot_be_backdated() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let second = account.add(PrincipalKind::Device, vec![]).await;
    let http = account.http.clone();
    // Entries 1 to 3 by the second device, the third a deletion; entry 4 by the first.
    let kept = account.version(&second, "general", None);
    let gone = account.version(&second, "general", None);
    http.push(&second.token, vec![kept.clone(), gone.clone()])
        .await;
    http.post(
        "/tombstones",
        &second.token,
        &account.tombstone(&second, &gone),
    )
    .await
    .ok::<LogEntry>();
    http.push_one(
        &account.device.token,
        &account.version(&account.device, "general", None),
    )
    .await;
    let hashes: Vec<_> = http
        .pull(&account.device.token, 0)
        .await
        .entries
        .into_iter()
        .map(|e| e.hash)
        .collect();
    let at = |seq: usize| match seq {
        0 => (0, zero_hash()),
        seq => (seq as u64, hashes[seq - 1].clone()),
    };
    let update = |position| {
        account.next_update(
            vec![],
            vec![account.revocation_at(&second.id, position)],
            vec![],
        )
    };
    let before: AccountState = http.get("/account", &account.device.token).await.ok();
    for seq in 0..3 {
        account
            .send(&update(at(seq)))
            .await
            .fails(409, "stale_revocation");
    }
    // The hash must still belong to the position.
    account
        .send(&update((3, at(2).1)))
        .await
        .fails(400, "bad_revocation");
    assert_eq!(
        http.get("/account", &account.device.token)
            .await
            .ok::<AccountState>(),
        before
    );
    // The device's own last entry is enough: what came later is not its work.
    let good = update(at(3));
    assert_eq!(
        account.apply(good.clone()).await.revocations,
        good.revocations
    );
}
