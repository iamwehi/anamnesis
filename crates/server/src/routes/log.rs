//! The append-only version log.
use crate::{
    auth::{Caller, LockedAccount, Principal},
    error::{AppError, AppResult},
    gate::Lane,
    maintenance,
    routes::deleted_blobs,
    state::AppState,
    util::{
        ApiJson, ApiQuery, DAY, b64_decode, b64_encode, check_collection, check_id, now_ms,
        valid_collection, valid_id,
    },
};
use anamnesis_crypto::{chain_hash, item_digest, verify_tombstone, verify_version};
use anamnesis_protocol::*;
use axum::{
    Json,
    extract::{FromRequest, Request, State},
};
use serde::Deserialize;
use sqlx::{FromRow, PgConnection};
use std::collections::HashMap;

pub const MAX_PUSH: usize = 100;
/// One version's ciphertext. Files go to blobs.
pub const MAX_CIPHERTEXT: usize = 1024 * 1024;
const MAX_PULL_ENTRIES: i64 = 1000;
/// A page stops here, but always holds at least one entry.
const MAX_PULL_BYTES: i64 = 8 * 1024 * 1024;

/// A version that passed every check that needs no lock.
struct Checked {
    sealed: SealedVersion,
    ciphertext: Vec<u8>,
    digest: String,
}

fn check_version(
    account: &str,
    author: &Principal,
    sealed: SealedVersion,
) -> Result<Checked, &'static str> {
    if sealed.account != account {
        return Err("wrong_account");
    }
    if sealed.author != author.id {
        return Err("wrong_author");
    }
    if ![&sealed.record, &sealed.version_id]
        .into_iter()
        .chain(&sealed.previous)
        .all(|id| valid_id(id))
        || !valid_collection(&sealed.collection)
    {
        return Err("malformed");
    }
    if !author.may_push(&sealed.collection) {
        return Err("not_granted");
    }
    let ciphertext = b64_decode(&sealed.ciphertext).map_err(|_| "malformed")?;
    if ciphertext.len() > MAX_CIPHERTEXT {
        return Err("too_large");
    }
    if b64_decode(&sealed.signature).map_or(true, |s| s.len() != 64) {
        return Err("malformed");
    }
    verify_version(&sealed, &author.sign_public).map_err(|_| "bad_signature")?;
    let item = LogItem::Version { sealed };
    let digest = item_digest(&item).map_err(|_| "malformed")?;
    let LogItem::Version { sealed } = item else {
        return Err("malformed");
    };
    Ok(Checked {
        sealed,
        ciphertext,
        digest,
    })
}

pub async fn push(
    State(state): State<AppState>,
    caller: Caller,
    request: Request,
) -> AppResult<Json<PushResponse>> {
    let author = caller.device_or_agent()?.clone();
    let _body_slot = caller.wait(Lane::Push).await?;
    let ApiJson(body) = ApiJson::<PushRequest>::from_request(request, &state).await?;
    if body.versions.len() > MAX_PUSH {
        return Err(AppError::bad_request(
            "too_many_versions",
            "send at most 100 versions at once",
        ));
    }
    let account = caller.account.clone();
    // Up to 32 MB to decode and hash, which would hold up other requests on this thread.
    let checked: Vec<_> = tokio::task::spawn_blocking(move || {
        body.versions
            .into_iter()
            .map(|sealed| {
                (
                    sealed.version_id.clone(),
                    check_version(&account, &author, sealed),
                )
            })
            .collect()
    })
    .await
    .map_err(|_| AppError::internal())?;

    let (_slot, mut tx, mut account) = caller.write(&state).await?;
    let current_keys: Vec<(String, i64)> =
        sqlx::query_as("SELECT collection, max(key_version) FROM account_keys WHERE account = $1 GROUP BY collection")
            .bind(&caller.account)
            .fetch_all(&mut *tx)
            .await?;
    let current_keys = current_keys.into_iter().collect();
    let mut today = Today::load(&mut tx, &state, &caller).await?;
    let mut results = Vec::with_capacity(checked.len());
    for (version_id, version) in checked {
        let outcome = match version {
            Ok(version) => {
                append_version(
                    &mut tx,
                    &mut account,
                    &current_keys,
                    version,
                    state.config.account_storage_bytes,
                    &mut today,
                )
                .await?
            }
            Err(reason) => refused(reason),
        };
        results.push(PushResult {
            version_id,
            outcome,
        });
    }
    save_position(&mut tx, &caller.account, &account).await?;
    today.save(&mut tx, &caller.account).await?;
    tx.commit().await?;
    Ok(Json(PushResponse { results }))
}

