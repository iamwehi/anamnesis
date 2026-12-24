//! Sessions and what each kind of principal may do.
use crate::{
    error::{AppError, AppResult},
    gate::{Entry, Lane, Party, Slot},
    state::AppState,
    util::{ApiJson, HOUR, MINUTE, now_ms, random_token, sha256},
};
use anamnesis_protocol::{Access, Grant, PrincipalKind, Session, SignedManifest};
use axum::{
    extract::{FromRequest, FromRequestParts, Request},
    http::{header, request::Parts},
};
use serde::de::DeserializeOwned;
use sqlx::{FromRow, PgConnection, PgExecutor, PgTransaction};
use sqlx_core::types::Json;
use std::{sync::Arc, time::Instant};

/// Whatever is open only to a passkey session needs one that began just now. So they are all short.
const PASSKEY_SESSION: i64 = 5 * MINUTE;
/// Only a session that holds its account can last longer: [`PASSKEY_SESSION`] after its last
/// request, and this long in total. It cannot do more for it, see [`Caller::fresh_passkey`].
const LONGEST_HOLD: i64 = 60 * MINUTE;
const KEY_SESSION: i64 = 24 * HOUR;

#[derive(Debug, Clone)]
pub struct Principal {
    pub id: String,
    pub kind: PrincipalKind,
    pub sign_public: String,
    grants: Vec<Grant>,
}

/// The caller of an authenticated route. Its principal was valid when the request arrived;
/// [`Caller::write`] checks it again under the account lock.
///
/// Database work of a caller goes through [`Caller::read`], [`Caller::write`] or a slot of
/// [`Caller::wait`], never straight to the pool. See [`crate::gate`].
pub struct Caller {
    pub account: String,
    /// None for a passkey session.
    pub principal: Option<Principal>,
    /// The credential ID, for a passkey session.
    pub passkey: Option<Vec<u8>>,
    pub token_hash: Vec<u8>,
    began_at: i64,
    entry: Arc<Entry>,
}

pub fn kind_from_text(kind: &str) -> AppResult<PrincipalKind> {
    match kind {
        "device" => Ok(PrincipalKind::Device),
        "agent" => Ok(PrincipalKind::Agent),
        _ => Err(AppError::internal()),
    }
}
pub fn kind_to_text(kind: PrincipalKind) -> &'static str {
    match kind {
        PrincipalKind::Device => "device",
        PrincipalKind::Agent => "agent",
    }
}

fn not_allowed() -> AppError {
    AppError::forbidden("not_allowed", "this session may not do that")
}
/// A stolen device that is still signed in must not get further than this.
pub fn passkey_needed() -> AppError {
    AppError::forbidden("passkey_needed", "sign in with the passkey to do that")
}
/// Revoked, or removed when everyone else was signed out.
pub fn access_ended() -> AppError {
    AppError::unauthorized("principal_revoked", "access was revoked")
}
pub fn check_active(revoked_at: Option<i64>, expires_at: Option<i64>) -> AppResult<()> {
    if revoked_at.is_some() {
        return Err(access_ended());
    }
    if expires_at.is_some_and(|at| at <= now_ms()) {
        return Err(AppError::unauthorized(
            "principal_expired",
            "access has expired",
        ));
    }
    Ok(())
}

impl Principal {
    /// Devices hold the account key, so every collection is open to them.
    fn access(&self, collection: &str) -> Option<Access> {
        match self.kind {
            PrincipalKind::Device => Some(Access::Full),
            PrincipalKind::Agent => self
                .grants
                .iter()
                .find(|g| g.collection == collection)
                .map(|g| g.access),
        }
    }
    pub fn may_read(&self, collection: &str) -> bool {
        self.access(collection).is_some()
    }
    pub fn may_push(&self, collection: &str) -> bool {
        matches!(
            self.access(collection),
            Some(Access::Full | Access::ReadAndPropose)
        )
    }
    /// None: no filter.
    pub fn readable_collections(&self) -> Option<Vec<String>> {
        (self.kind == PrincipalKind::Agent)
            .then(|| self.grants.iter().map(|g| g.collection.clone()).collect())
    }
}

