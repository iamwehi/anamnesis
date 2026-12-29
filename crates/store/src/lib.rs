//! What stays on the device: one SQLCipher database with raw entries, the secret that opens it, and backup files.
//! Decrypted events are never written, not even into the encrypted database.
mod backup;
mod db;
mod secrets;

pub use backup::{Backup, RecoveryFile};
pub use db::{Blob, Database, StoredEntry, Tx, database_path};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub use secrets::Keyring;
pub use secrets::{DeviceSecret, KeyFile, SecretStore, write_new};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("there is no health record on this computer yet")]
    NotFound,
    #[error("a health record already exists here")]
    Exists,
    #[error("{0} already exists. It may be the only key or copy of something, so it is not replaced")]
    FileExists(std::path::PathBuf),
    #[error("the database cannot be opened with this key")]
    WrongKey,
    #[error("written by a newer version")]
    NewerVersion,
    #[error("no system keyring is available. Use --key-file PATH to keep the key in a file instead")]
    NoKeyring,
    #[error("the key of this database is missing")]
    KeyMissing,
    #[error("the file is not valid: {0}")]
    Invalid(&'static str),
    #[error("the log moved on; try again")]
    Position,
    #[error("the database reported an error")]
    Database(#[source] rusqlite::Error),
    #[error("cannot read or write a file: {0}")]
    Io(#[from] std::io::Error),
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        match e.sqlite_error_code() {
            Some(rusqlite::ErrorCode::NotADatabase) => Error::WrongKey,
            _ => Error::Database(e),
        }
    }
}
impl From<hl_crypto::Error> for Error {
    fn from(e: hl_crypto::Error) -> Self {
        match e {
            hl_crypto::Error::NewerVersion => Error::NewerVersion,
            _ => Error::Invalid("damaged"),
        }
    }
}
impl From<hl_schema::Error> for Error {
    fn from(_: hl_schema::Error) -> Self {
        Error::Invalid("damaged")
    }
}
