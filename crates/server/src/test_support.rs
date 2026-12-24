//! Helpers for end-to-end tests. Only with the feature `test-support`, never in release builds.
//!
//! ```toml
//! [dev-dependencies]
//! anamnesis-server = { path = "../server", features = ["test-support"] }
//! ```
//! ```no_run
//! # async fn example() {
//! use anamnesis_server::test_support::TestServer;
//! let server = TestServer::start().await;
//! // A new account as it is right after passkey sign-up: a session without a principal.
//! let session = server.passkey_session().await;
//! // Now call `PUT {server.url}/v1/account` with `session.token`, as an app would.
//! # }
//! ```
//!
//! The first run downloads PostgreSQL (about 30 MB) into `embedded-postgres` in the target directory.
//! Servers in one process share one PostgreSQL, each with its own database.
use crate::{
    App, BlobConfig, Config, Secret, auth,
    routes::passkey::insert_account,
    state::AppState,
    util::{b64_decode, b64_encode, random_id, sha256, test_clock},
};
use anamnesis_protocol::{PasskeyStart, Session};
use axum::{
    extract::{Request, State},
    middleware::Next,
    response::Response,
};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use postgresql_embedded::{PostgreSQL, SettingsBuilder};
use serde_json::{Value, json};
use sqlx::PgPool;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Weak, atomic::Ordering},
};
use tokio::sync::Mutex;

pub(crate) async fn use_clock(
    State(state): State<AppState>,
    request: Request,
    next: Next,
) -> Response {
    test_clock::with(&state, next.run(request)).await
}

/// Stops PostgreSQL when the last server that uses it is dropped.
static CLUSTER: Mutex<Weak<Cluster>> = Mutex::const_new(Weak::new());

/// Cargo marks its target directory with this file.
fn target_dir() -> PathBuf {
    let exe = std::env::current_exe().expect("the test program has a path");
    exe.ancestors()
        .find(|dir| dir.join("CACHEDIR.TAG").exists())
        .map_or_else(std::env::temp_dir, Path::to_owned)
}

/// PostgreSQL and its data. Dropping it stops the server and removes the data, also when a test fails.
struct Cluster {
    postgres: PostgreSQL,
    /// Dropped after `postgres`.
    _data: tempfile::TempDir,
}

/// What a test program that was killed left behind: its PostgreSQL and its data. The directory's
/// name holds that program's process ID.
fn remove_leftovers(dir: &Path, pg_ctl: &Path) {
    let succeeds = |command: &mut Command| {
        let quiet = command.stdout(Stdio::null()).stderr(Stdio::null());
        quiet.status().is_ok_and(|status| status.success())
    };
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let pid = name.to_str().and_then(|n| n.strip_prefix("run-"));
        let Some((pid, _)) = pid.and_then(|n| n.split_once('-')) else {
            continue;
        };
        if succeeds(Command::new("kill").args(["-0", pid])) {
            continue;
        }
        let data = entry.path().join("data");
        succeeds(
            Command::new(pg_ctl)
                .args(["stop", "-m", "immediate", "-D"])
                .arg(data),
        );
        let _ = std::fs::remove_dir_all(entry.path());
    }
}

async fn cluster() -> Arc<Cluster> {
    let mut shared = CLUSTER.lock().await;
    if let Some(running) = shared.upgrade() {
        return running;
    }
    let installation = target_dir().join("embedded-postgres");
    std::fs::create_dir_all(&installation).expect("a directory for PostgreSQL");
    let data = tempfile::Builder::new()
        .prefix(&format!("run-{}-", std::process::id()))
        .tempdir_in(&installation)
        .expect("a data directory");
    let settings = SettingsBuilder::new()
        .installation_dir(&installation)
        .data_dir(data.path().join("data"))
        .password_file(data.path().join("password"))
        .host("127.0.0.1")
        .timeout(Some(std::time::Duration::from_secs(120)))
        .temporary(true)
        // Test data is thrown away, so skip waiting for the disk.
        .config("fsync", "off")
        .config("max_connections", "300")
        .build();
    let mut postgres = PostgreSQL::new(settings);
    postgres.setup().await.expect("PostgreSQL installs");
    let pg_ctl = postgres.settings().binary_dir().join("pg_ctl");
    remove_leftovers(&installation, &pg_ctl);
    postgres.start().await.expect("PostgreSQL starts");
    let cluster = Arc::new(Cluster {
        postgres,
        _data: data,
    });
    *shared = Arc::downgrade(&cluster);
    cluster
}

/// A running server on a free local port, with its own database and blob directory.
/// Its rate limits are too high to notice.
pub struct TestServer {
    /// Such as `http://localhost:50123`. Also the passkey origin.
    pub url: String,
    state: AppState,
    server: tokio::task::JoinHandle<()>,
    blobs: tempfile::TempDir,
    _cluster: Arc<Cluster>,
}
impl Drop for TestServer {
    fn drop(&mut self) {
        // Only shown when the test fails, and then it explains requests that find no server.
        eprintln!(
            "TestServer {} was dropped and stopped; keep it in a variable until the test ends",
            self.url
        );
        self.server.abort();
    }
}

