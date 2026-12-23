//! Sessions and what each kind of principal may do.
use crate::{
    error::{AppError, AppResult},
    gate::{Entry, Lane, Party, Slot},
    state::AppState,
    util::{ApiJson, HOUR, now_ms, random_token, sha256},
};
use anamnesis_protocol::{
    Access, AccountPhase, AccountStatus, Grant, PrincipalKind, Session, SignedManifest,
};
use axum::{
    extract::{FromRequest, FromRequestParts, Request},
    http::{header, request::Parts},
};
use serde::de::DeserializeOwned;
use sqlx::{FromRow, PgConnection, PgExecutor, PgTransaction};
use sqlx_core::types::Json;
use std::{sync::Arc, time::Instant};

/// Enough to set up an account or enrol a device.
const PASSKEY_SESSION: i64 = HOUR;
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
    /// When the session began.
    pub since: i64,
    pub token_hash: Vec<u8>,
    entry: Arc<Entry>,
}

pub fn kind_from_text(kind: &str) -> AppResult<PrincipalKind> {
    match kind {
        "device" => Ok(PrincipalKind::Device),
        "agent" => Ok(PrincipalKind::Agent),
        "recovery" => Ok(PrincipalKind::Recovery),
        _ => Err(AppError::internal()),
    }
}
pub fn kind_to_text(kind: PrincipalKind) -> &'static str {
    match kind {
        PrincipalKind::Device => "device",
        PrincipalKind::Agent => "agent",
        PrincipalKind::Recovery => "recovery",
    }
}

fn not_allowed() -> AppError {
    AppError::forbidden("not_allowed", "this session may not do that")
}
/// Revoked, or removed by a key replacement.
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
            PrincipalKind::Recovery => None,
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
    pub fn recovery(&self) -> AppResult<&Principal> {
        self.require(&[PrincipalKind::Recovery])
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
        self.check(&mut tx).await?;
        Ok((slot, tx))
    }

    /// Whether the session still holds, for a request that may have begun before a revocation, a
    /// freeze, a deletion or a key replacement.
    async fn check(&self, db: &mut PgConnection) -> AppResult<()> {
        load_session(db, &self.token_hash, 0).await?.check()
    }

    /// Locks the account. Whatever ends access takes the same lock, so nothing is accepted after it.
    pub async fn write(
        &self,
        state: &AppState,
    ) -> AppResult<(Slot, PgTransaction<'static>, LockedAccount)> {
        let slot = self.wait(Lane::Write).await?;
        let mut tx = state.db.begin().await?;
        let account = lock_account(&mut tx, &self.account).await?;
        self.check(&mut tx).await?;
        Ok((slot, tx, account))
    }

    fn party(&self) -> Party {
        Party {
            account: self.account.clone(),
            recovery: self.recovery().is_ok(),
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

#[derive(FromRow)]
struct SessionRow {
    account: String,
    created_at: i64,
    ended: bool,
    frozen: bool,
    erase_at: Option<i64>,
    /// The rest is None for a passkey session.
    id: Option<String>,
    kind: Option<String>,
    sign_public: Option<String>,
    grants: Option<Json<Vec<Grant>>>,
    revoked_at: Option<i64>,
    expires_at: Option<i64>,
}
impl SessionRow {
    fn check(&self) -> AppResult<()> {
        check_active(self.revoked_at, self.expires_at)?;
        let recovery = kind_to_text(PrincipalKind::Recovery);
        if self.kind.as_deref() != Some(recovery) {
            check_open(&account_status(self.frozen, self.erase_at))?;
        }
        if self.ended {
            return Err(sign_in_again());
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
        "SELECT s.account, s.created_at, s.ended, a.frozen_at IS NOT NULL AS frozen, a.erase_at,
                p.id, p.kind, p.sign_public, p.grants, p.revoked_at, p.expires_at
         FROM sessions s JOIN accounts a ON a.id = s.account LEFT JOIN principals p ON p.id = s.principal
         WHERE s.token_hash = $1 AND s.expires_at > $2",
    )
    .bind(token_hash)
    .bind(after)
    .fetch_optional(db)
    .await?
    .ok_or_else(sign_in_again)
}

pub fn account_status(frozen: bool, erase_at: Option<i64>) -> AccountStatus {
    let state = match (frozen, erase_at) {
        (true, _) => AccountPhase::Frozen,
        (false, Some(_)) => AccountPhase::Closing,
        (false, None) => AccountPhase::Active,
    };
    AccountStatus { state, erase_at }
}
/// For everyone but the recovery key.
pub fn check_open(status: &AccountStatus) -> AppResult<()> {
    match (status.state, status.erase_at) {
        (AccountPhase::Frozen, _) => Err(AppError::frozen()),
        (_, Some(erase_at)) => Err(AppError::closing(erase_at)),
        _ => Ok(()),
    }
}

impl FromRequestParts<AppState> for Caller {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, AppError> {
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
        row.check()?;
        let principal = match (row.id, row.kind, row.sign_public, row.grants) {
            (Some(id), Some(kind), Some(sign_public), Some(Json(grants))) => Some(Principal {
                id,
                kind: kind_from_text(&kind)?,
                sign_public,
                grants,
            }),
            _ => None,
        };
        let recovery = principal
            .as_ref()
            .is_some_and(|p| p.kind == PrincipalKind::Recovery);
        let party = Party {
            account: row.account.clone(),
            recovery,
        };
        Ok(Self {
            entry: state.gates.enter(party)?,
            account: row.account,
            principal,
            since: row.created_at,
            token_hash,
        })
    }
}

/// Who signed in.
pub enum By<'a> {
    /// The credential ID. None only in tests.
    Passkey(Option<&'a [u8]>),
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
    recovery: bool,
) -> AppResult<(Slot, PgTransaction<'static>, LockedAccount)> {
    let party = Party {
        account: account.to_owned(),
        recovery,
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
        By::Passkey(passkey) => (None, passkey, now + PASSKEY_SESSION),
        By::Principal { id, expires_at } => {
            let end = (now + KEY_SESSION).min(expires_at.unwrap_or(i64::MAX));
            (Some(id), None, end)
        }
    };
    sqlx::query(
        "INSERT INTO sessions (token_hash, account, principal, expires_at, created_at, passkey)
         VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(sha256(&token))
    .bind(account)
    .bind(principal)
    .bind(expires_at)
    .bind(now)
    .bind(passkey)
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
    pub status: AccountStatus,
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
        bool,
        Option<i64>,
    );
    let row: Option<Row> = sqlx::query_as(
        "SELECT sign_public, manifest, manifest_signature, log_seq, log_hash, stored_bytes,
                frozen_at IS NOT NULL, erase_at
             FROM accounts WHERE id = $1 FOR UPDATE",
    )
    .bind(account)
    .fetch_optional(db)
    .await?;
    // The account was erased after the session check.
    let (sign_public, manifest, signature, log_seq, log_hash, stored_bytes, frozen, erase_at) =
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
        status: account_status(frozen, erase_at),
    })
}
