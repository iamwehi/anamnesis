use crate::support::*;
use anamnesis_crypto::*;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use futures_util::future::join_all;
use reqwest::Method;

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
    assert_eq!(
        (state.prf_wrap.as_ref(), state.passkeys),
        (Some(&setup.prf_wrap), 1)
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
    let extra_key = Some(CollectionKey::generate().key_id());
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
    // The way back in must be there, for this very passkey.
    try_with(
        &|s| s.prf_wrap.credential_id = "AAAA".into(),
        400,
        "wrong_passkey",
    )
    .await;
    try_with(&|s| s.prf_wrap.sealed.clear(), 400, "bad_length").await;
    try_with(&|s| s.prf_wrap.sealed.truncate(100), 400, "bad_length").await;
    let mut without = serde_json::to_value(&good).unwrap();
    without["prf_wrap"].take();
    let token = &account.passkey_token;
    account
        .http
        .send(Method::PUT, "/account", token, Some(&without))
        .await
        .fails(400, "bad_json");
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
        "bad_name",
    )
    .await;
    try_with(
        &|s| {
            s.certs[0] = account
                .key
                .sign_cert(&device(&|c| c.name = "Pixel 9".into()))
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
    account
        .set_up(&setup)
        .await
        .fails(400, "one_device_required");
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
    let key_id = Some(CollectionKey::generate().key_id());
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
    let agent = Principal::new();
    let grants = vec![grant("general", Access::Read)];
    let signed = account
        .key
        .sign_cert(&cert(&account.id, &agent, PrincipalKind::Agent, grants));
    let mut keys = account.wraps_for(&agent, &["general"]);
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
        .login(&agent.id, &agent.secret)
        .await
        .fails(401, "sign_in_failed");
}

#[tokio::test(flavor = "multi_thread")]
async fn of_updates_at_once_one_wins_and_nothing_mixes() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let mut updates = Vec::new();
    for _ in 0..8 {
        // Each adds an agent and rotates the same collection.
        account
            .keys
            .get_mut("general")
            .unwrap()
            .push(CollectionKey::generate());
        let agent = Principal::new();
        let grants = vec![grant("general", Access::Read)];
        let signed =
            account
                .key
                .sign_cert(&cert(&account.id, &agent, PrincipalKind::Agent, grants));
        let mut keys = account.wraps_for(&agent, &["general"]);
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
    assert_eq!(state.certs.len(), 2);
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
    assert_eq!(state.certs.len(), 2);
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
    assert_eq!((&state.prf_wrap, state.passkeys), (&None, 0));
    for (token, wraps) in [(&account.passkey_token, 1), (&account.device.token, 0)] {
        let state: AccountState = account.http.get("/account", token).await.ok();
        assert_eq!((state.prf_wrap.iter().count(), state.passkeys), (wraps, 1));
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
async fn a_principal_id_belongs_to_one_cert() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let other = Account::create(&server).await;
    let body = cert(&other.id, &account.device, PrincipalKind::Device, vec![]);
    let update = other.next_update(vec![other.key.sign_cert(&body)], vec![], vec![]);
    other
        .http
        .post("/account/update", &other.passkey_token, &update)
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
    let grants = vec![grant("general", Access::Read)];
    let cert = account
        .key
        .sign_cert(&cert(&account.id, &agent, PrincipalKind::Agent, grants));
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
    let grants = || vec![grant("general", Access::Read)];
    let devices: Vec<_> = (0..20).map(|_| Principal::new()).collect();
    let certs = devices
        .iter()
        .map(|d| {
            account
                .key
                .sign_cert(&cert(&account.id, d, PrincipalKind::Agent, grants()))
        })
        .collect();
    let keys = devices
        .iter()
        .flat_map(|d| account.wraps_for(d, &["general"]))
        .collect();
    let update = account.next_update(certs, vec![], keys);
    let state = account.apply(update.clone()).await;
    // In the order in which they were sent.
    assert_eq!(state.certs[1..], update.certs);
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
    // Set-up counts for the passkey, which has an allowance of its own.
    account
        .apply(account.next_update(vec![], vec![], vec![]))
        .await;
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
        .post("/passkey/add/start", &account.passkey_token, &())
        .await
        .ok::<PasskeyStart>();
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
            PrincipalKind::Agent,
            vec![grant("general", Access::Read)],
        );
        body.name = name.into();
        let update = account.next_update(vec![account.key.sign_cert(&body)], vec![], vec![]);
        account.send(&update).await.fails(400, "bad_name");
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revocation_cannot_be_backdated() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let grants = vec![grant("general", Access::ReadAndPropose)];
    let second = account.add(PrincipalKind::Agent, grants).await;
    let http = account.http.clone();
    // Entries 1 to 3 by the agent; entry 4 by the device.
    let kept = account.version(&second, "general", None);
    let more = [(); 2].map(|()| account.version(&second, "general", None));
    http.push(&second.token, [vec![kept], more.to_vec()].concat())
        .await;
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
    // The agent's own last entry is enough: what came later is not its work.
    let good = update(at(3));
    assert_eq!(
        account.apply(good.clone()).await.revocations,
        good.revocations
    );
}

/// Nobody can take a good copy away again, whatever a thief stores.
#[tokio::test(flavor = "multi_thread")]
async fn each_device_adds_its_own_copy_of_a_key() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let thief = account.add(PrincipalKind::Device, vec![]).await;
    let grants = vec![grant("general", Access::Read)];
    let agent = account.add(PrincipalKind::Agent, grants).await;
    let http = account.http.clone();
    let purpose = "collection:general:2";
    // The thief changed the key and stored a false account copy.
    account
        .keys
        .get_mut("general")
        .unwrap()
        .push(CollectionKey::generate());
    let junk = |n: &str| WrappedKey {
        sealed: n.repeat(108),
        ..fake_key(ACCOUNT_PRINCIPAL, purpose)
    };
    account
        .apply(account.next_update(vec![], vec![], vec![junk("A")]))
        .await;

    let add = async |token: &str, keys: Vec<WrappedKey>| {
        http.post(
            "/account/key-copies",
            token,
            &KeyCopies { wrapped_keys: keys },
        )
        .await
    };
    let copies = async |token: &str| -> Vec<String> {
        let state: AccountState = http.get("/account", token).await.ok();
        let keys = state.wrapped_keys.into_iter();
        keys.filter(|k| k.principal == ACCOUNT_PRINCIPAL && k.purpose == purpose)
            .map(|k| k.sealed)
            .collect()
    };
    let good = account.copy("general");
    for _ in 0..2 {
        assert_eq!(
            add(&account.device.token, vec![good.clone()]).await.status,
            204
        );
    }
    for n in ["C", "D"] {
        assert_eq!(add(&thief.token, vec![junk(n)]).await.status, 204);
    }
    let found = copies(&account.passkey_token).await;
    assert_eq!(found[0], junk("A").sealed, "the first copy comes first");
    let mut rest = found[1..].to_vec();
    rest.sort();
    let mut expected = vec![good.sealed.clone(), junk("D").sealed];
    expected.sort();
    assert_eq!(rest, expected);
    assert!(copies(&agent.token).await.is_empty());

    // Only copies, only of keys that exist, all or none.
    for (keys, code) in [
        (
            vec![
                good.clone(),
                fake_key(ACCOUNT_PRINCIPAL, "collection:general:3"),
            ],
            "bad_key_version",
        ),
        (vec![fake_key(ACCOUNT_PRINCIPAL, "account")], "bad_purpose"),
        (vec![fake_key(&thief.id, purpose)], "bad_purpose"),
        (vec![good.clone(), good.clone()], "duplicate_item"),
    ] {
        add(&thief.token, keys).await.fails(400, code);
    }
    assert_eq!(copies(&account.passkey_token).await, found);

    // The good copy outlives the phone that added it.
    let own = account.revocation(&account.device.id);
    account
        .apply(account.next_update(vec![], vec![own], vec![]))
        .await;
    assert_eq!(copies(&account.passkey_token).await, found);
}

