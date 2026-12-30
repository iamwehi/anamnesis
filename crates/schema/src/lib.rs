//! Event types, deterministic CBOR and validation. No I/O: time and zone rules come from the caller or are compiled in.
pub mod base64url;
pub mod cbor;
mod event;
pub mod json;
pub mod time;
pub mod types;
mod validate;

pub use cbor::{Read, Value};
pub use event::{Clock, Event, Id, Map, Moment, collection_of_target, id_hex, new_id, parse_id};
pub use types::{COLLECTIONS, Field, Kind, TYPES, TypeDef, is_meta, is_private, type_def};
pub use validate::{Mode, decimal, references, validate_data};

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("invalid CBOR: {0}")]
    Cbor(&'static str),
    #[error("{0} is missing")]
    Missing(&'static str),
    /// Names the field and what was expected, never the value: messages may end up in logs.
    #[error("{field}: {problem}")]
    Field { field: String, problem: &'static str },
    #[error("unknown type of entry")]
    UnknownType,
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

pub(crate) fn bad<T>(field: impl Into<String>, problem: &'static str) -> Result<T> {
    Err(Error::Field { field: field.into(), problem })
}
