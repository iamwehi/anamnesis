//! A stolen device: freeze, key replacement, delayed deletion. See `docs/round-3.md`.
use crate::support::*;
use anamnesis_crypto::*;
use anamnesis_protocol::*;
use anamnesis_server::test_support::{SoftPasskey, TestServer};
use reqwest::Method;
use serde_json::{Value, json};
use std::{collections::BTreeMap, time::Duration};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

async fn freeze(account: &Account) -> Reply {
    let token = &account.recovery.token;
    account.http.post("/account/freeze", token, &()).await
}
async fn unfreeze(account: &Account) -> Reply {
    let token = &account.recovery.token;
    account.http.delete("/account/freeze", token).await
}
async fn sign_in(http: &Http, principal: &mut Principal) {
    let session: Session = http.login(&principal.id, &principal.secret).await.ok();
    principal.token = session.token;
}
async fn status(account: &Account) -> AccountStatus {
    let token = &account.recovery.token;
    account.http.get("/account/status", token).await.ok()
}
/// Every stored row of the account that a replacement could change.
async fn rows(server: &TestServer, account: &str) -> BTreeMap<&'static str, Vec<String>> {
    let mut all = BTreeMap::new();
    for table in [
        "accounts",
        "principals",
        "sessions",
        "wrapped_keys",
        "account_keys",
        "passkeys",
        "pairings",
        "used_account_keys",
        "retired_principals",
    ] {
        let column = if table == "accounts" { "id" } else { "account" };
        let sql = sqlx::AssertSqlSafe(format!(
            "SELECT t::text FROM {table} t WHERE {column} = $1 ORDER BY 1"
        ));
        let found: Vec<(String,)> = sqlx::query_as(sql)
            .bind(account)
            .fetch_all(server.database())
            .await
            .unwrap();
        all.insert(table, found.into_iter().map(|(row,)| row).collect());
    }
    all
}

/// A replacement before it is signed, so that a test can break one part of it.
struct Plan {
    key: AccountKey,
    device: Principal,
    recovery: Principal,
    certs: Vec<PrincipalCert>,
    revocations: Vec<Revocation>,
    keys: BTreeMap<String, Vec<CollectionKey>>,
    wraps: Vec<WrappedKey>,
    head: (u64, String),
}
impl Plan {
    /// What an honest client makes from the state and the log that the recovery key can read.
    async fn new(account: &Account) -> Self {
        let (http, token) = (&account.http, &account.recovery.token);
        let state: AccountState = http.get("/account", token).await.ok();
        let mut entries: Vec<LogEntry> = vec![];
        loop {
            let after = entries.last().map_or(0, |e| e.seq);
            let page = http.pull(token, after).await;
            entries.extend(page.entries);
            if !page.has_more {
                break;
            }
        }
        check_chain(&entries);
        let head = entries
            .last()
            .map_or((0, zero_hash()), |e| (e.seq, e.hash.clone()));
        let authors: Vec<&String> = entries
            .iter()
            .map(|entry| match &entry.item {
                LogItem::Version { sealed } => &sealed.author,
                LogItem::Deleted { tombstone } => &tombstone.author,
                LogItem::Purged { purged } => &purged.author,
            })
            .collect();
        let mut certs: Vec<PrincipalCert> = state
            .certs
            .iter()
            .map(|c| verify_cert(&state.account_sign_public, c).unwrap())
            .filter(|c| authors.contains(&&c.principal))
            .collect();
        let old: Vec<Revocation> = state
            .revocations
            .iter()
            .map(|r| verify_revocation(&state.account_sign_public, r).unwrap())
            .collect();
        let revocations = certs
            .iter()
            .map(|cert| {
                let known = old.iter().find(|r| r.principal == cert.principal);
                known.cloned().unwrap_or_else(|| Revocation {
                    account: account.id.clone(),
                    principal: cert.principal.clone(),
                    revoked_at: 7,
                    log_seq: head.0,
                    log_hash: head.1.clone(),
                })
            })
            .collect();
        let (device, recovery) = (Principal::new(), Principal::new());
        for (principal, kind) in [
            (&device, PrincipalKind::Device),
            (&recovery, PrincipalKind::Recovery),
        ] {
            certs.push(cert(&account.id, principal, kind, vec![]));
        }
        let old_keys = verify_signed_manifest(&state.account_sign_public, &state.manifest)
            .unwrap()
            .keys;
        let keys = ["general", "sensitive", "wearable_raw"].map(|name| {
            let count = old_keys.get(name).map_or(0, Vec::len) + 1;
            let keys = (0..count).map(|_| CollectionKey::generate()).collect();
            (name.to_owned(), keys)
        });
        let mut plan = Self {
            key: AccountKey::generate(),
            device,
            recovery,
            certs,
            revocations,
            keys: keys.into(),
            wraps: vec![],
            head,
        };
        plan.wrap(&account.id);
        plan
    }
    fn wrap(&mut self, account: &str) {
        let (key, device) = (&self.key, &self.device);
        let kem = device.secret.kem_public();
        let bytes = key.to_bytes();
        let own = key.wrap_key(account, &device.id, &kem, "account", &bytes);
        let recovery = &self.recovery;
        let words = recovery
            .secret
            .self_wrap_key(account, &recovery.id, "account", &bytes);
        self.wraps = vec![own.unwrap(), words.unwrap()];
        for (name, keys) in &self.keys {
            for (index, collection_key) in keys.iter().enumerate() {
                let purpose = format!("collection:{name}:{}", index + 1);
                let bytes = collection_key.to_bytes();
                let copy = key.wrap_collection_key(account, &purpose, &bytes);
                let own = key.wrap_key(account, &device.id, &kem, &purpose, &bytes);
                self.wraps.extend([copy.unwrap(), own.unwrap()]);
            }
        }
    }
    fn sign(&self, account: &Account) -> KeyReplacement {
        self.sign_with(account, |_| {})
    }
    fn sign_with(&self, account: &Account, edit: impl FnOnce(&mut Manifest)) -> KeyReplacement {
        let certs: Vec<_> = self.certs.iter().map(|c| self.key.sign_cert(c)).collect();
        let revocations: Vec<_> = self
            .revocations
            .iter()
            .map(|r| self.key.sign_revocation(r))
            .collect();
        let mut manifest = Manifest {
            certs: cert_hashes(&certs),
            revocations: revocation_hashes(&revocations),
            keys: self
                .keys
                .iter()
                .map(|(name, keys)| {
                    let ids = keys.iter().map(CollectionKey::key_id).collect();
                    (name.clone(), ids)
                })
                .collect(),
            log_seq: self.head.0,
            log_hash: self.head.1.clone(),
            ..account.next_manifest()
        };
        edit(&mut manifest);
        let manifest = self.key.sign_manifest_v1(&manifest);
        let (old, new) = (account.key.sign_public(), self.key.sign_public());
        let signed =
            account
                .recovery
                .secret
                .sign_key_replacement(&account.id, &old, &new, &manifest);
        KeyReplacement {
            account_sign_public: new,
            certs,
            revocations,
            wrapped_keys: self.wraps.clone(),
            manifest,
            // The same key cannot replace itself; the server must refuse that too.
            authorization: signed.unwrap_or_else(|_| "A".repeat(86)),
        }
    }
    /// The account as the owner has it afterwards, signed in.
    async fn adopt(self, account: Account, sent: KeyReplacement) -> Account {
        let mut new = Account {
            key: self.key,
            device: self.device,
            recovery: self.recovery,
            certs: sent.certs,
            revocations: sent.revocations,
            keys: self.keys,
            current: Some(sent.manifest),
            ..account
        };
        sign_in(&new.http, &mut new.device).await;
        sign_in(&new.http, &mut new.recovery).await;
        new
    }
}
async fn replace(account: &Account, body: &KeyReplacement) -> Reply {
    let token = &account.recovery.token;
    account.http.post("/account/replace-key", token, body).await
}