/// With an unlocked phone a thief has a session and, with a changed app, the account key.
#[tokio::test(flavor = "multi_thread")]
async fn a_device_session_can_not_touch_devices() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let second = account.add(PrincipalKind::Device, vec![]).await;
    let agent = account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    let http = account.http.clone();
    let before: AccountState = http.get("/account", &account.device.token).await.ok();
    let sign = |principal: &Principal, kind, grants| {
        let body = cert(&account.id, principal, kind, grants);
        account.key.sign_cert(&body)
    };
    let thief = Principal::new();
    let device = sign(&thief, PrincipalKind::Device, vec![]);
    let helper = sign(
        &Principal::new(),
        PrincipalKind::Agent,
        vec![grant("general", Access::Read)],
    );
    let (other, ends_agent) = (
        account.revocation(&second.id),
        account.revocation(&agent.id),
    );
    for update in [
        account.next_update(vec![device.clone()], vec![], vec![]),
        account.next_update(vec![], vec![other.clone()], vec![]),
        // Hidden among what is allowed, or what is there already.
        account.next_update(vec![helper.clone(), device], vec![], vec![]),
        account.next_update(vec![account.certs[1].clone()], vec![], vec![]),
        account.next_update(
            vec![helper.clone()],
            vec![ends_agent.clone(), other],
            vec![],
        ),
    ] {
        account.send(&update).await.fails(403, "passkey_needed");
    }
    let after: AccountState = http.get("/account", &account.device.token).await.ok();
    assert_eq!(after, before);
    http.login(&thief.id, &thief.secret)
        .await
        .fails(401, "sign_in_failed");

    // Agents, and its own access when it signs out.
    account
        .apply(account.next_update(vec![helper], vec![ends_agent], vec![]))
        .await;
    let own = account.revocation(&account.device.id);
    let update = account.next_update(vec![], vec![own], vec![]);
    account.apply(update).await;
    http.get("/account", &account.device.token)
        .await
        .fails(401, "principal_revoked");
    http.get("/account", &second.token)
        .await
        .ok::<AccountState>();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_passkey_session_enrols_one_device_and_ends_after_five_minutes() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let agent = account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    let token = account.passkey_token.clone();
    let send =
        async |update: AccountUpdate| account.http.post("/account/update", &token, &update).await;
    let sign = |principal: &Principal, kind, grants| {
        let body = cert(&account.id, principal, kind, grants);
        account.key.sign_cert(&body)
    };
    let (one, two) = (Principal::new(), Principal::new());
    let [first, second] = [&one, &two].map(|d| sign(d, PrincipalKind::Device, vec![]));
    let other_agent = sign(
        &Principal::new(),
        PrincipalKind::Agent,
        vec![grant("general", Access::Read)],
    );
    let gone = account.revocation(&agent.id);
    for (certs, revocations) in [
        (vec![], vec![]),
        (vec![other_agent], vec![]),
        (vec![first.clone(), second], vec![]),
        (vec![first.clone()], vec![gone]),
    ] {
        send(account.next_update(certs, revocations, vec![]))
            .await
            .fails(400, "one_device_required");
    }
    let body = cert(&account.id, &one, PrincipalKind::Device, vec![]);
    let forged = AccountKey::generate().sign_cert(&body);
    send(account.next_update(vec![forged], vec![], vec![]))
        .await
        .fails(400, "bad_cert");
    // Nor a new key, nor keys for someone else.
    let copy = fake_key(ACCOUNT_PRINCIPAL, "collection:general:2");
    for extra in [copy, fake_key(&agent.id, "collection:general:1")] {
        send(account.next_update(vec![first.clone()], vec![], vec![extra]))
            .await
            .fails(400, "one_device_required");
    }
    let keys = account.wraps_for(&one, &["general"]);
    account
        .enrol(account.next_update(vec![first], vec![], keys))
        .await;
    account
        .http
        .login(&one.id, &one.secret)
        .await
        .ok::<Session>();

    server.advance_clock(std::time::Duration::from_secs(299));
    account
        .http
        .get("/account", &token)
        .await
        .ok::<AccountState>();
    server.advance_clock(std::time::Duration::from_secs(2));
    account
        .http
        .get("/account", &token)
        .await
        .fails(401, "unauthorized");
}

