//! Replacing the account key and the recovery key of a frozen account. See `docs/round-3.md`,
//! section 4.4, for the checks. Nothing that the old account key signed counts afterwards.
use crate::{
    auth::Caller,
    error::{AppError, AppResult},
    routes::{
        account::{
            MAX_SIGNED_TEXT, add_certs, add_wrapped_keys, check_cert_content, no_duplicates,
        },
        lock::end_ceremonies,
    },
    state::AppState,
    util::{COLLECTIONS, b64_encode, check_b64, now_ms},
};
use anamnesis_crypto::{
    ACCOUNT_PRINCIPAL, cert_hashes, manifest_hash, revocation_hashes, verify_cert,
    verify_key_replacement, verify_revocation, verify_signed_manifest,
};
use anamnesis_protocol::*;
use axum::{
    extract::{Request, State},
    http::StatusCode,
};
use sqlx::PgConnection;
use std::collections::{HashMap, HashSet};

fn bad(message: &'static str) -> AppError {
    AppError::bad_request("bad_replacement", message)
}

/// A request whose signatures by its own account key are all valid.
struct Opened {
    body: KeyReplacement,
    certs: Vec<PrincipalCert>,
    revocations: HashMap<String, Revocation>,
    manifest: Manifest,
}

/// Every check that needs only the request.
fn open(account: &str, body: KeyReplacement) -> AppResult<Opened> {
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

pub async fn replace_key(
    State(state): State<AppState>,
    caller: Caller,
    request: Request,
) -> AppResult<StatusCode> {
    // The stored key: a session's principal is always read from the database.
    let recovery_key = caller.recovery()?.sign_public.clone();
    let (_slots, body): (_, KeyReplacement) = caller.change(&state, request).await?;
    // Thousands of signatures, which would hold up other requests on this thread.
    let id = caller.account.clone();
    let new = tokio::task::spawn_blocking(move || open(&id, body))
        .await
        .map_err(|_| AppError::internal())??;

    let (_slot, mut tx, account) = caller.write(&state).await?;
    if account.status.state != AccountPhase::Frozen {
        return Err(AppError::conflict(
            "account_not_frozen",
            "freeze the account first",
        ));
    }
    let (Some(old_key), Some(old_manifest)) = (&account.sign_public, &account.manifest) else {
        return Err(AppError::internal());
    };
    let new_key = &new.body.account_sign_public;
    let (used,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM used_account_keys WHERE account = $1 AND sign_public = $2)",
    )
    .bind(&caller.account)
    .bind(new_key)
    .fetch_one(&mut *tx)
    .await?;
    if used || new_key == old_key {
        return Err(AppError::conflict(
            "account_key_used",
            "this account key was used before; make a new one",
        ));
    }
    verify_key_replacement(
        &recovery_key,
        &caller.account,
        old_key,
        new_key,
        &new.body.manifest,
        &new.body.authorization,
    )
    .map_err(|_| {
        AppError::bad_request(
            "bad_authorization",
            "the recovery key did not sign this replacement",
        )
    })?;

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
    let (device, recovery) = check_certs(&mut tx, &caller.account, &new.certs, &authors).await?;
    check_revocations(&new.revocations, &authors, &head)?;
    check_keys(&new, &old, device, recovery)?;
    store(&mut tx, &caller.account, &new, old_key, &authors).await?;
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Every old author unchanged, one new device and one new recovery principal. Returns the new two.
async fn check_certs<'a>(
    db: &mut PgConnection,
    account: &str,
    certs: &'a [PrincipalCert],
    authors: &HashMap<String, Author>,
) -> AppResult<(&'a str, &'a str)> {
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
    let wrong = || {
        bad(
            "besides the old authors there must be exactly one new device and one recovery principal",
        )
    };
    let [one, two] = added[..] else {
        return Err(wrong());
    };
    let (device, recovery) = match (one.kind, two.kind) {
        (PrincipalKind::Device, PrincipalKind::Recovery) => (one, two),
        (PrincipalKind::Recovery, PrincipalKind::Device) => (two, one),
        _ => return Err(wrong()),
    };
    for cert in [device, recovery] {
        check_cert_content(account, cert)?;
        if cert.expires_at.is_some() {
            return Err(bad("the new device and recovery key may not expire"));
        }
    }
    let ids = [&device.principal, &recovery.principal].map(String::as_str);
    let keys = [&device.sign_public, &recovery.sign_public].map(String::as_str);
    // IDs are compared across accounts, because a sign-in names only the principal.
    let (known,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM (SELECT id, account, sign_public FROM principals
                                       UNION ALL SELECT id, account, sign_public FROM retired_principals) known
                        WHERE id = ANY($2) OR (account = $1 AND sign_public = ANY($3)))",
    )
    .bind(account)
    .bind(ids)
    .bind(keys)
    .fetch_one(db)
    .await?;
    if known || keys[0] == keys[1] {
        return Err(AppError::conflict(
            "principal_exists",
            "the new device and recovery key need IDs and keys that were never used",
        ));
    }
    Ok((&device.principal, &recovery.principal))
}

