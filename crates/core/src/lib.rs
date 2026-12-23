//! Records and rules. No I/O, no clock, no randomness: callers pass those in.
#[cfg(feature = "uniffi")]
uniffi::setup_scaffolding!();
pub mod model;
pub mod rules;
pub use model::*;
