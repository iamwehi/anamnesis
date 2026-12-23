//! Passkey sign-up and sign-in. No email or user name is asked for.
use crate::{
    auth::{By, Caller, check_open, lock_for_sign_in, new_session},
    error::{AppError, AppResult},
    gate::Lane,
    state::AppState,
    util::{ApiJson, MINUTE, b64_decode, b64_encode, check_name, now_ms, random_id},
};
use anamnesis_protocol::{NewPasskey, PasskeyFinish, PasskeyInfo, PasskeyStart, Session};
use axum::{
    Json,
    extract::{Path, State},
    http::StatusCode,
};
use serde_json::{Value, json};
use sqlx::{PgConnection, PgExecutor};
use uuid::Uuid;
use webauthn_rs::prelude::{
    DiscoverableAuthentication, Passkey, PasskeyRegistration, PublicKeyCredential,
    RegisterPublicKeyCredential,
};

const PRF_SALT: &[u8] = b"anamnesis/prf/v1";
const CEREMONY_LIFETIME: i64 = 10 * MINUTE;
/// For one account.
pub const MAX_PASSKEYS: usize = 20;

fn check_new(passkey: &NewPasskey) -> AppResult<()> {
    passkey.name.as_deref().map_or(Ok(()), check_name)?;
    refuse_prf_output(&passkey.credential)
}

/// The `publicKey` object itself, which is what Android's Credential Manager takes, with the PRF
/// extension added.
fn options(challenge: impl serde::Serialize) -> AppResult<Value> {
    let mut value = serde_json::to_value(challenge).map_err(|_| AppError::internal())?;
    let mut options = value
        .get_mut("publicKey")
        .map(Value::take)
        .ok_or_else(AppError::internal)?;
    options["extensions"] = json!({ "prf": { "eval": { "first": b64_encode(PRF_SALT) } } });
    Ok(options)
}

async fn save_ceremony(
    db: impl PgExecutor<'_>,
    kind: &str,
    account: Option<&str>,
    ceremony: impl serde::Serialize,
) -> AppResult<String> {
    let id = random_id();
    sqlx::query(
        "INSERT INTO ceremonies (id, kind, account, state, expires_at) VALUES ($1, $2, $3, $4, $5)",
    )
    .bind(&id)
    .bind(kind)
    .bind(account)
    .bind(serde_json::to_value(ceremony).map_err(|_| AppError::internal())?)
    .bind(now_ms() + CEREMONY_LIFETIME)
    .execute(db)
    .await?;
    Ok(id)
}

/// Deletes the ceremony before anything is checked, so each can be tried once.
async fn take_ceremony(
    state: &AppState,
    kind: &str,
    id: &str,
    account: Option<&str>,
) -> AppResult<(Option<String>, Value)> {
    sqlx::query_as(
        "DELETE FROM ceremonies WHERE id = $1 AND kind = $2 AND expires_at > $3
                    AND ($4::text IS NULL OR account = $4) RETURNING account, state",
    )
    .bind(id)
    .bind(kind)
    .bind(now_ms())
    .bind(account)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| {
        AppError::bad_request(
            "ceremony_expired",
            "this passkey request was used or has expired",
        )
    })
}

/// The PRF output unwraps the account key, so a client must never send it here.
fn refuse_prf_output(credential: &Value) -> AppResult<()> {
    let leaked = ["clientExtensionResults", "extensions"]
        .iter()
        .filter_map(|key| credential.get(key))
        .any(|results| {
            ["/prf/results", "/hmacGetSecret", "/hmac_get_secret"]
                .iter()
                .any(|path| results.pointer(path).is_some_and(|v| !v.is_null()))
        });
    if leaked {
        return Err(AppError::bad_request(
            "prf_output_sent",
            "remove the PRF results before sending the credential",
        ));
    }
    Ok(())
}

async fn start_registration(
    state: &AppState,
    db: impl PgExecutor<'_>,
    kind: &str,
    account: Uuid,
    existing: Vec<Vec<u8>>,
) -> AppResult<Json<PasskeyStart>> {
    // Shown by the phone's passkey picker. The suffix tells two accounts apart.
    let label = format!("Anamnesis {}", &account.simple().to_string()[..4]);
    let (challenge, ceremony) = state
        .webauthn
        .start_passkey_registration(account, &label, &label, Some(existing))
        .map_err(|_| AppError::internal())?;
    let mut options = options(challenge)?;
    options["authenticatorSelection"] = json!({ "residentKey": "required", "requireResidentKey": true, "userVerification": "required" });
    let id = save_ceremony(db, kind, Some(&account.to_string()), ceremony).await?;
    Ok(Json(PasskeyStart {
        ceremony: id,
        options,
    }))
}

fn passkey_refused() -> AppError {
    AppError::bad_request("passkey_refused", "the passkey could not be registered")
}

