//! "Sign out everywhere else": a new account key and new collection keys. Only the passkey of this
//! session and one new device keep access. Nothing that the old account key signed counts afterwards.
use crate::{
    auth::{Caller, Use, extend_hold},
    error::{AppError, AppResult},
    manifest::are_log_positions,
    routes::{
        account::{
            MAX_SIGNED_TEXT, add_certs, add_wrapped_keys, check_cert_content, load_state,
            no_duplicates, not_set_up, store_prf_wrap,
        },
        deleted_blobs,
    },
    state::AppState,
    util::{COLLECTIONS, b64_encode, check_b64, now_ms},
};
use anamnesis_crypto::{
    ACCOUNT_PRINCIPAL, cert_hashes, manifest_hash, revocation_hashes, verify_cert,
    verify_revocation, verify_signed_manifest,
};
use anamnesis_protocol::*;
use axum::{
    Json,
    extract::{Request, State},
    http::StatusCode,
};
use sqlx::PgConnection;
use std::collections::{HashMap, HashSet};

fn bad(message: &'static str) -> AppError {
    AppError::bad_request("bad_sign_out", message)
}

/// A request whose signatures by its own account key are all valid.
struct Opened {
    body: SignOutOthers,
    certs: Vec<PrincipalCert>,
    revocations: HashMap<String, Revocation>,
    manifest: Manifest,
}

/// Every check that needs only the request.
fn open(account: &str, body: SignOutOthers) -> AppResult<Opened> {
    let key = &body.account_sign_public;
    check_b64(key, 32..=32)?;
    let manifest = verify_signed_manifest(key, &body.manifest)
        .map_err(|_| bad("the manifest is malformed or its signature is not valid"))?;
    if manifest.account != account {
        return Err(bad("the manifest is for another account"));
    }
    let mut certs = Vec::with_capacity(body.certs.len());
    for signed in &body.certs {
        if signed.cert.len() > MAX_SIGNED_TEXT {
            return Err(bad("a certificate is too long"));
        }
        let cert =
            verify_cert(key, signed).map_err(|_| bad("a certificate's signature is not valid"))?;
        if cert.account != account {
            return Err(bad("a certificate is for another account"));
        }
        certs.push(cert);
    }
    no_duplicates(certs.iter().map(|c| &c.principal))?;
    let mut revocations = HashMap::with_capacity(body.revocations.len());
    for signed in &body.revocations {
        if signed.revocation.len() > MAX_SIGNED_TEXT {
            return Err(bad("a revocation is too long"));
        }
        let revocation = verify_revocation(key, signed)
            .map_err(|_| bad("a revocation's signature is not valid"))?;
        if revocation.account != account {
            return Err(bad("a revocation is for another account"));
        }
        if revocations
            .insert(revocation.principal.clone(), revocation)
            .is_some()
        {
            return Err(bad("a principal is revoked twice"));
        }
    }
    if manifest.certs != cert_hashes(&body.certs)
        || manifest.revocations != revocation_hashes(&body.revocations)
    {
        return Err(bad(
            "the manifest does not list exactly the certificates and revocations",
        ));
    }
    Ok(Opened {
        body,
        certs,
        revocations,
        manifest,
    })
}

/// A principal of the old state that wrote to the log.
struct Author {
    cert: PrincipalCert,
    revoked: Option<(i64, Revocation)>,
}

async fn authors(db: &mut PgConnection, account: &str) -> AppResult<HashMap<String, Author>> {
    type Row = (String, String, Option<i64>, Option<String>);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, cert, revoked_at, revocation FROM principals p WHERE account = $1
         AND EXISTS (SELECT 1 FROM log WHERE log.account = $1 AND log.author = p.id)",
    )
    .bind(account)
    .fetch_all(db)
    .await?;
    // Both texts were checked when they were stored.
    let author = |(id, cert, revoked_at, revocation): Row| {
        let revoked = match revoked_at.zip(revocation) {
            None => None,
            Some((at, text)) => Some((at, serde_json::from_str(&text).ok()?)),
        };
        let cert = serde_json::from_str(&cert).ok()?;
        Some((id, Author { cert, revoked }))
    };
    rows.into_iter()
        .map(author)
        .collect::<Option<_>>()
        .ok_or_else(AppError::internal)
}