/// An account with every sort of old principal. Returns it with a revoked author, an expired
/// author, and an agent that wrote nothing.
async fn lived_in(server: &TestServer) -> (Account, [Principal; 3]) {
    let mut account = Account::create(server).await;
    let grants = || vec![grant("general", Access::ReadAndPropose)];
    let revoked = account.add(PrincipalKind::Agent, grants()).await;
    let expired = account.add(PrincipalKind::Agent, grants()).await;
    let silent = account.add(PrincipalKind::Agent, grants()).await;
    for author in [&revoked, &expired] {
        let version = account.version(author, "general", None);
        let outcome = account.http.push_one(&author.token, &version).await;
        assert!(matches!(outcome, PushOutcome::Accepted { .. }));
    }
    account.revoke(&revoked.id).await;
    let version = account.version(&account.device, "sensitive", None);
    account.http.push_one(&account.device.token, &version).await;
    let tombstone = account.tombstone(&account.device, &version);
    account
        .http
        .post("/tombstones", &account.device.token, &tombstone)
        .await
        .ok::<LogEntry>();
    account.rotate("general").await;
    sqlx::query("UPDATE principals SET expires_at = 1 WHERE id = $1")
        .bind(&expired.id)
        .execute(server.database())
        .await
        .unwrap();
    (account, [revoked, expired, silent])
}

