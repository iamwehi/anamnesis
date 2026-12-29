//! `hl-server`: reads its settings from the environment and serves section 8.
#![forbid(unsafe_code)]
use clap::Parser;
use hl_server::{Config, RelyingParty, Server, ai, http, postgres::Postgres, push::LocalSink};
use object_store::{ObjectStore, aws::AmazonS3Builder, local::LocalFileSystem};
use std::{error::Error, net::SocketAddr, sync::Arc};

/// Stores encrypted health records. It cannot read them.
///
/// Access keys for S3 come from the usual variables, such as AWS_ACCESS_KEY_ID and AWS_ENDPOINT_URL.
#[derive(Parser)]
#[command(version)]
struct Settings {
    /// Such as postgres://user:password@localhost/hl. It holds a password, so set it in the environment
    #[arg(long, env = "HL_DATABASE_URL", hide_env_values = true)]
    database_url: String,
    /// s3://BUCKET, or a directory
    #[arg(long, env = "HL_BLOBS")]
    blobs: String,
    #[arg(long, env = "HL_LISTEN", default_value = "127.0.0.1:8080")]
    listen: SocketAddr,
    /// Domain of the passkeys, such as example.org. It can NEVER change once people have passkeys
    #[arg(long, env = "HL_RP_ID")]
    rp_id: String,
    /// Web origins that may use the passkeys; https://DOMAIN if missing
    #[arg(long, env = "HL_ORIGINS", value_delimiter = ',')]
    origins: Vec<String>,
    /// TEAMID.bundle of the iOS apps
    #[arg(long, env = "HL_APPLE_APPS", value_delimiter = ',')]
    apple_apps: Vec<String>,
    #[arg(long, env = "HL_ANDROID_PACKAGE", requires = "android_certificates")]
    android_package: Option<String>,
    /// SHA-256 fingerprints of the certificates that sign the Android app
    #[arg(long, env = "HL_ANDROID_CERTIFICATES", value_delimiter = ',')]
    android_certificates: Vec<String>,
    /// How many proxies stand in front of the server. Each one adds an address to X-Forwarded-For
    #[arg(long, env = "HL_PROXIES", default_value_t = 0)]
    proxies: usize,
    /// API key of Tinfoil. Without it there is no chat. It is a secret, so set it in the environment
    #[arg(long, env = "HL_TINFOIL_KEY", hide_env_values = true)]
    tinfoil_key: Option<String>,
    /// Models that may be used
    #[arg(long, env = "HL_AI_MODELS", value_delimiter = ',', default_value = "deepseek-v4-1-flash")]
    ai_models: Vec<String>,
    /// Longest answer, in tokens
    #[arg(long, env = "HL_AI_MAX_OUTPUT", default_value_t = 8192, value_parser = clap::value_parser!(u32).range(1..))]
    ai_max_output: u32,
    /// Tokens that each account may use in a month
    #[arg(long, env = "HL_AI_TOKENS", default_value_t = 5_000_000)]
    ai_tokens: u64,
}

fn blobs(place: &str) -> Result<Arc<dyn ObjectStore>, Box<dyn Error>> {
    if let Some(bucket) = place.strip_prefix("s3://") {
        return Ok(Arc::new(AmazonS3Builder::from_env().with_bucket_name(bucket.trim_end_matches('/')).build()?));
    }
    std::fs::create_dir_all(place)?;
    Ok(Arc::new(LocalFileSystem::new_with_prefix(place)?.with_automatic_cleanup(true)))
}

fn relying_party(s: &Settings) -> Result<RelyingParty, Box<dyn Error>> {
    let fingerprint = |text: &String| {
        let mut out = [0; 32];
        hex::decode_to_slice(text.trim().replace(':', ""), &mut out).map(|()| out)
    };
    let certificates = s.android_certificates.iter().map(fingerprint).collect::<Result<Vec<_>, _>>();
    let certificates = certificates.map_err(|_| "HL_ANDROID_CERTIFICATES needs SHA-256 fingerprints in hex")?;
    let origins = if s.origins.is_empty() { vec![format!("https://{}", s.rp_id)] } else { s.origins.clone() };
    let android_app = s.android_package.clone().map(|p| (p, certificates));
    let rp = RelyingParty { id: s.rp_id.clone(), origins, apple_apps: s.apple_apps.clone(), android_app };
    if !rp.is_valid() {
        return Err("HL_RP_ID and HL_ORIGINS do not fit together".into());
    }
    Ok(rp)
}

async fn stop() {
    let interrupt = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut terminate) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = interrupt => {}
                _ = terminate.recv() => {}
            }
            return;
        }
    }
    let _ = interrupt.await;
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let settings = Settings::parse();
    // Only our own messages: libraries might log addresses or statements.
    let ours = tracing_subscriber::filter::Targets::new().with_target("hl_server", tracing::Level::INFO);
    use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt};
    tracing_subscriber::registry().with(tracing_subscriber::fmt::layer()).with(ours).init();

    let ai = settings.tinfoil_key.clone().map(|key| ai::Settings {
        models: settings.ai_models.clone(),
        max_output_tokens: settings.ai_max_output,
        plan: ai::Plan { tokens_per_month: settings.ai_tokens },
        ..ai::Settings::new(key)
    });
    let config = Config { ai, relying_party: relying_party(&settings)?, ..Config::default() };
    let storage = Postgres::connect(&settings.database_url).await.map_err(|_| "cannot open the database")?;
    let server = Server::new(storage, blobs(&settings.blobs)?, Arc::new(LocalSink::default()), config);
    let listener = tokio::net::TcpListener::bind(settings.listen).await?;
    tracing::info!(address = %listener.local_addr()?, "listening");
    http::serve(http::Http::new(Arc::new(server), settings.proxies), listener, stop()).await?;
    Ok(())
}
