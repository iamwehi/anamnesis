//! From raw entries to what is shown: chains, causality, conflicts and computed state. No I/O.
//!
//! [`read_vault`] checks every entry in the order of section 4.5, [`State::new`] computes section 7 from the result.
mod causal;
mod clash;
mod doses;
mod read;
mod rights;
mod state;

pub use doses::{AsNeeded, Dose, DoseVersion, Regimen, Schedule, Slot, SlotEntry, SlotState};
pub use read::{Damage, Item, KeyRing, Notice, NoticeKind, VaultRead, read_vault};
pub use rights::may_write;
pub use state::{Allergies, Conflict, Detail, Record, State};