fn check_registration(state: &AppState, credential: Value, ceremony: Value) -> AppResult<Passkey> {
    let credential: RegisterPublicKeyCredential =
        serde_json::from_value(credential).map_err(|_| passkey_refused())?;
    if credential.extensions.cred_props.as_ref().and_then(|p| p.rk) == Some(false) {
        return Err(AppError::bad_request(
            "passkey_not_discoverable",
            "this passkey could not be found again at sign-in",
        ));
    }
    let ceremony: PasskeyRegistration =
        serde_json::from_value(ceremony).map_err(|_| AppError::internal())?;
    state
        .webauthn
        .finish_passkey_registration(&credential, &ceremony)
        .map_err(|_| passkey_refused())
}

/// The caller holds the account lock, or has just made the account.
async fn insert_passkey(
    db: &mut PgConnection,
    account: &str,
    passkey: &Passkey,
    name: Option<String>,
) -> AppResult<()> {
    let names: Vec<(String,)> = sqlx::query_as("SELECT name FROM passkeys WHERE account = $1")
        .bind(account)
        .fetch_all(&mut *db)
        .await?;
    if names.len() >= MAX_PASSKEYS {
        return Err(too_many_passkeys());
    }
    let free = |name: &String| !names.iter().any(|(taken,)| taken == name);
    let numbered = || (1..).map(|n| format!("Passkey {n}")).find(free);
    let name = name.or_else(numbered).ok_or_else(AppError::internal)?;
    let added = sqlx::query(
        "INSERT INTO passkeys (credential_id, account, passkey, created_at, name)
         VALUES ($1, $2, $3, $4, $5) ON CONFLICT DO NOTHING",
    )
    .bind(cred_id(passkey))
    .bind(account)
    .bind(serde_json::to_value(passkey).map_err(|_| AppError::internal())?)
    .bind(now_ms())
    .bind(name)
    .execute(db)
    .await?;
    if added.rows_affected() == 0 {
        return Err(passkey_refused());
    }
    Ok(())
}

fn cred_id(passkey: &Passkey) -> &[u8] {
    passkey.cred_id().as_ref()
}

pub async fn register_start(State(state): State<AppState>) -> AppResult<Json<PasskeyStart>> {
    start_registration(&state, &state.db, "register", Uuid::new_v4(), vec![]).await
}

pub async fn register_finish(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<NewPasskey>,
) -> AppResult<Json<Session>> {
    check_new(&body)?;
    let (account, ceremony) = take_ceremony(&state, "register", &body.ceremony, None).await?;
    let account = account.ok_or_else(AppError::internal)?;
    let passkey = check_registration(&state, body.credential, ceremony)?;
    let mut tx = state.db.begin().await?;
    insert_account(&mut tx, &account).await?;
    insert_passkey(&mut tx, &account, &passkey, body.name).await?;
    let session = new_session(&mut tx, &account, By::Passkey(Some(cred_id(&passkey)))).await?;
    tx.commit().await?;
    Ok(Json(session))
}

fn too_many_passkeys() -> AppError {
    AppError::conflict("too_many_passkeys", "the account has too many passkeys")
}