#[tokio::test(flavor = "multi_thread")]
async fn while_frozen_only_the_recovery_key_gets_in() {
    let server = TestServer::start().await;
    let http = Http::new(&server);
    // An account with a real passkey.
    let start: PasskeyStart = http.post("/passkey/register/start", "", &()).await.ok();
    let (passkey, credential) = SoftPasskey::register(&start, &server.url);
    let body = json!({ "ceremony": start.ceremony, "credential": credential });
    let session: Session = http.post("/passkey/register/finish", "", &body).await.ok();
    let (mut account, setup) =
        Account::prepare_for(&server, server.passkey_login(&session.account).await);
    account.set_up(&setup).await.ok::<AccountState>();
    account.current = Some(setup.manifest);
    sign_in(&http, &mut account.device).await;
    sign_in(&http, &mut account.recovery).await;
    let agent = account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    let passkey_login = async || {
        let start: PasskeyStart = http.post("/passkey/login/start", "", &()).await.ok();
        let body = json!({ "ceremony": start.ceremony, "credential": passkey.login(&start) });
        http.post("/passkey/login/finish", "", &body).await
    };
    let other_recovery: Session = http
        .login(&account.recovery.id, &account.recovery.secret)
        .await
        .ok();
    passkey_login().await.ok::<Session>();

    for _ in 0..2 {
        assert_eq!(freeze(&account).await.status, 204, "safe to repeat");
    }
    assert_eq!(status(&account).await.state, AccountPhase::Frozen);
    for token in [&account.device.token, &agent.token, &session.token] {
        for path in ["/account", "/account/status", "/versions", "/passkeys"] {
            http.get(path, token).await.fails(423, "account_frozen");
        }
        http.delete("/account", token)
            .await
            .fails(423, "account_frozen");
        http.post("/tinfoil/proxy/v1/responses", token, &())
            .await
            .fails(423, "account_frozen");
    }
    for principal in [&account.device, &agent] {
        http.login(&principal.id, &principal.secret)
            .await
            .fails(423, "account_frozen");
    }
    passkey_login().await.fails(423, "account_frozen");
    // Only the right key learns that the account is frozen.
    http.login(&account.device.id, &agent.secret)
        .await
        .fails(401, "sign_in_failed");
    http.get("/account", &other_recovery.token)
        .await
        .fails(401, "unauthorized");
    http.get("/account", &account.recovery.token)
        .await
        .ok::<AccountState>();
    http.pull(&account.recovery.token, 0).await;
    http.delete("/account", &account.recovery.token)
        .await
        .fails(423, "account_frozen");

    for _ in 0..2 {
        assert_eq!(unfreeze(&account).await.status, 204);
    }
    // The old sessions stay ended; signing in works again.
    for token in [&account.device.token, &agent.token, &session.token] {
        http.get("/account", token).await.fails(401, "unauthorized");
    }
    sign_in(&http, &mut account.device).await;
    passkey_login().await.ok::<Session>();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_freeze_catches_requests_that_are_already_waiting() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let version = account.version(&account.device, "general", None);
    let mut lock = server.database().begin().await.unwrap();
    sqlx::query("SELECT 1 FROM accounts WHERE id = $1 FOR UPDATE")
        .bind(&account.id)
        .execute(&mut *lock)
        .await
        .unwrap();
    let spawn = |method: Method, path: &'static str, token: &str, body: Value| {
        let (http, token) = (account.http.clone(), token.to_owned());
        tokio::spawn(async move { http.send(method, path, &token, Some(&body)).await })
    };
    let token = &account.recovery.token;
    let freezing = spawn(Method::POST, "/account/freeze", token, Value::Null);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let token = &account.device.token;
    let push = spawn(
        Method::POST,
        "/versions",
        token,
        json!({ "versions": [version] }),
    );
    let deletion = spawn(Method::DELETE, "/account", token, Value::Null);
    tokio::time::sleep(Duration::from_millis(500)).await;
    lock.commit().await.unwrap();
    assert_eq!(freezing.await.unwrap().status, 204);
    push.await.unwrap().fails(423, "account_frozen");
    deletion.await.unwrap().fails(423, "account_frozen");
    assert!(
        account
            .http
            .pull(&account.recovery.token, 0)
            .await
            .entries
            .is_empty()
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn what_was_opened_before_a_freeze_cannot_finish_after_it() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let http = account.http.clone();
    let add: PasskeyStart = http
        .post("/passkey/add/start", &account.device.token, &())
        .await
        .ok();
    let (_, credential) = SoftPasskey::register(&add, &server.url);
    let add = json!({ "ceremony": add.ceremony, "credential": credential });

    let mut pairings = vec![];
    for _ in 0..2 {
        let new = Principal::new();
        let (sign_public, kem_public) = (new.secret.sign_public(), new.secret.kem_public());
        let code = pairing_code(PrincipalKind::Device, &sign_public, &kem_public);
        let request = PairingRequest {
            code_prefix: pairing_prefix(&code).unwrap(),
            kind: PrincipalKind::Device,
            name: "Thief".into(),
            sign_public,
            kem_public,
        };
        let created: PairingCreated = http.post("/pairings", "", &request).await.ok();
        pairings.push((new, created));
    }
    let approval = |new: &Principal| {
        let signed = account
            .key
            .sign_cert(&cert(&account.id, new, PrincipalKind::Device, vec![]));
        PairingApproval {
            account_sign_public: account.key.sign_public(),
            cert: signed.clone(),
            wrapped_keys: vec![],
            manifest: account.next_update(vec![signed], vec![], vec![]).manifest,
        }
    };
    let (approved, waiting) = (&pairings[0], &pairings[1]);
    let path = |pairing: &PairingCreated| format!("/pairings/{}/approve", pairing.pairing);
    let first = approval(&approved.0);
    let reply = http
        .post(&path(&approved.1), &account.device.token, &first)
        .await;
    assert_eq!(reply.status, 204);

    assert_eq!(freeze(&account).await.status, 204);
    http.post("/passkey/add/finish", &account.device.token, &add)
        .await
        .fails(423, "account_frozen");
    http.post(
        &path(&waiting.1),
        &account.device.token,
        &approval(&waiting.0),
    )
    .await
    .fails(423, "account_frozen");
    http.login(&approved.0.id, &approved.0.secret)
        .await
        .fails(423, "account_frozen");
    let poll = http
        .client
        .get(format!("{}/pairings/{}", http.url, approved.1.pairing))
        .header("x-poll-secret", &approved.1.poll_secret)
        .send()
        .await
        .unwrap();
    assert_eq!(poll.status(), 404);

    // Not after the freeze is lifted either.
    assert_eq!(unfreeze(&account).await.status, 204);
    sign_in(&http, &mut account.device).await;
    http.post("/passkey/add/finish", &account.device.token, &add)
        .await
        .fails(400, "ceremony_expired");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_ends_all_old_access_and_keeps_the_log() {
    let server = TestServer::start().await;
    let (account, [revoked, expired, silent]) = lived_in(&server).await;
    let http = account.http.clone();
    let before = http.pull(&account.device.token, 0).await;
    let old_state: AccountState = http.get("/account", &account.device.token).await.ok();
    let old = [
        (account.device.id.clone(), account.device.secret.clone()),
        (account.recovery.id.clone(), account.recovery.secret.clone()),
        (revoked.id.clone(), revoked.secret.clone()),
        (expired.id.clone(), expired.secret.clone()),
        (silent.id.clone(), silent.secret.clone()),
    ];
    let tokens = [
        account.device.token.clone(),
        account.recovery.token.clone(),
        silent.token.clone(),
        account.passkey_token.clone(),
    ];
    let plan = Plan::new(&account).await;
    let sent = plan.sign(&account);
    replace(&account, &sent)
        .await
        .fails(409, "account_not_frozen");
    assert_eq!(freeze(&account).await.status, 204);
    assert_eq!(replace(&account, &sent).await.status, 204);

    for token in &tokens {
        http.get("/account", token).await.fails(401, "unauthorized");
    }
    for (id, secret) in &old {
        http.login(id, secret).await.fails(401, "principal_revoked");
    }
    // Only its own key learns that.
    http.login(&old[0].0, &old[1].1)
        .await
        .fails(401, "sign_in_failed");
    // A lost answer: the same bytes again need the old recovery key, which is gone.
    replace(&account, &sent).await.fails(401, "unauthorized");

    let old_key = account.key.sign_public();
    let mut account = plan.adopt(account, sent.clone()).await;
    let state: AccountState = http.get("/account", &account.device.token).await.ok();
    assert_eq!(state.account_sign_public, sent.account_sign_public);
    assert_eq!(state.manifest, sent.manifest);
    assert_eq!(state.certs, sent.certs);
    assert_eq!(state.revocations.len(), sent.revocations.len());
    assert_eq!(state.wrapped_keys.len(), sent.wrapped_keys.len());
    assert!(state.prf_wraps.is_empty());
    // The earlier cut-off stayed where it was.
    let at = |r: &SignedRevocation, key: &str| verify_revocation(key, r).unwrap();
    let first = at(&old_state.revocations[0], &old_key);
    let same = state
        .revocations
        .iter()
        .map(|r| at(r, &sent.account_sign_public))
        .find(|r| r.principal == revoked.id);
    assert_eq!(same, Some(first));
    assert_eq!(http.pull(&account.device.token, 0).await, before);
    for (table, count) in [
        ("passkeys", 0),
        ("retired_principals", 2),
        ("used_account_keys", 1),
    ] {
        assert_eq!(
            rows(&server, &account.id).await[table].len(),
            count,
            "{table}"
        );
    }

    // The account works as usual: write, rotate, add a device.
    let version = account.version(&account.device, "wearable_raw", None);
    assert!(matches!(
        http.push_one(&account.device.token, &version).await,
        PushOutcome::Accepted { .. }
    ));
    account.rotate("general").await;
    let agent = account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    // Nobody comes back under an old ID.
    let back = Principal {
        id: silent.id.clone(),
        ..Principal::new()
    };
    let cert = cert(&account.id, &back, PrincipalKind::Device, vec![]);
    let update = account.next_update(vec![account.key.sign_cert(&cert)], vec![], vec![]);
    account.send(&update).await.fails(409, "principal_exists");

    // And again, with the new words.
    let plan = Plan::new(&account).await;
    assert_eq!(freeze(&account).await.status, 204);
    let sent = plan.sign(&account);
    assert_eq!(replace(&account, &sent).await.status, 204);
    let account = plan.adopt(account, sent).await;
    http.login(&agent.id, &agent.secret)
        .await
        .fails(401, "principal_revoked");
    assert_eq!(http.pull(&account.device.token, 0).await.entries.len(), 5);
}

#[tokio::test(flavor = "multi_thread")]
async fn an_empty_account_can_replace_its_keys_and_takes_over_a_deletion() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let closing: AccountStatus = account
        .http
        .delete("/account", &account.device.token)
        .await
        .ok();
    assert_eq!(closing.state, AccountPhase::Closing);
    let sent = Plan::new(&account).await;
    assert_eq!(freeze(&account).await.status, 204);
    server.advance_clock(8 * DAY);
    server.clean_up().await;
    let mut account = account;
    sign_in(&account.http.clone(), &mut account.recovery).await;
    let body = sent.sign(&account);
    assert_eq!(replace(&account, &body).await.status, 204);
    let account = sent.adopt(account, body).await;
    let status = status(&account).await;
    assert_eq!(
        (status.state, status.erase_at),
        (AccountPhase::Active, None)
    );
}

