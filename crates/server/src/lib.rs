//! The Anamnesis server: passkey accounts, an append-only log of encrypted record versions,
//! encrypted files, pairing, and a relay for sealed AI requests. It never holds a decryption key.
//!
//! Routes are listed in `docs/contracts.md`. To embed it:
//!
//! ```no_run
//! # async fn example() -> Result<(), Box<dyn std::error::Error>> {
//! use anamnesis_server::{App, Config};
//! let config = Config::from_env()?;
//! let listener = tokio::net::TcpListener::bind(config.listen).await?;
//! App::build(config).await?.serve(listener, std::future::pending()).await?;
//! # Ok(()) }
//! ```
//!
//! For end-to-end tests in other crates, add this crate as a dev-dependency with the feature
//! `test-support` and see [`test_support::TestServer`]. The feature adds no route and no setting
//! to the server program, and a release build with it does not compile.

#[cfg(all(feature = "test-support", not(debug_assertions)))]
compile_error!(
    "the `test-support` feature creates sessions without a passkey and must not be in a release build"
);

mod auth;
mod config;
mod error;
mod gate;
mod maintenance;
mod manifest;
mod middleware;
mod rate;
mod routes;
mod state;
#[cfg(feature = "test-support")]
pub mod test_support;
mod util;

pub use config::{AndroidApp, BlobConfig, Config, ConfigError, RateLimits, RelayConfig, Secret};
pub use state::StartError;

use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware::{from_fn, from_fn_with_state},
    routing::{delete, get, post, put},
};
use rate::Class;
use routes::{
    account, blobs, key_login, lock, log, pairing, passkey, relay, replace_key, well_known,
};
use state::AppState;
use std::{future::Future, net::SocketAddr, time::Duration};
use tower_http::catch_panic::CatchPanicLayer;

const KIB: usize = 1024;
const MIB: usize = 1024 * KIB;

/// A connected server, ready to serve.
#[derive(Clone)]
pub struct App {
    state: AppState,
    router: Router,
}

impl App {
    /// Connects to the database and the blob store, runs migrations and builds the router.
    pub async fn build(config: Config) -> Result<Self, StartError> {
        let state = AppState::connect(config).await?;
        let router = router(state.clone());
        Ok(Self { state, router })
    }

    /// The router alone. Serve it with `into_make_service_with_connect_info::<SocketAddr>()`, or
    /// all clients share one rate limit. Expired rows are only removed by [`App::serve`].
    pub fn router(&self) -> Router {
        self.router.clone()
    }

    /// Serves until `shutdown` completes, then lets open requests finish for the configured time.
    pub async fn serve(
        self,
        listener: tokio::net::TcpListener,
        shutdown: impl Future<Output = ()> + Send + 'static,
    ) -> std::io::Result<()> {
        let grace = self.state.config.shutdown_grace;
        let cleaner = maintenance::run(self.state.clone());
        #[cfg(feature = "test-support")]
        let cleaner = {
            let state = self.state.clone();
            async move { util::test_clock::with(&state, cleaner).await }
        };
        let cleaner = tokio::spawn(cleaner);
        let (stopping, stopped) = tokio::sync::oneshot::channel::<()>();
        let server = axum::serve(
            listener,
            self.router
                .into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move {
            shutdown.await;
            tracing::info!("shutting down");
            let _ = stopping.send(());
        });
        let result = tokio::select! {
            result = server => result,
            () = async { let _ = stopped.await; tokio::time::sleep(grace).await } => {
                tracing::warn!("some requests were still open and are cut off");
                Ok(())
            }
        };
        cleaner.abort();
        self.state.db.close().await;
        self.state.quick.close().await;
        result
    }
}

fn router(state: AppState) -> Router {
    let limited = |class| from_fn_with_state((state.clone(), class), rate::limit);
    let timeout = |seconds| from_fn_with_state(Duration::from_secs(seconds), middleware::timeout);

    let sign_in = Router::new()
        .route("/passkey/register/start", post(passkey::register_start))
        .route("/passkey/register/finish", post(passkey::register_finish))
        .route("/passkey/login/start", post(passkey::login_start))
        .route("/passkey/login/finish", post(passkey::login_finish))
        .route("/auth/challenge", post(key_login::challenge))
        .route("/auth/key", post(key_login::key_login))
        .route_layer(limited(Class::SignIn));
    let small = Router::new()
        .route("/tombstones", post(log::delete_record))
        .route(
            "/pairings",
            post(pairing::create)
                .route_layer(limited(Class::PairingCreate))
                .get(pairing::find),
        )
        .route(
            "/pairings/{id}",
            get(pairing::poll).route_layer(limited(Class::PairingPoll)),
        )
        .route("/pairings/{id}/decline", post(pairing::decline))
        .route("/passkeys", get(passkey::list))
        .route("/passkeys/{id}", delete(passkey::remove))
        .merge(sign_in)
        .layer(DefaultBodyLimit::max(64 * KIB));
    let medium = Router::new()
        .route(
            "/account",
            put(account::set_up).get(account::get).delete(lock::delete),
        )
        .route("/account/status", get(lock::status))
        .route("/account/freeze", post(lock::freeze).delete(lock::unfreeze))
        .route("/account/deletion", delete(lock::cancel_deletion))
        .route("/account/update", post(account::update))
        .route("/passkey/add/start", post(passkey::add_start))
        .route("/passkey/add/finish", post(passkey::add_finish))
        .route("/pairings/{id}/approve", post(pairing::approve))
        .layer(DefaultBodyLimit::max(3 * MIB));
    let attestation = Router::new()
        .route(
            "/tinfoil/.well-known/tinfoil-attestation",
            get(relay::attestation),
        )
        .route(
            "/tinfoil/router-attestation",
            get(relay::router_attestation),
        )
        .route_layer(limited(Class::Attestation));
    let quick = small.merge(medium).merge(attestation).layer(timeout(30));
    let versions = Router::new()
        .route("/versions", post(log::push).get(log::pull))
        // About 6 KiB for each of 2,000 old authors, and 6,000 wrapped keys.
        .route("/account/replace-key", post(replace_key::replace_key))
        .layer(DefaultBodyLimit::max(32 * MIB))
        .layer(timeout(120));
    // These two read the body as a stream and count it themselves.
    let slow = Router::new()
        .route(
            "/blobs/{id}",
            put(blobs::put).get(blobs::get).merge(delete(blobs::delete)),
        )
        .route("/tinfoil/proxy/{*path}", post(relay::proxy))
        .layer(DefaultBodyLimit::disable())
        .layer(timeout(15 * 60));

    let router = Router::new()
        .nest("/v1", quick.merge(versions).merge(slow))
        .route("/healthz", get(well_known::health))
        .route("/.well-known/assetlinks.json", get(well_known::asset_links))
        .route(
            "/.well-known/apple-app-site-association",
            get(well_known::apple_app_site_association),
        )
        .fallback(async || error::AppError::not_found())
        .method_not_allowed_fallback(async || {
            error::AppError::new(
                axum::http::StatusCode::METHOD_NOT_ALLOWED,
                "method_not_allowed",
                "wrong method",
            )
        })
        .layer(CatchPanicLayer::custom(middleware::panicked))
        .layer(from_fn_with_state(
            state.clone(),
            middleware::security_headers,
        ))
        .layer(from_fn(middleware::log_request));
    #[cfg(feature = "test-support")]
    let router = router.layer(from_fn_with_state(state.clone(), test_support::use_clock));
    router.with_state(state)
}