/// The first step of a sign-out: until it is done, given up or the session ends, everyone else
/// waits. Otherwise a stolen device could write all the time, and each entry would make the request
/// out of date. The session lasts for as long as it makes requests, see [`extend_hold`]. A later
/// passkey session takes the hold over, so an app that stopped half-way goes on at once.
pub async fn hold(State(state): State<AppState>, caller: Caller) -> AppResult<StatusCode> {
    caller.passkey()?;
    let (_slot, mut tx, account) = caller.write_for(&state, Use::Hold).await?;
    if account.sign_public.is_none() {
        return Err(not_set_up());
    }
    let taken = sqlx::query(
        "UPDATE accounts a SET held_by = s.token_hash
         FROM sessions s WHERE a.id = $1 AND s.token_hash = $2 AND s.expires_at > $3
              AND NOT EXISTS (SELECT 1 FROM sessions h WHERE h.token_hash = a.held_by
                              AND h.expires_at > $3 AND h.began_at > s.began_at)",
    )
    .bind(&caller.account)
    .bind(&caller.token_hash)
    .bind(now_ms())
    .execute(&mut *tx)
    .await?;
    if taken.rows_affected() == 0 {
        return Err(AppError::busy());
    }
    extend_hold(&mut *tx, &caller.token_hash).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Safe to repeat. The hold of another session stays.
pub async fn release(State(state): State<AppState>, caller: Caller) -> AppResult<StatusCode> {
    caller.passkey()?;
    let (_slot, mut tx, _) = caller.write_for(&state, Use::Hold).await?;
    sqlx::query("UPDATE accounts SET held_by = NULL WHERE id = $1 AND held_by = $2")
        .bind(&caller.account)
        .bind(&caller.token_hash)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

pub async fn sign_out_others(
    State(state): State<AppState>,
    caller: Caller,
    request: Request,
) -> AppResult<Json<AccountState>> {
    let passkey = caller.passkey()?;
    let (_slots, body): (_, SignOutOthers) = caller.change(&state, request).await?;
    // Thousands of signatures, which would hold up other requests on this thread.
    let id = caller.account.clone();
    let new = tokio::task::spawn_blocking(move || open(&id, body))
        .await
        .map_err(|_| AppError::internal())??;

    let (_slot, mut tx, account) = caller.write(&state).await?;
    let (Some(old_key), Some(old_manifest)) = (&account.sign_public, &account.manifest) else {
        return Err(not_set_up());
    };
    if !account.held_by_caller {
        return Err(AppError::conflict("hold_needed", "hold the account first"));
    }
    if &new.body.account_sign_public == old_key {
        return Err(bad("the account key is still the old one"));
    }

    let old = verify_signed_manifest(old_key, old_manifest).map_err(|_| AppError::internal())?;
    let head = (
        u64::try_from(account.log_seq).map_err(|_| AppError::internal())?,
        account
            .log_hash
            .clone()
            .unwrap_or_else(|| b64_encode(&[0; 32])),
    );
    let follows = Some(new.manifest.epoch) == old.epoch.checked_add(1)
        && new.manifest.previous == Some(manifest_hash(old_manifest))
        && (new.manifest.log_seq, &new.manifest.log_hash) == (head.0, &head.1);
    if !follows {
        return Err(AppError::conflict(
            "stale_epoch",
            "the account has changed; fetch it and start again",
        ));
    }

    let authors = authors(&mut tx, &caller.account).await?;
    let device = check_certs(&mut tx, &caller.account, &new.certs, &authors).await?;
    check_revocations(&new.revocations, &authors, head.0)?;
    let positions = new.revocations.values();
    let positions = positions.map(|r| (r.log_seq, r.log_hash.as_str()));
    if !are_log_positions(&mut tx, &caller.account, positions).await? {
        return Err(bad("a revocation's log position is not in the log"));
    }
    check_keys(&new, &old, device)?;
    store(&mut tx, &caller, &new, &authors).await?;
    store_prf_wrap(&mut tx, &caller.account, passkey, &new.body.prf_wrap).await?;
    void_late_tombstones(&mut tx, &caller.account, &new.revocations).await?;
    deleted_blobs::keep_only(&mut tx, &caller.account, &new.body.files).await?;
    let result = load_state(&mut tx, &caller).await?;
    tx.commit().await?;
    Ok(Json(result))
}

/// Every old author unchanged, and one new device. Returns its ID.
async fn check_certs<'a>(
    db: &mut PgConnection,
    account: &str,
    certs: &'a [PrincipalCert],
    authors: &HashMap<String, Author>,
) -> AppResult<&'a str> {
    let (old, added): (Vec<_>, Vec<_>) = certs
        .iter()
        .partition(|cert| authors.contains_key(&cert.principal));
    if old.len() != authors.len() {
        return Err(bad("the certificate of an old author is missing"));
    }
    // An expired one is fine: what it wrote was written before.
    if old
        .iter()
        .any(|cert| authors.get(&cert.principal).map(|a| &a.cert) != Some(*cert))
    {
        return Err(bad("the certificate of an old author was changed"));
    }
    let [device] = added[..] else {
        return Err(bad("besides the old authors there must be exactly one"));
    };
    if device.kind != PrincipalKind::Device || device.expires_at.is_some() {
        return Err(bad(
            "the new principal must be a device that does not expire",
        ));
    }
    check_cert_content(account, device)?;
    // IDs are compared across accounts, because a sign-in names only the principal.
    let (known,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM (SELECT id, account, sign_public FROM principals
                                       UNION ALL SELECT id, account, sign_public FROM retired_principals) known
                        WHERE id = $2 OR (account = $1 AND sign_public = $3))",
    )
    .bind(account)
    .bind(&device.principal)
    .bind(&device.sign_public)
    .fetch_one(db)
    .await?;
    if known {
        return Err(AppError::conflict(
            "principal_exists",
            "the new device needs an ID and a key that were never used",
        ));
    }
    Ok(&device.principal)
}