/// The user can always make room, even where a thief filled the account with agents.
#[tokio::test(flavor = "multi_thread")]
async fn a_full_account_says_so_when_a_device_joins() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    sqlx::query(
        "INSERT INTO principals (id, account, kind, sign_public, grants, cert, cert_signature)
         SELECT $1 || n, $1, 'agent', '', '[]', '', '' FROM generate_series(1, 199) n",
    )
    .bind(&account.id)
    .execute(server.database())
    .await
    .unwrap();
    let body = cert(
        &account.id,
        &Principal::new(),
        PrincipalKind::Device,
        vec![],
    );
    let update = account.next_update(vec![account.key.sign_cert(&body)], vec![], vec![]);
    account
        .http
        .post("/account/update", &account.passkey_token, &update)
        .await
        .fails(409, "too_many_installations");
}

/// While one account signs others out and so retires an ID, a thief adds the same ID to another.
/// That must fail, or this other account could never sign anyone out: the ID would be there twice.
#[tokio::test(flavor = "multi_thread")]
async fn an_id_that_is_being_retired_cannot_be_taken() {
    let server = TestServer::start().await;
    let mut own = Account::create(&server).await;
    let grants = || vec![grant("general", Access::Read)];
    let agent = own.add(PrincipalKind::Agent, grants()).await;
    let victim = Account::create(&server).await;
    let mut retiring = server.database().begin().await.unwrap();
    for sql in [
        "INSERT INTO retired_principals (id, account, sign_public) SELECT id, account, sign_public FROM principals WHERE id = $1",
        "DELETE FROM principals WHERE id = $1",
    ] {
        sqlx::query(sql)
            .bind(&agent.id)
            .execute(&mut *retiring)
            .await
            .unwrap();
    }
    let body = cert(&victim.id, &agent, PrincipalKind::Agent, grants());
    let update = victim.next_update(vec![victim.key.sign_cert(&body)], vec![], vec![]);
    let adding = async {
        let reply = victim.send(&update).await;
        reply.fails(409, "principal_exists");
    };
    let committing = async {
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        retiring.commit().await.unwrap();
    };
    tokio::join!(adding, committing);
}