/// Exactly one for each old author: where it was already cut off, otherwise at the end of the log.
fn check_revocations(
    revocations: &HashMap<String, Revocation>,
    authors: &HashMap<String, Author>,
    head: &(u64, String),
) -> AppResult<()> {
    let right = |(id, author): (&String, &Author)| {
        revocations
            .get(id)
            .is_some_and(|new| match &author.revoked {
                Some((_, old)) => {
                    (new.revoked_at, new.log_seq, &new.log_hash)
                        == (old.revoked_at, old.log_seq, &old.log_hash)
                }
                None => (new.log_seq, &new.log_hash) == (head.0, &head.1),
            })
    };
    if revocations.len() == authors.len() && authors.iter().all(right) {
        Ok(())
    } else {
        Err(bad(
            "each old author needs exactly one revocation, at its old position or at the end of the log",
        ))
    }
}

/// One more version of each collection's key, and copies for exactly those who need them.
fn check_keys(new: &Opened, old: &Manifest, device: &str, recovery: &str) -> AppResult<()> {
    if !new.manifest.keys.keys().eq(COLLECTIONS) {
        return Err(bad("the manifest must list exactly the known collections"));
    }
    let account_key = "account".to_owned();
    let mut expected = HashSet::from([(device, account_key.clone()), (recovery, account_key)]);
    for (name, ids) in &new.manifest.keys {
        if ids.len() != old.keys.get(name).map_or(0, Vec::len) + 1 {
            return Err(bad(
                "each collection needs exactly one more key version than before",
            ));
        }
        for version in 1..=ids.len() {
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
    account: &str,
    new: &Opened,
    old_key: &str,
    authors: &HashMap<String, Author>,
) -> AppResult<()> {
    let kept: Vec<&str> = authors.keys().map(String::as_str).collect();
    sqlx::query(
        "INSERT INTO retired_principals (id, account, sign_public)
         SELECT id, account, sign_public FROM principals WHERE account = $1 AND id <> ALL($2)",
    )
    .bind(account)
    .bind(&kept)
    .execute(&mut *db)
    .await?;
    sqlx::query("INSERT INTO used_account_keys (account, sign_public) VALUES ($1, $2)")
        .bind(account)
        .bind(old_key)
        .execute(&mut *db)
        .await?;
    end_ceremonies(db, account).await?;
    for statement in [
        "DELETE FROM sessions WHERE account = $1",
        // With their PRF wraps.
        "DELETE FROM passkeys WHERE account = $1",
        // With their wrapped keys.
        "DELETE FROM principals WHERE account = $1",
        "DELETE FROM account_keys WHERE account = $1",
        // Used up by the thief, perhaps, and the owner now has devices to scan.
        "DELETE FROM usage WHERE account = $1 AND kind IN ('pairing_minute', 'pairing_day')",
    ] {
        sqlx::query(statement)
            .bind(account)
            .execute(&mut *db)
            .await?;
    }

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
                replacement_authorization = $5, carried_principals = $6, carried_key_versions = $7, frozen_at = NULL, erase_at = NULL
         WHERE id = $1",
    )
    .bind(account)
    .bind(&new.body.account_sign_public)
    .bind(&new.body.manifest.manifest)
    .bind(&new.body.manifest.signature)
    .bind(&new.body.authorization)
    .bind(carried)
    .bind(versions)
    .execute(db)
    .await?;
    Ok(())
}
