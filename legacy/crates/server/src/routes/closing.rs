//! Deleting an account, keeping it after all, and erasing it. Between the two lie 7 days, in which
//! only a passkey gets in, and only to keep the account.
use crate::{
    auth::{Owner, Use},
    error::AppResult,
    maintenance,
    state::AppState,
    util::{DAY, now_ms},
};
use anamnesis_protocol::AccountClosing;
use axum::{
    Json,
    extract::State,
    http::StatusCode,
    response::{IntoResponse, Response},
};
use sqlx::PgConnection;

const ERASE_AFTER: i64 = 7 * DAY;

/// Closes the account and sets the date on which it is erased.
pub async fn delete(State(state): State<AppState>, Owner(caller): Owner) -> AppResult<Response> {
    let (slot, mut tx, account) = caller.write_for(&state, Use::Closing).await?;
    // An account that was never set up holds nothing.
    if account.sign_public.is_none() {
        erase(&mut tx, &caller.account).await?;
        tx.commit().await?;
        drop(slot);
        maintenance::collect_garbage(&state).await;
        return Ok(StatusCode::NO_CONTENT.into_response());
    }
    // A repeated request does not move the date.
    let erase_at = account.erase_at.unwrap_or_else(|| now_ms() + ERASE_AFTER);
    sqlx::query("UPDATE accounts SET erase_at = $2, held_by = NULL WHERE id = $1")
        .bind(&caller.account)
        .bind(erase_at)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(Json(AccountClosing { erase_at }).into_response())
}

/// Everything goes on as before the deletion. Safe to repeat.
pub async fn keep(State(state): State<AppState>, Owner(caller): Owner) -> AppResult<StatusCode> {
    let (_slot, mut tx, _) = caller.write_for(&state, Use::Closing).await?;
    sqlx::query("UPDATE accounts SET erase_at = NULL WHERE id = $1")
        .bind(&caller.account)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Removes everything of the account. Its blob objects are listed for the garbage collector in the
/// same transaction, so none is forgotten if the server stops. The caller holds the account lock.
async fn erase(db: &mut PgConnection, account: &str) -> AppResult<()> {
    sqlx::query("INSERT INTO blob_garbage (object_key, delete_after) SELECT object_key, 0 FROM blobs WHERE account = $1")
        .bind(account)
        .execute(&mut *db)
        .await?;
    // It has no reference to the account, because the first one is made before there is an account.
    sqlx::query("DELETE FROM ceremonies WHERE account = $1")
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
/// and looked at again first. One that is locked by someone else, who may be keeping it, is left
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
        "SELECT 1 FROM accounts WHERE id = $1 AND erase_at <= $2 FOR UPDATE SKIP LOCKED",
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