/// What the caller may still add to the log today (UTC). A device has its own allowance. All agents
/// share one, because a stolen device can connect any number of them.
///
/// Permanent deletions do not count: there is at most one for each record, and the owner needs them
/// to clear up.
struct Today {
    whose: String,
    start: i64,
    left: (i64, i64),
    used: (i64, i64),
}
impl Today {
    async fn load(db: &mut PgConnection, state: &AppState, caller: &Caller) -> AppResult<Self> {
        let whose = match caller.device() {
            Ok(device) => device.id.clone(),
            Err(_) => "agents".to_owned(),
        };
        let now = now_ms();
        let start = now - now.rem_euclid(DAY);
        let (entries, bytes): (i64, i64) = sqlx::query_as(
            "SELECT coalesce(max(count) FILTER (WHERE kind = 'log_entries:' || $3), 0),
                    coalesce(max(count) FILTER (WHERE kind = 'log_bytes:' || $3), 0)
             FROM usage WHERE account = $1 AND window_start = $2",
        )
        .bind(&caller.account)
        .bind(start)
        .bind(&whose)
        .fetch_one(db)
        .await?;
        let limits = &state.config.limits;
        Ok(Self {
            whose,
            start,
            left: (
                i64::from(limits.log_entries_per_day) - entries,
                i64::from(limits.log_bytes_per_day) - bytes,
            ),
            used: (0, 0),
        })
    }
    fn take(&mut self, bytes: i64) -> bool {
        let fits = self.used.0 < self.left.0 && self.used.1 + bytes <= self.left.1;
        if fits {
            self.used.0 += 1;
            self.used.1 += bytes;
        }
        fits
    }
    async fn save(self, db: &mut PgConnection, account: &str) -> AppResult<()> {
        if self.used.0 == 0 {
            return Ok(());
        }
        sqlx::query(
            "INSERT INTO usage (account, kind, window_start, count)
             VALUES ($1, 'log_entries:' || $3, $2, $4), ($1, 'log_bytes:' || $3, $2, $5)
             ON CONFLICT (account, kind, window_start) DO UPDATE SET count = usage.count + excluded.count",
        )
        .bind(account)
        .bind(self.start)
        .bind(self.whose)
        .bind(self.used.0)
        .bind(self.used.1)
        .execute(db)
        .await?;
        Ok(())
    }
}

fn refused(reason: &str) -> PushOutcome {
    PushOutcome::Refused {
        reason: reason.to_owned(),
    }
}
fn to_u64(seq: i64) -> AppResult<u64> {
    u64::try_from(seq).map_err(|_| AppError::internal())
}