/// For each check in section 4.4: a request that breaks only that one changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_with_one_fault_changes_nothing() {
    let server = TestServer::start().await;
    let (account, [revoked, _, silent]) = lived_in(&server).await;
    let stranger = Account::create(&server).await;
    server.passkey_login(&account.id).await;
    assert_eq!(freeze(&account).await.status, 204);
    let id = account.id.as_str();
    let mut cases: Vec<(&str, u16, &str, KeyReplacement)> = vec![];
    const BAD: &str = "bad_replacement";
    macro_rules! case {
        ($name:literal, $status:literal, $code:expr, |$plan:ident| $change:block) => {{
            #[allow(unused_mut)]
            let mut $plan = Plan::new(&account).await;
            let body: KeyReplacement = $change;
            cases.push(($name, $status, $code, body));
        }};
    }
    // 2. The authorization.
    case!("signed by a device", 400, "bad_authorization", |p| {
        let mut body = p.sign(&account);
        let (old, new) = (account.key.sign_public(), p.key.sign_public());
        let device = &account.device.secret;
        body.authorization = device
            .sign_key_replacement(id, &old, &new, &body.manifest)
            .unwrap();
        body
    });
    case!(
        "signed by the new recovery key",
        400,
        "bad_authorization",
        |p| {
            let mut body = p.sign(&account);
            let (old, new) = (account.key.sign_public(), p.key.sign_public());
            let new_recovery = &p.recovery.secret;
            body.authorization = new_recovery
                .sign_key_replacement(id, &old, &new, &body.manifest)
                .unwrap();
            body
        }
    );
    case!("for another old key", 400, "bad_authorization", |p| {
        let mut body = p.sign(&account);
        let (old, new) = (stranger.key.sign_public(), p.key.sign_public());
        let recovery = &account.recovery.secret;
        body.authorization = recovery
            .sign_key_replacement(id, &old, &new, &body.manifest)
            .unwrap();
        body
    });
    case!("for another manifest", 400, "bad_authorization", |p| {
        let mut body = p.sign(&account);
        body.authorization = p.sign_with(&account, |m| m.issued_at = 2).authorization;
        body
    });
    // 3. The account key.
    case!("the same account key", 409, "account_key_used", |p| {
        p.key = account.key.clone();
        p.wrap(id);
        p.sign(&account)
    });
    // 4. The manifest.
    case!("manifest by the old key", 400, BAD, |p| {
        let mut body = p.sign(&account);
        let manifest = serde_json::from_str(&body.manifest.manifest).unwrap();
        body.manifest = account.key.sign_manifest_v1(&manifest);
        body
    });
    case!("manifest for another account", 400, BAD, |p| {
        p.sign_with(&account, |m| m.account = stranger.id.clone())
    });
    case!("an epoch too far", 409, "stale_epoch", |p| {
        p.sign_with(&account, |m| m.epoch += 1)
    });
    case!("the same epoch", 409, "stale_epoch", |p| {
        p.sign_with(&account, |m| m.epoch -= 1)
    });
    case!("another previous manifest", 409, "stale_epoch", |p| {
        p.sign_with(&account, |m| m.previous = Some(wrong_hash()))
    });
    case!("an older log head", 409, "stale_epoch", |p| {
        p.sign_with(&account, |m| m.log_seq -= 1)
    });
    case!("another log hash", 409, "stale_epoch", |p| {
        p.sign_with(&account, |m| m.log_hash = wrong_hash())
    });
    // 5. The certificates.
    case!("a missing author", 400, BAD, |p| {
        let gone = p.certs.remove(0).principal;
        p.revocations.retain(|r| r.principal != gone);
        p.sign(&account)
    });
    case!("a changed author", 400, BAD, |p| {
        p.certs[0].name = "Other".into();
        p.sign(&account)
    });
    case!("a wider grant", 400, BAD, |p| {
        let agent = p.certs.iter_mut().find(|c| c.principal == revoked.id);
        agent.unwrap().grants = vec![grant("sensitive", Access::Read)];
        p.sign(&account)
    });
    case!("a second device", 400, BAD, |p| {
        p.certs
            .push(cert(id, &Principal::new(), PrincipalKind::Device, vec![]));
        p.sign(&account)
    });
    case!("the old principal that wrote nothing", 400, BAD, |p| {
        let grants = vec![grant("general", Access::ReadAndPropose)];
        p.certs
            .push(cert(id, &silent, PrincipalKind::Agent, grants));
        p.sign(&account)
    });
    case!("no device", 400, BAD, |p| {
        p.certs.retain(|c| c.principal != p.device.id);
        p.sign(&account)
    });
    case!("no recovery key", 400, BAD, |p| {
        p.certs.retain(|c| c.principal != p.recovery.id);
        p.sign(&account)
    });
    case!("an agent instead of the device", 400, BAD, |p| {
        let index = p.certs.len() - 2;
        p.certs[index].kind = PrincipalKind::Agent;
        p.certs[index].grants = vec![grant("general", Access::Read)];
        p.sign(&account)
    });
    case!("the old recovery ID", 409, "principal_exists", |p| {
        p.certs.last_mut().unwrap().principal = account.recovery.id.clone();
        p.recovery.id = account.recovery.id.clone();
        p.wrap(id);
        p.sign(&account)
    });
    case!("the old recovery key", 409, "principal_exists", |p| {
        p.certs.last_mut().unwrap().sign_public = account.recovery.secret.sign_public();
        p.sign(&account)
    });
    case!(
        "another account's principal ID",
        409,
        "principal_exists",
        |p| {
            let index = p.certs.len() - 2;
            p.certs[index].principal = stranger.device.id.clone();
            p.device.id = stranger.device.id.clone();
            p.wrap(id);
            p.sign(&account)
        }
    );
    case!("the old device's key", 409, "principal_exists", |p| {
        let index = p.certs.len() - 2;
        p.certs[index].sign_public = account.device.secret.sign_public();
        p.sign(&account)
    });
    case!("a recovery key that expires", 400, BAD, |p| {
        p.certs.last_mut().unwrap().expires_at = Some(i64::MAX);
        p.sign(&account)
    });
    case!("a cert by the old key", 400, BAD, |p| {
        let mut body = p.sign(&account);
        body.certs[0] = account.key.sign_cert(&p.certs[0]);
        body
    });
    // 6. The revocations.
    case!("an author who is not revoked", 400, BAD, |p| {
        p.revocations.pop();
        p.sign(&account)
    });
    case!("the new device revoked", 400, BAD, |p| {
        let mut extra = p.revocations[0].clone();
        extra.principal = p.device.id.clone();
        p.revocations.push(extra);
        p.sign(&account)
    });
    case!("an earlier cut-off moved", 400, BAD, |p| {
        let head = p.head.clone();
        let old = p.revocations.iter_mut().find(|r| r.principal == revoked.id);
        let old = old.unwrap();
        (old.log_seq, old.log_hash) = head;
        p.sign(&account)
    });
    case!("an earlier revocation time changed", 400, BAD, |p| {
        let old = p.revocations.iter_mut().find(|r| r.principal == revoked.id);
        old.unwrap().revoked_at += 1;
        p.sign(&account)
    });
    case!("a cut-off before the head", 400, BAD, |p| {
        let other = p.revocations.iter_mut().find(|r| r.principal != revoked.id);
        let other = other.unwrap();
        (other.log_seq, other.log_hash) = (0, zero_hash());
        p.sign(&account)
    });
    case!("a principal revoked twice", 400, BAD, |p| {
        let mut again = p.revocations[0].clone();
        again.revoked_at += 1;
        p.revocations.push(again);
        p.sign(&account)
    });
    // 7. The keys.
    case!("a missing collection", 400, BAD, |p| {
        p.keys.remove("wearable_raw");
        p.wrap(id);
        p.sign(&account)
    });
    case!("an unknown collection", 400, BAD, |p| {
        p.keys
            .insert("other".into(), vec![CollectionKey::generate()]);
        p.wrap(id);
        p.sign(&account)
    });
    case!("no new key version", 400, BAD, |p| {
        p.keys.get_mut("general").unwrap().pop();
        p.wrap(id);
        p.sign(&account)
    });
    case!("two new key versions", 400, BAD, |p| {
        let keys = p.keys.get_mut("general").unwrap();
        keys.push(CollectionKey::generate());
        p.wrap(id);
        p.sign(&account)
    });
    case!("a missing wrap", 400, BAD, |p| {
        p.wraps.pop();
        p.sign(&account)
    });
    case!("a wrap twice", 400, BAD, |p| {
        p.wraps.push(p.wraps[0].clone());
        p.sign(&account)
    });
    case!("a wrap for an old device", 400, BAD, |p| {
        p.wraps.push(fake_key(&account.device.id, "account"));
        p.sign(&account)
    });
    // 8. The manifest's lists.
    case!("a cert that is not listed", 400, BAD, |p| {
        p.sign_with(&account, |m| {
            m.certs.pop();
        })
    });
    case!("a revocation that is not listed", 400, BAD, |p| {
        p.sign_with(&account, |m| {
            m.revocations.pop();
        })
    });

    let before = rows(&server, id).await;
    for (name, code, error, body) in &cases {
        let reply = replace(&account, body).await;
        assert_eq!(
            (reply.status.as_u16(), reply.body["code"].as_str()),
            (*code, Some(*error)),
            "{name}: {}",
            reply.body
        );
        assert!(
            rows(&server, id).await == before,
            "{name} changed something"
        );
    }
    // 1. Only the current recovery key of this very account.
    let body = Plan::new(&account).await.sign(&account);
    replace(&stranger, &body).await.fails(400, BAD);
    // Without a fault it is accepted.
    assert_eq!(replace(&account, &body).await.status, 204);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_replacement_gives_a_filled_account_room_again() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    // Revoked principals up to the limit. The manifest does not list them, which is checked later.
    sqlx::query(
        "INSERT INTO principals (id, account, kind, sign_public, grants, cert, cert_signature, revoked_at)
         SELECT $1 || n, $1, 'agent', '', '[]', '', '', 1 FROM generate_series(1, 1999) n",
    )
    .bind(&account.id)
    .execute(server.database())
    .await
    .unwrap();
    let update = account.next_update(vec![], vec![], vec![]);
    account
        .send(&update)
        .await
        .fails(409, "too_many_principals");
    sqlx::query("UPDATE accounts SET carried_principals = 1999 WHERE id = $1")
        .bind(&account.id)
        .execute(server.database())
        .await
        .unwrap();
    account.send(&update).await.fails(400, "bad_manifest");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_deletion_locks_at_once_and_erases_after_seven_days() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let bystander = Account::create(&server).await;
    let http = account.http.clone();
    for owner in [&account, &bystander] {
        put(&http, &owner.device.token, "b1", "general", vec![7; 100])
            .await
            .ok::<()>();
    }
    let closing: AccountStatus = http.delete("/account", &account.device.token).await.ok();
    let date = closing.erase_at.unwrap();
    // The device can show the date, also after signing in again.
    let expected = json!({ "code": "account_closing", "erase_at": date });
    for reply in [
        http.get("/account", &account.device.token).await,
        http.get("/versions", &account.passkey_token).await,
        http.delete("/account", &account.device.token).await,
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
        .fails(423, "account_closing");
    // The recovery key's session goes on. Asking again does not move the date.
    assert_eq!(status(&account).await, closing);
    server.advance_clock(DAY);
    sign_in(&http, &mut account.recovery).await;
    let again: AccountStatus = http.delete("/account", &account.recovery.token).await.ok();
    assert_eq!(again, closing);

    server.advance_clock(6 * DAY - Duration::from_secs(60));
    server.clean_up().await;
    sign_in(&http, &mut account.recovery).await;
    assert_eq!(status(&account).await, closing);
    assert_eq!(crate::blobs::objects(&server), 2);

    // Several instances at once.
    server.advance_clock(Duration::from_secs(120));
    tokio::join!(server.clean_up(), server.clean_up(), server.clean_up());
    server.clean_up().await;
    http.login(&account.recovery.id, &account.recovery.secret)
        .await
        .fails(401, "sign_in_failed");
    assert!(rows(&server, &account.id).await.values().all(Vec::is_empty));
    assert_eq!(crate::blobs::objects(&server), 1);
    http.login(&bystander.device.id, &bystander.device.secret)
        .await
        .ok::<Session>();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_recovery_key_cancels_a_deletion_or_makes_it_immediate() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let http = account.http.clone();
    http.delete("/account?now=true", &account.device.token)
        .await
        .fails(403, "not_allowed");
    http.delete("/account", &account.device.token)
        .await
        .ok::<AccountStatus>();
    server.advance_clock(8 * DAY);
    sign_in(&http, &mut account.recovery).await;

    // The job meets a cancellation that has not committed yet: it leaves the account alone.
    let mut cancelling = server.database().begin().await.unwrap();
    sqlx::query("UPDATE accounts SET erase_at = NULL WHERE id = $1")
        .bind(&account.id)
        .execute(&mut *cancelling)
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(5), server.clean_up())
        .await
        .expect("the job does not wait");
    cancelling.rollback().await.unwrap();
    // Cancelled a moment before.
    let cancelled = http
        .delete("/account/deletion", &account.recovery.token)
        .await;
    assert_eq!(cancelled.status, 204);
    server.clean_up().await;
    assert_eq!(status(&account).await.state, AccountPhase::Active);
    http.get("/account", &account.device.token)
        .await
        .fails(401, "unauthorized");
    sign_in(&http, &mut account.device).await;

    http.delete("/account", &account.device.token)
        .await
        .ok::<AccountStatus>();
    let gone = http
        .delete("/account?now=true", &account.recovery.token)
        .await;
    assert_eq!(gone.status, 204);
    http.login(&account.recovery.id, &account.recovery.secret)
        .await
        .fails(401, "sign_in_failed");
}

