//! Encrypted files. A blob never changes: a new content needs a new ID. Only one under a lost key,
//! which nobody can open any more, is replaced when a device uploads it again.
use crate::{
    auth::Caller,
    error::{AppError, AppResult},
    gate::Lane,
    maintenance,
    routes::deleted_blobs,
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
use sqlx::{FromRow, PgConnection};
use tokio::io::AsyncWriteExt;

pub const MAX_BLOB: i64 = 64 * 1024 * 1024;
/// Longer than the route's time limit. After this an upload is over, however it ended.
const UPLOAD_ENDS: i64 = 30 * MINUTE;
/// Whoever signs everyone else out lists the files that stay, so the list must have an end.
const MAX_LIVE: i64 = 50_000;
const PART: usize = 8 * 1024 * 1024;

#[derive(Deserialize)]
pub struct BlobQuery {
    pub collection: String,
}
#[derive(Deserialize)]
pub struct PutQuery {
    collection: String,
    /// The document. When it is deleted for good, its files go too. The first upload settles it, so
    /// a thief cannot tie a file to another record later.
    record: Option<String>,
    /// Of the collection key that the file is sealed with. So a new device sees which files are under
    /// a key that nobody has any more. The server cannot check it.
    key_version: u32,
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
    ApiQuery(query): ApiQuery<PutQuery>,
    body: Body,
) -> AppResult<StatusCode> {
    caller.device()?;
    check_id(&id)?;
    check_collection(&query.collection)?;
    if let Some(record) = &query.record {
        check_id(record)?;
    }
    check_key_version(&state, &caller, &query).await?;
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
        Ok(sha256) => commit(&state, &caller, &id, &query, &key, size, &sha256).await,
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

async fn check_key_version(state: &AppState, caller: &Caller, query: &PutQuery) -> AppResult<()> {
    let (_slot, mut tx) = caller.read(state).await?;
    check_known_version(&mut tx, caller, query).await
}
/// A lost version has no account copy.
async fn check_known_version(
    db: &mut PgConnection,
    caller: &Caller,
    query: &PutQuery,
) -> AppResult<()> {
    sqlx::query(
        "SELECT 1 FROM account_keys WHERE account = $1 AND collection = $2 AND key_version = $3",
    )
    .bind(&caller.account)
    .bind(&query.collection)
    .bind(i64::from(query.key_version))
    .fetch_optional(db)
    .await?
    .map(|_| ())
    .ok_or_else(|| {
        AppError::bad_request("bad_key_version", "the collection has no such key version")
    })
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
    // A deleted one that is still kept needs room again. Its ID is taken all the same.
    let old = stored(&mut tx, &caller.account, id).await?;
    let (reserved, count): (i64, i64) = sqlx::query_as(
        "SELECT (SELECT coalesce(sum(size), 0)::bigint FROM blob_garbage WHERE account = $1 AND delete_after > $2),
                (SELECT count(*) FROM blobs WHERE account = $1 AND erase_at IS NULL)",
    )
    .bind(&caller.account)
    .bind(now)
    .fetch_one(&mut *tx)
    .await?;
    let live = old.as_ref().is_some_and(|old| old.live);
    let added = match &old {
        Some(old) if old.lost => size - if live { old.size } else { 0 },
        Some(old) if old.size != size => return Err(blob_exists()),
        // A repeated upload needs no room of its own, but still counts towards those under way.
        _ if live => 0,
        _ => size,
    };
    if account.stored_bytes + reserved + added > state.config.account_storage_bytes
        || (!live && count >= MAX_LIVE)
    {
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

#[derive(FromRow)]
struct Stored {
    collection: String,
    size: i64,
    sha256: Vec<u8>,
    live: bool,
    /// Under a key version that nobody can open, as its uploader said.
    lost: bool,
}
async fn stored(db: &mut PgConnection, account: &str, id: &str) -> AppResult<Option<Stored>> {
    let blob = sqlx::query_as(
        "SELECT collection, size, sha256, erase_at IS NULL AS live,
                NOT EXISTS (SELECT 1 FROM account_keys k WHERE k.account = b.account
                            AND k.collection = b.collection AND k.key_version = b.key_version) AS lost
         FROM blobs b WHERE account = $1 AND id = $2",
    )
    .bind(account)
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(blob)
}

/// True if the new object is now in use.
async fn commit(
    state: &AppState,
    caller: &Caller,
    id: &str,
    query: &PutQuery,
    key: &str,
    size: i64,
    sha256: &[u8],
) -> AppResult<bool> {
    let (_slot, mut tx, mut account) = caller.write(state).await?;
    let purged =
        sqlx::query("SELECT 1 FROM records WHERE account = $1 AND record = $2 AND deleted")
            .bind(&caller.account)
            .bind(&query.record)
            .fetch_optional(&mut *tx)
            .await?;
    if purged.is_some() {
        return Err(AppError::conflict(
            "record_deleted",
            "the file's document was deleted for good",
        ));
    }
    // The key can have been given up since the upload began.
    check_known_version(&mut tx, caller, query).await?;
    let mut old = stored(&mut tx, &caller.account, id).await?;
    if let Some(lost) = old.take_if(|old| old.lost) {
        sqlx::query(
            "WITH gone AS (DELETE FROM blobs WHERE account = $1 AND id = $2 RETURNING object_key)
             INSERT INTO blob_garbage (object_key, delete_after) SELECT object_key, 0 FROM gone",
        )
        .bind(&caller.account)
        .bind(id)
        .execute(&mut *tx)
        .await?;
        if lost.live {
            add_stored_bytes(&mut tx, &caller.account, -lost.size).await?;
            account.stored_bytes -= lost.size;
        }
    }
    if let Some(old) = &old {
        if old.collection != query.collection || old.sha256 != sha256 {
            return Err(blob_exists());
        }
        if old.live {
            return Ok(false);
        }
    }
    // Again, because parallel uploads each found room for themselves.
    let (count,): (i64,) =
        sqlx::query_as("SELECT count(*) FROM blobs WHERE account = $1 AND erase_at IS NULL")
            .bind(&caller.account)
            .fetch_one(&mut *tx)
            .await?;
    if account.stored_bytes + size > state.config.account_storage_bytes || count >= MAX_LIVE {
        return Err(storage_full());
    }
    if old.is_some() {
        // The same file, deleted but still kept. The new object is not needed.
        deleted_blobs::make_live(&mut tx, &caller.account, id).await?;
        tx.commit().await?;
        return Ok(false);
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
        "INSERT INTO blobs (account, id, collection, size, sha256, object_key, record, key_version)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(&caller.account)
    .bind(id)
    .bind(&query.collection)
    .bind(size)
    .bind(sha256)
    .bind(key)
    .bind(&query.record)
    .bind(i64::from(query.key_version))
    .execute(&mut *tx)
    .await?;
    add_stored_bytes(&mut tx, &caller.account, size).await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn add_stored_bytes(db: &mut PgConnection, account: &str, bytes: i64) -> AppResult<()> {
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
    // A passkey session can read everything else too.
    if caller.passkey().is_err() && !caller.device_or_agent()?.may_read(&query.collection) {
        return Err(AppError::forbidden(
            "not_granted",
            "this collection was not granted",
        ));
    }
    let (slot, mut tx) = caller.read(&state).await?;
    let (key, size): (String, i64) = sqlx::query_as(
        "SELECT object_key, size FROM blobs WHERE account = $1 AND id = $2 AND collection = $3 AND erase_at IS NULL",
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