/// Exactly one for each old author: where it was already cut off, otherwise anywhere in the log. After
/// a restore of the server someone whose access had ended can write again, until the owner signs
/// everyone out, and that must not count. The caller checks that the positions are in the log.
fn check_revocations(
    revocations: &HashMap<String, Revocation>,
    authors: &HashMap<String, Author>,
    head: u64,
) -> AppResult<()> {
    let right = |(id, author): (&String, &Author)| {
        revocations
            .get(id)
            .is_some_and(|new| match &author.revoked {
                Some((_, old)) => {
                    (new.revoked_at, new.log_seq, &new.log_hash)
                        == (old.revoked_at, old.log_seq, &old.log_hash)
                }
                None => new.log_seq <= head,
            })
    };
    if revocations.len() == authors.len() && authors.iter().all(right) {
        Ok(())
    } else {
        Err(bad(
            "each old author needs exactly one revocation, at its old position or within the log",
        ))
    }
}

/// A tombstone after its author was cut off does not count, so its record can be written again. The
/// log stays as it is: readers see the same from the signed revocations.
async fn void_late_tombstones(
    db: &mut PgConnection,
    account: &str,
    revocations: &HashMap<String, Revocation>,
) -> AppResult<()> {
    let (authors, ends): (Vec<&str>, Vec<i64>) = revocations
        .values()
        // Already checked to be in the log.
        .map(|r| (r.principal.as_str(), i64::try_from(r.log_seq).unwrap_or(0)))
        .unzip();
    // Not by the latest tombstone: a record can have a late one from before the last sign-out, and
    // a good one after it.
    sqlx::query(
        "DELETE FROM records r WHERE account = $1 AND deleted AND NOT EXISTS (
             SELECT 1 FROM log JOIN unnest($2::text[], $3::bigint[]) AS cut (author, seq) ON cut.author = log.author
             WHERE log.account = $1 AND log.record = r.record AND log.kind = 'deleted' AND log.seq <= cut.seq)",
    )
    .bind(account)
    .bind(authors)
    .bind(ends)
    .execute(db)
    .await?;
    Ok(())
}

