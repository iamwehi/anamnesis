//! Files that a device deleted. Deleting one leaves nothing in the signed log, so whoever stole a
//! device could destroy the last copy unseen. It is therefore kept for a while, and any device can
//! bring it back. Only a tombstone for the document erases its files at once: that is signed,
//! and everyone sees it.
//!
//! What is kept does not count towards the quota, but has a limit of its own. When that is reached,
//! further deletions are refused and nothing is erased early. Otherwise a thief could push a file
//! out by deleting others after it. What was set aside when everyone else was signed out counts
//! towards neither.
use crate::{
    auth::Caller,
    error::{AppError, AppResult},
    routes::blobs::{BlobQuery, add_stored_bytes},
    state::AppState,
    util::{ApiQuery, DAY, now_ms},
};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde::{Deserialize, Serialize};
use sqlx::{FromRow, PgConnection};

const KEPT: i64 = 30 * DAY;
const MAX_KEPT: i64 = 10_000;
const MAX_PAGE: i64 = 1000;

pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    ApiQuery(query): ApiQuery<BlobQuery>,
) -> AppResult<StatusCode> {
    caller.device()?;
    let (_slot, mut tx, _) = caller.write(&state).await?;
    let size: Option<(i64,)> = sqlx::query_as(
        "UPDATE blobs SET erase_at = $4
         WHERE account = $1 AND id = $2 AND collection = $3 AND erase_at IS NULL RETURNING size",
    )
    .bind(&caller.account)
    .bind(id)
    .bind(&query.collection)
    .bind(now_ms() + KEPT)
    .fetch_optional(&mut *tx)
    .await?;
    let Some((size,)) = size else {
        return Ok(StatusCode::NO_CONTENT);
    };
    add_stored_bytes(&mut tx, &caller.account, -size).await?;
    let (count, bytes): (i64, i64) = sqlx::query_as(
        "SELECT count(*), coalesce(sum(size), 0)::bigint FROM blobs WHERE account = $1 AND erase_at IS NOT NULL AND NOT set_aside",
    )
    .bind(&caller.account)
    .fetch_one(&mut *tx)
    .await?;
    if count > MAX_KEPT || bytes > state.config.account_storage_bytes {
        return Err(AppError::conflict(
            "too_many_deleted",
            "too many deleted files are still kept; try again later",
        ));
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Everyone else was signed out. Exactly the files that a record names are live from now on, whatever
/// a thief deleted or added. The rest is set aside, and any device can still bring it back. The live
/// files may take more than the quota: what a thief pushed out comes back whether or not it fits.
pub async fn keep_only(db: &mut PgConnection, account: &str, named: &[String]) -> AppResult<()> {
    // Live files change only under the account lock, which the caller holds.
    let (live,): (i64,) = sqlx::query_as(
        "SELECT coalesce(sum(size), 0)::bigint FROM blobs WHERE account = $1 AND erase_at IS NULL",
    )
    .bind(account)
    .fetch_one(&mut *db)
    .await?;
    // Joined, because a comparison of each file with the whole list would take minutes.
    sqlx::query(
        "WITH named AS (SELECT DISTINCT id FROM unnest($2::text[]) AS id),
              sorted AS (SELECT b.id, named.id IS NOT NULL AS stays
                         FROM blobs b LEFT JOIN named ON named.id = b.id WHERE b.account = $1),
              done AS (UPDATE blobs b SET erase_at = CASE WHEN stays THEN NULL ELSE $3 END, set_aside = NOT stays
                       FROM sorted WHERE b.account = $1 AND b.id = sorted.id RETURNING b.size, b.erase_at)
         UPDATE accounts SET stored_bytes = stored_bytes - $4
                + (SELECT coalesce(sum(size), 0)::bigint FROM done WHERE erase_at IS NULL)
         WHERE id = $1",
    )
    .bind(account)
    .bind(named)
    .bind(now_ms() + KEPT)
    .bind(live)
    .execute(db)
    .await?;
    Ok(())
}

/// Erases every file of a document that was just deleted for good, and returns how many bytes of
/// them counted towards the quota. The caller holds the account lock.
pub async fn erase_record(db: &mut PgConnection, account: &str, record: &str) -> AppResult<i64> {
    let (freed,): (i64,) = sqlx::query_as(
        "WITH gone AS (DELETE FROM blobs WHERE account = $1 AND record = $2 RETURNING object_key, size, erase_at),
              listed AS (INSERT INTO blob_garbage (object_key, delete_after) SELECT object_key, 0 FROM gone)
         SELECT coalesce(sum(size) FILTER (WHERE erase_at IS NULL), 0)::bigint FROM gone",
    )
    .bind(account)
    .bind(record)
    .fetch_one(db)
    .await?;
    Ok(freed)
}

/// Erases what was kept long enough. Rows that someone has locked, perhaps to restore them, are left
/// for the next run.
pub async fn erase_due(state: &AppState) -> AppResult<()> {
    sqlx::query(
        "WITH gone AS (DELETE FROM blobs WHERE ctid = ANY(ARRAY(
                           SELECT ctid FROM blobs WHERE erase_at <= $1 FOR UPDATE SKIP LOCKED))
                       RETURNING object_key)
         INSERT INTO blob_garbage (object_key, delete_after) SELECT object_key, 0 FROM gone",
    )
    .bind(now_ms())
    .execute(&state.db)
    .await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct PageQuery {
    #[serde(default)]
    after: String,
    limit: Option<u32>,
}
#[derive(Serialize)]
pub struct BlobPage<T> {
    blobs: Vec<T>,
    has_more: bool,
}
#[derive(Serialize, FromRow)]
pub struct Blob {
    id: String,
    collection: String,
    /// Of the sealed bytes.
    size: i64,
    record: Option<String>,
    /// What the uploader said. A client must not rely on it.
    key_version: i64,
}
#[derive(Serialize, FromRow)]
pub struct DeletedBlob {
    id: String,
    collection: String,
    size: i64,
    record: Option<String>,
    key_version: i64,
    /// UTC milliseconds.
    erase_at: i64,
}