impl Caller {
    pub fn require(&self, kinds: &[PrincipalKind]) -> AppResult<&Principal> {
        self.principal
            .as_ref()
            .filter(|p| kinds.contains(&p.kind))
            .ok_or_else(not_allowed)
    }
    pub fn device(&self) -> AppResult<&Principal> {
        self.require(&[PrincipalKind::Device])
    }
    pub fn device_or_agent(&self) -> AppResult<&Principal> {
        self.require(&[PrincipalKind::Device, PrincipalKind::Agent])
    }
    /// The credential ID of a passkey session.
    pub fn passkey(&self) -> AppResult<&[u8]> {
        self.passkey.as_deref().ok_or_else(passkey_needed)
    }
    /// As [`Caller::passkey`], but not for a session that lasts longer because of a hold. That one
    /// may only read, bring files back and sign everyone else out.
    pub fn fresh_passkey(&self) -> AppResult<&[u8]> {
        self.passkey()
            .ok()
            .filter(|_| now_ms() < self.began_at + PASSKEY_SESSION)
            .ok_or_else(passkey_needed)
    }
    pub fn device_or_passkey(&self) -> AppResult<()> {
        self.device().map(|_| ()).or(self.passkey().map(|_| ()))
    }
    pub fn is_agent(&self) -> bool {
        self.principal
            .as_ref()
            .is_some_and(|p| p.kind == PrincipalKind::Agent)
    }

    /// Waits behind this account's other requests of the same sort.
    pub async fn wait(&self, lane: Lane) -> AppResult<Slot> {
        self.entry.wait(lane).await
    }

    /// One snapshot, so that everything read in it fits together. Keep the slot until the end.
    pub async fn read(&self, state: &AppState) -> AppResult<(Slot, PgTransaction<'static>)> {
        let slot = self.wait(Lane::Read).await?;
        let mut tx = state.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
            .execute(&mut *tx)
            .await?;
        load_session(&mut *tx, &self.token_hash, 0)
            .await?
            .check(Use::Read)?;
        Ok((slot, tx))
    }

    /// Locks the account. Whatever ends access takes the same lock, so nothing is accepted after it.
    pub async fn write(
        &self,
        state: &AppState,
    ) -> AppResult<(Slot, PgTransaction<'static>, LockedAccount)> {
        self.write_for(state, Use::Write).await
    }
    /// The request may have begun before a revocation, a deletion or a hold, so the session is
    /// checked again.
    pub async fn write_for(
        &self,
        state: &AppState,
        purpose: Use,
    ) -> AppResult<(Slot, PgTransaction<'static>, LockedAccount)> {
        let slot = self.wait(Lane::Write).await?;
        let mut tx = state.db.begin().await?;
        let mut account = lock_account(&mut tx, &self.account).await?;
        let session = load_session(&mut *tx, &self.token_hash, 0).await?;
        session.check(purpose)?;
        account.held_by_caller = session.holds;
        Ok((slot, tx, account))
    }

    fn party(&self) -> Party {
        Party {
            account: self.account.clone(),
            passkey: self.passkey.is_some(),
        }
    }

    pub fn count_change(&self, state: &AppState) -> AppResult<()> {
        let limit = state.config.limits.account_changes;
        state
            .change_rates
            .take(self.party(), limit, Instant::now())
            .map_err(AppError::rate_limited)
    }

    /// Reads the body of a request that changes keys or principals. Of two at once the later is
    /// refused, before it takes a connection from the pool. Keep the slots until the end.
    pub async fn change<T: DeserializeOwned>(
        &self,
        state: &AppState,
        request: Request,
    ) -> AppResult<([Slot; 2], T)> {
        self.count_change(state)?;
        let body_slot = self.wait(Lane::ChangeBody).await?;
        // Before the change slot, so that a slow sender does not hold up the others.
        let ApiJson(body) = ApiJson::from_request(request, state).await?;
        let slot = self.entry.try_now(Lane::Change).ok_or_else(|| AppError {
            retry_after: Some(1),
            ..AppError::conflict(
                "account_busy",
                "the account is being changed; fetch it and start again",
            )
        })?;
        Ok(([body_slot, slot], body))
    }
}

/// What a session is needed for, where the account's state matters.
#[derive(Clone, Copy, PartialEq)]
pub enum Use {
    Read,
    Write,
    /// Deleting the account or keeping it, which must work while it is closing.
    Closing,
    /// Holding the account, which may take over another passkey session's hold.
    Hold,
}