/// One more version of each collection's key, and copies for exactly those who need them.
fn check_keys(new: &Opened, old: &Manifest, device: &str) -> AppResult<()> {
    if !new.manifest.keys.keys().eq(COLLECTIONS) {
        return Err(bad("the manifest must list exactly the known collections"));
    }
    let mut expected = HashSet::from([(device, "account".to_owned())]);
    for (name, ids) in &new.manifest.keys {
        if ids.len() != old.keys.get(name).map_or(0, Vec::len) + 1 {
            return Err(bad(
                "each collection needs exactly one more key version than before",
            ));
        }
        // A lost one has no copies. Which are lost is for the client to say: only it can open them.
        for (version, _) in (1..).zip(ids).filter(|(_, id)| id.is_some()) {
            let purpose = format!("collection:{name}:{version}");
            expected.insert((ACCOUNT_PRINCIPAL, purpose.clone()));
            expected.insert((device, purpose));
        }
    }
    let sent: HashSet<(&str, String)> = new
        .body
        .wrapped_keys
        .iter()
        .map(|key| (key.principal.as_str(), key.purpose.clone()))
        .collect();
    if sent != expected || new.body.wrapped_keys.len() != expected.len() {
        return Err(bad("the wrapped keys are not exactly those needed"));
    }
    Ok(())
}

async fn store(
    db: &mut PgConnection,
    caller: &Caller,
    new: &Opened,
    authors: &HashMap<String, Author>,
) -> AppResult<()> {
    let account = &caller.account;
    let kept: Vec<&str> = authors.keys().map(String::as_str).collect();
    sqlx::query(
        "INSERT INTO retired_principals (id, account, sign_public)
         SELECT id, account, sign_public FROM principals WHERE account = $1 AND id <> ALL($2)
         ON CONFLICT (id) DO NOTHING",
    )
    .bind(account)
    .bind(&kept)
    .execute(&mut *db)
    .await?;
    for statement in [
        "DELETE FROM pairings WHERE account = $1",
        // The thief may have used up the agents' share of the day.
        "DELETE FROM usage WHERE account = $1 AND kind LIKE 'log\\_%'",
        "DELETE FROM ceremonies WHERE account = $1",
        // With their sessions, wrapped keys and own account copies.
        "DELETE FROM principals WHERE account = $1",
        "DELETE FROM account_keys WHERE account = $1",
    ] {
        sqlx::query(statement)
            .bind(account)
            .execute(&mut *db)
            .await?;
    }
    // The same passkey can be signed in on several phones.
    sqlx::query("DELETE FROM sessions WHERE account = $1 AND token_hash <> $2")
        .bind(account)
        .bind(&caller.token_hash)
        .execute(&mut *db)
        .await?;
    sqlx::query("DELETE FROM passkeys WHERE account = $1 AND credential_id IS DISTINCT FROM $2")
        .bind(account)
        .bind(&caller.passkey)
        .execute(&mut *db)
        .await?;

    add_certs(db, account, &new.certs, &new.body.certs).await?;
    let now = now_ms();
    let revoked_at = |id: &String| {
        let revoked = authors.get(id).and_then(|author| author.revoked.as_ref());
        revoked.map_or(now, |(at, _)| *at)
    };
    let mut rows = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    for signed in &new.body.revocations {
        let id = serde_json::from_str::<Revocation>(&signed.revocation)
            .map_err(|_| AppError::internal())?
            .principal;
        rows.1.push(revoked_at(&id));
        rows.0.push(id);
        rows.2.push(signed.revocation.as_str());
        rows.3.push(signed.signature.as_str());
    }
    sqlx::query(
        "UPDATE principals p SET revoked_at = new.at, revocation = new.revocation, revocation_signature = new.signature
         FROM unnest($2::text[], $3::bigint[], $4::text[], $5::text[]) AS new (id, at, revocation, signature)
         WHERE p.id = new.id AND p.account = $1",
    )
    .bind(account)
    .bind(rows.0)
    .bind(rows.1)
    .bind(rows.2)
    .bind(rows.3)
    .execute(&mut *db)
    .await?;
    add_wrapped_keys(db, account, &new.body.wrapped_keys).await?;
    let carried = i64::try_from(authors.len()).map_err(|_| AppError::internal())?;
    let versions = new.manifest.keys.values().map(Vec::len).max().unwrap_or(0);
    let versions = i64::try_from(versions).map_err(|_| AppError::internal())?;
    sqlx::query(
        "UPDATE accounts SET sign_public = $2, manifest = $3, manifest_signature = $4,
                carried_principals = $5, carried_key_versions = $6, held_by = NULL
         WHERE id = $1",
    )
    .bind(account)
    .bind(&new.body.account_sign_public)
    .bind(&new.body.manifest.manifest)
    .bind(&new.body.manifest.signature)
    .bind(carried)
    .bind(versions)
    .execute(db)
    .await?;
    Ok(())
}