async fn page<T: for<'r> FromRow<'r, sqlx::postgres::PgRow> + Send + Unpin>(
    state: &AppState,
    caller: &Caller,
    query: PageQuery,
    statement: &'static str,
) -> AppResult<Json<BlobPage<T>>> {
    let limit = i64::from(query.limit.unwrap_or(500)).clamp(1, MAX_PAGE);
    let (_slot, mut tx) = caller.read(state).await?;
    let mut blobs: Vec<T> = sqlx::query_as(statement)
        .bind(&caller.account)
        .bind(query.after)
        .bind(limit + 1)
        .fetch_all(&mut *tx)
        .await?;
    let limit = usize::try_from(limit).map_err(|_| AppError::internal())?;
    let has_more = blobs.len() > limit;
    blobs.truncate(limit);
    Ok(Json(BlobPage { blobs, has_more }))
}

pub async fn list_live(
    State(state): State<AppState>,
    caller: Caller,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> AppResult<Json<BlobPage<Blob>>> {
    caller.device_or_passkey()?;
    let statement = "SELECT id, collection, size, record, key_version FROM blobs
                     WHERE account = $1 AND id > $2 AND erase_at IS NULL ORDER BY id LIMIT $3";
    page(&state, &caller, query, statement).await
}

pub async fn list_deleted(
    State(state): State<AppState>,
    caller: Caller,
    ApiQuery(query): ApiQuery<PageQuery>,
) -> AppResult<Json<BlobPage<DeletedBlob>>> {
    caller.device_or_passkey()?;
    let statement = "SELECT id, collection, size, record, key_version, erase_at
                     FROM blobs WHERE account = $1 AND id > $2 AND erase_at IS NOT NULL ORDER BY id LIMIT $3";
    page(&state, &caller, query, statement).await
}

/// Makes a kept blob live again. The caller holds the account lock and has checked the quota if it
/// matters.
pub async fn make_live(db: &mut PgConnection, account: &str, id: &str) -> AppResult<bool> {
    let restored: Option<(i64,)> = sqlx::query_as(
        "UPDATE blobs SET erase_at = NULL, set_aside = FALSE
         WHERE account = $1 AND id = $2 AND erase_at IS NOT NULL RETURNING size",
    )
    .bind(account)
    .bind(id)
    .fetch_optional(&mut *db)
    .await?;
    if let Some((size,)) = restored {
        add_stored_bytes(db, account, size).await?;
    }
    Ok(restored.is_some())
}

/// The quota is not checked: a thief may have filled it. This only brings back what is stored
/// already.
pub async fn restore(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    caller.device_or_passkey()?;
    let (_slot, mut tx, _) = caller.write(&state).await?;
    if !make_live(&mut tx, &caller.account, &id).await? {
        // Safe to repeat.
        sqlx::query("SELECT 1 FROM blobs WHERE account = $1 AND id = $2")
            .bind(&caller.account)
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(AppError::not_found)?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}