impl TestServer {
    pub async fn start() -> Self {
        Self::start_with(|_| {}).await
    }

    /// Lets the test change settings, such as limits or the relay's test upstream.
    pub async fn start_with(change: impl FnOnce(&mut Config)) -> Self {
        let cluster = cluster().await;
        let postgres = &cluster.postgres;
        let database = format!("test_{}", random_id().replace('-', ""));
        postgres
            .create_database(&database)
            .await
            .expect("a test database");
        let blobs = tempfile::tempdir().expect("a blob directory");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("a free port");
        let address = listener.local_addr().expect("a bound socket");
        let url = format!("http://localhost:{}", address.port());
        let mut config = Config::new(
            Secret::new(postgres.settings().url(&database)),
            BlobConfig::Local(blobs.path().to_owned()),
            url.parse().expect("a valid URL"),
        )
        .expect("a valid configuration");
        config.listen = address;
        for limit in [
            &mut config.limits.sign_in,
            &mut config.limits.pairing_create,
            &mut config.limits.pairing_poll,
            &mut config.limits.attestation,
            &mut config.limits.pairing_lookup_per_minute,
            &mut config.limits.pairing_lookup_per_day,
            &mut config.limits.account_changes,
        ] {
            *limit = 1_000_000;
        }
        change(&mut config);
        let app = App::build(config).await.expect("the server starts");
        let state = app.state.clone();
        let server = tokio::spawn(async move {
            app.serve(listener, std::future::pending())
                .await
                .expect("the server runs");
        });
        Self {
            url,
            state,
            server,
            blobs,
            _cluster: cluster,
        }
    }

    /// Makes a new account and signs in to it, as `POST /passkey/register/finish` does, with a
    /// passkey that can only be used through [`Self::passkey_login`]. A session lasts 5 minutes.
    pub async fn passkey_session(&self) -> Session {
        let account = random_id();
        let mut db = self.state.db.acquire().await.expect("a connection");
        let session = async {
            insert_account(&mut db, &account).await.expect("an account");
            // Its credential ID is all that a session needs.
            let id = sha256(&account);
            sqlx::query(
                "INSERT INTO passkeys (credential_id, account, passkey) VALUES ($1, $2, 'null')",
            )
            .bind(&id)
            .bind(&account)
            .execute(&mut *db)
            .await
            .expect("a passkey");
            auth::new_session(&mut db, &account, auth::By::Passkey(&id)).await
        };
        test_clock::with(&self.state, session)
            .await
            .expect("a session")
    }

    /// Signs in to an existing account again, as `POST /passkey/login/finish` does.
    /// The passkey is the account's first by credential ID; see [`Self::passkey_login_with`].
    pub async fn passkey_login(&self, account: &str) -> Session {
        let (id,): (Vec<u8>,) = sqlx::query_as(
            "SELECT credential_id FROM passkeys WHERE account = $1 ORDER BY credential_id LIMIT 1",
        )
        .bind(account)
        .fetch_one(self.database())
        .await
        .expect("a passkey");
        self.passkey_login_with(account, &id).await
    }

    pub async fn passkey_login_with(&self, account: &str, credential_id: &[u8]) -> Session {
        let mut db = self.state.db.acquire().await.expect("a connection");
        let session = auth::new_session(&mut db, account, auth::By::Passkey(credential_id));
        test_clock::with(&self.state, session)
            .await
            .expect("a session")
    }

    /// The credential ID of the passkey that began a session of `passkey_session` or
    /// `passkey_login`, for `PrfWrap::credential_id`.
    pub async fn credential_id(&self, session: &Session) -> String {
        let (id,): (Vec<u8>,) =
            sqlx::query_as("SELECT passkey FROM sessions WHERE token_hash = $1")
                .bind(sha256(&session.token))
                .fetch_one(self.database())
                .await
                .expect("a passkey session");
        b64_encode(&id)
    }

