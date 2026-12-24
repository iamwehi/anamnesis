//! Sign-in with the key of a device or agent.
use crate::{
    auth::{By, access_ended, check_active, check_open, is_held, lock_for_sign_in, new_session},
    error::{AppError, AppResult},
    state::AppState,
    util::{ApiJson, MINUTE, now_ms, random_id, random_token},
};
use anamnesis_protocol::{Challenge, KeyLogin, Session};
use axum::{Json, extract::State};

pub async fn challenge(State(state): State<AppState>) -> AppResult<Json<Challenge>> {
    let challenge = Challenge {
        challenge_id: random_id(),
        challenge: random_token(),
    };
    sqlx::query("INSERT INTO challenges (id, challenge, expires_at) VALUES ($1, $2, $3)")
        .bind(&challenge.challenge_id)
        .bind(&challenge.challenge)
        .bind(now_ms() + 2 * MINUTE)
        .execute(&state.db)
        .await?;
    Ok(Json(challenge))
}

pub async fn key_login(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<KeyLogin>,
) -> AppResult<Json<Session>> {
    // One answer for a used challenge, an unknown principal and a bad signature.
    let refused = || AppError::unauthorized("sign_in_failed", "sign-in failed");
    let (challenge,): (String,) = sqlx::query_as(
        "DELETE FROM challenges WHERE id = $1 AND expires_at > $2 RETURNING challenge",
    )
    .bind(&body.challenge_id)
    .bind(now_ms())
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(refused)?;
    // The second table has those that were removed when everyone was signed out.
    let (account, sign_public): (String, String) = sqlx::query_as(
        "SELECT account, sign_public FROM principals WHERE id = $1
         UNION ALL SELECT account, sign_public FROM retired_principals WHERE id = $1",
    )
    .bind(&body.principal)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(refused)?;
    anamnesis_crypto::verify_challenge(&sign_public, &challenge, &body.signature)
        .map_err(|_| refused())?;

    let (_slot, mut tx, locked) = lock_for_sign_in(&state, &account, false).await?;
    // Again under the lock: it may have been revoked or removed just now.
    let current: Option<(Option<i64>, Option<i64>)> =
        sqlx::query_as("SELECT revoked_at, expires_at FROM principals WHERE id = $1")
            .bind(&body.principal)
            .fetch_optional(&mut *tx)
            .await?;
    let (revoked_at, expires_at) = current.ok_or_else(access_ended)?;
    check_active(revoked_at, expires_at)?;
    check_open(locked.erase_at)?;
    if is_held(&mut tx, &account).await? {
        return Err(AppError::busy());
    }
    let by = By::Principal {
        id: &body.principal,
        expires_at,
    };
    let session = new_session(&mut tx, &account, by).await?;
    tx.commit().await?;
    Ok(Json(session))
}
