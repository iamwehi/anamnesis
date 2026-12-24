//! Errors as `ApiError` JSON. Messages never repeat request content.
use anamnesis_protocol::{ApiError, ClosingError};
use axum::{
    Json,
    http::{HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};

#[derive(Debug)]
pub struct AppError {
    pub status: StatusCode,
    pub code: &'static str,
    pub message: &'static str,
    pub retry_after: Option<u64>,
    /// Only with `account_closing`.
    pub erase_at: Option<i64>,
}
pub type AppResult<T> = Result<T, AppError>;

impl AppError {
    pub fn new(status: StatusCode, code: &'static str, message: &'static str) -> Self {
        Self {
            status,
            code,
            message,
            retry_after: None,
            erase_at: None,
        }
    }
    pub fn bad_request(code: &'static str, message: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code, message)
    }
    pub fn unauthorized(code: &'static str, message: &'static str) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, code, message)
    }
    pub fn forbidden(code: &'static str, message: &'static str) -> Self {
        Self::new(StatusCode::FORBIDDEN, code, message)
    }
    pub fn not_found() -> Self {
        Self::new(StatusCode::NOT_FOUND, "not_found", "not found")
    }
    pub fn conflict(code: &'static str, message: &'static str) -> Self {
        Self::new(StatusCode::CONFLICT, code, message)
    }
    pub fn closing(erase_at: i64) -> Self {
        Self {
            erase_at: Some(erase_at),
            ..Self::new(
                StatusCode::LOCKED,
                "account_closing",
                "the account is being deleted; sign in with the passkey to keep it",
            )
        }
    }
    pub fn too_large() -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "too_large",
            "the request is too large",
        )
    }
    pub fn rate_limited(retry_after: u64) -> Self {
        Self {
            retry_after: Some(retry_after.max(1)),
            ..Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                "rate_limited",
                "too many requests, try again later",
            )
        }
    }
    /// Nothing was committed.
    pub fn busy() -> Self {
        Self {
            retry_after: Some(5),
            ..Self::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "busy",
                "the server is busy, try again soon",
            )
        }
    }
    pub fn internal() -> Self {
        Self::new(
            StatusCode::INTERNAL_SERVER_ERROR,
            "internal",
            "internal error",
        )
    }
}

/// Serialization failure, deadlock, lock timeout, too many connections, starting up or shutting
/// down. All of them undo the transaction.
fn is_passing(sqlstate: &str) -> bool {
    matches!(sqlstate, "40001" | "40P01" | "55P03" | "53300" | "57P03")
}

impl From<sqlx::Error> for AppError {
    fn from(error: sqlx::Error) -> Self {
        // A database error's detail can hold column values, so only its SQLSTATE is logged.
        let state = error
            .as_database_error()
            .and_then(|e| e.code())
            .map(|c| c.into_owned());
        if matches!(error, sqlx::Error::PoolTimedOut) || state.as_deref().is_some_and(is_passing) {
            tracing::warn!(sqlstate = state, "the database is too busy");
            return Self::busy();
        }
        let kind = match &error {
            sqlx::Error::Io(_) => "connection",
            sqlx::Error::Database(_) => "database",
            sqlx::Error::RowNotFound => "row not found",
            _ => "other",
        };
        tracing::error!(kind, sqlstate = state, "database error");
        Self::internal()
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (code, message) = (self.code.into(), self.message.into());
        let mut response = match self.erase_at {
            None => (self.status, Json(ApiError { code, message })).into_response(),
            Some(erase_at) => {
                let body = ClosingError {
                    code,
                    message,
                    erase_at,
                };
                (self.status, Json(body)).into_response()
            }
        };
        let headers = response.headers_mut();
        if self.status == StatusCode::UNAUTHORIZED {
            headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        if let Some(seconds) = self.retry_after {
            headers.insert(header::RETRY_AFTER, seconds.into());
        }
        response
    }
}
