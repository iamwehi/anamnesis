//! Clean-up. Safe to run in several instances at once.
use crate::{
    error::AppResult,
    routes::{closing::erase_due, deleted_blobs, pairing::KEPT_AFTER_EXPIRY},
    state::AppState,
    util::{DAY, now_ms},
};
use object_store::{ObjectStoreExt, path::Path};
use std::time::Duration;

/// An account whose owner never finished set-up holds no data.
const ABANDONED_AFTER: i64 = 7 * DAY;

/// Runs until the process ends.
pub async fn run(state: AppState) {
    let mut timer = tokio::time::interval(Duration::from_secs(60));
    timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        timer.tick().await;
        // The error was logged where it was converted.
        let _ = remove_expired(&state).await;
        let _ = erase_due(&state).await;
        let _ = deleted_blobs::erase_due(&state).await;
        while collect_garbage(&state).await {}
    }
}

pub async fn remove_expired(state: &AppState) -> AppResult<()> {
    let now = now_ms();
    // Rows that someone else has locked are left for the next run. So this never waits, and cannot
    // end in a deadlock with a sign-out of everyone else, which touches many rows of an account.
    macro_rules! remove {
        ($table:literal, $condition:literal, $before:expr) => {
            sqlx::query(concat!(
                "DELETE FROM ",
                $table,
                " WHERE ctid = ANY(ARRAY(SELECT ctid FROM ",
                $table,
                " WHERE ",
                $condition,
                " FOR UPDATE SKIP LOCKED))"
            ))
            .bind($before)
            .execute(&state.db)
            .await?;
        };
    }
    remove!("challenges", "expires_at < $1", now);
    remove!("ceremonies", "expires_at < $1", now);
    remove!("sessions", "expires_at < $1", now);
    remove!("pairings", "expires_at < $1", now - KEPT_AFTER_EXPIRY);
    remove!("usage", "window_start < $1", now - 2 * DAY);
    remove!(
        "accounts",
        "sign_public IS NULL AND created_at < $1",
        now - ABANDONED_AFTER
    );
    Ok(())
}

/// Deletes blob objects that nothing refers to. What fails is tried again on the next run.
/// Stops after a while, so that no request has to clear up after everyone. True if there is more.
pub async fn collect_garbage(state: &AppState) -> bool {
    for _ in 0..10 {
        // Waits here and not with a connection in hand: the blob store can be slow.
        let _turn = state.garbage.lock().await;
        if !matches!(collect_batch(state).await, Ok(1..)) {
            return false;
        }
    }
    true
}

async fn collect_batch(state: &AppState) -> AppResult<usize> {
    let mut tx = state.db.begin().await?;
    let keys: Vec<(String,)> = sqlx::query_as(
        "SELECT object_key FROM blob_garbage WHERE delete_after < $1 LIMIT 50 FOR UPDATE SKIP LOCKED",
    )
    .bind(now_ms())
    .fetch_all(&mut *tx)
    .await?;
    let mut deleted = Vec::new();
    for (key,) in keys {
        match state.blobs.delete(&Path::from(key.as_str())).await {
            Ok(()) | Err(object_store::Error::NotFound { .. }) => deleted.push(key),
            Err(error) => tracing::error!(%error, "cannot delete a blob object, will retry"),
        }
    }
    sqlx::query("DELETE FROM blob_garbage WHERE object_key = ANY($1)")
        .bind(&deleted)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(deleted.len())
}
