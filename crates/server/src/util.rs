//! Small helpers: time, random tokens, encoding, input checks and extractors.
use crate::error::{AppError, AppResult};
use axum::{
    body::Bytes,
    extract::{FromRequest, FromRequestParts, Query, Request},
    http::{StatusCode, request::Parts},
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::de::DeserializeOwned;
use sha2::{Digest, Sha256};

pub const MINUTE: i64 = 60_000;
pub const HOUR: i64 = 60 * MINUTE;
pub const DAY: i64 = 24 * HOUR;

pub fn now_ms() -> i64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX));
    #[cfg(feature = "test-support")]
    let now = now + test_clock::ahead();
    now
}

/// Lets a test move one server's clock. The offset belongs to the task, not to the process, so
/// servers of other tests in the same program keep their time.
#[cfg(feature = "test-support")]
pub mod test_clock {
    use crate::state::AppState;
    use std::sync::{
        Arc,
        atomic::{AtomicI64, Ordering},
    };
    tokio::task_local! { static AHEAD: Arc<AtomicI64>; }
    pub fn ahead() -> i64 {
        AHEAD
            .try_with(|ahead| ahead.load(Ordering::SeqCst))
            .unwrap_or(0)
    }
    pub async fn with<T>(state: &AppState, work: impl Future<Output = T>) -> T {
        AHEAD.scope(state.clock_ahead.clone(), work).await
    }
}

/// 256 random bits from the operating system's generator, base64url.
pub fn random_token() -> String {
    let mut bytes = [0u8; 32];
    rand::fill(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}
pub fn random_id() -> String {
    uuid::Uuid::new_v4().to_string()
}
pub fn sha256(data: impl AsRef<[u8]>) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}

pub fn b64_encode(data: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(data)
}
/// Strict: no padding and no stray trailing bits, so decoding and encoding again gives the same text.
pub fn b64_decode(text: &str) -> AppResult<Vec<u8>> {
    URL_SAFE_NO_PAD.decode(text).map_err(|_| {
        AppError::bad_request("bad_encoding", "a binary value is not unpadded base64url")
    })
}
pub fn check_b64(text: &str, bytes: std::ops::RangeInclusive<usize>) -> AppResult<()> {
    if bytes.contains(&b64_decode(text)?.len()) {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "bad_length",
            "a binary value has a wrong length",
        ))
    }
}

pub fn valid_id(id: &str) -> bool {
    (1..=64).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
pub fn check_id(id: &str) -> AppResult<()> {
    if valid_id(id) {
        Ok(())
    } else {
        Err(AppError::bad_request("bad_id", "an ID is malformed"))
    }
}
/// Only these. Otherwise a stolen device could fill the account with collections that no client
/// knows, and a key replacement would have to carry them all.
pub const COLLECTIONS: [&str; 3] = ["general", "sensitive", "wearable_raw"];
pub fn valid_collection(name: &str) -> bool {
    COLLECTIONS.contains(&name)
}
pub fn check_collection(name: &str) -> AppResult<()> {
    if valid_collection(name) {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "bad_collection",
            "there is no such collection",
        ))
    }
}
/// Characters that cannot be seen, or that reorder the text around them. In a name they could make
/// one agent look like another. This includes the joiner of combined emoji, but not the
/// variation selectors, which many keyboards add to a plain one.
fn is_hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
            '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}'
            | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}'
            | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e0fff}')
}
pub fn check_name(name: &str) -> AppResult<()> {
    if !name.trim().is_empty() && name.len() <= 200 && !name.chars().any(is_hidden) {
        Ok(())
    } else {
        Err(AppError::bad_request(
            "bad_name",
            "the name is empty, too long or has control or invisible characters",
        ))
    }
}

/// JSON body. Rejections do not say what was wrong with which value.
pub struct ApiJson<T>(pub T);
impl<T: DeserializeOwned, S: Send + Sync> FromRequest<S> for ApiJson<T> {
    type Rejection = AppError;
    async fn from_request(request: Request, state: &S) -> Result<Self, AppError> {
        let bytes = Bytes::from_request(request, state)
            .await
            .map_err(|rejection| {
                if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
                    AppError::too_large()
                } else {
                    AppError::bad_request("bad_body", "the request body could not be read")
                }
            })?;
        serde_json::from_slice(&bytes).map(Self).map_err(|_| {
            AppError::bad_request("bad_json", "the request body is not the expected JSON")
        })
    }
}

pub struct ApiQuery<T>(pub T);
impl<T: DeserializeOwned, S: Send + Sync> FromRequestParts<S> for ApiQuery<T> {
    type Rejection = AppError;
    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, AppError> {
        Query::from_request_parts(parts, state)
            .await
            .map(|Query(value)| Self(value))
            .map_err(|_| {
                AppError::bad_request("bad_query", "the query parameters are missing or malformed")
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn base64_must_be_canonical() {
        assert_eq!(b64_decode("AA").unwrap(), [0]);
        for bad in ["AA==", "AB", "A", "+/8", "A A"] {
            assert!(b64_decode(bad).is_err(), "{bad}");
        }
    }
    #[test]
    fn hidden_characters_in_names_are_refused() {
        for good in [
            "Anna's phone",
            "Телефон",
            "هاتف",
            "携帯",
            "My ❤\u{fe0f} phone",
            "a b",
        ] {
            check_name(good).unwrap();
        }
        for hidden in [
            '\0',
            '\n',
            '\u{7f}',
            '\u{9b}',
            '\u{ad}',
            '\u{61c}',
            '\u{200b}',
            '\u{200c}',
            '\u{200d}',
            '\u{200e}',
            '\u{200f}',
            '\u{2028}',
            '\u{202a}',
            '\u{202e}',
            '\u{2060}',
            '\u{2066}',
            '\u{2069}',
            '\u{3164}',
            '\u{feff}',
            '\u{e0041}',
        ] {
            assert!(
                check_name(&format!("Clau{hidden}de")).is_err(),
                "{hidden:?}"
            );
        }
        assert!(check_name(" ").is_err());
    }
    #[test]
    fn only_known_collections_and_plain_ids() {
        for bad in ["", "a:b", "a/b", "..", "a b", &"x".repeat(65)] {
            assert!(!valid_id(bad) && !valid_collection(bad), "{bad}");
        }
        for unknown in ["other", "General", "general "] {
            assert!(!valid_collection(unknown), "{unknown}");
        }
        assert!(COLLECTIONS.into_iter().all(valid_collection));
    }
}
