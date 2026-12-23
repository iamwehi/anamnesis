//! Encrypted files. A blob never changes: a new content needs a new ID.
use crate::{
    auth::Caller,
    error::{AppError, AppResult},
    gate::Lane,
    maintenance,
    state::AppState,
    util::{ApiQuery, MINUTE, check_collection, check_id, now_ms, random_id},
};
use axum::{
    body::{Body, HttpBody},
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use object_store::{ObjectStoreExt, buffered::BufWriter, path::Path as ObjectPath};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;

pub const MAX_BLOB: i64 = 64 * 1024 * 1024;
/// Longer than the route's time limit. After this an upload is over, however it ended.
const UPLOAD_ENDS: i64 = 30 * MINUTE;
const PART: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
pub struct BlobQuery {
    collection: String,
}

fn store_failed(error: impl std::fmt::Display) -> AppError {
    // Object keys are random, and the store's messages hold no content.
    tracing::error!(%error, "blob store error");
    AppError::internal()
}

pub async fn put(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    ApiQuery(query): ApiQuery<BlobQuery>,
    body: Body,
) -> AppResult<StatusCode> {
    caller.device()?;
    check_id(&id)?;
    check_collection(&query.collection)?;
    // From Content-Length; hyper then holds the client to it.
    let size = body.size_hint().exact().ok_or_else(|| {
        AppError::new(
            StatusCode::LENGTH_REQUIRED,
            "length_required",
            "send the blob's size in Content-Length",
        )
    })?;
    let size = i64::try_from(size).map_err(|_| AppError::too_large())?;
    if size == 0 {
        return Err(AppError::bad_request("empty_body", "the blob is empty"));
    }
    if size > MAX_BLOB {
        return Err(AppError::too_large());
    }

    let _upload = caller.wait(Lane::Upload).await?;
    let key = random_id();
    reserve(&state, &caller, &id, &key, size).await?;
    let stored = upload(&state, &key, size, body).await;
    let result = match stored {
        Ok(sha256) => commit(&state, &caller, &id, &query.collection, &key, size, &sha256).await,
        Err(error) => Err(error),
    };
    if !matches!(result, Ok(true)) {
        // Failed, or the same blob was there already.
        let slot = caller.wait(Lane::Write).await?;
        sqlx::query("UPDATE blob_garbage SET delete_after = 0 WHERE object_key = $1")
            .bind(&key)
            .execute(&state.db)
            .await?;
        drop(slot);
        maintenance::collect_garbage(&state).await;
    }
    result.map(|_| StatusCode::NO_CONTENT)
}

fn storage_full() -> AppError {
    AppError::new(
        StatusCode::INSUFFICIENT_STORAGE,
        "storage_full",
        "the account's storage is full",
    )
}
fn blob_exists() -> AppError {
    AppError::conflict("blob_exists", "this blob ID holds other content")
}

/// Checks the quota before anything is uploaded, with the uploads under way on all instances.
/// The object is listed as garbage until its blob row commits, so nothing is left behind if this
/// stops half-way.
async fn reserve(
    state: &AppState,
    caller: &Caller,
    id: &str,
    key: &str,
    size: i64,
) -> AppResult<()> {
    let (_slot, mut tx, account) = caller.write(state).await?;
    let now = now_ms();
    let (existing, reserved): (Option<i64>, i64) = sqlx::query_as(
        "SELECT (SELECT size FROM blobs WHERE account = $1 AND id = $2),
                (SELECT coalesce(sum(size), 0)::bigint FROM blob_garbage WHERE account = $1 AND delete_after > $3)",
    )
    .bind(&caller.account)
    .bind(id)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    if existing.is_some_and(|existing| existing != size) {
        return Err(blob_exists());
    }
    // A repeated upload needs no room of its own, but still counts towards those under way.
    let added = if existing.is_some() { 0 } else { size };
    if account.stored_bytes + reserved + added > state.config.account_storage_bytes {
        return Err(storage_full());
    }
    sqlx::query("INSERT INTO blob_garbage (object_key, delete_after, account, size) VALUES ($1, $2, $3, $4)")
        .bind(key)
        .bind(now + UPLOAD_ENDS)
        .bind(&caller.account)
        .bind(size)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(())
}

/// Returns the SHA-256.
async fn upload(state: &AppState, key: &str, size: i64, body: Body) -> AppResult<Vec<u8>> {
    let mut writer = BufWriter::with_capacity(state.blobs.clone(), ObjectPath::from(key), PART);
    let mut left = size;
    let mut hasher = Sha256::new();
    let mut stream = body.into_data_stream();
    let failure = loop {
        let chunk = match stream.next().await {
            None if left == 0 => {
                writer.shutdown().await.map_err(store_failed)?;
                return Ok(hasher.finalize().to_vec());
            }
            None | Some(Err(_)) => {
                break AppError::bad_request("bad_body", "the request body could not be read");
            }
            Some(Ok(chunk)) => chunk,
        };
        left -= i64::try_from(chunk.len()).unwrap_or(MAX_BLOB + 1);
        if left < 0 {
            break AppError::too_large();
        }
        hasher.update(&chunk);
        if let Err(error) = writer.put(chunk).await {
            break store_failed(error);
        }
    };
    let _ = writer.abort().await;
    Err(failure)
}

/// True if the new object is now in use.
async fn commit(
    state: &AppState,
    caller: &Caller,
    id: &str,
    collection: &str,
    key: &str,
    size: i64,
    sha256: &[u8],
) -> AppResult<bool> {
    let (_slot, mut tx, account) = caller.write(state).await?;
    let known: Option<(bool,)> = sqlx::query_as(
        "SELECT collection = $3 AND sha256 = $4 FROM blobs WHERE account = $1 AND id = $2",
    )
    .bind(&caller.account)
    .bind(id)
    .bind(collection)
    .bind(sha256)
    .fetch_optional(&mut *tx)
    .await?;
    match known {
        Some((true,)) => return Ok(false),
        Some((false,)) => {
            return Err(blob_exists());
        }
        None => {}
    }
    if account.stored_bytes + size > state.config.account_storage_bytes {
        return Err(storage_full());
    }
    let listed = sqlx::query("DELETE FROM blob_garbage WHERE object_key = $1")
        .bind(key)
        .execute(&mut *tx)
        .await?;
    if listed.rows_affected() == 0 {
        // The upload took too long and the object was collected.
        return Err(AppError::new(
            StatusCode::REQUEST_TIMEOUT,
            "timeout",
            "the upload took too long",
        ));
    }
    sqlx::query(
        "INSERT INTO blobs (account, id, collection, size, sha256, object_key, created_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7)",
    )
    .bind(&caller.account)
    .bind(id)
    .bind(collection)
    .bind(size)
    .bind(sha256)
    .bind(key)
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    add_stored_bytes(&mut tx, &caller.account, size).await?;
    tx.commit().await?;
    Ok(true)
}

async fn add_stored_bytes(db: &mut sqlx::PgConnection, account: &str, bytes: i64) -> AppResult<()> {
    sqlx::query("UPDATE accounts SET stored_bytes = stored_bytes + $2 WHERE id = $1")
        .bind(account)
        .bind(bytes)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn get(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    ApiQuery(query): ApiQuery<BlobQuery>,
) -> AppResult<Response> {
    if !caller.device_or_agent()?.may_read(&query.collection) {
        return Err(AppError::forbidden(
            "not_granted",
            "this collection was not granted",
        ));
    }
    let (slot, mut tx) = caller.read(&state).await?;
    let (key, size): (String, i64) = sqlx::query_as(
        "SELECT object_key, size FROM blobs WHERE account = $1 AND id = $2 AND collection = $3",
    )
    .bind(&caller.account)
    .bind(&id)
    .bind(&query.collection)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(AppError::not_found)?;
    drop((tx, slot));
    let slot = caller.wait(Lane::Download).await?;
    let object = match state.blobs.get(&ObjectPath::from(key)).await {
        Ok(object) => object,
        // Deleted between the two reads.
        Err(object_store::Error::NotFound { .. }) => return Err(AppError::not_found()),
        Err(error) => return Err(store_failed(error)),
    };
    let stream = object.into_stream().inspect(move |_| {
        let _held = &slot;
    });
    let headers = [
        (header::CONTENT_TYPE, "application/octet-stream".to_owned()),
        (header::CONTENT_LENGTH, size.to_string()),
    ];
    Ok((headers, Body::from_stream(stream)).into_response())
}

pub async fn delete(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    ApiQuery(query): ApiQuery<BlobQuery>,
) -> AppResult<StatusCode> {
    caller.device()?;
    let (slot, mut tx, _) = caller.write(&state).await?;
    let gone: Option<(String, i64)> = sqlx::query_as(
        "DELETE FROM blobs WHERE account = $1 AND id = $2 AND collection = $3 RETURNING object_key, size",
    )
    .bind(&caller.account)
    .bind(&id)
    .bind(&query.collection)
    .fetch_optional(&mut *tx)
    .await?;
    if let Some((key, size)) = gone {
        sqlx::query("INSERT INTO blob_garbage (object_key, delete_after) VALUES ($1, 0)")
            .bind(key)
            .execute(&mut *tx)
            .await?;
        add_stored_bytes(&mut tx, &caller.account, -size).await?;
    }
    tx.commit().await?;
    drop(slot);
    maintenance::collect_garbage(&state).await;
    Ok(StatusCode::NO_CONTENT)
}
