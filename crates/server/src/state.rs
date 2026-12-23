//! Shared handles: database, blob store, passkey verifier, outgoing HTTP client.
use crate::{
    config::*,
    gate::{Gates, Party},
    rate::{AddressLimiter, RateLimiter},
};
use object_store::{ObjectStore, aws::AmazonS3Builder, local::LocalFileSystem};
use sqlx::{
    ConnectOptions, PgPool,
    postgres::{PgConnectOptions, PgPoolOptions},
};
use sqlx_core::{
    migrate::{Migration, MigrationType, Migrator},
    sql_str::SqlSafeStr,
};
use std::{str::FromStr, sync::Arc, time::Duration};
use url::Url;
use webauthn_rs::{Webauthn, WebauthnBuilder};

/// On top of the configured number.
const QUICK_CONNECTIONS: u32 = 3;

#[derive(Clone)]
pub struct AppState(Arc<Inner>);
pub struct Inner {
    pub config: Config,
    pub db: PgPool,
    /// Only for session lookups and the health check, which are one short query each. So they work
    /// even when `db` is busy, and a refused request never touches `db`.
    pub quick: PgPool,
    pub blobs: Arc<dyn ObjectStore>,
    pub webauthn: Webauthn,
    pub http: reqwest::Client,
    pub rates: AddressLimiter,
    /// Changes of keys and principals.
    pub change_rates: RateLimiter<Party>,
    pub gates: Arc<Gates>,
    /// Held while blob objects are deleted, so that this takes one connection at most.
    pub garbage: tokio::sync::Mutex<()>,
    /// Milliseconds that this server's clock is ahead of the real one.
    #[cfg(feature = "test-support")]
    pub clock_ahead: Arc<std::sync::atomic::AtomicI64>,
}
impl std::ops::Deref for AppState {
    type Target = Inner;
    fn deref(&self) -> &Inner {
        &self.0
    }
}

/// Start-up errors. Their text holds no credentials.
#[derive(Debug, thiserror::Error)]
pub enum StartError {
    #[error("DATABASE_URL is not valid")]
    DatabaseUrl,
    #[error("cannot connect to the database")]
    Database(#[source] sqlx::Error),
    #[error("a database migration failed")]
    Migration(#[from] sqlx_core::migrate::MigrateError),
    #[error("cannot open the blob store")]
    Blobs(#[from] object_store::Error),
    #[error("cannot create the blob directory")]
    BlobDirectory(#[source] std::io::Error),
    #[error("the public origin, passkey domain or Android app do not fit together")]
    Passkeys(#[from] webauthn_rs::prelude::WebauthnError),
    #[error("cannot create the HTTP client")]
    Http(#[from] reqwest::Error),
}

impl AppState {
    /// Connects to everything and runs the migrations, which take a database lock.
    pub async fn connect(config: Config) -> Result<Self, StartError> {
        let options = PgConnectOptions::from_str(config.database_url.expose())
            .map_err(|_| StartError::DatabaseUrl)?
            .application_name("anamnesis")
            .disable_statement_logging();
        let pool = |connections| {
            PgPoolOptions::new()
                .max_connections(connections)
                .acquire_timeout(Duration::from_secs(10))
        };
        let db = pool(config.database_connections)
            .connect_with(options.clone())
            .await
            .map_err(StartError::Database)?;
        let quick = pool(QUICK_CONNECTIONS).connect_lazy_with(options);
        migrator().run(&db).await?;
        let state = Inner {
            blobs: blob_store(&config.blobs)?,
            webauthn: webauthn(&config)?,
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(10))
                .read_timeout(Duration::from_secs(300))
                .user_agent(concat!("anamnesis-server/", env!("CARGO_PKG_VERSION")))
                .build()?,
            rates: AddressLimiter::default(),
            change_rates: RateLimiter::default(),
            gates: Arc::default(),
            garbage: tokio::sync::Mutex::default(),
            #[cfg(feature = "test-support")]
            clock_ahead: Arc::default(),
            db,
            quick,
            config,
        };
        Ok(Self(Arc::new(state)))
    }
}

/// Never edit a released migration: its checksum is stored in every database. Add a new one.
fn migrator() -> Migrator {
    let up = |version, name: &'static str, sql: &'static str| {
        Migration::new(
            version,
            name.into(),
            MigrationType::Simple,
            sql.into_sql_str(),
            false,
        )
    };
    Migrator::with_migrations(vec![
        up(1, "init", include_str!("../migrations/0001_init.sql")),
        up(
            2,
            "limits and passkeys",
            include_str!("../migrations/0002_limits_and_passkeys.sql"),
        ),
        up(
            3,
            "passkey list",
            include_str!("../migrations/0003_passkey_list.sql"),
        ),
        up(
            4,
            "freeze and replace",
            include_str!("../migrations/0004_freeze_and_replace.sql"),
        ),
    ])
}

fn blob_store(config: &BlobConfig) -> Result<Arc<dyn ObjectStore>, StartError> {
    Ok(match config {
        BlobConfig::Local(dir) => {
            std::fs::create_dir_all(dir).map_err(StartError::BlobDirectory)?;
            Arc::new(LocalFileSystem::new_with_prefix(dir)?.with_fsync(true))
        }
        BlobConfig::S3 {
            bucket,
            region,
            endpoint,
            access_key_id,
            secret_access_key,
        } => {
            let mut builder = AmazonS3Builder::new()
                .with_bucket_name(bucket)
                .with_region(region)
                .with_access_key_id(access_key_id)
                .with_secret_access_key(secret_access_key.expose());
            if let Some(endpoint) = endpoint {
                builder = builder
                    .with_endpoint(endpoint.as_str().trim_end_matches('/'))
                    .with_allow_http(endpoint.scheme() == "http");
            }
            Arc::new(builder.build()?)
        }
    })
}

fn webauthn(config: &Config) -> Result<Webauthn, StartError> {
    let mut builder =
        WebauthnBuilder::new(&config.rp_id, &config.public_origin)?.rp_name("Anamnesis");
    if let Some(android) = &config.android {
        for fingerprint in &android.cert_sha256 {
            // The origin that Android's Credential Manager reports for a native app.
            let origin = format!(
                "android:apk-key-hash:{}",
                crate::util::b64_encode(fingerprint)
            );
            let origin = Url::parse(&origin)
                .map_err(|_| webauthn_rs::prelude::WebauthnError::Configuration)?;
            builder = builder.append_allowed_origin(&origin);
        }
    }
    Ok(builder.build()?)
}
