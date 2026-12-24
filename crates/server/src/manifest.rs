//! The signed account manifest: one statement, with a counter, of who may do what.
//! Clients rely on it to notice a server that hides a revocation or serves an old state. The server
//! checks it too, so that a faulty client cannot store one that every other client will refuse.
use crate::{
    error::{AppError, AppResult},
    util::{COLLECTIONS, b64_encode, check_collection, sha256},
};
use anamnesis_crypto::{verify_next_manifest, verify_signed_manifest};
use anamnesis_protocol::{Manifest, SignedManifest};
use sqlx::PgConnection;
use std::collections::BTreeSet;

const MAX_MANIFEST: usize = 1024 * 1024;
/// With quotes and a comma.
const HASH: usize = 46;

/// What the last sign-out of everyone else kept. It does not count towards the limits, so signing
/// everyone out gives an account room again that a thief filled.
#[derive(Default)]
pub struct Carried {
    pub principals: usize,
    /// Of the collection key with the most.
    pub key_versions: usize,
}
impl Carried {
    /// Keys of all collections together.
    pub fn keys(&self) -> usize {
        self.key_versions * COLLECTIONS.len()
    }
}
pub async fn carried(db: &mut PgConnection, account: &str) -> AppResult<Carried> {
    let (principals, versions): (i64, i64) = sqlx::query_as(
        "SELECT carried_principals, carried_key_versions FROM accounts WHERE id = $1",
    )
    .bind(account)
    .fetch_one(db)
    .await?;
    let count = |n: i64| usize::try_from(n).map_err(|_| AppError::internal());
    Ok(Carried {
        principals: count(principals)?,
        key_versions: count(versions)?,
    })
}

fn bad(message: &'static str) -> AppError {
    AppError::bad_request("bad_manifest", message)
}

/// Checks what does not depend on the rest of the update: the signature, and that it follows the
/// current manifest. `current` is None only at set-up.
pub fn open(
    account: &str,
    sign_public: &str,
    current: Option<&SignedManifest>,
    carried: &Carried,
    signed: &SignedManifest,
) -> AppResult<Manifest> {
    // Each old author has a certificate and a revocation.
    let kept = (2 * carried.principals + carried.keys()) * HASH;
    if signed.manifest.len() > MAX_MANIFEST + kept {
        return Err(bad("the manifest is too long"));
    }
    let manifest = verify_signed_manifest(sign_public, signed)
        .map_err(|_| bad("the manifest is malformed or its signature is not valid"))?;
    if manifest.account != account {
        return Err(bad("the manifest is for another account"));
    }
    for collection in manifest.keys.keys() {
        check_collection(collection)?;
    }
    let current_epoch = match current {
        None => 0,
        Some(current) => {
            verify_signed_manifest(sign_public, current)
                .map_err(|_| AppError::internal())?
                .epoch
        }
    };
    if Some(manifest.epoch) != current_epoch.checked_add(1) {
        return Err(AppError::conflict(
            "stale_epoch",
            "the account has changed; fetch it and start again",
        ));
    }
    if let Some(current) = current {
        verify_next_manifest(sign_public, current, signed)
            .map_err(|_| bad("the manifest does not follow the current one"))?;
    }
    Ok(manifest)
}

/// Whether the account's log had each hash at its position. Position 0 is before the first entry.
pub async fn are_log_positions(
    db: &mut PgConnection,
    account: &str,
    positions: impl IntoIterator<Item = (u64, &str)>,
) -> AppResult<bool> {
    let mut wanted = BTreeSet::new();
    for (seq, hash) in positions {
        match i64::try_from(seq) {
            Ok(0) if hash == b64_encode(&[0; 32]) => {}
            Ok(seq @ 1..) => {
                wanted.insert((seq, hash));
            }
            _ => return Ok(false),
        }
    }
    if wanted.is_empty() {
        return Ok(true);
    }
    let (seqs, hashes): (Vec<i64>, Vec<&str>) = wanted.iter().copied().unzip();
    let (found,): (i64,) = sqlx::query_as(
        "SELECT count(*) FROM unnest($2::bigint[], $3::text[]) AS wanted (seq, hash)
         JOIN log ON log.account = $1 AND log.seq = wanted.seq AND log.hash = wanted.hash",
    )
    .bind(account)
    .bind(seqs)
    .bind(hashes)
    .fetch_one(db)
    .await?;
    Ok(usize::try_from(found) == Ok(wanted.len()))
}

/// Compares the manifest with the account as it is after the update, then makes it current.
pub async fn check_and_store(
    db: &mut PgConnection,
    manifest: &Manifest,
    signed: &SignedManifest,
) -> AppResult<()> {
    let account = &manifest.account;
    let texts: Vec<(String, Option<String>)> =
        sqlx::query_as("SELECT cert, revocation FROM principals WHERE account = $1")
            .bind(account)
            .fetch_all(&mut *db)
            .await?;
    let hashes = |texts: Vec<&String>| {
        let mut hashes: Vec<String> = texts
            .into_iter()
            .map(|text| b64_encode(&sha256(text)))
            .collect();
        hashes.sort_unstable();
        hashes
    };
    if manifest.certs != hashes(texts.iter().map(|(cert, _)| cert).collect()) {
        return Err(bad(
            "the manifest does not list exactly the account's certificates",
        ));
    }
    if manifest.revocations
        != hashes(
            texts
                .iter()
                .filter_map(|(_, revocation)| revocation.as_ref())
                .collect(),
        )
    {
        return Err(bad(
            "the manifest does not list exactly the account's revocations",
        ));
    }

    // Whoever unlocks the account key must be able to open every key version that is not lost.
    let copies: Vec<(String, i64)> =
        sqlx::query_as("SELECT collection, key_version FROM account_keys WHERE account = $1")
            .bind(account)
            .fetch_all(&mut *db)
            .await?;
    let copies: BTreeSet<(&str, i64)> = copies
        .iter()
        .map(|(name, version)| (name.as_str(), *version))
        .collect();
    let listed: BTreeSet<(&str, i64)> = manifest
        .keys
        .iter()
        .flat_map(|(name, ids)| {
            (1i64..)
                .zip(ids)
                .filter(|(_, id)| id.is_some())
                .map(|(version, _)| (name.as_str(), version))
        })
        .collect();
    if copies != listed {
        return Err(bad(
            "the manifest's keys do not match the account copies of the collection keys",
        ));
    }
    let position = (manifest.log_seq, manifest.log_hash.as_str());
    if !are_log_positions(db, account, [position]).await? {
        return Err(bad("the manifest's log position is not in the log"));
    }
    sqlx::query("UPDATE accounts SET manifest = $2, manifest_signature = $3 WHERE id = $1")
        .bind(account)
        .bind(&signed.manifest)
        .bind(&signed.signature)
        .execute(db)
        .await?;
    Ok(())
}