#[derive(FromRow)]
struct SessionRow {
    account: String,
    passkey: Option<Vec<u8>>,
    erase_at: Option<i64>,
    /// By another session that still lasts.
    held: bool,
    /// By this one, if it still lasts.
    holds: bool,
    began_at: i64,
    /// The rest is None for a passkey session.
    id: Option<String>,
    kind: Option<String>,
    sign_public: Option<String>,
    grants: Option<Json<Vec<Grant>>>,
    revoked_at: Option<i64>,
    expires_at: Option<i64>,
}
impl SessionRow {
    fn check(&self, purpose: Use) -> AppResult<()> {
        check_active(self.revoked_at, self.expires_at)?;
        if purpose != Use::Closing {
            check_open(self.erase_at)?;
        }
        // Another passkey session may read, so that it can prepare to take the hold over.
        let waits = match purpose {
            Use::Hold => false,
            Use::Read => self.passkey.is_none(),
            Use::Write | Use::Closing => true,
        };
        if self.held && waits {
            return Err(AppError::busy());
        }
        Ok(())
    }
}

fn sign_in_again() -> AppError {
    AppError::unauthorized("unauthorized", "sign in again")
}

/// The session as it is now. It must last beyond `after`.
async fn load_session(
    db: impl PgExecutor<'_>,
    token_hash: &[u8],
    after: i64,
) -> AppResult<SessionRow> {
    // The lookup is by hash, so its timing says nothing useful about a token.
    sqlx::query_as(
        "SELECT s.account, s.passkey, s.began_at, a.erase_at,
                h.token_hash IS NOT NULL AND h.token_hash <> s.token_hash AS held,
                h.token_hash IS NOT NULL AND h.token_hash = s.token_hash AS holds,
                p.id, p.kind, p.sign_public, p.grants, p.revoked_at, p.expires_at
         FROM sessions s JOIN accounts a ON a.id = s.account LEFT JOIN principals p ON p.id = s.principal
              LEFT JOIN sessions h ON h.token_hash = a.held_by AND h.expires_at > $3
         WHERE s.token_hash = $1 AND s.expires_at > $2",
    )
    .bind(token_hash)
    .bind(after)
    .bind(now_ms())
    .fetch_optional(db)
    .await?
    .ok_or_else(sign_in_again)
}

/// Whether a session that still lasts holds the account. The caller has locked it.
pub async fn is_held(db: &mut PgConnection, account: &str) -> AppResult<bool> {
    let (held,): (bool,) = sqlx::query_as(
        "SELECT EXISTS (SELECT 1 FROM accounts a JOIN sessions s ON s.token_hash = a.held_by
                        WHERE a.id = $1 AND s.expires_at > $2)",
    )
    .bind(account)
    .bind(now_ms())
    .fetch_one(db)
    .await?;
    Ok(held)
}

/// Every request of the session that holds its account makes both last longer, up to a limit that
/// counts from the sign-in. Nobody else's requests do.
pub async fn extend_hold(db: impl PgExecutor<'_>, token_hash: &[u8]) -> AppResult<()> {
    let now = now_ms();
    sqlx::query(
        "UPDATE sessions s SET expires_at = least($2, s.began_at + $3) FROM accounts a
         WHERE s.token_hash = $1 AND s.expires_at > $4 AND a.id = s.account AND a.held_by = s.token_hash",
    )
    .bind(token_hash)
    .bind(now + PASSKEY_SESSION)
    .bind(LONGEST_HOLD)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub fn check_open(erase_at: Option<i64>) -> AppResult<()> {
    erase_at.map_or(Ok(()), |at| Err(AppError::closing(at)))
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        let caller = Self::signed_in(parts, state, Use::Read).await?;
        Ok(caller)
    }
}

/// A passkey session, also of an account that is closing.
pub struct Owner(pub Caller);
impl FromRequestParts<AppState> for Owner {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
        // As a read: whether it must wait for a hold is decided under the account lock.
        let caller = Caller::signed_in(parts, state, Use::Closing).await?;
        caller.fresh_passkey()?;
        Ok(Self(caller))
    }
}

