//! For programs that want to use a part of somebody's health record: `hl-core` with the identity of an app.
//!
//! 1. [`App::open`] makes keys for this copy of the app, or opens what is there.
//! 2. [`App::link`] is shown as a QR code or opened as a link. The user chooses a person, collections, whether the app
//!    may write, and the last day. Whoever sees the link can connect the app to a record of their own, so show it to
//!    your user only, and never write to "the first" of several people: see [`App::people`].
//! 3. [`App::sync`] gets what the app may read and sends what it wrote. Until the user has decided, it is
//!    [`Failure::NotConnected`].
//!
//! Everything is encrypted on the device of the user, and our server cannot read it. An app can: tell your users what
//! you do with it. Calls block, so make them away from the main thread. The types of entries and their fields are in
//! `FORMAT.md`.
use hl_core::{AppRequest, Core, DeviceSecret, Draft, Env, Error, Http, Id, KeyFile, Moment, SecretStore, parse_id};
use serde_json::Value as Json;
use std::{
    path::Path,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use zeroize::Zeroizing;

uniffi::setup_scaffolding!();

/// The text is for people and never holds health data.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum Failure {
    /// Nobody has connected this app yet. Show the link. After an access has ended, `sync` still works, and the person
    /// is gone from [`App::people`].
    #[error("{text}")]
    NotConnected { text: String },
    /// Everything is saved here. Try again later.
    #[error("{text}")]
    Offline { text: String },
    /// The app may not do this, for example because its access ended.
    #[error("{text}")]
    Refused { text: String },
    /// A value is missing or impossible.
    #[error("{text}")]
    Usage { text: String },
    #[error("{text}")]
    Other { text: String },
}
impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        let text = e.to_string();
        match e {
            Error::UnknownDevice => Self::NotConnected { text: "nobody has connected this app yet".into() },
            Error::Offline => Self::Offline { text },
            Error::Refused(_) => Self::Refused { text },
            Error::Usage(_) | Error::Schema(_) | Error::NotFound(_) | Error::Ambiguous(_) => Self::Usage { text },
            _ => Self::Other { text },
        }
    }
}
type Result<T> = std::result::Result<T, Failure>;

/// Keeps the 64 bytes that open everything of this app: put them into the key store of the platform.
#[uniffi::export(with_foreign)]
pub trait KeyStore: Send + Sync {
    /// `None` only if there is certainly none.
    fn load(&self) -> std::result::Result<Option<Vec<u8>>, KeyStoreError>;
    /// Must fail if there is one already.
    fn save(&self, secret: Vec<u8>) -> std::result::Result<(), KeyStoreError>;
    fn delete(&self) -> std::result::Result<(), KeyStoreError>;
}
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum KeyStoreError {
    #[error("the key of this app cannot be read now")]
    Unavailable,
}
impl From<uniffi::UnexpectedUniFFICallbackError> for KeyStoreError {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Unavailable
    }
}
struct Keys(Arc<dyn KeyStore>);
fn closed(e: KeyStoreError) -> hl_core::StoreError {
    std::io::Error::other(e).into()
}
impl SecretStore for Keys {
    fn load(&self) -> std::result::Result<DeviceSecret, hl_core::StoreError> {
        let bytes = self.0.load().map_err(closed)?.map(Zeroizing::new);
        DeviceSecret::from_bytes(&bytes.ok_or(hl_core::StoreError::KeyMissing)?)
    }
    fn save(&self, secret: &DeviceSecret) -> std::result::Result<(), hl_core::StoreError> {
        self.0.save(secret.to_bytes().to_vec()).map_err(closed)
    }
    fn delete(&self) -> std::result::Result<(), hl_core::StoreError> {
        self.0.delete().map_err(closed)
    }
}

/// Somebody whose record this app may use now.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Person {
    pub id: String,
    /// Empty if the app may not read `background`, where the name is.
    pub name: String,
    pub collections: Vec<String>,
    pub write: bool,
}

/// What a sync did.
#[derive(Debug, Clone, uniffi::Record)]
pub struct Synced {
    pub sent: u32,
    pub received: u32,
    /// Written here and not sent, for example because the access ended first.
    pub waiting: u32,
    /// In words, for the user: something may be missing, or the server does not tell the truth.
    pub problems: Vec<String>,
}

#[derive(uniffi::Object)]
pub struct App {
    core: Mutex<Core>,
    http: Http,
}

impl App {
    fn with(directory: &str, server: &str, zone: String, keys: &dyn SecretStore) -> Result<Arc<Self>> {
        let directory = Path::new(directory);
        let server = hl_core::check_url(server).map_err(Error::from)?;
        let env = Env::system(Some(zone))?;
        let core = match hl_core::database_path(directory).exists() {
            true => Core::open(directory, keys, env)?,
            false => Core::create_app(directory, keys, env, &server)?,
        };
        if !core.is_app() {
            return Err(Error::usage("this folder holds the record of a person, not that of an app").into());
        }
        if core.server() != Some(server.trim_end_matches('/')) {
            return Err(Error::usage("this app was made for another server; use another folder").into());
        }
        let http = Http::new(&server).map_err(Error::from)?;
        Ok(Arc::new(Self { core: Mutex::new(core), http }))
    }
    fn fresh(&self) -> Result<MutexGuard<'_, Core>> {
        let mut core = self.core.lock().unwrap_or_else(PoisonError::into_inner);
        core.refresh()?;
        Ok(core)
    }
}
fn id(text: &str) -> Result<Id> {
    parse_id(text).ok_or_else(|| Error::usage("this is not an ID").into())
}
fn parse(text: &str) -> Result<Json> {
    serde_json::from_str(text).map_err(|_| Error::usage("the data is not JSON").into())
}

