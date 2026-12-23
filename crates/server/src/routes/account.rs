//! Account keys and principals. Everything that grants access must be signed by the account key;
//! the server checks it, and so does every client.
use crate::{
    auth::{Caller, kind_to_text},
    error::{AppError, AppResult},
    manifest,
    routes::passkey::MAX_PASSKEYS,
    state::AppState,
    util::{b64_decode, b64_encode, check_b64, check_collection, check_id, check_name, now_ms},
};
use anamnesis_crypto::{ACCOUNT_PRINCIPAL, verify_cert, verify_revocation};
use anamnesis_protocol::*;
use axum::{
    Json,
    extract::{Request, State},
    http::StatusCode,
};
use sqlx::PgConnection;
use sqlx_core::types::Json as DbJson;
use std::collections::{HashMap, HashSet};

/// One certificate or revocation. With the longest name and every collection it stays below 2 KiB.
pub const MAX_SIGNED_TEXT: usize = 4 * 1024;
const MAX_ACTIVE_PRINCIPALS: i64 = 200;
/// Certificates are kept for ever, and everyone who reads the account gets them all. As with the
/// limits below, those that a key replacement carried over do not count.
const MAX_PRINCIPALS: i64 = 2000;
/// Versions of one collection's key. A new device needs them all, so without a limit someone with a
/// stolen account key could rotate until no device can be added.
const MAX_KEY_VERSIONS: usize = 1000;
/// Wrapped keys in one update. The largest that an honest client needs is to add a device, which
/// gets every version of all 3 collections (3 * 1000) and the account key: 3001. To rotate everything for 200 principals and the account copy takes
/// only 3 * 201 = 603.
const MAX_WRAPPED_KEYS: usize = 3100;
/// All wrapped keys of an account, again because they are read together.
const MAX_STORED_KEYS: i64 = 50_000;
/// So many devices with every key fit in that, and must still fit after a key replacement.
const KEY_HOLDERS: usize = 16;
const MAX_CERTS: usize = 100;
/// Everyone at once.
const MAX_REVOCATIONS: usize = 200;

pub async fn set_up(
    State(state): State<AppState>,
    caller: Caller,
    request: Request,
) -> AppResult<Json<AccountState>> {
    if caller.principal.is_some() {
        return Err(AppError::forbidden(
            "not_allowed",
            "only a new passkey session can set up an account",
        ));
    }
    let (_slots, body): (_, AccountSetup) = caller.change(&state, request).await?;
    check_b64(&body.account_sign_public, 32..=32)?;
    let (_slot, mut tx, account) = caller.write(&state).await?;
    if account.sign_public.is_some() {
        return Err(AppError::conflict(
            "already_set_up",
            "the account is already set up",
        ));
    }
    let update = AccountUpdate {
        certs: body.certs,
        revocations: vec![],
        wrapped_keys: body.wrapped_keys,
        prf_wraps: body.prf_wraps,
        manifest: body.manifest,
    };
    if apply_update(
        &mut tx,
        &caller.account,
        &body.account_sign_public,
        None,
        &update,
    )
    .await?
        == 0
    {
        return Err(AppError::bad_request(
            "no_device",
            "set-up needs a certificate for this device",
        ));
    }
    sqlx::query("UPDATE accounts SET sign_public = $2 WHERE id = $1")
        .bind(&caller.account)
        .bind(&body.account_sign_public)
        .execute(&mut *tx)
        .await?;
    let result = load_state(&mut tx, &caller).await?;
    tx.commit().await?;
    Ok(Json(result))
}

pub async fn get(State(state): State<AppState>, caller: Caller) -> AppResult<Json<AccountState>> {
    let (_slot, mut tx) = caller.read(&state).await?;
    Ok(Json(load_state(&mut tx, &caller).await?))
}