/// Whoever is first, the owner's freeze holds.
#[tokio::test(flavor = "multi_thread")]
async fn a_freeze_wins_every_race_with_a_deletion() {
    let server = TestServer::start().await;
    for _ in 0..15 {
        let account = Account::create(&server).await;
        let (frozen, deleted) = tokio::join!(
            freeze(&account),
            account.http.delete("/account", &account.device.token)
        );
        assert_eq!(frozen.status, 204);
        assert!(matches!(deleted.status.as_u16(), 200 | 423), "{deleted:?}");
        let status = status(&account).await;
        assert_eq!(
            (status.state, status.erase_at),
            (AccountPhase::Frozen, None)
        );
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_thief_who_floods_the_account_does_not_hold_up_a_freeze() {
    // The usual limit on account changes, which the thief uses up at once.
    let server = TestServer::start_with(|config| config.limits.account_changes = 30).await;
    let mut account = Account::create(&server).await;
    let update = json!(account.next_update(vec![], vec![], vec![]));
    let versions: Vec<_> = (0..20)
        .map(|_| account.version(&account.device, "general", None))
        .collect();
    let mut stale = update.clone();
    stale["manifest"] = json!(account.current);
    let requests = std::sync::Arc::new([
        (Method::POST, "/account/update", stale),
        (Method::POST, "/versions", json!({ "versions": versions })),
        (Method::GET, "/account", Value::Null),
        (Method::POST, "/passkey/add/start", Value::Null),
    ]);
    let mut thief = tokio::task::JoinSet::new();
    for n in 0..100 {
        let (http, token) = (account.http.clone(), account.device.token.clone());
        let requests = requests.clone();
        thief.spawn(async move {
            loop {
                let (method, path, body) = &requests[n % requests.len()];
                let reply = http.send(method.clone(), path, &token, Some(body)).await;
                if reply.body["code"] == "account_frozen" {
                    return;
                }
            }
        });
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let owner = async {
        let http = account.http.clone();
        sign_in(&http, &mut account.recovery).await;
        assert_eq!(freeze(&account).await.status, 204);
        // From here on every request of the thief ends the same way.
        while thief.join_next().await.is_some() {}
        let plan = Plan::new(&account).await;
        let sent = plan.sign(&account);
        assert_eq!(replace(&account, &sent).await.status, 204);
    };
    tokio::time::timeout(Duration::from_secs(20), owner)
        .await
        .expect("the owner gets through");
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_three_collections_exist() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let http = account.http.clone();
    let agent = cert(
        &account.id,
        &Principal::new(),
        PrincipalKind::Agent,
        vec![grant("other", Access::Read)],
    );
    let update = account.next_update(vec![account.key.sign_cert(&agent)], vec![], vec![]);
    account.send(&update).await.fails(400, "bad_collection");
    put(&http, &account.device.token, "b1", "other", vec![1])
        .await
        .fails(400, "bad_collection");
    let copy = fake_key(ACCOUNT_PRINCIPAL, "collection:other:1");
    let update = account.next_update(vec![], vec![], vec![copy]);
    account.send(&update).await.fails(400, "bad_purpose");

    let names = ["wearable_raw", "other"];
    for (name, fails) in names.into_iter().zip([false, true]) {
        account
            .keys
            .insert(name.into(), vec![CollectionKey::generate()]);
        let copy = account.copy("wearable_raw");
        let update = account.next_update(vec![], vec![], vec![copy]);
        if fails {
            account.send(&update).await.fails(400, "bad_collection");
        } else {
            account.apply(update).await;
        }
    }
    let version = account.version(&account.device, "other", None);
    let outcome = http.push_one(&account.device.token, &version).await;
    refused(&outcome, "malformed");
}

/// The most that the ordinary limits let a thief pile up: 1,998 authors with long names, and 1,000
/// versions of each key.
#[tokio::test(flavor = "multi_thread")]
async fn the_largest_account_can_replace_its_keys() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let mut copies = vec![];
    for name in ["general", "sensitive", "wearable_raw"] {
        let keys = account.keys.entry(name.into()).or_default();
        let first = keys.len() + 1;
        keys.resize_with(1000, CollectionKey::generate);
        copies.extend(
            (first..=1000).map(|n| fake_key(ACCOUNT_PRINCIPAL, &format!("collection:{name}:{n}"))),
        );
    }
    let update = account.next_update(vec![], vec![], copies);
    account.apply(update).await;

    // Straight into the tables, but signed and chained as if they had come over the wire.
    let mut head = None;
    let mut db = server.database().begin().await.unwrap();
    for n in 1..=1998i64 {
        let author = Principal::new();
        let grants = ["general", "sensitive", "wearable_raw"]
            .map(|name| grant(name, Access::ReadAndPropose));
        let grants = grants.to_vec();
        let mut body = cert(&account.id, &author, PrincipalKind::Agent, grants);
        body.name = "\"".repeat(200);
        let signed = account.key.sign_cert(&body);
        let tombstone = sign_tombstone(&account.id, "general", &id(), &author.id, &author.secret);
        sqlx::query(
            "INSERT INTO principals (id, account, kind, sign_public, grants, cert, cert_signature)
             VALUES ($1, $2, 'agent', $3, '[]', $4, $5)",
        )
        .bind(&author.id)
        .bind(&account.id)
        .bind(&body.sign_public)
        .bind(&signed.cert)
        .bind(&signed.signature)
        .execute(&mut *db)
        .await
        .unwrap();
        let digest = item_digest(&LogItem::Deleted {
            tombstone: tombstone.clone(),
        })
        .unwrap();
        let hash = chain_hash(head.as_deref(), &digest).unwrap();
        sqlx::query(
            "INSERT INTO log (account, seq, hash, digest, uploaded_at, kind, collection, record, author, signature)
             VALUES ($1, $2, $3, $4, 1, 'deleted', 'general', $5, $6, $7)",
        )
        .bind(&account.id)
        .bind(n)
        .bind(&hash)
        .bind(&digest)
        .bind(&tombstone.record)
        .bind(&author.id)
        .bind(&tombstone.signature)
        .execute(&mut *db)
        .await
        .unwrap();
        head = Some(hash);
    }
    sqlx::query("UPDATE accounts SET log_seq = 1998, log_hash = $2 WHERE id = $1")
        .bind(&account.id)
        .bind(&head)
        .execute(&mut *db)
        .await
        .unwrap();
    db.commit().await.unwrap();

    assert_eq!(freeze(&account).await.status, 204);
    let plan = Plan::new(&account).await;
    let sent = plan.sign(&account);
    println!("{} bytes", serde_json::to_vec(&sent).unwrap().len());
    let start = std::time::Instant::now();
    assert_eq!(replace(&account, &sent).await.status, 204);
    println!("replaced in {:?}", start.elapsed());
    let mut account = plan.adopt(account, sent).await;
    // There is room for more, although 1,998 old certificates are kept.
    account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    let more = (0..10)
        .map(|_| {
            cert(
                &account.id,
                &Principal::new(),
                PrincipalKind::Device,
                vec![],
            )
        })
        .map(|body| account.key.sign_cert(&body))
        .collect();
    let update = account.next_update(more, vec![], vec![]);
    account.apply(update).await;
    // The key can be changed again, and a new device gets every version of it.
    account.rotate("general").await;
    let device = Principal::new();
    let body = cert(&account.id, &device, PrincipalKind::Device, vec![]);
    let all = account
        .keys
        .iter()
        .flat_map(|(name, keys)| (1..=keys.len()).map(move |n| format!("collection:{name}:{n}")));
    let wraps: Vec<_> = all.map(|purpose| fake_key(&device.id, &purpose)).collect();
    assert_eq!(wraps.len(), 3004);
    let update = account.next_update(vec![account.key.sign_cert(&body)], vec![], wraps);
    account.apply(update).await;
}
