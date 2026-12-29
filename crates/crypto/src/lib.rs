//! The byte formats of section 4: derivation, sealing, entries, signatures. No I/O; randomness is an argument.
//! Every primitive comes from another crate.
pub mod admin;
pub mod entry;
#[cfg(feature = "keys")]
pub mod files;
pub mod hash;
#[cfg(feature = "keys")]
pub mod keys;
pub mod request;
#[cfg(feature = "keys")]
pub mod seal;
#[cfg(feature = "keys")]
mod secret;
pub mod sign;

pub use hash::{Hash, h, label, sha256};
#[cfg(feature = "keys")]
pub use secret::{Random, Secret};

/// Says which check failed, and nothing about the data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("malformed data")]
    Malformed,
    #[error("written by a newer version")]
    NewerVersion,
    #[error("the signature is not valid")]
    Signature,
    #[error("the hash does not match")]
    Hash,
    #[error("cannot be decrypted")]
    Decrypt,
    #[error("the padding is not valid")]
    Padding,
    #[error("too large: one entry holds at most 8191 bytes")]
    TooLarge,
    #[error("the file is larger than 25 MB")]
    FileTooLarge,
    #[error("the system gave no random numbers")]
    Random,
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl From<hl_schema::Error> for Error {
    fn from(_: hl_schema::Error) -> Self {
        Error::Malformed
    }
}

#[cfg(test)]
mod tests;