pub async fn update(
    State(state): State<AppState>,
    caller: Caller,
    request: Request,
) -> AppResult<Json<AccountState>> {
    if caller.principal.is_some() {
        caller.require(&[PrincipalKind::Device, PrincipalKind::Recovery])?;
    }
    let (_slots, body): (_, AccountUpdate) = caller.change(&state, request).await?;
    let (_slot, mut tx, account) = caller.write(&state).await?;
    let sign_public = account.sign_public.ok_or_else(not_set_up)?;
    let new_devices = apply_update(
        &mut tx,
        &caller.account,
        &sign_public,
        account.manifest.as_ref(),
        &body,
    )
    .await?;
    if caller.principal.is_none() && new_devices == 0 {
        return Err(AppError::forbidden(
            "device_cert_required",
            "a passkey session must add a new device",
        ));
    }
    let result = load_state(&mut tx, &caller).await?;
    tx.commit().await?;
    Ok(Json(result))
}

pub fn not_set_up() -> AppError {
    AppError::new(
        StatusCode::NOT_FOUND,
        "account_not_set_up",
        "the account is not set up yet",
    )
}

async fn load_state(db: &mut PgConnection, caller: &Caller) -> AppResult<AccountState> {
    let row: Option<(Option<String>, Option<String>, Option<String>)> = sqlx::query_as(
        "SELECT sign_public, manifest, manifest_signature FROM accounts WHERE id = $1",
    )
    .bind(&caller.account)
    .fetch_optional(&mut *db)
    .await?;
    let (Some(account_sign_public), Some(manifest), Some(signature)) =
        row.ok_or_else(|| AppError::unauthorized("unauthorized", "sign in again"))?
    else {
        return Err(not_set_up());
    };

    type Row = (String, String, Option<String>, Option<String>);
    let principals: Vec<Row> = sqlx::query_as(
        "SELECT cert, cert_signature, revocation, revocation_signature FROM principals WHERE account = $1 ORDER BY position",
    )
    .bind(&caller.account)
    .fetch_all(&mut *db)
    .await?;
    let mut certs = Vec::with_capacity(principals.len());
    let mut revocations = Vec::new();
    for (cert, signature, revocation, revocation_signature) in principals {
        certs.push(SignedCert { cert, signature });
        if let (Some(revocation), Some(signature)) = (revocation, revocation_signature) {
            revocations.push(SignedRevocation {
                revocation,
                signature,
            });
        }
    }

    let only = caller
        .principal
        .as_ref()
        .filter(|_| caller.is_agent())
        .map(|p| &p.id);
    let wrapped_keys: Vec<(String, String, String)> = sqlx::query_as(
        "SELECT principal, purpose, sealed FROM wrapped_keys
         WHERE account = $1 AND ($2::text IS NULL OR principal = $2) ORDER BY principal, purpose",
    )
    .bind(&caller.account)
    .bind(only)
    .fetch_all(&mut *db)
    .await?;
    let account_keys: Vec<(String, i64, String)> = if caller.is_agent() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT collection, key_version, sealed FROM account_keys WHERE account = $1 ORDER BY collection, key_version",
        )
        .bind(&caller.account)
        .fetch_all(&mut *db)
        .await?
    };
    let prf_wraps: Vec<(Vec<u8>, String)> = if caller.is_agent() {
        Vec::new()
    } else {
        sqlx::query_as(
            "SELECT credential_id, sealed FROM prf_wraps WHERE account = $1 ORDER BY credential_id",
        )
        .bind(&caller.account)
        .fetch_all(&mut *db)
        .await?
    };
    Ok(AccountState {
        account: caller.account.clone(),
        account_sign_public,
        manifest: SignedManifest {
            manifest,
            signature,
        },
        certs,
        revocations,
        wrapped_keys: account_keys
            .into_iter()
            .map(|(name, version, sealed)| {
                (
                    ACCOUNT_PRINCIPAL.to_owned(),
                    format!("collection:{name}:{version}"),
                    sealed,
                )
            })
            .chain(wrapped_keys)
            .map(|(principal, purpose, sealed)| WrappedKey {
                principal,
                purpose,
                sealed,
            })
            .collect(),
        prf_wraps: prf_wraps
            .into_iter()
            .map(|(id, sealed)| PrfWrap {
                credential_id: b64_encode(&id),
                sealed,
            })
            .collect(),
    })
}

