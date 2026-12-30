//! The only crate clients call. It holds the keys, checks everything it reads and writes, and never prints.
mod ai;
mod apps;
mod attachments;
mod backup;
mod chat;
mod devices;
mod doses;
mod env;
mod error;
mod fhir;
pub mod forms;
mod model;
mod passkeys;
mod people;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod place;
mod reminders;
mod sharing;
mod simulation;
mod sync;
pub mod text;
mod write;

pub use ai::{AiAccess, AiAsk, Told};
pub use apps::{AppGrant, AppRequest, OFFERED, collection_title, grant_app};
pub use attachments::{attachment, save_new_file};
pub use backup::{Restored, add_recovery, erase, export_recovery, new_recovery};
pub use chat::{ChatMessage, SavedChat, SignedHeaders};
pub use devices::{DeviceInfo, Pairing, approve_pairing, remove_device};
pub use doses::{Take, is_unclear, parse_dose};
pub use env::{Env, SystemRandom};
pub use error::{Error, Result};
pub use hl_account::{Role, UnlockerKind};
pub use hl_crypto::{Hash, Random, Secret, files::MAX_FILE};
pub use hl_log::{
    Allergies, AsNeeded, Conflict, Damage, Detail, Dose, DoseVersion, Notice, NoticeKind, Record, Regimen, Schedule,
    Slot, SlotEntry, SlotState, State,
};
pub use hl_reminders::{ANDROID_LIMIT, DEFAULT_GRACE_MINUTES, End, IOS_LIMIT, KEEP_ON, PUSH_TEXT, Queue, Reminder};
pub use hl_schema::{
    Field, Id, Kind, Map, Moment, TYPES, decimal, id_hex, is_private, json, parse_id, references, time, type_def,
};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub use hl_store::Keyring;
pub use hl_store::{Backup, DeviceSecret, Error as StoreError, KeyFile, RecoveryFile, SecretStore, database_path};
pub use hl_sync::{Http, Transport, check_url};
pub use model::{AppInfo, MemberInfo, PersonInfo, Verification};
pub use passkeys::{
    NewPasskey, PasskeyRequest, add_passkey, connect_with_passkey, opener_from_passkey, passkey_for_backup,
    passkey_options, sign_in_options,
};
#[cfg(not(any(target_os = "ios", target_os = "android")))]
pub use place::default_directory;
pub use reminders::{Alert, AlertText, set_push};
pub use sharing::{accept, delete_account, delete_record, leave, remove_member, revoke_app, set_role, share};
pub use sync::{Problem, SyncReport, connect, sync};
pub use write::Draft;

use backup::Place;
use hl_store::Database;
use model::Model;
use std::path::Path;

/// One account on one device.
pub struct Core {
    pub(crate) db: Database,
    pub(crate) m: Model,
}

impl Core {
    /// A new account with this device as its first unlocker. The caller adds the first person.
    pub fn create(directory: &Path, secrets: &dyn SecretStore, env: Env) -> Result<Self> {
        Self::make(Place::Disk(directory, secrets), None, env, |_, _, _| Ok(()))
    }

    pub fn open(directory: &Path, secrets: &dyn SecretStore, env: Env) -> Result<Self> {
        if !database_path(directory).exists() {
            return Err(Error::NoRecord);
        }
        let secret = secrets.load()?;
        let mut db = Database::open(directory, &secret.database)?;
        let m = db.read(|tx| Model::load(tx, &secret.unlocker, env))?;
        Ok(Self { db, m })
    }

    /// Before `erase`: nothing can be read from the disk or written any more.
    pub fn close(&mut self) -> Result<()> {
        Ok(self.db.close()?)
    }

    /// Reads what another process or a sync wrote since the last call.
    pub fn refresh(&mut self) -> Result<()> {
        let m = &mut self.m;
        self.db.read(|tx| m.reload_if_changed(tx))
    }

    pub fn now(&self) -> jiff::Timestamp {
        self.m.env.now()
    }
    pub fn zone(&self) -> &str {
        &self.m.env.zone
    }
    /// The device moved to another time zone.
    pub fn set_zone(&mut self, zone: &str) -> Result<()> {
        time::zone(zone).ok_or(Error::usage("unknown time zone"))?;
        self.m.env.zone = zone.into();
        Ok(())
    }
    pub fn time_zone(&self) -> jiff::tz::TimeZone {
        time::zone(&self.m.env.zone).unwrap_or(jiff::tz::TimeZone::UTC)
    }
    pub fn today(&self) -> jiff::civil::Date {
        self.time_zone().to_datetime(self.now()).date()
    }
    /// The first moment after this day, on the clock here. An access "until" a day includes the day.
    pub fn end_of(&self, day: jiff::civil::Date) -> Result<jiff::Timestamp> {
        let next = day.tomorrow().and_then(|d| self.time_zone().to_timestamp(d.into()));
        next.map_err(|_| Error::usage("write a date as YYYY-MM-DD"))
    }
    pub fn account_id(&self) -> Hash {
        self.m.me
    }
}