/// Compare-and-swap on the record's current version. Runs under the account lock.
async fn append_version(
    db: &mut PgConnection,
    account: &mut LockedAccount,
    current_keys: &HashMap<String, i64>,
    version: Checked,
    storage_limit: i64,
    today: &mut Today,
) -> AppResult<PushOutcome> {
    let Checked {
        sealed,
        ciphertext,
        digest,
    } = version;
    let known: Option<(i64, String)> =
        sqlx::query_as("SELECT seq, digest FROM log WHERE account = $1 AND version_id = $2")
            .bind(&sealed.account)
            .bind(&sealed.version_id)
            .fetch_optional(&mut *db)
            .await?;
    if let Some((seq, known_digest)) = known {
        // The digest outlives a purge, so a late retry still gets the right answer.
        return Ok(if known_digest == digest {
            PushOutcome::Duplicate { seq: to_u64(seq)? }
        } else {
            refused("version_id_in_use")
        });
    }
    // Whoever was revoked may still hold an older key, so nothing new is written under it.
    if current_keys.get(&sealed.collection) != Some(&i64::from(sealed.key_version)) {
        return Ok(refused("stale_key"));
    }
    let current: Option<(String, i64, String, bool)> =
        sqlx::query_as("SELECT collection, version, version_id, deleted FROM records WHERE account = $1 AND record = $2")
            .bind(&sealed.account)
            .bind(&sealed.record)
            .fetch_optional(&mut *db)
            .await?;
    let expected_version = match current {
        Some((collection, ..)) if collection != sealed.collection => {
            return Ok(refused("wrong_collection"));
        }
        Some((_, _, _, true)) => return Ok(refused("deleted")),
        Some((_, _, current, _)) if sealed.previous.as_ref() != Some(&current) => {
            return Ok(PushOutcome::Conflict { current });
        }
        Some((_, version, _, _)) => version + 1,
        None if sealed.previous.is_some() => return Ok(refused("unknown_previous")),
        None => 1,
    };
    if i64::from(sealed.version) != expected_version {
        return Ok(refused("wrong_version_number"));
    }
    let size = i64::try_from(ciphertext.len()).map_err(|_| AppError::internal())?;
    if account.stored_bytes + size > storage_limit {
        return Ok(refused("storage_full"));
    }
    if !today.take(size) {
        return Ok(refused("daily_limit"));
    }
    account.stored_bytes += size;
    let (seq, hash) = next_position(account, &digest)?;
    sqlx::query(
        "INSERT INTO log (account, seq, hash, digest, uploaded_at, kind, collection, record, version_id, version,
                          previous, key_version, author, ciphertext, signature)
         VALUES ($1, $2, $3, $4, $5, 'version', $6, $7, $8, $9, $10, $11, $12, $13, $14)",
    )
    .bind(&sealed.account)
    .bind(seq)
    .bind(hash)
    .bind(digest)
    .bind(now_ms())
    .bind(&sealed.collection)
    .bind(&sealed.record)
    .bind(&sealed.version_id)
    .bind(i64::from(sealed.version))
    .bind(&sealed.previous)
    .bind(i64::from(sealed.key_version))
    .bind(&sealed.author)
    .bind(ciphertext)
    .bind(&sealed.signature)
    .execute(&mut *db)
    .await?;
    sqlx::query(
        "INSERT INTO records (account, record, collection, version, version_id) VALUES ($1, $2, $3, $4, $5)
         ON CONFLICT (account, record) DO UPDATE SET version = excluded.version, version_id = excluded.version_id",
    )
    .bind(&sealed.account)
    .bind(&sealed.record)
    .bind(&sealed.collection)
    .bind(i64::from(sealed.version))
    .bind(&sealed.version_id)
    .execute(&mut *db)
    .await?;
    Ok(PushOutcome::Accepted { seq: to_u64(seq)? })
}

/// Moves the locked account to its next log position.
fn next_position(account: &mut LockedAccount, digest: &str) -> AppResult<(i64, String)> {
    let hash = chain_hash(account.log_hash.as_deref(), digest).map_err(|_| AppError::internal())?;
    account.log_seq += 1;
    account.log_hash = Some(hash.clone());
    Ok((account.log_seq, hash))
}
async fn save_position(db: &mut PgConnection, id: &str, account: &LockedAccount) -> AppResult<()> {
    sqlx::query("UPDATE accounts SET log_seq = $2, log_hash = $3, stored_bytes = $4 WHERE id = $1")
        .bind(id)
        .bind(account.log_seq)
        .bind(&account.log_hash)
        .bind(account.stored_bytes)
        .execute(db)
        .await?;
    Ok(())
}

#[derive(Deserialize)]
pub struct PullQuery {
    #[serde(default)]
    after: u64,
    limit: Option<u32>,
}