/// Checks and stores an update, and returns how many devices it added. The caller holds the account
/// lock and rolls back on an error. Of two updates made at the same moment, the second gets
/// `stale_epoch`, whatever else they hold.
pub async fn apply_update(
    db: &mut PgConnection,
    account: &str,
    sign_public: &str,
    current: Option<&SignedManifest>,
    update: &AccountUpdate,
) -> AppResult<usize> {
    let carried = manifest::carried(db, account).await?;
    if update.certs.len() > MAX_CERTS
        || update.revocations.len() > MAX_REVOCATIONS
        || update.wrapped_keys.len() > MAX_WRAPPED_KEYS + carried.keys()
        || update.prf_wraps.len() > MAX_PASSKEYS
    {
        return Err(AppError::bad_request(
            "too_many_items",
            "the update has too many items",
        ));
    }
    let manifest = manifest::open(account, sign_public, current, &carried, &update.manifest)?;
    if manifest
        .keys
        .values()
        .any(|versions| versions.len() > MAX_KEY_VERSIONS + carried.key_versions)
    {
        return Err(AppError::conflict(
            "too_many_key_versions",
            "a collection's key was changed too often",
        ));
    }
    // Everything below takes a fixed number of statements, however large the update is.
    let certs = check_certs(account, sign_public, &update.certs)?;
    let recoveries = certs
        .iter()
        .filter(|c| c.kind == PrincipalKind::Recovery)
        .count();
    if current.is_some() && recoveries > 0 {
        return Err(recovery_fixed());
    }
    if current.is_none() && recoveries != 1 {
        return Err(AppError::bad_request(
            "one_recovery_required",
            "set-up needs exactly one recovery certificate",
        ));
    }
    let new_devices = add_certs(db, account, &certs, &update.certs).await?;
    revoke(db, account, sign_public, &update.revocations).await?;
    add_wrapped_keys(db, account, &update.wrapped_keys).await?;
    add_prf_wraps(db, account, &update.prf_wraps).await?;
    let (all, active, keys): (i64, i64, i64) = sqlx::query_as(
        "SELECT count(*), count(*) FILTER (WHERE revoked_at IS NULL),
                (SELECT count(*) FROM wrapped_keys WHERE account = $1)
                + (SELECT count(*) FROM account_keys WHERE account = $1)
         FROM principals WHERE account = $1",
    )
    .bind(account)
    .fetch_one(&mut *db)
    .await?;
    let [kept_principals, kept_keys] = [carried.principals, KEY_HOLDERS * carried.keys()]
        .map(|n| i64::try_from(n).unwrap_or(i64::MAX));
    if active > MAX_ACTIVE_PRINCIPALS || all - kept_principals > MAX_PRINCIPALS {
        return Err(AppError::conflict(
            "too_many_principals",
            "revoke unused devices or agents first",
        ));
    }
    if keys - kept_keys > MAX_STORED_KEYS {
        return Err(AppError::conflict(
            "too_many_keys",
            "the account holds too many wrapped keys",
        ));
    }
    manifest::check_and_store(db, &manifest, &update.manifest).await?;
    Ok(new_devices)
}

/// Verifies a certificate's signature and that its content makes sense for this account.
pub fn check_cert(
    account: &str,
    sign_public: &str,
    signed: &SignedCert,
) -> AppResult<PrincipalCert> {
    let bad = |message| AppError::bad_request("bad_cert", message);
    if signed.cert.len() > MAX_SIGNED_TEXT {
        return Err(bad("the certificate is too long"));
    }
    let cert = verify_cert(sign_public, signed)
        .map_err(|_| bad("the certificate's signature is not valid"))?;
    check_cert_content(account, &cert)?;
    Ok(cert)
}