/// Another passkey for the caller's account, for example from a second password manager.
pub async fn add_start(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<Json<PasskeyStart>> {
    caller.device()?;
    caller.count_change(&state)?;
    let account = Uuid::parse_str(&caller.account).map_err(|_| AppError::internal())?;
    // Under the account lock, so that a freeze finds every ceremony.
    let (_slot, mut tx, _) = caller.write(&state).await?;
    let existing: Vec<(Vec<u8>,)> =
        sqlx::query_as("SELECT credential_id FROM passkeys WHERE account = $1")
            .bind(&caller.account)
            .fetch_all(&mut *tx)
            .await?;
    if existing.len() >= MAX_PASSKEYS {
        return Err(too_many_passkeys());
    }
    let existing = existing.into_iter().map(|(id,)| id).collect();
    let start = start_registration(&state, &mut *tx, "add", account, existing).await?;
    tx.commit().await?;
    Ok(start)
}

pub async fn add_finish(
    State(state): State<AppState>,
    caller: Caller,
    ApiJson(body): ApiJson<NewPasskey>,
) -> AppResult<StatusCode> {
    caller.device()?;
    check_new(&body)?;
    let slot = caller.wait(Lane::Read).await?;
    // Another account's ceremony is not found, and is not used up either.
    let (_, ceremony) = take_ceremony(&state, "add", &body.ceremony, Some(&caller.account)).await?;
    drop(slot);
    let passkey = check_registration(&state, body.credential, ceremony)?;
    let (_slot, mut tx, _) = caller.write(&state).await?;
    insert_passkey(&mut tx, &caller.account, &passkey, body.name).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn list(
    State(state): State<AppState>,
    caller: Caller,
) -> AppResult<Json<Vec<PasskeyInfo>>> {
    caller.device()?;
    let (_slot, mut tx) = caller.read(&state).await?;
    let passkeys: Vec<(Vec<u8>, String, i64, Option<i64>)> = sqlx::query_as(
        "SELECT credential_id, name, created_at, last_used_at FROM passkeys WHERE account = $1
         ORDER BY created_at, credential_id",
    )
    .bind(&caller.account)
    .fetch_all(&mut *tx)
    .await?;
    Ok(Json(
        passkeys
            .into_iter()
            .map(|(id, name, created_at, last_used_at)| PasskeyInfo {
                id: b64_encode(&id),
                name,
                created_at,
                last_used_at,
            })
            .collect(),
    ))
}

/// Also deletes its PRF wrap and its sessions, by cascade. The last passkey may go too: devices
/// and the recovery key still open the account.
pub async fn remove(
    State(state): State<AppState>,
    caller: Caller,
    Path(id): Path<String>,
) -> AppResult<StatusCode> {
    caller.device()?;
    let id = b64_decode(&id)?;
    let (_slot, mut tx, _) = caller.write(&state).await?;
    let removed = sqlx::query("DELETE FROM passkeys WHERE credential_id = $1 AND account = $2")
        .bind(id)
        .bind(&caller.account)
        .execute(&mut *tx)
        .await?;
    if removed.rows_affected() == 0 {
        return Err(AppError::not_found());
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn insert_account(db: &mut PgConnection, account: &str) -> AppResult<()> {
    sqlx::query("INSERT INTO accounts (id, created_at) VALUES ($1, $2)")
        .bind(account)
        .bind(now_ms())
        .execute(db)
        .await?;
    Ok(())
}

pub async fn login_start(State(state): State<AppState>) -> AppResult<Json<PasskeyStart>> {
    let (challenge, ceremony) = state
        .webauthn
        .start_discoverable_authentication()
        .map_err(|_| AppError::internal())?;
    let options = options(challenge)?;
    let id = save_ceremony(&state.db, "login", None, ceremony).await?;
    Ok(Json(PasskeyStart {
        ceremony: id,
        options,
    }))
}

pub async fn login_finish(
    State(state): State<AppState>,
    ApiJson(body): ApiJson<PasskeyFinish>,
) -> AppResult<Json<Session>> {
    refuse_prf_output(&body.credential)?;
    let (_, ceremony) = take_ceremony(&state, "login", &body.ceremony, None).await?;
    // One answer for an unknown passkey and for a bad signature.
    let refused = || AppError::new(StatusCode::UNAUTHORIZED, "sign_in_failed", "sign-in failed");
    let credential: PublicKeyCredential =
        serde_json::from_value(body.credential).map_err(|_| refused())?;
    let ceremony: DiscoverableAuthentication =
        serde_json::from_value(ceremony).map_err(|_| AppError::internal())?;
    let (user, credential_id) = state
        .webauthn
        .identify_discoverable_authentication(&credential)
        .map_err(|_| refused())?;

    // The account before the passkey, as in `remove`, or the two could wait for each other.
    let locked = lock_for_sign_in(&state, &user.to_string(), false).await;
    let (_slot, mut tx, locked) = locked.map_err(|error| match error.status {
        StatusCode::UNAUTHORIZED => refused(),
        _ => error,
    })?;
    let (account, stored): (String, Value) =
        sqlx::query_as("SELECT account, passkey FROM passkeys WHERE credential_id = $1 AND account = $2 FOR UPDATE")
            .bind(credential_id)
            .bind(user.to_string())
            .fetch_optional(&mut *tx)
            .await?
            .ok_or_else(refused)?;
    let mut passkey: Passkey = serde_json::from_value(stored).map_err(|_| AppError::internal())?;
    let result = state
        .webauthn
        .finish_discoverable_authentication_v2(&credential, ceremony, &passkey)
        .map_err(|_| refused())?;
    if !result.user_verified() {
        return Err(refused());
    }
    // Only now: whoever cannot sign in learns nothing about the account.
    check_open(&locked.status)?;
    passkey.update_credential(&result);
    sqlx::query("UPDATE passkeys SET passkey = $2, last_used_at = $3 WHERE credential_id = $1")
        .bind(credential_id)
        .bind(serde_json::to_value(&passkey).map_err(|_| AppError::internal())?)
        .bind(now_ms())
        .execute(&mut *tx)
        .await?;
    let session = new_session(&mut tx, &account, By::Passkey(Some(credential_id))).await?;
    tx.commit().await?;
    Ok(Json(session))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prf_output_is_refused_and_support_flags_are_not() {
        for bad in [
            json!({"clientExtensionResults": {"prf": {"results": {"first": "AA"}}}}),
            json!({"extensions": {"prf": {"enabled": true, "results": {"first": "AA"}}}}),
            json!({"extensions": {"hmacGetSecret": {"output1": "AA"}}}),
        ] {
            assert_eq!(refuse_prf_output(&bad).unwrap_err().code, "prf_output_sent");
        }
        refuse_prf_output(&json!({"clientExtensionResults": {"prf": {"enabled": true}}})).unwrap();
        refuse_prf_output(&json!({})).unwrap();
    }
}
