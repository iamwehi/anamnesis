//! Settings. `Config::from_env` reads the variables listed in `deploy/.env.example`.
use std::{net::SocketAddr, path::PathBuf, time::Duration};
use url::Url;

/// A value that is never printed.
#[derive(Clone)]
pub struct Secret(String);
impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("[secret]")
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("{0} is not set")]
    Missing(&'static str),
    #[error("{0} is not valid: {1}")]
    Invalid(&'static str, &'static str),
    #[error("cannot read the file named by {0}_FILE")]
    File(&'static str),
}

#[derive(Debug, Clone)]
pub enum BlobConfig {
    /// One directory. For small self-hosts with a single server instance, and for tests.
    Local(PathBuf),
    S3 {
        bucket: String,
        region: String,
        /// None for AWS itself.
        endpoint: Option<Url>,
        access_key_id: String,
        secret_access_key: Secret,
    },
}

#[derive(Debug, Clone)]
pub struct AndroidApp {
    pub package: String,
    /// SHA-256 of each signing certificate.
    pub cert_sha256: Vec<[u8; 32]>,
}

#[derive(Debug, Clone)]
pub struct RelayConfig {
    pub api_key: Option<Secret>,
    /// Exact host names, in which one `*` stands for part of a single label.
    /// Our API key goes to these hosts, so never allow names that Tinfoil customers can get.
    pub allowed_hosts: Vec<String>,
    pub daily_requests: u32,
    /// Sets an upper limit on output tokens and allows one choice per request.
    pub max_output_tokens: Option<u32>,
    pub max_body_bytes: u64,
    /// Sends every upstream request here instead. Host checks still apply to the original URL.
    #[cfg(feature = "test-support")]
    pub test_upstream: Option<Url>,
}
impl Default for RelayConfig {
    fn default() -> Self {
        Self {
            api_key: None,
            allowed_hosts: vec!["inference.tinfoil.sh".into(), "router-*.tinfoil.sh".into()],
            daily_requests: 200,
            max_output_tokens: None,
            max_body_bytes: 64 * 1024 * 1024,
            #[cfg(feature = "test-support")]
            test_upstream: None,
        }
    }
}

/// Requests per minute for one client address and server instance, except where noted.
#[derive(Debug, Clone)]
pub struct RateLimits {
    pub sign_in: u32,
    pub pairing_create: u32,
    pub pairing_poll: u32,
    pub attestation: u32,
    /// Per account, across all server instances.
    pub pairing_lookup_per_minute: u32,
    pub pairing_lookup_per_day: u32,
    /// Per account and server instance: changes of keys and principals, and passkey additions.
    pub account_changes: u32,
    /// Log entries that one device may add in a day (UTC), and all agents of an account together.
    /// A thief can write until they are signed out, and whoever does that has to read it all.
    ///
    /// A first import is about 120 records. 40 scans in a day, each a document with 40 results that
    /// are all corrected once, are about 3,300. This is three times that.
    pub log_entries_per_day: u32,
    /// Their ciphertext. Most records are padded to 1 KiB; 40 long letters with their text take a
    /// few MiB.
    pub log_bytes_per_day: u32,
}
impl Default for RateLimits {
    fn default() -> Self {
        Self {
            sign_in: 30,
            pairing_create: 10,
            pairing_poll: 120,
            attestation: 60,
            pairing_lookup_per_minute: 10,
            pairing_lookup_per_day: 100,
            account_changes: 30,
            log_entries_per_day: 10_000,
            log_bytes_per_day: 64 * 1024 * 1024,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Config {
    pub listen: SocketAddr,
    pub database_url: Secret,
    /// One account uses up to 3 of them, so allow for several at once. 3 more are for short checks.
    pub database_connections: u32,
    pub blobs: BlobConfig,
    /// The public address, such as `https://health.example.com`.
    pub public_origin: Url,
    /// Passkeys belong to this domain for ever. Defaults to the host of `public_origin`.
    pub rp_id: String,
    pub android: Option<AndroidApp>,
    /// `TEAMID.bundle.id`
    pub apple_app_ids: Vec<String>,
    pub relay: RelayConfig,
    pub limits: RateLimits,
    /// How many reverse proxies in front append to `X-Forwarded-For`. 0 uses the socket address.
    pub trusted_proxies: usize,
    /// Ciphertext and blobs together.
    pub account_storage_bytes: i64,
    pub shutdown_grace: Duration,
}

impl Config {
    pub fn new(
        database_url: Secret,
        blobs: BlobConfig,
        public_origin: Url,
    ) -> Result<Self, ConfigError> {
        const VAR: &str = "ANAMNESIS_PUBLIC_ORIGIN";
        let host = public_origin
            .domain()
            .ok_or(ConfigError::Invalid(VAR, "it needs a domain name"))?
            .to_owned();
        if public_origin.scheme() != "https" && host != "localhost" {
            return Err(ConfigError::Invalid(
                VAR,
                "it must use https, except on localhost",
            ));
        }
        if public_origin.path() != "/"
            || public_origin.query().is_some()
            || !public_origin.username().is_empty()
        {
            return Err(ConfigError::Invalid(
                VAR,
                "it must be only a scheme, host and port",
            ));
        }
        Ok(Self {
            listen: SocketAddr::from(([127, 0, 0, 1], 8080)),
            database_url,
            database_connections: 10,
            blobs,
            public_origin,
            rp_id: host,
            android: None,
            apple_app_ids: Vec::new(),
            relay: RelayConfig::default(),
            limits: RateLimits::default(),
            trusted_proxies: 0,
            account_storage_bytes: 5 * 1024 * 1024 * 1024,
            shutdown_grace: Duration::from_secs(30),
        })
    }

    pub fn from_env() -> Result<Self, ConfigError> {
        Self::from_lookup(|name| std::env::var(name).ok())
    }

    fn from_lookup(get: impl Fn(&str) -> Option<String>) -> Result<Self, ConfigError> {
        let text = |name: &'static str| {
            get(name)
                .map(|v| v.trim().to_owned())
                .filter(|v| !v.is_empty())
        };
        let required = |name: &'static str| text(name).ok_or(ConfigError::Missing(name));
        // Either NAME, or NAME_FILE with the path of a file that holds the value.
        let secret = |name: &'static str| -> Result<Option<Secret>, ConfigError> {
            if let Some(value) = text(name) {
                return Ok(Some(Secret::new(value)));
            }
            let Some(path) = get(&format!("{name}_FILE")).filter(|p| !p.trim().is_empty()) else {
                return Ok(None);
            };
            let value =
                std::fs::read_to_string(path.trim()).map_err(|_| ConfigError::File(name))?;
            Ok(Some(value.trim())
                .filter(|v| !v.is_empty())
                .map(Secret::new))
        };
        fn number<T: std::str::FromStr>(
            name: &'static str,
            value: Option<String>,
            to: &mut T,
        ) -> Result<(), ConfigError> {
            if let Some(value) = value {
                *to = value
                    .parse()
                    .map_err(|_| ConfigError::Invalid(name, "expected a number"))?;
            }
            Ok(())
        }
        let list = |name: &'static str| -> Vec<String> {
            text(name)
                .map(|v| {
                    v.split(',')
                        .map(|s| s.trim().to_owned())
                        .filter(|s| !s.is_empty())
                        .collect()
                })
                .unwrap_or_default()
        };
        let url = |name: &'static str, value: String| {
            Url::parse(&value).map_err(|_| ConfigError::Invalid(name, "expected a URL"))
        };

        let blobs = match required("ANAMNESIS_BLOB_BACKEND")?.as_str() {
            "local" => BlobConfig::Local(required("ANAMNESIS_BLOB_DIR")?.into()),
            "s3" => BlobConfig::S3 {
                bucket: required("ANAMNESIS_S3_BUCKET")?,
                region: text("ANAMNESIS_S3_REGION").unwrap_or_else(|| "us-east-1".into()),
                endpoint: text("ANAMNESIS_S3_ENDPOINT")
                    .map(|v| url("ANAMNESIS_S3_ENDPOINT", v))
                    .transpose()?,
                access_key_id: required("ANAMNESIS_S3_ACCESS_KEY_ID")?,
                secret_access_key: secret("ANAMNESIS_S3_SECRET_ACCESS_KEY")?
                    .ok_or(ConfigError::Missing("ANAMNESIS_S3_SECRET_ACCESS_KEY"))?,
            },
            _ => {
                return Err(ConfigError::Invalid(
                    "ANAMNESIS_BLOB_BACKEND",
                    "expected local or s3",
                ));
            }
        };
        let mut config = Self::new(
            secret("DATABASE_URL")?.ok_or(ConfigError::Missing("DATABASE_URL"))?,
            blobs,
            url(
                "ANAMNESIS_PUBLIC_ORIGIN",
                required("ANAMNESIS_PUBLIC_ORIGIN")?,
            )?,
        )?;
        if let Some(listen) = text("ANAMNESIS_LISTEN") {
            config.listen = listen
                .parse()
                .map_err(|_| ConfigError::Invalid("ANAMNESIS_LISTEN", "expected address:port"))?;
        }
        if let Some(rp_id) = text("ANAMNESIS_RP_ID") {
            config.rp_id = rp_id;
        }
        number(
            "ANAMNESIS_DATABASE_CONNECTIONS",
            text("ANAMNESIS_DATABASE_CONNECTIONS"),
            &mut config.database_connections,
        )?;
        number(
            "ANAMNESIS_TRUSTED_PROXIES",
            text("ANAMNESIS_TRUSTED_PROXIES"),
            &mut config.trusted_proxies,
        )?;
        number(
            "ANAMNESIS_ACCOUNT_STORAGE_BYTES",
            text("ANAMNESIS_ACCOUNT_STORAGE_BYTES"),
            &mut config.account_storage_bytes,
        )?;
        number(
            "ANAMNESIS_RELAY_DAILY_REQUESTS",
            text("ANAMNESIS_RELAY_DAILY_REQUESTS"),
            &mut config.relay.daily_requests,
        )?;
        if let Some(value) = text("ANAMNESIS_RELAY_MAX_OUTPUT_TOKENS") {
            let mut tokens = 0u32;
            number(
                "ANAMNESIS_RELAY_MAX_OUTPUT_TOKENS",
                Some(value),
                &mut tokens,
            )?;
            if tokens == 0 {
                return Err(ConfigError::Invalid(
                    "ANAMNESIS_RELAY_MAX_OUTPUT_TOKENS",
                    "it must be above 0",
                ));
            }
            config.relay.max_output_tokens = Some(tokens);
        }
        config.relay.api_key = secret("TINFOIL_API_KEY")?;
        let hosts = list("ANAMNESIS_RELAY_ALLOWED_HOSTS");
        if !hosts.is_empty() {
            config.relay.allowed_hosts = hosts;
        }
        if let Some(package) = text("ANAMNESIS_ANDROID_PACKAGE") {
            const VAR: &str = "ANAMNESIS_ANDROID_CERT_SHA256";
            let cert_sha256 = list(VAR)
                .iter()
                .map(|hex_text| {
                    hex::decode(hex_text.replace(':', ""))
                        .ok()
                        .and_then(|bytes| bytes.try_into().ok())
                        .ok_or(ConfigError::Invalid(
                            VAR,
                            "expected SHA-256 fingerprints in hex",
                        ))
                })
                .collect::<Result<Vec<[u8; 32]>, _>>()?;
            if cert_sha256.is_empty() {
                return Err(ConfigError::Missing(VAR));
            }
            config.android = Some(AndroidApp {
                package,
                cert_sha256,
            });
        }
        config.apple_app_ids = list("ANAMNESIS_APPLE_APP_IDS");
        Ok(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn load(extra: &[(&str, &str)]) -> Result<Config, ConfigError> {
        let mut vars: HashMap<String, String> = [
            ("DATABASE_URL", "postgres://u:topsecret@h/d"),
            ("ANAMNESIS_BLOB_BACKEND", "local"),
            ("ANAMNESIS_BLOB_DIR", "/tmp/x"),
            ("ANAMNESIS_PUBLIC_ORIGIN", "https://health.example.com"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        vars.extend(
            extra
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned())),
        );
        Config::from_lookup(|name| vars.get(name).cloned())
    }

    #[test]
    fn minimal_settings_and_defaults() {
        let config = load(&[]).unwrap();
        assert_eq!(config.rp_id, "health.example.com");
        assert!(config.relay.api_key.is_none());
        assert!(!format!("{config:?}").contains("topsecret"));
    }
    #[test]
    fn an_insecure_or_partial_setup_is_refused() {
        assert!(load(&[("ANAMNESIS_PUBLIC_ORIGIN", "http://health.example.com")]).is_err());
        assert!(load(&[("ANAMNESIS_PUBLIC_ORIGIN", "https://health.example.com/app")]).is_err());
        assert!(load(&[("ANAMNESIS_ANDROID_PACKAGE", "org.example")]).is_err());
        assert!(load(&[("ANAMNESIS_BLOB_BACKEND", "s3")]).is_err());
        assert!(load(&[("TINFOIL_API_KEY_FILE", "/does/not/exist")]).is_err());
    }
    #[test]
    fn a_secret_can_come_from_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("key");
        std::fs::write(&path, "from-file\n").unwrap();
        let config = load(&[("TINFOIL_API_KEY_FILE", path.to_str().unwrap())]).unwrap();
        assert_eq!(config.relay.api_key.unwrap().expose(), "from-file");
    }
}