/// What the signature does not say: that a new certificate makes sense.
pub fn check_cert_content(account: &str, cert: &PrincipalCert) -> AppResult<()> {
    let bad = |message| AppError::bad_request("bad_cert", message);
    if cert.account != account {
        return Err(bad("the certificate is for another account"));
    }
    check_id(&cert.principal)?;
    if cert.principal == ACCOUNT_PRINCIPAL {
        return Err(bad("this principal ID is reserved"));
    }
    check_name(&cert.name)?;
    check_b64(&cert.sign_public, 32..=32)?;
    check_b64(&cert.kem_public, 32..=32)?;
    if cert.expires_at.is_some_and(|at| at <= now_ms()) {
        return Err(bad("the certificate has expired"));
    }
    let mut seen = HashSet::new();
    for grant in &cert.grants {
        check_collection(&grant.collection)?;
        if !seen.insert(&grant.collection) {
            return Err(bad("the certificate grants a collection twice"));
        }
    }
    if cert.kind == PrincipalKind::Agent
        && (cert.grants.is_empty() || cert.grants.iter().any(|g| g.access == Access::Full))
    {
        return Err(bad(
            "an agent needs at least one grant and may only read or propose",
        ));
    }
    Ok(())
}

pub fn no_duplicates<T: Eq + std::hash::Hash>(items: impl IntoIterator<Item = T>) -> AppResult<()> {
    let mut seen = HashSet::new();
    if items.into_iter().all(|item| seen.insert(item)) {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "duplicate_item",
            "the update has an item twice",
        ))
    }
}

/// The account keeps the recovery principal from set-up. Whoever steals a device has the account
/// key and can sign anything, so otherwise they could lock the owner out.
pub fn recovery_fixed() -> AppError {
    AppError::forbidden("recovery_fixed", "the recovery key cannot be changed")
}

fn check_certs(
    account: &str,
    sign_public: &str,
    signed: &[SignedCert],
) -> AppResult<Vec<PrincipalCert>> {
    let certs = signed
        .iter()
        .map(|signed| check_cert(account, sign_public, signed))
        .collect::<AppResult<Vec<_>>>()?;
    no_duplicates(certs.iter().map(|c| &c.principal))?;
    Ok(certs)
}

/// Returns how many devices were added.
pub async fn add_certs(
    db: &mut PgConnection,
    account: &str,
    certs: &[PrincipalCert],
    signed: &[SignedCert],
) -> AppResult<usize> {
    if signed.is_empty() {
        return Ok(0);
    }
    let ids: Vec<&str> = certs.iter().map(|c| c.principal.as_str()).collect();
    let texts: Vec<&str> = signed.iter().map(|s| s.cert.as_str()).collect();
    let added: Vec<(String,)> = sqlx::query_as(
        "INSERT INTO principals (id, account, kind, sign_public, grants, expires_at, cert, cert_signature)
         SELECT id, $1, kind, sign_public, grants, expires_at, cert, signature
         FROM unnest($2::text[], $3::text[], $4::text[], $5::jsonb[], $6::bigint[], $7::text[], $8::text[])
              WITH ORDINALITY AS new (id, kind, sign_public, grants, expires_at, cert, signature, n)
         WHERE NOT EXISTS (SELECT 1 FROM retired_principals r WHERE r.id = new.id)
         ORDER BY n ON CONFLICT (id) DO NOTHING RETURNING id",
    )
    .bind(account)
    .bind(&ids)
    .bind(certs.iter().map(|c| kind_to_text(c.kind)).collect::<Vec<_>>())
    .bind(certs.iter().map(|c| c.sign_public.as_str()).collect::<Vec<_>>())
    .bind(certs.iter().map(|c| DbJson(&c.grants)).collect::<Vec<_>>())
    .bind(certs.iter().map(|c| c.expires_at).collect::<Vec<_>>())
    .bind(&texts)
    .bind(signed.iter().map(|s| s.signature.as_str()).collect::<Vec<_>>())
    .fetch_all(&mut *db)
    .await?;
    if added.len() < certs.len() {
        // One principal has one certificate for ever; to change a grant, revoke and issue a new one.
        let (same,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM unnest($2::text[], $3::text[]) AS new (id, cert)
             JOIN principals p ON p.id = new.id AND p.account = $1 AND p.cert = new.cert",
        )
        .bind(account)
        .bind(&ids)
        .bind(&texts)
        .fetch_one(&mut *db)
        .await?;
        if usize::try_from(same) != Ok(certs.len()) {
            return Err(AppError::conflict(
                "principal_exists",
                "this principal ID is already in use",
            ));
        }
    }
    let added: HashSet<&str> = added.iter().map(|(id,)| id.as_str()).collect();
    Ok(certs
        .iter()
        .filter(|c| c.kind == PrincipalKind::Device && added.contains(c.principal.as_str()))
        .count())
}