#[derive(FromRow)]
struct LogRow {
    account: String,
    seq: i64,
    hash: String,
    uploaded_at: i64,
    kind: String,
    collection: String,
    record: String,
    version_id: Option<String>,
    version: Option<i64>,
    previous: Option<String>,
    key_version: Option<i64>,
    author: Option<String>,
    ciphertext: Option<Vec<u8>>,
    ciphertext_sha256: Option<Vec<u8>>,
    signature: Option<String>,
}
impl LogRow {
    fn into_entry(self) -> Option<LogEntry> {
        let item = match self.kind.as_str() {
            "version" => LogItem::Version {
                sealed: SealedVersion {
                    account: self.account,
                    collection: self.collection,
                    record: self.record,
                    version: self.version?.try_into().ok()?,
                    version_id: self.version_id?,
                    previous: self.previous,
                    key_version: self.key_version?.try_into().ok()?,
                    author: self.author?,
                    ciphertext: b64_encode(&self.ciphertext?),
                    signature: self.signature?,
                },
            },
            "deleted" => LogItem::Deleted {
                tombstone: Tombstone {
                    account: self.account,
                    collection: self.collection,
                    record: self.record,
                    author: self.author?,
                    signature: self.signature?,
                },
            },
            _ => LogItem::Purged {
                purged: PurgedVersion {
                    account: self.account,
                    collection: self.collection,
                    record: self.record,
                    version: self.version?.try_into().ok()?,
                    version_id: self.version_id?,
                    previous: self.previous,
                    key_version: self.key_version?.try_into().ok()?,
                    author: self.author?,
                    ciphertext_sha256: b64_encode(&self.ciphertext_sha256?),
                    signature: self.signature?,
                },
            },
        };
        Some(LogEntry {
            seq: self.seq.try_into().ok()?,
            hash: self.hash,
            uploaded_at: self.uploaded_at,
            item,
        })
    }
}

pub async fn pull(
    State(state): State<AppState>,
    caller: Caller,
    ApiQuery(query): ApiQuery<PullQuery>,
) -> AppResult<Json<PullResponse>> {
    // A passkey session checks the whole log before it signs everyone else out.
    let collections = match caller.passkey() {
        Ok(_) => None,
        Err(_) => caller.device_or_agent()?.readable_collections(),
    };
    let after = i64::try_from(query.after).unwrap_or(i64::MAX);
    let limit = i64::from(query.limit.unwrap_or(500)).clamp(1, MAX_PULL_ENTRIES);

    let (_slot, mut tx) = caller.read(&state).await?;
    // Sizes first, so that a page of large versions is never loaded in full.
    let sizes: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT seq, coalesce(octet_length(ciphertext), 0)::bigint FROM log
         WHERE account = $1 AND seq > $2 AND ($3::text[] IS NULL OR collection = ANY($3)) ORDER BY seq LIMIT $4",
    )
    .bind(&caller.account)
    .bind(after)
    .bind(&collections)
    .bind(limit + 1)
    .fetch_all(&mut *tx)
    .await?;
    let mut last = after;
    let mut taken = 0;
    let mut bytes = 0;
    for (seq, size) in sizes
        .iter()
        .take(usize::try_from(limit).unwrap_or(usize::MAX))
    {
        bytes += size;
        if taken > 0 && bytes > MAX_PULL_BYTES {
            break;
        }
        last = *seq;
        taken += 1;
    }
    let rows: Vec<LogRow> = sqlx::query_as(
        "SELECT account, seq, hash, uploaded_at, kind, collection, record, version_id, version, previous,
                key_version, author, ciphertext, ciphertext_sha256, signature
         FROM log WHERE account = $1 AND seq > $2 AND seq <= $4 AND ($3::text[] IS NULL OR collection = ANY($3))
         ORDER BY seq",
    )
    .bind(&caller.account)
    .bind(after)
    .bind(&collections)
    .bind(last)
    .fetch_all(&mut *tx)
    .await?;
    let entries = rows
        .into_iter()
        .map(LogRow::into_entry)
        .collect::<Option<Vec<_>>>()
        .ok_or_else(AppError::internal)?;
    Ok(Json(PullResponse {
        entries,
        has_more: sizes.len() > taken,
    }))
}