    /// For looking at or changing rows that no route exposes, such as expiry times.
    pub fn database(&self) -> &PgPool {
        &self.state.db
    }
    pub fn blob_dir(&self) -> &Path {
        self.blobs.path()
    }
    /// The router of a second server on the same database and blobs.
    pub async fn second_instance(&self) -> axum::Router {
        App::build(self.state.config.clone())
            .await
            .expect("a second instance")
            .router()
    }
    /// Runs the periodic clean-up now.
    pub async fn clean_up(&self) {
        let work = async {
            crate::maintenance::remove_expired(&self.state)
                .await
                .expect("clean-up");
            crate::routes::closing::erase_due(&self.state)
                .await
                .expect("erasing");
            crate::routes::deleted_blobs::erase_due(&self.state)
                .await
                .expect("erasing");
            crate::maintenance::collect_garbage(&self.state).await;
        };
        test_clock::with(&self.state, work).await;
    }
    /// Moves this server's clock forward, for example past the 7 days before a deleted account is
    /// erased. Sessions expire as they would. Other servers and the database's own clock stay.
    pub fn advance_clock(&self, by: std::time::Duration) {
        let by = i64::try_from(by.as_millis()).expect("a sensible time");
        self.state.clock_ahead.fetch_add(by, Ordering::SeqCst);
    }
}

/// A software passkey for one account. It verifies the "user" every time.
pub struct SoftPasskey {
    key: SigningKey,
    pub credential_id: Vec<u8>,
    user_handle: Vec<u8>,
    rp_id: String,
    pub origin: String,
    /// Reported in the authenticator data. Clear it to act as a passkey without a PIN or biometrics.
    pub user_verified: bool,
    pub counter: u32,
}

fn text(value: &Value) -> &str {
    value.as_str().expect("a string")
}
fn client_data(kind: &str, options: &Value, origin: &str) -> Vec<u8> {
    json!({ "type": kind, "challenge": text(&options["challenge"]), "origin": origin, "crossOrigin": false })
        .to_string()
        .into_bytes()
}
/// A CBOR byte string with a two-byte length.
fn cbor_bytes(data: &[u8]) -> Vec<u8> {
    let length = u16::try_from(data.len())
        .expect("a short value")
        .to_be_bytes();
    [&[0x59], &length[..], data].concat()
}

impl SoftPasskey {
    /// Answers `/passkey/register/start`. Returns the passkey and the credential for `/finish`.
    pub fn register(start: &PasskeyStart, origin: &str) -> (Self, Value) {
        let options = &start.options;
        let passkey = Self {
            key: SigningKey::from_slice(&sha256(random_id())).expect("a valid scalar"),
            credential_id: sha256(random_id()),
            user_handle: b64_decode(text(&options["user"]["id"])).expect("base64url"),
            rp_id: text(&options["rp"]["id"]).to_owned(),
            origin: origin.to_owned(),
            user_verified: true,
            counter: 0,
        };
        let credential = passkey.registration(start);
        (passkey, credential)
    }

    /// Registers this same key again, for another request.
    pub fn registration(&self, start: &PasskeyStart) -> Value {
        let point = self.key.verifying_key().to_sec1_point(false);
        let point = point.as_bytes();
        // COSE key: {1: 2, 3: -7, -1: 1, -2: x, -3: y}
        let cose = [
            &[0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32],
            &point[1..33],
            &[0x22, 0x58, 32],
            &point[33..],
        ]
        .concat();
        let mut auth_data = self.auth_data(0x40);
        auth_data.extend([0; 16]);
        auth_data.extend(
            u16::try_from(self.credential_id.len())
                .expect("a short ID")
                .to_be_bytes(),
        );
        auth_data.extend(&self.credential_id);
        auth_data.extend(cose);
        // {"fmt": "none", "attStmt": {}, "authData": ...}
        let attestation = [
            b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData",
            &cbor_bytes(&auth_data)[..],
        ]
        .concat();
        let id = b64_encode(&self.credential_id);
        json!({
            "id": id, "rawId": id, "type": "public-key",
            "response": {
                "clientDataJSON": b64_encode(&client_data("webauthn.create", &start.options, &self.origin)),
                "attestationObject": b64_encode(&attestation),
                "transports": ["internal", "hybrid"],
            },
            "clientExtensionResults": { "credProps": { "rk": true }, "prf": { "enabled": true } },
        })
    }

    /// Answers `/passkey/login/start` with the credential for `/finish`.
    pub fn login(&self, start: &PasskeyStart) -> Value {
        let client_data = client_data("webauthn.get", &start.options, &self.origin);
        let auth_data = self.auth_data(0);
        let signature: Signature = self
            .key
            .sign(&[auth_data.clone(), sha256(&client_data)].concat());
        let id = b64_encode(&self.credential_id);
        json!({
            "id": id, "rawId": id, "type": "public-key",
            "response": {
                "clientDataJSON": b64_encode(&client_data),
                "authenticatorData": b64_encode(&auth_data),
                "signature": b64_encode(signature.to_der().as_bytes()),
                "userHandle": b64_encode(&self.user_handle),
            },
            "clientExtensionResults": {},
        })
    }

    fn auth_data(&self, extra_flags: u8) -> Vec<u8> {
        let flags = 1 | extra_flags | if self.user_verified { 4 } else { 0 };
        [
            &sha256(&self.rp_id)[..],
            &[flags],
            &self.counter.to_be_bytes(),
        ]
        .concat()
    }
}