#[uniffi::export]
impl App {
    /// `directory` belongs to this app alone. `zone` is the IANA name of the time zone of the device.
    #[uniffi::constructor]
    pub fn open(directory: String, server: String, zone: String, keys: Arc<dyn KeyStore>) -> Result<Arc<Self>> {
        Self::with(&directory, &server, zone, &Keys(keys))
    }
    /// For computers without a key store: the key is in the file `app.key` in the same folder. Whoever can read the
    /// folder can read everything in it.
    #[uniffi::constructor]
    pub fn open_with_key_file(directory: String, server: String, zone: String) -> Result<Arc<Self>> {
        let keys = KeyFile(Path::new(&directory).join("app.key"));
        Self::with(&directory, &server, zone, &keys)
    }

    /// Asks the user for access. Show it as a QR code, or open it as a link on the same device. It holds no secret.
    /// `name` is what the user sees. The collections are `medicines`, `symptoms`, `care`, `background`, `notes` and
    /// `private`: ask only for what you need. The user can give less.
    pub fn link(&self, name: String, collections: Vec<String>, write: bool) -> Result<String> {
        let collections: Vec<&str> = collections.iter().map(String::as_str).collect();
        let request: AppRequest = self.fresh()?.app_request(&name, &collections, write)?;
        Ok(request.link())
    }

    /// Gets what is new and sends what was written here.
    pub fn sync(&self) -> Result<Synced> {
        let report = hl_core::sync(&self.core, &self.http)?;
        let mut core = self.fresh()?;
        let waiting = core.all_unsent()?;
        let failed = report.failed.iter().map(|(_, why)| why.clone());
        let problems = report.problems.iter().map(|(_, p)| p.to_string()).chain(failed).collect();
        let number = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
        Ok(Synced { sent: number(report.sent), received: number(report.received), waiting: number(waiting), problems })
    }

    /// Everyone whose record this app may use now, as far as it knows since the last sync.
    ///
    /// Anyone who saw the link can be in this list, with a record of their own. If you expect one person, remember the
    /// ID that you found when they connected, and stop if there is more than one at that time. Otherwise you could write
    /// your user's health data into the record of a stranger.
    pub fn people(&self) -> Result<Vec<Person>> {
        let core = self.fresh()?;
        let rights = core.app_rights();
        let known = |id: &Id, kind: &str| core.state(id).is_ok_and(|s| s.timeline().iter().any(|r| r.kind == kind));
        let one = |p: hl_core::PersonInfo| {
            let id = parse_id(&p.id)?;
            let (collections, write) = rights.get(&id)?;
            let name = if known(&id, "PersonDetailsUpdated") { p.name } else { String::new() };
            Some(Person { name, collections: collections.iter().cloned().collect(), write: *write, id: p.id })
        };
        Ok(core.people().into_iter().filter_map(one).collect())
    }

    /// The entries of these types, all if there are none, the newest first. Each is JSON with `id`, `type`, `at`,
    /// `author`, `data` and more. An entry that somebody took back is not in the list any more, so do not keep copies.
    ///
    /// Two marks matter: with `set_aside: true` the entry does not count, because somebody chose another one instead.
    /// With `versions`, people disagree about it: these are all versions, and `data` is only the first of them. Show
    /// all of them, or none.
    pub fn entries(&self, person: String, types: Vec<String>) -> Result<Vec<String>> {
        let core = self.fresh()?;
        let mut list = core.state(&id(&person)?)?.timeline();
        list.reverse();
        list.retain(|r| types.is_empty() || types.contains(&r.kind));
        list.iter().map(|r| serde_json::to_string(r).map_err(|_| Error::usage("not JSON").into())).collect()
    }

    /// Saves an entry here. The next sync sends it. `at` is a time such as `2027-01-31T08:15:00Z`; missing means now.
    /// Returns the ID.
    pub fn add(&self, person: String, kind: String, data: String, at: Option<String>) -> Result<String> {
        let mut core = self.fresh()?;
        let at = match at {
            Some(text) => {
                let at = hl_core::time::utc(&text).ok_or_else(|| Error::usage("this is not a time"))?;
                Some(Moment::new(at, core.zone()).map_err(Error::from)?)
            }
            None => None,
        };
        let draft = Draft::from_json(&kind, &parse(&data)?, "app")?;
        Ok(core.add(&id(&person)?, draft.at(at))?.id)
    }
    /// Replaces all data of an entry that this app made. The old version stays in the history.
    pub fn correct(&self, person: String, entry: String, data: String, reason: Option<String>) -> Result<()> {
        let mut core = self.fresh()?;
        core.correct(&id(&person)?, &id(&entry)?, &parse(&data)?, reason.as_deref(), "app")?;
        Ok(())
    }
    /// Takes back an entry that this app made.
    pub fn retract(&self, person: String, entry: String, reason: Option<String>) -> Result<()> {
        self.fresh()?.retract(&id(&person)?, &id(&entry)?, reason.as_deref(), "app")?;
        Ok(())
    }
}
