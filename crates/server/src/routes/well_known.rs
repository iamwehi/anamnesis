//! Health check, and the files that tie the apps to this domain's passkeys.
use crate::{
    error::{AppError, AppResult},
    state::AppState,
};
use axum::{Json, extract::State, http::StatusCode};
use serde_json::{Value, json};

pub async fn health(State(state): State<AppState>) -> AppResult<&'static str> {
    sqlx::query("SELECT 1")
        .execute(&state.quick)
        .await
        .map_err(|error| {
            let _ = AppError::from(error);
            AppError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "database_down",
                "the database cannot be reached",
            )
        })?;
    Ok("ok")
}

pub async fn asset_links(State(state): State<AppState>) -> AppResult<Json<Value>> {
    let app = state
        .config
        .android
        .as_ref()
        .ok_or_else(AppError::not_found)?;
    let fingerprints: Vec<String> = app
        .cert_sha256
        .iter()
        .map(|cert| {
            cert.iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(":")
        })
        .collect();
    Ok(Json(json!([{
        "relation": ["delegate_permission/common.handle_all_urls", "delegate_permission/common.get_login_creds"],
        "target": {
            "namespace": "android_app",
            "package_name": app.package,
            "sha256_cert_fingerprints": fingerprints,
        }
    }])))
}

pub async fn apple_app_site_association(State(state): State<AppState>) -> AppResult<Json<Value>> {
    if state.config.apple_app_ids.is_empty() {
        return Err(AppError::not_found());
    }
    Ok(Json(
        json!({ "webcredentials": { "apps": state.config.apple_app_ids } }),
    ))
}