async fn revoke(
    db: &mut PgConnection,
    account: &str,
    sign_public: &str,
    signed: &[SignedRevocation],
) -> AppResult<()> {
    if signed.is_empty() {
        return Ok(());
    }
    let bad = |message| AppError::bad_request("bad_revocation", message);
    let mut revocations = Vec::with_capacity(signed.len());
    for signed in signed {
        if signed.revocation.len() > MAX_SIGNED_TEXT {
            return Err(bad("the revocation is too long"));
        }
        let revocation = verify_revocation(sign_public, signed)
            .map_err(|_| bad("the revocation's signature is not valid"))?;
        if revocation.account != account {
            return Err(bad("the revocation is for another account"));
        }
        revocations.push(revocation);
    }
    no_duplicates(revocations.iter().map(|r| &r.principal))?;
    let positions = revocations.iter().map(|r| (r.log_seq, r.log_hash.as_str()));
    if !manifest::are_log_positions(db, account, positions).await? {
        return Err(bad("the revocation's log position is not in the log"));
    }
    let ids: Vec<&str> = revocations.iter().map(|r| r.principal.as_str()).collect();
    let known: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT p.id, p.kind, coalesce((SELECT max(seq) FROM log WHERE log.account = $1 AND log.author = p.id), 0)
         FROM principals p WHERE p.account = $1 AND p.id = ANY($2)",
    )
    .bind(account)
    .bind(&ids)
    .fetch_all(&mut *db)
    .await?;
    let known: HashMap<&str, (&str, i64)> = known
        .iter()
        .map(|(id, kind, last)| (id.as_str(), (kind.as_str(), *last)))
        .collect();
    let mut stale = false;
    for revocation in &revocations {
        let (kind, last) = known
            .get(revocation.principal.as_str())
            .ok_or_else(|| bad("the revoked principal is not known"))?;
        if *kind == kind_to_text(PrincipalKind::Recovery) {
            return Err(recovery_fixed());
        }
        // Everyone discards what the principal wrote after this position. Nothing more can arrive
        // while the account is locked, so its true end is known.
        stale |= i64::try_from(revocation.log_seq).is_ok_and(|seq| seq < *last);
    }
    if stale {
        return Err(AppError::conflict(
            "stale_revocation",
            "the principal has written more since; fetch the log and start again",
        ));
    }
    // The server's clock decides what came later. The signed text is kept for clients.
    // A principal that was revoked before keeps its first revocation.
    sqlx::query(
        "UPDATE principals p SET revoked_at = $3, revocation = new.revocation, revocation_signature = new.signature
         FROM unnest($2::text[], $4::text[], $5::text[]) AS new (id, revocation, signature)
         WHERE p.id = new.id AND p.account = $1 AND p.revoked_at IS NULL",
    )
    .bind(account)
    .bind(&ids)
    .bind(now_ms())
    .bind(signed.iter().map(|s| s.revocation.as_str()).collect::<Vec<_>>())
    .bind(signed.iter().map(|s| s.signature.as_str()).collect::<Vec<_>>())
    .execute(&mut *db)
    .await?;
    sqlx::query("DELETE FROM wrapped_keys WHERE account = $1 AND principal = ANY($2)")
        .bind(account)
        .bind(&ids)
        .execute(&mut *db)
        .await?;
    Ok(())
}