impl Caller {
    async fn signed_in(parts: &Parts, state: &AppState, purpose: Use) -> AppResult<Self> {
        let token = parts
            .headers
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split_once(' '))
            .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("bearer"))
            .map(|(_, token)| token.trim())
            .ok_or_else(sign_in_again)?;
        let token_hash = sha256(token);
        let row = load_session(&state.quick, &token_hash, now_ms()).await?;
        row.check(purpose)?;
        if row.holds {
            extend_hold(&state.quick, &token_hash).await?;
        }
        let principal = match (row.id, row.kind, row.sign_public, row.grants) {
            (Some(id), Some(kind), Some(sign_public), Some(Json(grants))) => Some(Principal {
                id,
                kind: kind_from_text(&kind)?,
                sign_public,
                grants,
            }),
            _ => None,
        };
        let party = Party {
            account: row.account.clone(),
            passkey: row.passkey.is_some(),
        };
        Ok(Self {
            entry: state.gates.enter(party)?,
            account: row.account,
            principal,
            passkey: row.passkey,
            token_hash,
            began_at: row.began_at,
        })
    }
}

/// Who signed in.
pub enum By<'a> {
    /// The credential ID.
    Passkey(&'a [u8]),
    Principal {
        id: &'a str,
        expires_at: Option<i64>,
    },
}

/// Locks the account for a sign-in, once the caller has shown its key or passkey. The gate keeps
/// repeated sign-ins from piling up at the lock.
pub async fn lock_for_sign_in(
    state: &AppState,
    account: &str,
    passkey: bool,
) -> AppResult<(Slot, PgTransaction<'static>, LockedAccount)> {
    let party = Party {
        account: account.to_owned(),
        passkey,
    };
    let slot = state.gates.enter(party)?.wait(Lane::Write).await?;
    let mut tx = state.db.begin().await?;
    let account = lock_account(&mut tx, account).await?;
    Ok((slot, tx, account))
}

/// Makes a session. Only the token's hash is stored.
pub async fn new_session(db: &mut PgConnection, account: &str, by: By<'_>) -> AppResult<Session> {
    let token = random_token();
    let now = now_ms();
    let (principal, passkey, expires_at) = match by {
        By::Passkey(passkey) => (None, Some(passkey), now + PASSKEY_SESSION),
        By::Principal { id, expires_at } => {
            let end = (now + KEY_SESSION).min(expires_at.unwrap_or(i64::MAX));
            (Some(id), None, end)
        }
    };
    sqlx::query(
        "INSERT INTO sessions (token_hash, account, principal, expires_at, passkey, began_at) VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(sha256(&token))
    .bind(account)
    .bind(principal)
    .bind(expires_at)
    .bind(passkey)
    .bind(now)
    .execute(db)
    .await?;
    Ok(Session {
        token,
        account: account.to_owned(),
        principal: principal.map(str::to_owned),
        expires_at,
    })
}

pub struct LockedAccount {
    pub sign_public: Option<String>,
    /// None before set-up.
    pub manifest: Option<SignedManifest>,
    pub log_seq: i64,
    pub log_hash: Option<String>,
    pub stored_bytes: i64,
    pub erase_at: Option<i64>,
    /// Set by [`Caller::write_for`]. While anyone else holds it, that refuses.
    pub held_by_caller: bool,
}
/// Every write to an account goes through this row lock, which puts them in one order.
pub async fn lock_account(db: &mut PgConnection, account: &str) -> AppResult<LockedAccount> {
    type Row = (
        Option<String>,
        Option<String>,
        Option<String>,
        i64,
        Option<String>,
        i64,
        Option<i64>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT sign_public, manifest, manifest_signature, log_seq, log_hash, stored_bytes, erase_at
             FROM accounts WHERE id = $1 FOR UPDATE",
    )
    .bind(account)
    .fetch_optional(db)
    .await?;
    // The account was erased after the session check.
    let (sign_public, manifest, signature, log_seq, log_hash, stored_bytes, erase_at) =
        row.ok_or_else(sign_in_again)?;
    let manifest = manifest
        .zip(signature)
        .map(|(manifest, signature)| SignedManifest {
            manifest,
            signature,
        });
    Ok(LockedAccount {
        sign_public,
        manifest,
        log_seq,
        log_hash,
        stored_bytes,
        erase_at,
        held_by_caller: false,
    })
}