/// Permanent deletion: every version's ciphertext and every file goes, the chain stays checkable.
pub async fn delete_record(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(tombstone): ApiJson<Tombstone>,
) -> AppResult<Json<LogEntry>> {
    let author = caller.device()?;
    let bad = |message| AppError::bad_request("bad_tombstone", message);
    check_id(&tombstone.record)?;
    check_collection(&tombstone.collection)?;
    if tombstone.account != caller.account || tombstone.author != author.id {
        return Err(bad(
            "the tombstone is for another account or by another device",
        ));
    }
    if b64_decode(&tombstone.signature)?.len() != 64 {
        return Err(bad("the signature is malformed"));
    }
    verify_tombstone(&tombstone, &author.sign_public)
        .map_err(|_| bad("the signature is not valid"))?;

    let (slot, mut tx, mut account) = caller.write(&state).await?;
    let (deleted,): (bool,) = sqlx::query_as(
        "SELECT deleted FROM records WHERE account = $1 AND record = $2 AND collection = $3",
    )
    .bind(&caller.account)
    .bind(&tombstone.record)
    .bind(&tombstone.collection)
    .fetch_optional(&mut *tx)
    .await?
    .ok_or_else(AppError::not_found)?;
    if !deleted {
        let (freed,): (i64,) = sqlx::query_as(
            "SELECT coalesce(sum(octet_length(ciphertext)), 0)::bigint FROM log WHERE account = $1 AND record = $2",
        )
        .bind(&caller.account)
        .bind(&tombstone.record)
        .fetch_one(&mut *tx)
        .await?;
        sqlx::query(
            "UPDATE log SET kind = 'purged', ciphertext_sha256 = sha256(ciphertext), ciphertext = NULL
             WHERE account = $1 AND record = $2 AND kind = 'version'",
        )
        .bind(&caller.account)
        .bind(&tombstone.record)
        .execute(&mut *tx)
        .await?;
        sqlx::query("UPDATE records SET deleted = TRUE WHERE account = $1 AND record = $2")
            .bind(&caller.account)
            .bind(&tombstone.record)
            .execute(&mut *tx)
            .await?;
        let files =
            deleted_blobs::erase_record(&mut tx, &caller.account, &tombstone.record).await?;
        account.stored_bytes -= freed + files;
        let digest = item_digest(&LogItem::Deleted {
            tombstone: tombstone.clone(),
        })
        .map_err(|_| bad("the tombstone is malformed"))?;
        let (seq, hash) = next_position(&mut account, &digest)?;
        sqlx::query(
            "INSERT INTO log (account, seq, hash, digest, uploaded_at, kind, collection, record, author, signature)
             VALUES ($1, $2, $3, $4, $5, 'deleted', $6, $7, $8, $9)",
        )
        .bind(&caller.account)
        .bind(seq)
        .bind(hash)
        .bind(digest)
        .bind(now_ms())
        .bind(&tombstone.collection)
        .bind(&tombstone.record)
        .bind(&tombstone.author)
        .bind(&tombstone.signature)
        .execute(&mut *tx)
        .await?;
        save_position(&mut tx, &caller.account, &account).await?;
    }
    // A repeated deletion, even from another device, returns the tombstone that counts. Earlier ones
    // became void at a sign-out.
    let row: LogRow = sqlx::query_as(
        "SELECT account, seq, hash, uploaded_at, kind, collection, record, version_id, version, previous,
                key_version, author, ciphertext, ciphertext_sha256, signature
         FROM log WHERE account = $1 AND record = $2 AND kind = 'deleted' ORDER BY seq DESC LIMIT 1",
    )
    .bind(&caller.account)
    .bind(&tombstone.record)
    .fetch_one(&mut *tx)
    .await?;
    let entry = row.into_entry().ok_or_else(AppError::internal)?;
    tx.commit().await?;
    drop(slot);
    maintenance::collect_garbage(&state).await;
    Ok(Json(entry))
}