/// The parts of a `collection:<name>:<key_version>` purpose, or None for `account`.
fn parse_purpose(purpose: &str) -> AppResult<Option<(&str, u32)>> {
    if purpose == "account" {
        return Ok(None);
    }
    let parse = || {
        let (name, text) = purpose.strip_prefix("collection:")?.split_once(':')?;
        let version: u32 = text.parse().ok()?;
        // Only the canonical number, so that one key version has one spelling.
        (crate::util::valid_collection(name) && version > 0 && version.to_string() == text)
            .then_some((name, version))
    };
    parse()
        .map(Some)
        .ok_or_else(|| AppError::bad_request("bad_purpose", "a wrapped key's purpose is malformed"))
}

pub async fn add_wrapped_keys(
    db: &mut PgConnection,
    account: &str,
    keys: &[WrappedKey],
) -> AppResult<()> {
    if keys.is_empty() {
        return Ok(());
    }
    no_duplicates(keys.iter().map(|k| (&k.principal, &k.purpose)))?;
    // Account copies first: the other keys are checked against them.
    let mut copies = (Vec::new(), Vec::new(), Vec::new());
    let mut others = Vec::new();
    for key in keys {
        check_b64(&key.sealed, 32..=1024)?;
        let collection = parse_purpose(&key.purpose)?;
        if key.principal != ACCOUNT_PRINCIPAL {
            others.push((key, collection));
            continue;
        }
        let (name, version) = collection.ok_or_else(|| {
            AppError::bad_request("bad_purpose", "the account key cannot be wrapped by itself")
        })?;
        copies.0.push(name);
        copies.1.push(i64::from(version));
        copies.2.push(key.sealed.as_str());
    }
    // Keys are never overwritten: two devices that rotate at once must not mix their keys.
    let all_same = |same: i64, sent: usize| {
        if usize::try_from(same) == Ok(sent) {
            Ok(())
        } else {
            Err(AppError::conflict(
                "key_exists",
                "this key version is already in use; fetch the account and try again",
            ))
        }
    };
    if !copies.0.is_empty() {
        sqlx::query(
            "INSERT INTO account_keys (account, collection, key_version, sealed)
             SELECT $1, new.* FROM unnest($2::text[], $3::bigint[], $4::text[]) AS new ON CONFLICT DO NOTHING",
        )
        .bind(account)
        .bind(&copies.0)
        .bind(&copies.1)
        .bind(&copies.2)
        .execute(&mut *db)
        .await?;
        let (same,): (i64,) = sqlx::query_as(
            "SELECT count(*) FROM unnest($2::text[], $3::bigint[], $4::text[]) AS new (collection, key_version, sealed)
             JOIN account_keys k ON k.account = $1 AND k.collection = new.collection
                  AND k.key_version = new.key_version AND k.sealed = new.sealed",
        )
        .bind(account)
        .bind(&copies.0)
        .bind(&copies.1)
        .bind(&copies.2)
        .fetch_one(&mut *db)
        .await?;
        all_same(same, copies.0.len())?;
    }
    if others.is_empty() {
        return Ok(());
    }

    let ids: HashSet<&str> = others.iter().map(|(k, _)| k.principal.as_str()).collect();
    type Row = (String, String, DbJson<Vec<Grant>>, Option<i64>);
    let principals: Vec<Row> = sqlx::query_as(
        "SELECT id, kind, grants, revoked_at FROM principals WHERE account = $1 AND id = ANY($2)",
    )
    .bind(account)
    .bind(ids.into_iter().collect::<Vec<_>>())
    .fetch_all(&mut *db)
    .await?;
    let principals: HashMap<&str, &Row> = principals.iter().map(|p| (p.0.as_str(), p)).collect();
    let copies: Vec<(String, i64)> =
        sqlx::query_as("SELECT collection, key_version FROM account_keys WHERE account = $1")
            .bind(account)
            .fetch_all(&mut *db)
            .await?;
    let copies: HashSet<(&str, i64)> = copies.iter().map(|(c, v)| (c.as_str(), *v)).collect();
    for (key, collection) in &others {
        let (_, kind, grants, revoked_at) =
            principals.get(key.principal.as_str()).ok_or_else(|| {
                AppError::bad_request(
                    "unknown_principal",
                    "a wrapped key is for an unknown principal",
                )
            })?;
        if revoked_at.is_some() {
            return Err(AppError::conflict(
                "principal_revoked",
                "a wrapped key is for a revoked principal",
            ));
        }
        if kind == "agent"
            && !collection.is_some_and(|(name, _)| grants.iter().any(|g| g.collection == name))
        {
            return Err(AppError::bad_request(
                "key_not_granted",
                "a wrapped key is outside the agent's grants",
            ));
        }
        if collection.is_some_and(|(name, version)| !copies.contains(&(name, i64::from(version)))) {
            return Err(AppError::bad_request(
                "no_account_copy",
                "a collection key has no copy for the account key",
            ));
        }
    }
    let column = |text: fn(&WrappedKey) -> &str| -> Vec<&str> {
        others.iter().map(|(key, _)| text(key)).collect()
    };
    let ids = column(|k| &k.principal);
    let purposes = column(|k| &k.purpose);
    let sealed = column(|k| &k.sealed);
    sqlx::query(
        "INSERT INTO wrapped_keys (account, principal, purpose, sealed)
         SELECT $1, new.* FROM unnest($2::text[], $3::text[], $4::text[]) AS new ON CONFLICT DO NOTHING",
    )
    .bind(account)
    .bind(&ids)
    .bind(&purposes)
    .bind(&sealed)
    .execute(&mut *db)
    .await?;
    let (same,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM unnest($2::text[], $3::text[], $4::text[]) AS new (principal, purpose, sealed)
         JOIN wrapped_keys k ON k.account = $1 AND k.principal = new.principal
              AND k.purpose = new.purpose AND k.sealed = new.sealed",
    )
    .bind(account)
    .bind(&ids)
    .bind(&purposes)
    .bind(&sealed)
    .fetch_one(&mut *db)
    .await?;
    all_same(same, others.len())
}

