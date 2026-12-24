//! "Sign out everywhere else", the hold before it, and what a thief can do against both.
use crate::support::*;
use anamnesis_crypto::*;
use anamnesis_protocol::*;
use anamnesis_server::test_support::{SoftPasskey, TestServer};
use reqwest::Method;
use serde_json::{Value, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    time::Duration,
};

async fn hold(http: &Http, token: &str) -> Reply {
    http.post("/account/hold", token, &()).await
}
async fn release(http: &Http, token: &str) -> Reply {
    http.delete("/account/hold", token).await
}
async fn sign_out(account: &Account, body: &SignOutOthers) -> Reply {
    let token = &account.passkey_token;
    let http = &account.http;
    http.post("/account/sign-out-others", token, body).await
}
/// Every stored row of the account that a sign-out could change, without the end of the sessions,
/// which every request of the holder moves.
async fn rows(server: &TestServer, account: &str) -> BTreeMap<&'static str, Vec<String>> {
    let mut all = BTreeMap::new();
    for table in [
        "accounts",
        "principals",
        "sessions",
        "wrapped_keys",
        "account_keys",
        "account_key_copies",
        "blobs",
        "passkeys",
        "pairings",
        "retired_principals",
    ] {
        let column = if table == "accounts" { "id" } else { "account" };
        let sql = sqlx::AssertSqlSafe(format!(
            "SELECT (to_jsonb(t) - CASE '{table}' WHEN 'sessions' THEN 'expires_at' ELSE '' END)::text FROM {table} t WHERE {column} = $1 ORDER BY 1"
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

/// A sign-out before it is signed, so that a test can break one part of it.
struct Plan {
    key: AccountKey,
    device: Principal,
    certs: Vec<PrincipalCert>,
    revocations: Vec<Revocation>,
    keys: BTreeMap<String, Vec<CollectionKey>>,
    lost: BTreeSet<(String, usize)>,
    wraps: Vec<WrappedKey>,
    head: (u64, String),
}
impl Plan {
    /// What an honest client makes from the state and the log that a passkey session can read.
    async fn new(account: &Account) -> Self {
        let (http, token) = (&account.http, &account.passkey_token);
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
        let device = Principal::new();
        certs.push(cert(&account.id, &device, PrincipalKind::Device, vec![]));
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
            certs,
            revocations,
            keys: keys.into(),
            lost: BTreeSet::new(),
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
        self.wraps = vec![own.unwrap()];
        for (name, keys) in &self.keys {
            for (index, collection_key) in keys.iter().enumerate() {
                if self.lost.contains(&(name.clone(), index + 1)) {
                    continue;
                }
                let purpose = format!("collection:{name}:{}", index + 1);
                let bytes = collection_key.to_bytes();
                let copy = key.wrap_collection_key(account, &purpose, &bytes);
                let own = key.wrap_key(account, &device.id, &kem, &purpose, &bytes);
                self.wraps.extend([copy.unwrap(), own.unwrap()]);
            }
        }
    }
    fn sign(&self, account: &Account) -> SignOutOthers {
        self.sign_with(account, |_| {})
    }
    fn sign_with(&self, account: &Account, edit: impl FnOnce(&mut Manifest)) -> SignOutOthers {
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
                .map(|(name, keys)| (name.clone(), key_ids(name, keys, &self.lost)))
                .collect(),
            log_seq: self.head.0,
            log_hash: self.head.1.clone(),
            ..account.next_manifest()
        };
        edit(&mut manifest);
        let manifest = self.key.sign_manifest_v1(&manifest);
        SignOutOthers {
            account_sign_public: self.key.sign_public(),
            certs,
            revocations,
            wrapped_keys: self.wraps.clone(),
            prf_wrap: prf(&account.id, &account.credential_id, 2, &self.key),
            manifest,
            files: vec![],
        }
    }
    /// The account as the owner has it afterwards, signed in.
    async fn adopt(self, account: Account, sent: SignOutOthers) -> Account {
        let mut new = Account {
            key: self.key,
            device: self.device,
            certs: sent.certs,
            revocations: sent.revocations,
            keys: self.keys,
            lost: self.lost,
            current: Some(sent.manifest),
            ..account
        };
        let device = &mut new.device;
        let session: Session = new.http.login(&device.id, &device.secret).await.ok();
        device.token = session.token;
        new
    }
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

/// A phone, an agent, a second passkey, a pairing and a sign-in on the same passkey: all end, and
/// the owner goes on with one new device and the whole log.
#[tokio::test(flavor = "multi_thread")]
async fn signing_out_ends_all_other_access_and_keeps_the_log() {
    let server = TestServer::start().await;
    let (mut account, [revoked, expired, silent]) = lived_in(&server).await;
    let http = account.http.clone();
    let phone = account.add(PrincipalKind::Device, vec![]).await;
    let written = account.version(&phone, "general", None);
    http.push_one(&phone.token, &written).await;
    // Another passkey, signed in, and one that is only begun.
    let mut passkeys = vec![];
    for _ in 0..2 {
        let start: PasskeyStart = http
            .post("/passkey/add/start", &account.passkey_token, &())
            .await
            .ok();
        let (passkey, credential) = SoftPasskey::register(&start, &server.url);
        let prf_wrap = prf(
            &account.id,
            credential["id"].as_str().unwrap(),
            1,
            &account.key,
        );
        let body = AddPasskey {
            ceremony: start.ceremony,
            credential,
            prf_wrap,
        };
        passkeys.push((passkey, body));
    }
    let (_, begun) = passkeys.pop().unwrap();
    let (passkey, body) = passkeys.pop().unwrap();
    let added = http
        .post("/passkey/add/finish", &account.passkey_token, &body)
        .await;
    assert_eq!(added.status, 204);
    let own_id = {
        use base64::Engine;
        let engine = base64::engine::general_purpose::URL_SAFE_NO_PAD;
        engine.decode(&account.credential_id).unwrap()
    };
    let same = server.passkey_login_with(&account.id, &own_id).await;
    let other = server
        .passkey_login_with(&account.id, &passkey.credential_id)
        .await;

    let before = http.pull(&account.device.token, 0).await;
    let old_state: AccountState = http.get("/account", &account.device.token).await.ok();
    assert_eq!(old_state.passkeys, 2);
    let old = [&account.device, &phone, &revoked, &expired, &silent]
        .map(|p| (p.id.clone(), p.secret.clone()));
    let tokens = [
        account.device.token.clone(),
        phone.token.clone(),
        silent.token.clone(),
        same.token.clone(),
        other.token.clone(),
    ];
    let plan = Plan::new(&account).await;
    let sent = plan.sign(&account);
    sign_out(&account, &sent).await.fails(409, "hold_needed");
    assert_eq!(hold(&http, &account.passkey_token).await.status, 204);
    let state: AccountState = sign_out(&account, &sent).await.ok();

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
    http.post("/passkey/add/finish", &account.passkey_token, &begun)
        .await
        .fails(400, "ceremony_expired");
    let login: PasskeyStart = http.post("/passkey/login/start", "", &()).await.ok();
    let body = json!({ "ceremony": login.ceremony, "credential": passkey.login(&login) });
    http.post("/passkey/login/finish", "", &body)
        .await
        .fails(401, "sign_in_failed");
    // The answer was lost: the same session, or a new one of the passkey, finds out.
    let again = server.passkey_login(&account.id).await;
    for token in [&account.passkey_token, &again.token] {
        let found: AccountState = http.get("/account", token).await.ok();
        assert_eq!(found, state);
    }
    sign_out(&account, &sent).await.fails(409, "hold_needed");

    assert_eq!(state.account_sign_public, sent.account_sign_public);
    assert_eq!(
        (&state.manifest, &state.certs),
        (&sent.manifest, &sent.certs)
    );
    assert_eq!(state.revocations.len(), sent.revocations.len());
    assert_eq!(state.wrapped_keys.len(), sent.wrapped_keys.len());
    assert_eq!(
        (state.prf_wrap.as_ref(), state.passkeys),
        (Some(&sent.prf_wrap), 1)
    );
    let (_, key) = prf_unwrap(&account.id, &[9; 32], &state.prf_wrap.unwrap()).unwrap();
    assert_eq!(key.sign_public(), sent.account_sign_public);
    // The earlier cut-off stayed where it was.
    let at = |r: &SignedRevocation, key: &str| verify_revocation(key, r).unwrap();
    let first = at(&old_state.revocations[0], &old_state.account_sign_public);
    let kept = state
        .revocations
        .iter()
        .map(|r| at(r, &sent.account_sign_public))
        .find(|r| r.principal == revoked.id);
    assert_eq!(kept, Some(first));

    // The account works as usual: read, write, rotate, add a device.
    let mut account = plan.adopt(account, sent).await;
    assert_eq!(http.pull(&account.device.token, 0).await, before);
    let version = account.version(&account.device, "wearable_raw", None);
    assert!(matches!(
        http.push_one(&account.device.token, &version).await,
        PushOutcome::Accepted { .. }
    ));
    account.rotate("general").await;
    let agent = account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    account.add(PrincipalKind::Device, vec![]).await;
    // Nobody comes back under an old ID.
    let back = Principal {
        id: silent.id.clone(),
        ..Principal::new()
    };
    let grants = vec![grant("general", Access::Read)];
    let cert = cert(&account.id, &back, PrincipalKind::Agent, grants);
    let update = account.next_update(vec![account.key.sign_cert(&cert)], vec![], vec![]);
    account.send(&update).await.fails(409, "principal_exists");

    // And once more.
    let plan = Plan::new(&account).await;
    assert_eq!(hold(&http, &account.passkey_token).await.status, 204);
    let sent = plan.sign(&account);
    sign_out(&account, &sent).await.ok::<AccountState>();
    let account = plan.adopt(account, sent).await;
    http.login(&agent.id, &agent.secret)
        .await
        .fails(401, "principal_revoked");
    let log = http.pull(&account.device.token, 0).await.entries;
    assert_eq!(log.len(), before.entries.len() + 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_makes_everyone_else_wait() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let agent = account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    let http = account.http.clone();
    let owner = account.passkey_token.clone();
    for token in [&account.device.token, &agent.token] {
        for reply in [
            hold(&http, token).await,
            release(&http, token).await,
            http.post("/account/sign-out-others", token, &()).await,
        ] {
            reply.fails(403, "passkey_needed");
        }
    }
    server.advance_clock(Duration::from_secs(60));
    let other = server.passkey_login(&account.id).await.token;
    let enrol = {
        let body = cert(
            &account.id,
            &Principal::new(),
            PrincipalKind::Device,
            vec![],
        );
        account.next_update(vec![account.key.sign_cert(&body)], vec![], vec![])
    };
    let version = account.version(&account.device, "general", None);
    let push = json!({ "versions": [version] });

    for _ in 0..2 {
        assert_eq!(hold(&http, &owner).await.status, 204, "safe to repeat");
    }
    for token in [&account.device.token, &agent.token] {
        http.get("/account", token).await.fails(503, "busy");
        http.get("/versions", token).await.fails(503, "busy");
        http.post("/versions", token, &push)
            .await
            .fails(503, "busy");
    }
    http.login(&account.device.id, &account.device.secret)
        .await
        .fails(503, "busy");
    // Another passkey session may look, and nothing else.
    http.get("/account", &other).await.ok::<AccountState>();
    http.pull(&other, 0).await;
    for reply in [
        http.post("/account/update", &other, &enrol).await,
        http.post("/passkey/add/start", &other, &()).await,
        http.delete("/account", &other).await,
    ] {
        reply.fails(503, "busy");
    }
    assert_eq!(release(&http, &other).await.status, 204);
    http.get("/account", &account.device.token)
        .await
        .fails(503, "busy");

    // The app stopped and the owner signed in again: the later session takes over at once, and the
    // earlier one cannot take it back.
    assert_eq!(hold(&http, &other).await.status, 204);
    hold(&http, &owner).await.fails(503, "busy");
    http.post("/passkey/add/start", &owner, &())
        .await
        .fails(503, "busy");
    http.post("/passkey/add/start", &other, &())
        .await
        .ok::<PasskeyStart>();

    // Given up: everything goes on, with the sessions that there were.
    assert_eq!(release(&http, &other).await.status, 204);
    assert!(matches!(
        http.push_one(&account.device.token, &version).await,
        PushOutcome::Accepted { .. }
    ));
    http.get("/account", &agent.token)
        .await
        .ok::<AccountState>();

    // Forgotten: it ends with its session.
    assert_eq!(hold(&http, &other).await.status, 204);
    http.get("/account", &account.device.token)
        .await
        .fails(503, "busy");
    server.advance_clock(Duration::from_secs(301));
    http.get("/account", &account.device.token)
        .await
        .ok::<AccountState>();
    account.passkey_token = server.passkey_login(&account.id).await.token;
    http.post("/account/update", &account.passkey_token, &enrol)
        .await
        .ok::<AccountState>();
}

/// These passed the session check before the hold began.
#[tokio::test(flavor = "multi_thread")]
async fn a_hold_catches_requests_that_are_already_waiting() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let other = server.passkey_login(&account.id).await.token;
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
    let holding = spawn(Method::POST, "/account/hold", &other, Value::Null);
    tokio::time::sleep(Duration::from_millis(500)).await;
    let push = json!({ "versions": [version] });
    let push = spawn(Method::POST, "/versions", &account.device.token, push);
    let deletion = spawn(
        Method::DELETE,
        "/account",
        &account.passkey_token,
        Value::Null,
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    lock.commit().await.unwrap();
    assert_eq!(holding.await.unwrap().status, 204);
    push.await.unwrap().fails(503, "busy");
    deletion.await.unwrap().fails(503, "busy");
    assert!(account.http.pull(&other, 0).await.entries.is_empty());
}

/// The thief writes, rotates keys and floods the server without a pause, so that the owner's request
/// would never fit the account as it is.
#[tokio::test(flavor = "multi_thread")]
async fn a_thief_who_never_stops_writing_is_signed_out() {
    let server = TestServer::start_with(|config| config.limits.account_changes = 200).await;
    let mut account = Account::create(&server).await;
    let http = account.http.clone();
    let owner = Account {
        http: http.clone(),
        id: account.id.clone(),
        key: account.key.clone(),
        passkey_token: account.passkey_token.clone(),
        credential_id: account.credential_id.clone(),
        device: Principal::new(),
        certs: vec![],
        revocations: vec![],
        keys: BTreeMap::new(),
        lost: BTreeSet::new(),
        current: None,
    };
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let thief_token = account.device.token.clone();
    let versions = [(); 5].map(|()| account.version(&account.device, "sensitive", None));
    let (thief_id, thief_secret) = (account.device.id.clone(), account.device.secret.clone());
    let stopping = stop.clone();
    let rotating = tokio::spawn(async move {
        let mut done = 0;
        while !stopping.load(std::sync::atomic::Ordering::SeqCst) {
            // Every version is a new entry, every rotation a new epoch.
            let version = account.version(&account.device, "sensitive", None);
            let push = json!({ "versions": [version] });
            let (http, token) = (account.http.clone(), account.device.token.clone());
            http.post("/versions", &token, &push).await;
            let ring = account.keys.get_mut("general").unwrap();
            ring.push(CollectionKey::generate());
            let keys = vec![account.copy("general")];
            let update = account.next_update(vec![], vec![], keys);
            if account.send(&update).await.status.is_success() {
                account.current = Some(update.manifest);
                done += 1;
            } else {
                account.keys.get_mut("general").unwrap().pop();
            }
        }
        done
    });
    tokio::time::sleep(Duration::from_secs(2)).await;
    // This uses up the device's allowance of account changes, but not the passkey's.
    let mut thieves = tokio::task::JoinSet::new();
    for n in 0..60 {
        let (http, token, stop) = (http.clone(), thief_token.clone(), stop.clone());
        let versions = versions.clone();
        thieves.spawn(async move {
            let push = json!({ "versions": versions });
            while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                match n % 3 {
                    0 => http.post("/versions", &token, &push).await,
                    1 => http.post("/account/update", &token, &Value::Null).await,
                    _ => http.get("/account", &token).await,
                };
            }
        });
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    let work = async {
        // Without the hold the state changes between any two looks.
        let first = Plan::new(&owner).await.head;
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_ne!(Plan::new(&owner).await.head, first);

        assert_eq!(hold(&http, &owner.passkey_token).await.status, 204);
        let state: AccountState = http.get("/account", &owner.passkey_token).await.ok();
        let owner = Account {
            current: Some(state.manifest),
            ..owner
        };
        let plan = Plan::new(&owner).await;
        // Time for the thief to spoil it.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let sent = plan.sign(&owner);
        sign_out(&owner, &sent).await.ok::<AccountState>();
        plan.adopt(owner, sent).await
    };
    let owner = tokio::time::timeout(Duration::from_secs(60), work)
        .await
        .expect("the owner gets through");
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    while thieves.join_next().await.is_some() {}
    assert!(rotating.await.unwrap() > 0, "the thief did rotate keys");
    http.login(&thief_id, &thief_secret)
        .await
        .fails(401, "principal_revoked");
    let head = owner.head().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(owner.head().await, head);
}

/// For each check: a request that breaks only that one changes nothing.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_with_one_fault_changes_nothing() {
    let server = TestServer::start().await;
    let (account, [revoked, _, silent]) = lived_in(&server).await;
    let stranger = Account::create(&server).await;
    assert_eq!(
        hold(&account.http, &account.passkey_token).await.status,
        204
    );
    let id = account.id.as_str();
    let mut cases: Vec<(&str, u16, &str, SignOutOthers)> = vec![];
    const BAD: &str = "bad_sign_out";
    macro_rules! case {
        ($name:literal, $status:literal, $code:expr, |$plan:ident| $change:block) => {{
            #[allow(unused_mut)]
            let mut $plan = Plan::new(&account).await;
            let body: SignOutOthers = $change;
            cases.push(($name, $status, $code, body));
        }};
    }
    // The passkey.
    case!("a wrap for another passkey", 400, "wrong_passkey", |p| {
        let mut body = p.sign(&account);
        body.prf_wrap.credential_id = stranger.credential_id.clone();
        body
    });
    case!("no wrap", 400, "bad_length", |p| {
        let mut body = p.sign(&account);
        body.prf_wrap.sealed.clear();
        body
    });
    // The account key.
    case!("the same account key", 400, BAD, |p| {
        p.key = account.key.clone();
        p.wrap(id);
        p.sign(&account)
    });
    // The manifest.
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
    // The certificates.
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
    case!("an agent instead of the device", 400, BAD, |p| {
        let index = p.certs.len() - 1;
        p.certs[index].kind = PrincipalKind::Agent;
        p.certs[index].grants = vec![grant("general", Access::Read)];
        p.sign(&account)
    });
    case!(
        "another account's principal ID",
        409,
        "principal_exists",
        |p| {
            let index = p.certs.len() - 1;
            p.certs[index].principal = stranger.device.id.clone();
            p.device.id = stranger.device.id.clone();
            p.wrap(id);
            p.sign(&account)
        }
    );
    case!("the old device's key", 409, "principal_exists", |p| {
        let index = p.certs.len() - 1;
        p.certs[index].sign_public = account.device.secret.sign_public();
        p.sign(&account)
    });
    case!("a device with a name", 400, "bad_cert", |p| {
        p.certs.last_mut().unwrap().name = "Pixel 9".into();
        p.sign(&account)
    });
    case!("a device that expires", 400, BAD, |p| {
        p.certs.last_mut().unwrap().expires_at = Some(i64::MAX);
        p.sign(&account)
    });
    case!("a cert by the old key", 400, BAD, |p| {
        let mut body = p.sign(&account);
        body.certs[0] = account.key.sign_cert(&p.certs[0]);
        body
    });
    // The revocations.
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
    case!(
        "a cut-off with the hash of another position",
        400,
        BAD,
        |p| {
            let other = p.revocations.iter_mut().find(|r| r.principal != revoked.id);
            other.unwrap().log_seq -= 1;
            p.sign(&account)
        }
    );
    case!("a cut-off after the head", 400, BAD, |p| {
        let other = p.revocations.iter_mut().find(|r| r.principal != revoked.id);
        other.unwrap().log_seq += 1;
        p.sign(&account)
    });
    case!("a cut-off beyond all numbers", 400, BAD, |p| {
        let other = p.revocations.iter_mut().find(|r| r.principal != revoked.id);
        other.unwrap().log_seq = u64::MAX;
        p.sign(&account)
    });
    case!("the start of the log with a hash", 400, BAD, |p| {
        let other = p.revocations.iter_mut().find(|r| r.principal != revoked.id);
        other.unwrap().log_seq = 0;
        p.sign(&account)
    });
    case!("an earlier cut-off moved back", 400, BAD, |p| {
        let old = p.revocations.iter_mut().find(|r| r.principal == revoked.id);
        let old = old.unwrap();
        (old.log_seq, old.log_hash) = (0, zero_hash());
        p.sign(&account)
    });
    case!("a principal revoked twice", 400, BAD, |p| {
        let mut again = p.revocations[0].clone();
        again.revoked_at += 1;
        p.revocations.push(again);
        p.sign(&account)
    });
    // The keys.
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
    case!("copies of a lost version", 400, BAD, |p| {
        p.lost.insert(("general".into(), 1));
        p.sign(&account)
    });
    case!("a lost current version", 400, BAD, |p| {
        let newest = p.keys["general"].len();
        p.lost.insert(("general".into(), newest));
        p.wrap(id);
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
    // The manifest's lists.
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
        let reply = sign_out(&account, body).await;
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
    // Only a passkey of this very account.
    let body = Plan::new(&account).await.sign(&account);
    sign_out(&stranger, &body).await.fails(400, BAD);
    // Without a fault it is accepted.
    sign_out(&account, &body).await.ok::<AccountState>();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_gives_a_filled_account_room_again() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    // Revoked principals up to the limit. The manifest does not list them, which is checked later.
    sqlx::query(
        "INSERT INTO principals (id, account, kind, sign_public, grants, cert, cert_signature, revoked_at)
         SELECT $1 || n, $1, 'agent', '', '[]', '', '', 1 FROM generate_series(1, 2000) n",
    )
    .bind(&account.id)
    .execute(server.database())
    .await
    .unwrap();
    let update = account.next_update(vec![], vec![], vec![]);
    account
        .send(&update)
        .await
        .fails(409, "too_many_installations");
    sqlx::query("UPDATE accounts SET carried_principals = 2000 WHERE id = $1")
        .bind(&account.id)
        .execute(server.database())
        .await
        .unwrap();
    account.send(&update).await.fails(400, "bad_manifest");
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

/// The most that the ordinary limits let a thief pile up: 1,999 authors with long names, and 1,000
/// versions of each key.
#[tokio::test(flavor = "multi_thread")]
async fn the_largest_account_can_sign_everyone_out() {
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
    for n in 1..=1999i64 {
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
    sqlx::query("UPDATE accounts SET log_seq = 1999, log_hash = $2 WHERE id = $1")
        .bind(&account.id)
        .bind(&head)
        .execute(&mut *db)
        .await
        .unwrap();
    db.commit().await.unwrap();

    assert_eq!(
        hold(&account.http, &account.passkey_token).await.status,
        204
    );
    let plan = Plan::new(&account).await;
    let sent = plan.sign(&account);
    println!("{} bytes", serde_json::to_vec(&sent).unwrap().len());
    let start = std::time::Instant::now();
    sign_out(&account, &sent).await.ok::<AccountState>();
    println!("signed out in {:?}", start.elapsed());
    let mut account = plan.adopt(account, sent).await;
    // There is room for more, although 1,999 old certificates are kept.
    account
        .add(PrincipalKind::Agent, vec![grant("general", Access::Read)])
        .await;
    let more = (0..10)
        .map(|_| {
            cert(
                &account.id,
                &Principal::new(),
                PrincipalKind::Agent,
                vec![grant("general", Access::Read)],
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
    account.enrol(update).await;
}

/// Reading a long log and a long list takes longer than a passkey session. Only the holder's own
/// requests make it longer, and only for the sign-out itself.
#[tokio::test(flavor = "multi_thread")]
async fn a_hold_lasts_while_its_owner_makes_progress() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, owner) = (account.http.clone(), account.passkey_token.clone());
    let device = account.device.token.clone();
    let idle = server.passkey_login(&account.id).await.token;
    let minutes = |n: u64| server.advance_clock(Duration::from_secs(60 * n));
    // The later session would take the hold over. This one does not try.
    assert_eq!(hold(&http, &owner).await.status, 204);
    minutes(4);
    http.get("/account", &owner).await.ok::<AccountState>();
    http.get("/account", &idle).await.ok::<AccountState>();
    minutes(2);
    // A session without the hold still ends after 5 minutes.
    http.get("/account", &idle).await.fails(401, "unauthorized");

    // Longer than a session, it is only good for the sign-out.
    let enrol = {
        let body = cert(
            &account.id,
            &Principal::new(),
            PrincipalKind::Device,
            vec![],
        );
        account.next_update(vec![account.key.sign_cert(&body)], vec![], vec![])
    };
    let add = json!({ "ceremony": "x", "credential": {}, "prf_wrap": { "credential_id": "", "sealed": "" } });
    for reply in [
        http.post("/account/update", &owner, &enrol).await,
        http.post("/passkey/add/start", &owner, &()).await,
        http.post("/passkey/add/finish", &owner, &add).await,
        http.delete("/account", &owner).await,
        http.delete("/account/deletion", &owner).await,
    ] {
        reply.fails(403, "passkey_needed");
    }
    for path in ["/account", "/versions", "/blobs", "/blobs/deleted"] {
        http.get(path, &owner).await.ok::<Value>();
    }
    // A thief who asks all the time does not shorten or lengthen anything.
    for _ in 0..13 {
        minutes(4);
        http.get("/account", &device).await.fails(503, "busy");
        http.login(&account.device.id, &account.device.secret)
            .await
            .fails(503, "busy");
        assert_eq!(hold(&http, &owner).await.status, 204);
    }
    // 58 minutes after the sign-in. After an hour it is over, whatever it does.
    let sent = Plan::new(&account).await.sign(&account);
    minutes(3);
    hold(&http, &owner).await.fails(401, "unauthorized");
    sign_out(&account, &sent).await.fails(401, "unauthorized");
    http.get("/account", &device).await.ok::<AccountState>();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hold_ends_five_minutes_after_the_last_request() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    let (http, device) = (&account.http, &account.device.token);
    assert_eq!(hold(http, &account.passkey_token).await.status, 204);
    server.advance_clock(Duration::from_secs(240));
    http.pull(&account.passkey_token, 0).await;
    server.advance_clock(Duration::from_secs(290));
    http.get("/account", device).await.fails(503, "busy");
    server.advance_clock(Duration::from_secs(11));
    http.get("/account", device).await.ok::<AccountState>();
    hold(http, &account.passkey_token)
        .await
        .fails(401, "unauthorized");
    // A later sign-in goes on, and works after more than 5 minutes too.
    let account = Account {
        passkey_token: server.passkey_login(&account.id).await.token,
        ..account
    };
    assert_eq!(
        hold(&account.http, &account.passkey_token).await.status,
        204
    );
    server.advance_clock(Duration::from_secs(200));
    let plan = Plan::new(&account).await;
    server.advance_clock(Duration::from_secs(200));
    let sent = plan.sign(&account);
    sign_out(&account, &sent).await.ok::<AccountState>();
}

/// (count, bytes) of live files, of set aside ones, and the stored bytes.
async fn files(server: &TestServer, account: &str) -> [i64; 5] {
    let row: (i64, i64, i64, i64, i64) = sqlx::query_as(
        "SELECT count(*) FILTER (WHERE erase_at IS NULL), coalesce(sum(size) FILTER (WHERE erase_at IS NULL), 0)::bigint,
                count(*) FILTER (WHERE set_aside), coalesce(sum(size) FILTER (WHERE set_aside), 0)::bigint,
                (SELECT stored_bytes FROM accounts WHERE id = $1)
         FROM blobs WHERE account = $1",
    )
    .bind(account)
    .fetch_one(server.database())
    .await
    .unwrap();
    row.into()
}

/// A thief deleted a scan and filled the quota and the space for deleted files with junk. The scan
/// comes back, the junk goes, and there is room again at once.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_keeps_exactly_the_files_that_records_name() {
    let server = TestServer::start_with(|c| c.account_storage_bytes = 100).await;
    let account = Account::create(&server).await;
    let (http, thief) = (account.http.clone(), account.device.token.clone());
    let send = async |id: &str, size: usize| put(&http, &thief, id, "general", vec![1; size]).await;
    let remove = async |token: &str, id: &str| {
        http.delete(&format!("/blobs/{id}?collection=general"), token)
            .await
    };
    assert_eq!(send("stays", 10).await.status, 204);
    assert_eq!(send("scan", 60).await.status, 204);
    assert_eq!(remove(&thief, "scan").await.status, 204);
    assert_eq!(send("junk1", 40).await.status, 204);
    assert_eq!(remove(&thief, "junk1").await.status, 204);
    assert_eq!(send("junk2", 90).await.status, 204);
    remove(&thief, "junk2").await.fails(409, "too_many_deleted");
    server.advance_clock(Duration::from_secs(29 * 24 * 60 * 60));

    let account = Account {
        passkey_token: server.passkey_login(&account.id).await.token,
        ..account
    };
    assert_eq!(hold(&http, &account.passkey_token).await.status, 204);
    let plan = Plan::new(&account).await;
    let mut sent = plan.sign(&account);
    // Named twice, and one that is not there: the phone uploads it afterwards.
    sent.files = ["stays", "scan", "scan", "missing"]
        .map(String::from)
        .to_vec();
    sign_out(&account, &sent).await.ok::<AccountState>();
    assert_eq!(files(&server, &account.id).await, [2, 70, 2, 130, 70]);
    let account = plan.adopt(account, sent).await;
    let token = &account.device.token;
    // What was set aside is in nobody's way, for uploads or deletions.
    assert_eq!(
        put(&http, token, "missing", "general", vec![1; 30])
            .await
            .status,
        204
    );
    assert_eq!(remove(token, "missing").await.status, 204);
    // Another phone finds that a record of its own names one.
    assert_eq!(
        http.post("/blobs/junk1/restore", token, &()).await.status,
        204
    );
    assert_eq!(files(&server, &account.id).await, [3, 110, 1, 90, 110]);
    put(&http, token, "more", "general", vec![1])
        .await
        .fails(507, "storage_full");

    // The 30 days began at the sign-out.
    server.advance_clock(Duration::from_secs(29 * 24 * 60 * 60));
    server.clean_up().await;
    assert_eq!(files(&server, &account.id).await, [3, 110, 1, 90, 110]);
    server.advance_clock(Duration::from_secs(2 * 24 * 60 * 60));
    server.clean_up().await;
    assert_eq!(files(&server, &account.id).await, [3, 110, 0, 0, 110]);
}

/// 50,000 live files and 10,000 deleted ones, which one statement sorts.
#[tokio::test(flavor = "multi_thread")]
async fn an_account_full_of_files_can_be_signed_out() {
    let server = TestServer::start().await;
    let account = Account::create(&server).await;
    sqlx::query(
        "INSERT INTO blobs (account, id, collection, size, sha256, object_key, key_version, erase_at)
         SELECT $1, lpad(n::text, 64, 'f'), 'general', 3, '', 'none', 1,
                CASE WHEN n > 50000 THEN 4000000000000 END FROM generate_series(1, 60000) n",
    )
    .bind(&account.id)
    .execute(server.database())
    .await
    .unwrap();
    sqlx::query("UPDATE accounts SET stored_bytes = 150000 WHERE id = $1")
        .bind(&account.id)
        .execute(server.database())
        .await
        .unwrap();
    assert_eq!(
        hold(&account.http, &account.passkey_token).await.status,
        204
    );
    let mut sent = Plan::new(&account).await.sign(&account);
    // The first half of each sort.
    sent.files = (1..=60_000)
        .filter(|n| n % 50_000 <= 25_000 && *n != 50_000)
        .map(|n| format!("{n:f>64}"))
        .collect();
    let named = sent.files.len() as i64;
    let start = std::time::Instant::now();
    sign_out(&account, &sent).await.ok::<AccountState>();
    println!("sorted 60,000 files in {:?}", start.elapsed());
    assert!(start.elapsed() < Duration::from_secs(30));
    let left = 60_000 - named;
    assert_eq!(
        files(&server, &account.id).await,
        [named, 3 * named, left, 3 * left, 3 * named]
    );
}

/// After a restore, a phone that had been ended wrote and deleted again. The owner cuts it off where
/// the histories part, and what it deleted after that can be written again under its old ID.
#[tokio::test(flavor = "multi_thread")]
async fn a_late_deletion_becomes_void_at_a_sign_out() {
    let server = TestServer::start().await;
    let mut account = Account::create(&server).await;
    let ended = account.add(PrincipalKind::Device, vec![]).await;
    let http = account.http.clone();
    let own = account.device.token.clone();
    let records = [(); 4].map(|()| account.version(&account.device, "general", None));
    http.push(&own, records.to_vec()).await;
    let delete = async |account: &Account, by: &Principal, version: &SealedVersion| -> LogEntry {
        let tombstone = account.tombstone(by, version);
        http.post("/tombstones", &by.token, &tombstone).await.ok()
    };
    let put_file = async |token: &str, id: &str, version: &SealedVersion| {
        let collection = format!("general&record={}", version.record);
        put(&http, token, id, &collection, vec![5; 10]).await
    };
    let [early, late, good, twice] = &records;
    assert_eq!(put_file(&own, "file", late).await.status, 204);
    delete(&account, &ended, early).await;
    let position = account.head().await;
    delete(&account, &ended, late).await;
    delete(&account, &account.device, good).await;
    delete(&account, &ended, twice).await;
    // Neither a device nor an enrolment changes anything about it.
    let again = |account: &Account, by: &Principal, old: &SealedVersion| {
        account.version_with(by, "general", None, |h| h.record = old.record.clone())
    };
    refused(
        &http
            .push_one(&own, &again(&account, &account.device, late))
            .await,
        "deleted",
    );
    account.add(PrincipalKind::Device, vec![]).await;
    refused(
        &http
            .push_one(&own, &again(&account, &account.device, late))
            .await,
        "deleted",
    );

    assert_eq!(hold(&http, &account.passkey_token).await.status, 204);
    let mut plan = Plan::new(&account).await;
    let cut = plan
        .revocations
        .iter_mut()
        .find(|r| r.principal == ended.id)
        .unwrap();
    (cut.log_seq, cut.log_hash) = position;
    let sent = plan.sign(&account);
    sign_out(&account, &sent).await.ok::<AccountState>();
    let account = plan.adopt(account, sent).await;
    let new = &account.device;
    for old in [early, good] {
        refused(
            &http.push_one(&new.token, &again(&account, new, old)).await,
            "deleted",
        );
        put_file(&new.token, "other", old)
            .await
            .fails(409, "record_deleted");
    }
    let back = again(&account, new, late);
    assert!(matches!(
        http.push_one(&new.token, &back).await,
        PushOutcome::Accepted { .. }
    ));
    assert_eq!(put_file(&new.token, "file", late).await.status, 204);
    let next = account.version(new, "general", Some(&back));
    assert!(matches!(
        http.push_one(&new.token, &next).await,
        PushOutcome::Accepted { .. }
    ));

    // Deleted once more, this time for good. The answer is the deletion that counts.
    http.push_one(&new.token, &again(&account, new, twice))
        .await;
    let first = delete(&account, new, twice).await;
    assert_eq!(first.seq, account.head().await.0);
    assert_eq!(delete(&account, new, twice).await, first);
    check_chain(&http.pull(&new.token, 0).await.entries);
    assert_eq!(hold(&http, &account.passkey_token).await.status, 204);
    let plan = Plan::new(&account).await;
    let sent = plan.sign(&account);
    sign_out(&account, &sent).await.ok::<AccountState>();
    let account = plan.adopt(account, sent).await;
    let new = &account.device;
    for old in [early, good, twice] {
        refused(
            &http.push_one(&new.token, &again(&account, new, old)).await,
            "deleted",
        );
    }
    let next = account.version(new, "general", Some(&next));
    assert!(matches!(
        http.push_one(&new.token, &next).await,
        PushOutcome::Accepted { .. }
    ));
    check_chain(&http.pull(&new.token, 0).await.entries);
}

/// Nobody can open the key of a file any more. A phone that still has the file uploads it again.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_under_a_lost_key_is_replaced() {
    let server = TestServer::start_with(|c| c.account_storage_bytes = 100).await;
    let mut account = Account::create(&server).await;
    account.rotate("general").await;
    let http = account.http.clone();
    let send = async |token: &str, id: &str, version: u32, data: Vec<u8>| {
        let url = format!(
            "{}/blobs/{id}?collection=general&key_version={version}",
            http.url
        );
        let request = http.client.put(url).bearer_auth(token).body(data);
        let response = request.send().await.unwrap();
        Reply {
            status: response.status(),
            body: response.json().await.unwrap_or_default(),
        }
    };
    let old = account.device.token.clone();
    for (id, version) in [("live", 2), ("aside", 2), ("fine", 1)] {
        assert_eq!(send(&old, id, version, vec![1; 30]).await.status, 204);
    }
    assert_eq!(hold(&http, &account.passkey_token).await.status, 204);
    let mut plan = Plan::new(&account).await;
    plan.lost.insert(("general".into(), 2));
    plan.wrap(&account.id);
    let mut sent = plan.sign(&account);
    sent.files = ["live", "fine"].map(String::from).to_vec();
    let state: AccountState = sign_out(&account, &sent).await.ok();
    assert!(
        state
            .wrapped_keys
            .iter()
            .all(|k| k.purpose != "collection:general:2")
    );
    let mut account = plan.adopt(account, sent).await;
    let token = account.device.token.clone();
    assert_eq!(files(&server, &account.id).await, [2, 60, 1, 30, 60]);

    // Nothing new under it: no file, no copy of the key.
    send(&token, "new", 2, vec![2])
        .await
        .fails(400, "bad_key_version");
    send(&token, "live", 2, vec![1; 30])
        .await
        .fails(400, "bad_key_version");
    let copy = KeyCopies {
        wrapped_keys: vec![fake_key(ACCOUNT_PRINCIPAL, "collection:general:2")],
    };
    http.post("/account/key-copies", &token, &copy)
        .await
        .fails(400, "bad_key_version");
    // Another size, up to the quota and not beyond.
    send(&token, "live", 3, vec![2; 71])
        .await
        .fails(507, "storage_full");
    for (id, size) in [("live", 50), ("aside", 20)] {
        assert_eq!(send(&token, id, 3, vec![2; size]).await.status, 204);
        // Once. From then on it is a file like any other.
        assert_eq!(send(&token, id, 3, vec![2; size]).await.status, 204);
        send(&token, id, 3, vec![3; size])
            .await
            .fails(409, "blob_exists");
    }
    send(&token, "fine", 3, vec![2; 30])
        .await
        .fails(409, "blob_exists");
    assert_eq!(files(&server, &account.id).await, [3, 100, 0, 0, 100]);
    assert_eq!(crate::blobs::objects(&server), 3);
    // An ordinary change must not touch the list of lost keys.
    account.rotate("general").await;
    account.lost.clear();
    account
        .send(&account.next_update(vec![], vec![], vec![]))
        .await
        .fails(400, "bad_manifest");
}

/// The thief makes random changes that the server accepts, and the owner's phone finds random keys to
/// be lost. Signing out must work every time, and the account must be usable afterwards.
#[tokio::test(flavor = "multi_thread")]
async fn a_sign_out_works_from_every_state_that_a_thief_can_make() {
    let server = std::sync::Arc::new(
        TestServer::start_with(|config| {
            config.limits.account_changes = 100_000;
            config.limits.sign_in = 100_000;
        })
        .await,
    );
    let mut runs = tokio::task::JoinSet::new();
    for seed in 1..=8u64 {
        let server = server.clone();
        runs.spawn(async move {
            let mut dice = Dice(seed);
            let mut account = Account::create(&server).await;
            for round in 0..4 {
                account = hostile_round(
                    &server,
                    account,
                    &mut dice,
                    &format!("seed {seed}, round {round}"),
                )
                .await;
            }
        });
    }
    runs.join_all().await;
}
/// The same numbers in every run.
struct Dice(u64);
impl Dice {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % n
    }
}
const NAMES: [&str; 3] = ["general", "sensitive", "wearable_raw"];

async fn hostile_round(
    server: &TestServer,
    mut account: Account,
    dice: &mut Dice,
    place: &str,
) -> Account {
    let http = account.http.clone();
    let token = account.device.token.clone();
    let mut agents: Vec<Principal> = vec![];
    let mut versions: Vec<SealedVersion> = vec![];
    let mut blobs: Vec<String> = vec![];
    for _ in 0..25 {
        match dice.below(9) {
            0 | 1 => {
                let known: Vec<&str> = NAMES
                    .into_iter()
                    .filter(|n| account.keys.contains_key(*n))
                    .collect();
                let count = 1 + dice.below(known.len());
                let grants = known[..count]
                    .iter()
                    .map(|n| grant(n, Access::ReadAndPropose))
                    .collect();
                agents.push(account.add(PrincipalKind::Agent, grants).await);
            }
            2 if !agents.is_empty() => {
                // At the head or at its own last entry.
                let agent = agents.swap_remove(dice.below(agents.len()));
                let entries = http.pull(&token, 0).await.entries;
                let wrote = |e: &&LogEntry| {
                    matches!(&e.item, LogItem::Version { sealed } if sealed.author == agent.id)
                        || matches!(&e.item, LogItem::Purged { purged } if purged.author == agent.id)
                };
                let last = entries.iter().rfind(wrote);
                let position = match dice.below(2) {
                    0 => account.head().await,
                    _ => last.map_or((0, zero_hash()), |e| (e.seq, e.hash.clone())),
                };
                let gone = account.revocation_at(&agent.id, position);
                account
                    .apply(account.next_update(vec![], vec![gone], vec![]))
                    .await;
            }
            3 | 4 => {
                // Several new versions, with copies that are junk or missing for the devices.
                let name = NAMES[dice.below(3)];
                let mut copies = vec![];
                for _ in 0..1 + dice.below(3) {
                    account
                        .keys
                        .entry(name.into())
                        .or_default()
                        .push(CollectionKey::generate());
                    let purpose = format!("collection:{name}:{}", account.keys[name].len());
                    copies.push(match dice.below(2) {
                        0 => account.copy(name),
                        _ => fake_key(ACCOUNT_PRINCIPAL, &purpose),
                    });
                }
                account
                    .apply(account.next_update(vec![], vec![], copies))
                    .await;
            }
            5 | 6 => {
                let version = match dice.below(3) {
                    0 if !agents.is_empty() => {
                        let agent = &agents[dice.below(agents.len())];
                        let version = account.version(agent, "general", None);
                        http.push_one(&agent.token, &version).await;
                        version
                    }
                    _ => {
                        let version = account.version(&account.device, "general", None);
                        http.push_one(&token, &version).await;
                        version
                    }
                };
                versions.push(version);
            }
            7 if !versions.is_empty() => {
                let version = versions.swap_remove(dice.below(versions.len()));
                let tombstone = account.tombstone(&account.device, &version);
                http.post("/tombstones", &token, &tombstone)
                    .await
                    .ok::<LogEntry>();
            }
            _ => {
                let id = id();
                let version = account.keys["sensitive"].len();
                let url = format!(
                    "{}/blobs/{id}?collection=sensitive&key_version={version}",
                    http.url
                );
                let data = vec![1; 1 + dice.below(50)];
                let request = http.client.put(url).bearer_auth(&token).body(data);
                assert_eq!(request.send().await.unwrap().status(), 204);
                if dice.below(2) == 0 {
                    http.delete(&format!("/blobs/{id}?collection=sensitive"), &token)
                        .await;
                }
                blobs.push(id);
            }
        }
    }
    if dice.below(2) == 0 {
        let own = account.revocation_at(&account.device.id, account.head().await);
        account
            .apply(account.next_update(vec![], vec![own], vec![]))
            .await;
    }

    account.passkey_token = server.passkey_login(&account.id).await.token;
    assert_eq!(hold(&http, &account.passkey_token).await.status, 204);
    let entries = http.pull(&account.passkey_token, 0).await.entries;
    let state: AccountState = http.get("/account", &account.passkey_token).await.ok();
    let mut plan = Plan::new(&account).await;
    // Which were lost before does not matter: this phone may know better, or worse.
    for name in NAMES {
        for version in 1..plan.keys[name].len() {
            if dice.below(3) == 0 {
                plan.lost.insert((name.into(), version));
            }
        }
    }
    plan.wrap(&account.id);
    // A restored server: some authors are cut off earlier.
    let ended: Vec<String> = state
        .revocations
        .iter()
        .map(|r| {
            verify_revocation(&state.account_sign_public, r)
                .unwrap()
                .principal
        })
        .collect();
    for cut in plan
        .revocations
        .iter_mut()
        .filter(|r| !ended.contains(&r.principal))
    {
        if dice.below(2) == 0 {
            let seq = dice.below(entries.len() + 1);
            let hash = seq
                .checked_sub(1)
                .map_or(zero_hash(), |i| entries[i].hash.clone());
            (cut.log_seq, cut.log_hash) = (seq as u64, hash);
        }
    }
    let mut sent = plan.sign(&account);
    sent.files = blobs.into_iter().filter(|_| dice.below(2) == 0).collect();
    let reply = sign_out(&account, &sent).await;
    assert!(reply.status.is_success(), "{place}: {}", reply.body);
    let mut account = plan.adopt(account, sent).await;

    // An ordinary life goes on.
    let version = account.version(&account.device, "wearable_raw", None);
    let outcome = http.push_one(&account.device.token, &version).await;
    assert!(
        matches!(outcome, PushOutcome::Accepted { .. }),
        "{place}: {outcome:?}"
    );
    account.rotate("general").await;
    account.add(PrincipalKind::Device, vec![]).await;
    let again: AccountState = http.get("/account", &account.device.token).await.ok();
    assert_eq!(Some(again.manifest), account.current, "{place}");
    check_chain(&http.pull(&account.device.token, 0).await.entries);
    account
}

/// Deleting a row looks for others that refer to it. Without an index that reads a whole table for
/// each of a thief's 2,000 agents, and the sign-out runs out of time on a large server.
#[tokio::test(flavor = "multi_thread")]
async fn every_reference_between_tables_has_an_index() {
    let server = TestServer::start().await;
    let without: Vec<(String,)> = sqlx::query_as(
        "SELECT conrelid::regclass || '.' || conname FROM pg_constraint c WHERE contype = 'f' AND NOT EXISTS (
             SELECT 1 FROM pg_index i WHERE i.indrelid = c.conrelid AND i.indkey[0] = c.conkey[1])",
    )
    .fetch_all(server.database())
    .await
    .unwrap();
    assert_eq!(without, []);
}
