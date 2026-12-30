//! The server program. All settings come from the environment; see `deploy/.env.example`.
use anamnesis_server::{App, Config};
use std::process::ExitCode;
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> ExitCode {
    // `anamnesis-server healthcheck` lets a container without a shell check itself.
    if std::env::args().nth(1).as_deref() == Some("healthcheck") {
        return healthcheck().await;
    }
    // Libraries may log request details, so only our own level can be raised.
    let level = std::env::var("ANAMNESIS_LOG")
        .ok()
        .and_then(|v| v.parse::<tracing::Level>().ok());
    let level = level.unwrap_or(tracing::Level::INFO);
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(EnvFilter::new(format!("off,anamnesis_server={level}")))
        .with_writer(std::io::stderr)
        .init();
    std::panic::set_hook(Box::new(|info| {
        let place = info
            .location()
            .map(|l| format!("{}:{}", l.file(), l.line()));
        tracing::error!(place, "panic");
    }));
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let cause = error.source().map(ToString::to_string);
            tracing::error!(%error, cause, "the server stopped");
            ExitCode::FAILURE
        }
    }
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let config = Config::from_env()?;
    let ai = config.relay.api_key.is_some();
    let listener = tokio::net::TcpListener::bind(config.listen).await?;
    let app = App::build(config).await?;
    tracing::info!(address = %listener.local_addr()?, ai, "listening");
    app.serve(listener, shutdown_signal()).await?;
    Ok(())
}

async fn shutdown_signal() {
    let interrupt = async {
        if tokio::signal::ctrl_c().await.is_err() {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! { () = interrupt => {}, () = terminate => {} }
}

async fn healthcheck() -> ExitCode {
    let port = std::env::var("ANAMNESIS_LISTEN")
        .ok()
        .and_then(|v| v.parse::<std::net::SocketAddr>().ok())
        .map_or(8080, |address| address.port());
    match reqwest::get(format!("http://127.0.0.1:{port}/healthz")).await {
        Ok(response) if response.status().is_success() => ExitCode::SUCCESS,
        _ => ExitCode::FAILURE,
    }
}
