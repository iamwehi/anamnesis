//! Pairing a new device or agent with an account by a short code.
use crate::{
    auth::Caller,
    error::{AppError, AppResult},
    rate::count_use,
    routes::account::{apply_update, check_cert, not_set_up, recovery_fixed},
    state::AppState,
    util::{
        ApiJson, ApiQuery, DAY, HOUR, MINUTE, check_b64, check_name, now_ms, random_id,
        random_token, sha256,
    },
};
use anamnesis_crypto::{PAIRING_PREFIX_LEN, pairing_code, pairing_prefix};
use anamnesis_protocol::*;
use axum::{
    Json,
    extract::{Path, Request, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use sqlx_core::types::Json as DbJson;
use subtle::ConstantTimeEq;

const LIFETIME: i64 = 10 * MINUTE;
/// How long the new principal can still fetch an approval.
pub const KEPT_AFTER_EXPIRY: i64 = HOUR;

pub async fn create(
    State(state): State<AppState>,
    ApiJson(request): ApiJson<PairingRequest>,
) -> AppResult<Json<PairingCreated>> {
    if request.kind == PrincipalKind::Recovery {
        return Err(AppError::bad_request(
            "bad_kind",
            "only a device or an agent can pair",
        ));
    }
    check_name(&request.name)?;
    check_b64(&request.sign_public, 32..=32)?;
    check_b64(&request.kem_public, 32..=32)?;
    let code = pairing_code(request.kind, &request.sign_public, &request.kem_public);
    if pairing_prefix(&code).as_ref() != Some(&request.code_prefix) {
        return Err(AppError::bad_request(
            "bad_code",
            "the code does not match the keys",
        ));
    }
    let poll_secret = random_token();
    let created = PairingCreated {
        pairing: random_id(),
        expires_at: now_ms() + LIFETIME,
        poll_secret,
    };
    sqlx::query("INSERT INTO pairings (id, code_prefix, request, poll_hash, expires_at) VALUES ($1, $2, $3, $4, $5)")
        .bind(&created.pairing)
        .bind(&request.code_prefix)
        .bind(DbJson(&request))
        .bind(sha256(&created.poll_secret))
        .bind(created.expires_at)
        .execute(&state.db)
        .await?;
    Ok(Json(created))
}

pub async fn poll(
    State(state): State<AppState>,
    Path(id): Path<String>,
    headers: HeaderMap,
) -> AppResult<Json<PairingStatus>> {
    let secret = headers
        .get("x-poll-secret")
        .map(|v| v.as_bytes())
        .unwrap_or_default();
    type Row = (Vec<u8>, i64, String, Option<DbJson<PairingApproval>>);
    let row: Option<Row> = sqlx::query_as(
        "SELECT poll_hash, expires_at, status, approval FROM pairings WHERE id = $1",
    )
    .bind(&id)
    .fetch_optional(&state.db)
    .await?;
    // A wrong secret and an unknown pairing look the same.
    let (_, expires_at, status, approval) = row
        .filter(|row| bool::from(sha256(secret).ct_eq(&row.0)))
        .ok_or_else(AppError::not_found)?;
    Ok(Json(match (status.as_str(), approval) {
        ("approved", Some(approval)) => PairingStatus::Approved {
            approval: approval.0,
        },
        ("declined", _) => PairingStatus::Declined,
        _ if expires_at <= now_ms() => PairingStatus::Expired,
        _ => PairingStatus::Waiting,
    }))
}

#[derive(Deserialize)]
pub struct PrefixQuery {
    prefix: String,
}
#[derive(Serialize)]
pub struct FoundPairing {
    pairing: Id,
    request: PairingRequest,
}

pub async fn find(
    State(state): State<AppState>,
    caller: Caller,
    ApiQuery(query): ApiQuery<PrefixQuery>,
) -> AppResult<Json<Vec<FoundPairing>>> {
    caller.device()?;
    // The same 6 characters that `pairing_prefix` gives: upper case, no hyphen.
    let prefix = query.prefix;
    if prefix.len() != PAIRING_PREFIX_LEN || !prefix.bytes().all(|b| b.is_ascii_alphanumeric()) {
        return Err(AppError::bad_request(
            "bad_code",
            "send the first 6 characters of the code",
        ));
    }
    let limits = &state.config.limits;
    count_use(
        &state,
        &caller,
        "pairing_minute",
        MINUTE,
        limits.pairing_lookup_per_minute,
    )
    .await?;
    count_use(
        &state,
        &caller,
        "pairing_day",
        DAY,
        limits.pairing_lookup_per_day,
    )
    .await?;
    let (_slot, mut tx) = caller.read(&state).await?;
    let found: Vec<(String, DbJson<PairingRequest>)> = sqlx::query_as(
        "SELECT id, request FROM pairings WHERE code_prefix = $1 AND status = 'waiting' AND expires_at > $2
         ORDER BY expires_at DESC LIMIT 20",
    )
    .bind(prefix)
    .bind(now_ms())
    .fetch_all(&mut *tx)
    .await?;
    Ok(Json(
        found
            .into_iter()
            .map(|(pairing, request)| FoundPairing {
                pairing,
                request: request.0,
            })
            .collect(),
    ))
}

pub async fn approve(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
    request: Request,
) -> AppResult<StatusCode> {
    caller.device()?;
    let (_slots, approval): (_, PairingApproval) = caller.change(&state, request).await?;
    let (_slot, mut tx, account) = caller.write(&state).await?;
    let sign_public = account.sign_public.ok_or_else(not_set_up)?;
    if approval.account_sign_public != sign_public {
        return Err(AppError::bad_request(
            "wrong_account",
            "the approval is for another account",
        ));
    }
    type Row = (
        DbJson<PairingRequest>,
        String,
        i64,
        Option<String>,
        Option<DbJson<PairingApproval>>,
    );
    let (request, status, expires_at, approved_by, earlier): Row =
        sqlx::query_as("SELECT request, status, expires_at, account, approval FROM pairings WHERE id = $1 FOR UPDATE")
            .bind(&id)
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(AppError::not_found)?;
    // The very same approval again, after a lost reply.
    if status == "approved"
        && approved_by.as_ref() == Some(&caller.account)
        && earlier.is_some_and(|e| e.0 == approval)
    {
        return Ok(StatusCode::NO_CONTENT);
    }
    if status != "waiting" || expires_at <= now_ms() {
        return Err(AppError::conflict(
            "pairing_closed",
            "this pairing was answered or has expired",
        ));
    }
    let cert = check_cert(&caller.account, &sign_public, &approval.cert)?;
    if cert.kind == PrincipalKind::Recovery {
        return Err(recovery_fixed());
    }
    if cert.kind != request.kind
        || cert.sign_public != request.sign_public
        || cert.kem_public != request.kem_public
    {
        return Err(AppError::bad_request(
            "wrong_keys",
            "the certificate does not match the pairing request",
        ));
    }
    if approval
        .wrapped_keys
        .iter()
        .any(|key| key.principal != cert.principal)
    {
        return Err(AppError::bad_request(
            "wrong_principal",
            "the wrapped keys are for another principal",
        ));
    }
    let update = AccountUpdate {
        certs: vec![approval.cert.clone()],
        revocations: vec![],
        wrapped_keys: approval.wrapped_keys.clone(),
        prf_wraps: vec![],
        manifest: approval.manifest.clone(),
    };
    apply_update(
        &mut tx,
        &caller.account,
        &sign_public,
        account.manifest.as_ref(),
        &update,
    )
    .await?;
    sqlx::query(
        "UPDATE pairings SET status = 'approved', account = $2, approval = $3 WHERE id = $1",
    )
    .bind(&id)
    .bind(&caller.account)
    .bind(DbJson(&approval))
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn decline(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    caller.device()?;
    let (_slot, mut tx, _) = caller.write(&state).await?;
    let declined = sqlx::query(
        "UPDATE pairings SET status = 'declined', account = $2
         WHERE id = $1 AND ((status = 'waiting' AND expires_at > $3) OR (status = 'declined' AND account = $2))",
    )
    .bind(&id)
    .bind(&caller.account)
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    if declined.rows_affected() == 0 {
        return Err(AppError::conflict(
            "pairing_closed",
            "this pairing was answered or has expired",
        ));
    }
    Ok(StatusCode::NO_CONTENT)
}