async fn add_prf_wraps(db: &mut PgConnection, account: &str, wraps: &[PrfWrap]) -> AppResult<()> {
    if wraps.is_empty() {
        return Ok(());
    }
    let mut credentials = Vec::with_capacity(wraps.len());
    for wrap in wraps {
        check_b64(&wrap.sealed, 32..=1024)?;
        credentials.push(b64_decode(&wrap.credential_id)?);
    }
    no_duplicates(&credentials)?;
    // Only for the account's own passkeys: others are left out, which shows in the count.
    let stored = sqlx::query(
        "INSERT INTO prf_wraps (credential_id, account, sealed)
         SELECT p.credential_id, $1, new.sealed FROM unnest($2::bytea[], $3::text[]) AS new (id, sealed)
         JOIN passkeys p ON p.credential_id = new.id AND p.account = $1
         ON CONFLICT (credential_id) DO UPDATE SET sealed = excluded.sealed",
    )
    .bind(account)
    .bind(&credentials)
    .bind(wraps.iter().map(|w| w.sealed.as_str()).collect::<Vec<_>>())
    .execute(&mut *db)
    .await?;
    if usize::try_from(stored.rows_affected()) != Ok(wraps.len()) {
        return Err(AppError::bad_request(
            "unknown_passkey",
            "a PRF wrap is for an unknown passkey",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn purposes() {
        assert_eq!(parse_purpose("account").unwrap(), None);
        assert_eq!(
            parse_purpose("collection:general:12").unwrap(),
            Some(("general", 12))
        );
        for bad in [
            "",
            "Account",
            "collection:general",
            "collection::1",
            "collection:general:01",
            "collection:general:0",
            "collection:general:+1",
            "collection:a:b:1",
        ] {
            assert!(parse_purpose(bad).is_err(), "{bad}");
        }
    }
}
