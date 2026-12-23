//! Freezing, deleting and erasing an account.
//!
//! A freeze is the recovery key's answer to a stolen device: nobody else gets in until it is lifted
//! or the keys are replaced. A deletion locks the account in the same way and erases it later, so
//! that a thief cannot destroy the records at once. A freeze takes over a deletion that is under way,
//! so it does not matter who was faster.
use crate::{
    auth::{Caller, account_status},
    error::{AppError, AppResult},
    maintenance,
    state::AppState,
    util::{ApiQuery, DAY, MINUTE, now_ms},
};
use anamnesis_protocol::*;
use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use serde::Deserialize;
use sqlx::PgConnection;

const ERASE_AFTER: i64 = 7 * DAY;
/// A passkey alone may delete the account only this soon after sign-in, so a token that was left
/// behind or stolen later cannot.
const DELETE_AFTER_SIGN_IN: i64 = 5 * MINUTE;

pub async fn status(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<Json<AccountStatus>> {
    let (_slot, mut tx) = caller.read(&state).await?;
    let (frozen, erase_at): (bool, Option<i64>) =
        sqlx::query_as("SELECT frozen_at IS NOT NULL, erase_at FROM accounts WHERE id = $1")
            .bind(&caller.account)
            .fetch_one(&mut *tx)
            .await?;
    Ok(Json(account_status(frozen, erase_at)))
}

/// Ends the account's sessions, and every pairing and passkey ceremony that could still finish.
/// `keep_recovery` spares the recovery key's sessions. The caller holds the account lock.
async fn end_access(db: &mut PgConnection, caller: &Caller, keep_recovery: bool) -> AppResult<()> {
    sqlx::query(
        "UPDATE sessions s SET ended = TRUE WHERE account = $1 AND token_hash <> $2
         AND NOT ($3 AND EXISTS (SELECT 1 FROM principals p WHERE p.id = s.principal AND p.kind = 'recovery'))",
    )
    .bind(&caller.account)
    .bind(&caller.token_hash)
    .bind(keep_recovery)
    .execute(&mut *db)
    .await?;
    end_ceremonies(db, &caller.account).await
}
pub async fn end_ceremonies(db: &mut PgConnection, account: &str) -> AppResult<()> {
    for statement in [
        "DELETE FROM pairings WHERE account = $1",
        "DELETE FROM ceremonies WHERE account = $1",
    ] {
        sqlx::query(statement)
            .bind(account)
            .execute(&mut *db)
            .await?;
    }
    Ok(())
}

pub async fn freeze(State(state): State<AppState>, caller: Caller) -> AppResult<StatusCode> {
    caller.recovery()?;
    let (_slot, mut tx, _) = caller.write(&state).await?;
    // The deletion is cancelled for good: the owner may need longer than it would have waited.
    sqlx::query(
        "UPDATE accounts SET frozen_at = coalesce(frozen_at, $2), erase_at = NULL WHERE id = $1",
    )
    .bind(&caller.account)
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    end_access(&mut tx, &caller, false).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn unfreeze(State(state): State<AppState>, caller: Caller) -> AppResult<StatusCode> {
    clear(
        &state,
        &caller,
        "UPDATE accounts SET frozen_at = NULL WHERE id = $1",
    )
    .await
}

pub async fn cancel_deletion(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<StatusCode> {
    clear(
        &state,
        &caller,
        "UPDATE accounts SET erase_at = NULL WHERE id = $1",
    )
    .await
}

/// Both are safe to repeat.
async fn clear(
    state: &AppState,
    caller: &Caller,
    statement: &'static str,
) -> AppResult<StatusCode> {
    caller.recovery()?;
    let (_slot, mut tx, _) = caller.write(state).await?;
    sqlx::query(statement)
        .bind(&caller.account)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct DeleteQuery {
    #[serde(default)]
    now: bool,
}

/// Locks the account and sets the date on which it is erased. With `now`, only for the recovery
/// key, erases it at once.
pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    ApiQuery(query): ApiQuery<DeleteQuery>,
) -> AppResult<Response> {
    if query.now {
        caller.recovery()?;
    } else if caller.principal.is_some() {
        caller.require(&[PrincipalKind::Device, PrincipalKind::Recovery])?;
    } else if now_ms() - caller.since >= DELETE_AFTER_SIGN_IN {
        return Err(AppError::forbidden(
            "recent_sign_in_required",
            "sign in with the passkey again to delete the account",
        ));
    }
    let (slot, mut tx, account) = caller.write(&state).await?;
    if account.status.state == AccountPhase::Frozen {
        return Err(AppError::frozen());
    }
    // An account that was never set up holds nothing, and has no recovery key.
    if query.now || account.sign_public.is_none() {
        erase(&mut tx, &caller.account).await?;
        tx.commit().await?;
        drop(slot);
        maintenance::collect_garbage(&state).await;
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    // A repeated request does not move the date.
    let erase_at = account
        .status
        .erase_at
        .unwrap_or_else(|| now_ms() + ERASE_AFTER);
    sqlx::query("UPDATE accounts SET erase_at = $2 WHERE id = $1")
        .bind(&caller.account)
        .bind(erase_at)
        .execute(&mut *tx)
        .await?;
    end_access(&mut tx, &caller, true).await?;
    tx.commit().await?;
    Ok(Json(AccountStatus {
        state: AccountPhase::Closing,
        erase_at: Some(erase_at),
    })
    .into_response())
}

/// Removes everything of the account. Its blob objects are listed for the garbage collector in the
/// same transaction, so none is forgotten if the server stops. The caller holds the account lock.
async fn erase(db: &mut PgConnection, account: &str) -> AppResult<()> {
    sqlx::query("INSERT INTO blob_garbage (object_key, delete_after) SELECT object_key, 0 FROM blobs WHERE account = $1")
        .bind(account)
        .execute(&mut *db)
        .await?;
    sqlx::query("DELETE FROM accounts WHERE id = $1")
        .bind(account)
        .execute(&mut *db)
        .await?;
    Ok(())
}

/// Erases accounts whose date has come. Safe in several instances at once: each account is locked
/// and looked at again first. One that is locked by someone else, who may be cancelling, is left
/// for the next run.
pub async fn erase_due(state: &AppState) -> AppResult<()> {
    let due: Vec<(String,)> =
        sqlx::query_as("SELECT id FROM accounts WHERE erase_at <= $1 ORDER BY erase_at LIMIT 1000")
            .bind(now_ms())
            .fetch_all(&state.db)
            .await?;
    for (account,) in due {
        // One that fails does not hold up the others. The error was logged where it was converted.
        let _ = erase_if_due(state, &account).await;
    }
    Ok(())
}
async fn erase_if_due(state: &AppState, account: &str) -> AppResult<()> {
    let mut tx = state.db.begin().await?;
    let due = sqlx::query(
        "SELECT 1 FROM accounts WHERE id = $1 AND erase_at <= $2 AND frozen_at IS NULL
         FOR UPDATE SKIP LOCKED",
    )
    .bind(account)
    .bind(now_ms())
    .fetch_optional(&mut *tx)
    .await?;
    if due.is_some() {
        erase(&mut tx, account).await?;
        tx.commit().await?;
        tracing::info!("erased a deleted account");
    }
    Ok(())
}
