//! Encrypted local store, sync and account flows. See README.md.
mod account;
#[cfg(feature = "ai")]
pub mod chat;
mod client;
mod db;
mod files;
#[cfg(feature = "ai")]
mod gate;
mod http;
mod import;
mod keys;
mod records;
mod replace;
mod sync;
mod types;

pub use anamnesis_core::rules::RecordView;
pub use client::Client;
pub use files::ScanDraft;
pub use records::View;
pub use types::*;
