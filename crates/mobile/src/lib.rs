//! The interface of `hl-core` for the iPhone and Android apps.
//!
//! Every call blocks, so the apps make them away from the main thread. Answers are JSON with the same shapes as
//! `hl --json`. No call has a default person: the caller always names one.
mod chat;
mod page;

pub use chat::Conversation;
pub use page::{TextPiece, page_text};

use hl_core::{
    Alert, AppGrant, AppRequest, Backup, Core, DeviceSecret, Draft, Env, Error, Hash, Http, Id, Moment, NewPasskey,
    Pairing, PasskeyRequest, Record, RecoveryFile, Role, SecretStore, Take, is_private, parse_dose, parse_id, text,
    time,
};
use serde_json::{Value as Json, json};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};
use zeroize::Zeroizing;

uniffi::setup_scaffolding!();

/// What the app shows. `kind` is for the program, the text for people. Never health data.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum Failure {
    #[error("{text}")]
    NoRecord { text: String },
    #[error("{text}")]
    Usage { text: String },
    #[error("{text}")]
    Refused { text: String },
    #[error("{text}")]
    Conflict { text: String },
    #[error("{text}")]
    Offline { text: String },
    #[error("{text}")]
    Server { text: String },
    #[error("{text}")]
    Damaged { text: String },
    #[error("{text}")]
    Other { text: String },
}
impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        let text = e.to_string();
        match e {
            Error::NoRecord => Self::NoRecord { text },
            Error::Usage(_) | Error::Schema(_) | Error::Ambiguous(_) | Error::NotFound(_) => Self::Usage { text },
            Error::Refused(_) => Self::Refused { text },
            Error::Conflict(_) => Self::Conflict { text },
            Error::Offline => Self::Offline { text },
            Error::Server(_) | Error::UnknownDevice => Self::Server { text },
            e if e.is_damage() => Self::Damaged { text },
            _ => Self::Other { text },
        }
    }
}
type Result<T> = std::result::Result<T, Failure>;

fn usage(text: &str) -> Failure {
    Error::usage(text).into()
}

/// Keeps the 64 bytes that open everything: the Keychain, or a file wrapped by a key of the Android Keystore.
#[uniffi::export(with_foreign)]
pub trait SecretKeeper: Send + Sync {
    /// `None` only if there is certainly none. While the phone is locked, it is an error.
    fn load(&self) -> std::result::Result<Option<Vec<u8>>, KeeperError>;
    /// Must fail if there is one already.
    fn save(&self, secret: Vec<u8>) -> std::result::Result<(), KeeperError>;
    fn delete(&self) -> std::result::Result<(), KeeperError>;
}
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum KeeperError {
    #[error("{NO_KEY}")]
    Unavailable,
}
impl From<uniffi::UnexpectedUniFFICallbackError> for KeeperError {
    fn from(_: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Unavailable
    }
}

pub const NO_KEY: &str = "the key of this device cannot be read now";
struct Keeper(Arc<dyn SecretKeeper>);
fn closed(_: KeeperError) -> hl_core::StoreError {
    std::io::Error::other(NO_KEY).into()
}
impl SecretStore for Keeper {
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

/// The forms for everything that a person can enter, as JSON.
#[uniffi::export]
pub fn forms() -> String {
    hl_core::forms::forms().to_string()
}

/// `1.000` is one for some people and a thousand for others: ask, do not guess.
#[uniffi::export]
pub fn is_unclear(number: String) -> bool {
    hl_core::is_unclear(&number)
}

/// What an app asks for, from its link. The name is what the app calls itself; nobody has checked it.
#[uniffi::export]
pub fn app_request(link: String) -> Result<String> {
    let app = AppRequest::read(&link)?;
    // In the order in which people see them. Private entries are never chosen in advance.
    let asked = hl_core::OFFERED.iter().filter(|c| app.collections.contains(**c));
    let one = |c: &&str| json!({"id": c, "title": hl_core::collection_title(c), "private": is_private(c)});
    let asked: Vec<Json> = asked.map(one).collect();
    Ok(json!({"id": hex::encode(app.id()), "name": app.name, "write": app.write, "collections": asked}).to_string())
}

#[derive(uniffi::Record)]
pub struct Passkey {
    pub ceremony: String,
    /// The `publicKey` object of WebAuthn, in JSON.
    pub options: String,
}
impl From<PasskeyRequest> for Passkey {
    fn from(r: PasskeyRequest) -> Self {
        Self { ceremony: r.ceremony, options: r.options }
    }
}
impl From<Passkey> for PasskeyRequest {
    fn from(r: Passkey) -> Self {
        Self { ceremony: r.ceremony, options: r.options }
    }
}

/// Where the data of this app is, before there is an account.
#[derive(uniffi::Object)]
pub struct Place {
    directory: PathBuf,
    keeper: Keeper,
    zone: String,
    server: String,
    http: Http,
}

impl Place {
    fn env(&self) -> hl_core::Result<Env> {
        Env::system(Some(self.zone.clone()))
    }
    fn restore_with(
        &self,
        backup: &Backup,
        opener: &RecoveryFile,
        connect: impl FnOnce(&Health) -> hl_core::Result<()>,
    ) -> Result<Restored> {
        let done = Core::restore(&self.directory, &self.keeper, self.env()?, backup, opener)?;
        let health = self.health(done.core)?;
        // The records are here either way.
        let problem = connect(&health).err().map(|e| e.to_string());
        Ok(Restored { health, damaged: done.damaged, problem })
    }
    /// For the desktop app. Phones remove their whole folder.
    pub fn erase(&self) -> hl_core::Result<()> {
        hl_core::erase(&self.directory, &self.keeper)
    }
    fn health(&self, core: Core) -> Result<Arc<Health>> {
        let http = Http::new(&self.server).map_err(Error::from)?;
        Ok(Arc::new(Health { core: Mutex::new(core), http, failed: Mutex::default() }))
    }
}

#[uniffi::export]
impl Place {
    /// `zone` is the IANA name of the zone the phone is in.
    #[uniffi::constructor]
    pub fn new(directory: String, server: String, zone: String, keeper: Arc<dyn SecretKeeper>) -> Result<Arc<Self>> {
        let http = Http::new(&server).map_err(Error::from)?;
        Ok(Arc::new(Self { directory: directory.into(), keeper: Keeper(keeper), zone, server, http }))
    }

    pub fn has_record(&self) -> bool {
        hl_core::database_path(&self.directory).exists()
    }
    pub fn open(&self) -> Result<Arc<Health>> {
        self.health(Core::open(&self.directory, &self.keeper, self.env()?)?)
    }

    /// An account that only this phone can open, until a passkey, a second device or a recovery file is added.
    pub fn create(&self) -> Result<Arc<Health>> {
        self.health(Core::create(&self.directory, &self.keeper, self.env()?)?)
    }

    /// From the two files that were kept. `connected`: the record was on the server, so this phone goes there again.
    pub fn restore(&self, backup: Vec<u8>, recovery: Vec<u8>, connected: bool) -> Result<Restored> {
        let backup = Backup::decode(&backup).map_err(Error::from)?;
        let recovery = RecoveryFile::decode(&Zeroizing::new(recovery)).map_err(Error::from)?;
        self.restore_with(&backup, &recovery, |health| match connected {
            true => hl_core::connect(&health.core, &health.http, &self.server, Some(&recovery)),
            false => Ok(()),
        })
    }
    /// What to give to the platform to open a backup with a passkey. Without the server this works too, but then the
    /// answer cannot connect this phone again.
    pub fn backup_passkey_options(&self, connected: bool) -> Result<Passkey> {
        if let Some(request) = connected.then(|| hl_core::sign_in_options(&self.http).ok()).flatten() {
            return Ok(request.into());
        }
        let address = self.server.split_once("://").map_or(self.server.as_str(), |(_, rest)| rest);
        let host = address.split(['/', ':']).next().unwrap_or_default();
        let options = hl_core::passkey_for_backup(host, &mut self.env()?)?;
        Ok(Passkey { ceremony: String::new(), options })
    }
    /// From a backup and the platform's answer to `backup_passkey_options`.
    pub fn restore_with_passkey(
        &self,
        backup: Vec<u8>,
        request: Passkey,
        credential: String,
        connected: bool,
    ) -> Result<Restored> {
        let credential = Zeroizing::new(credential);
        let backup = Backup::decode(&backup).map_err(Error::from)?;
        let opener = hl_core::opener_from_passkey(&backup, credential.clone())?;
        self.restore_with(&backup, &opener, |health| match (connected, request.ceremony.is_empty()) {
            (false, _) => Ok(()),
            (true, true) => Err(Error::Offline),
            (true, false) => {
                let request = request.into();
                hl_core::connect_with_passkey(&health.core, &health.http, &self.server, &request, credential)
            }
        })
    }

    pub fn passkey_options(&self) -> Result<Passkey> {
        Ok(hl_core::passkey_options(None, &self.http)?.into())
    }
    /// `None`: the provider gave no key at creation. Use `ask_again`, then this with its answer.
    pub fn create_with_passkey(
        &self,
        request: Passkey,
        credential: String,
        again: Option<String>,
    ) -> Result<Option<Arc<Health>>> {
        let new = NewPasskey::read(&request.into(), Zeroizing::new(credential), again.map(Zeroizing::new))?;
        let Some(new) = new else { return Ok(None) };
        let core = Core::create_with_passkey(&self.directory, &self.keeper, self.env()?, &self.server, &new)?;
        self.health(core).map(Some)
    }
    /// Options for a login with the new passkey, only to get its key.
    pub fn ask_again(&self, request: Passkey, credential: String) -> Result<String> {
        let credential = Zeroizing::new(credential);
        Ok(PasskeyRequest::from(request).ask_again(&credential, &mut self.env()?)?)
    }

    pub fn sign_in_options(&self) -> Result<Passkey> {
        Ok(hl_core::sign_in_options(&self.http)?.into())
    }
    pub fn sign_in(&self, request: Passkey, credential: String) -> Result<Arc<Health>> {
        let (request, credential) = (request.into(), Zeroizing::new(credential));
        let env = self.env()?;
        self.health(Core::sign_in(&self.directory, &self.keeper, env, &self.http, &self.server, &request, credential)?)
    }

    /// Shows a code that a device of the account scans.
    pub fn start_pairing(&self) -> Result<Arc<NewDevice>> {
        Ok(Arc::new(NewDevice(Pairing::start(&mut self.env()?, &self.http)?)))
    }
    /// `None`: nobody has scanned the code yet.
    pub fn finish_pairing(&self, device: &NewDevice) -> Result<Option<Arc<Health>>> {
        let done = device.0.finish(&self.directory, &self.keeper, || self.env(), &self.http, &self.server)?;
        done.map(|core| self.health(core)).transpose()
    }
}

#[derive(uniffi::Record)]
pub struct Restored {
    pub health: Arc<Health>,
    /// Part of the backup is damaged. Everything before the damage is here.
    pub damaged: bool,
    /// Why the server did not take this phone back.
    pub problem: Option<String>,
}

#[derive(uniffi::Object)]
pub struct NewDevice(Pairing);
#[uniffi::export]
impl NewDevice {
    /// The text of the QR code. Show it on the screen only.
    pub fn code(&self) -> String {
        hex::encode(self.0.code())
    }
}

/// The open record.
#[derive(uniffi::Object)]
pub struct Health {
    core: Mutex<Core>,
    http: Http,
    /// What the last sync could not do, by person. It is said until a later sync can.
    failed: Mutex<Vec<(Option<String>, String)>>,
}

fn id(text: &str) -> Result<Id> {
    parse_id(text).ok_or_else(|| usage("this is not an ID"))
}
fn account(text: &str) -> Result<Hash> {
    let mut out = [0; 32];
    hex::decode_to_slice(text.trim(), &mut out).map_err(|_| usage("this is not an account"))?;
    Ok(out)
}
fn role(text: &str) -> Result<Role> {
    [Role::Owner, Role::Editor, Role::Logger, Role::Viewer]
        .into_iter()
        .find(|r| r.as_str() == text)
        .ok_or_else(|| usage("this is not a role"))
}
fn parse(json: &str) -> Result<Json> {
    serde_json::from_str(json).map_err(|_| usage("this is not JSON"))
}

impl Health {
    /// For the desktop app, which is written in Rust and has some screens that phones do not have.
    pub fn with<T>(&self, work: impl FnOnce(&mut Core) -> hl_core::Result<T>) -> Result<T> {
        Ok(work(&mut *self.fresh()?)?)
    }
    /// For the desktop app, before `Place::erase`. A sync that still runs has this record too, and fails from now on.
    pub fn close(&self) -> hl_core::Result<()> {
        self.lock().close()
    }
    fn lock(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(PoisonError::into_inner)
    }
    /// The extension of the app may have written since the last call.
    fn fresh(&self) -> Result<MutexGuard<'_, Core>> {
        let mut core = self.lock();
        core.refresh()?;
        Ok(core)
    }
    fn moment(core: &Core, instant: Option<String>) -> Result<Option<Moment>> {
        let Some(text) = instant else { return Ok(None) };
        let at = time::utc(&text).ok_or_else(|| usage("this is not a time"))?;
        Ok(Some(Moment::new(at, core.zone()).map_err(Error::from)?))
    }
}

/// A record as lists and details show it: with its title and its fields in words.
fn shown(core: &Core, person: &Id, r: &Record) -> Result<Json> {
    let words = core.words(person, true)?;
    let fields = |data: &Json| {
        let list = words.details(&r.kind, data).into_iter();
        list.map(|(name, value)| json!({"name": hl_core::forms::label(&name.replace(' ', "_")), "value": value}))
            .collect::<Vec<_>>()
    };
    let (title, line) = (hl_core::forms::title(&r.kind), words.short_line(r));
    Ok(json!({
        "record": r,
        "title": title,
        "line": if line.is_empty() { title.clone() } else { line },
        "when": text::moment(&r.at),
        "author": core.author_name(&r.author),
        "fields": text::versions(r).into_iter().map(fields).collect::<Vec<_>>(),
    }))
}
fn shown_all(core: &Core, person: &Id, list: Vec<Record>, private: bool) -> Result<Vec<Json>> {
    list.iter().filter(|r| private || !is_private(&r.collection)).map(|r| shown(core, person, r)).collect()
}

#[uniffi::export]
impl Health {
    /// The phone moved. Call it on every start and on every change of the time zone.
    pub fn set_zone(&self, zone: String) -> Result<()> {
        Ok(self.lock().set_zone(&zone)?)
    }

    // ---- people ----

    pub fn people(&self) -> Result<String> {
        let core = self.fresh()?;
        let broken: Vec<Json> =
            core.broken_records().into_iter().map(|(id, why)| json!({"id": id, "why": why})).collect();
        Ok(json!({"people": core.people(), "broken": broken, "account": hex::encode(core.account_id()),
            "names": core.names()})
        .to_string())
    }
    /// A name for an account, a device or an app, by its ID. It stays on this phone.
    pub fn set_name(&self, key: String, name: String) -> Result<()> {
        Ok(self.fresh()?.set_name(&key, &name)?)
    }
    /// Returns the ID.
    pub fn add_person(&self, name: String) -> Result<String> {
        Ok(self.fresh()?.add_person(&name, "ui")?.id)
    }

    // ---- today ----

    /// Everyone's doses of a day (`YYYY-MM-DD`), by person. Without a day, today.
    pub fn day(&self, date: Option<String>) -> Result<String> {
        let core = self.fresh()?;
        let day = match date {
            Some(d) => time::date(&d).ok_or_else(|| usage("this is not a date"))?,
            None => core.today(),
        };
        let mut people = Vec::new();
        for info in core.people().into_iter().filter(|p| !p.pending) {
            let p = id(&info.id)?;
            let author = |a: &str| core.author_name(a);
            let slots: Vec<Json> = core
                .slots(&p, day)?
                .into_iter()
                .map(|s| here(&core, s))
                .map(|s| {
                    let authors: Vec<String> = s.entries.iter().map(|e| author(&e.author)).collect();
                    json!({"slot": s, "state": s.state.text(), "dose": doses(&s.doses), "authors": authors, "amounts": amounts(&s)})
                })
                .collect();
            let zone = core.time_zone();
            let as_needed: Vec<Json> = core
                .state(&p)?
                .as_needed(day, &zone)
                .into_iter()
                .map(|a| json!({"dose": doses(&a.doses), "plan": a}))
                .collect();
            people.push(json!({"person": info, "slots": slots, "as_needed": as_needed}));
        }
        Ok(json!({"date": day.to_string(), "people": people}).to_string())
    }

    /// What is logged for a slot now. Show it before anything is added to it.
    pub fn slot(&self, person: String, slot: String) -> Result<String> {
        let core = self.fresh()?;
        let found = core.slot(&id(&person)?, &slot)?.map(|s| here(&core, s));
        let authors: Vec<String> = found.iter().flat_map(|s| &s.entries).map(|e| core.author_name(&e.author)).collect();
        let amounts = found.as_ref().map(amounts).unwrap_or_default();
        let dose = found.as_ref().map(|s| doses(&s.doses)).unwrap_or_default();
        Ok(json!({"slot": found, "dose": dose, "authors": authors, "amounts": amounts}).to_string())
    }

    /// `dose` such as "50 mg"; without it as planned, and then `shown` is the planned dose that the user sees: if the plan
    /// says something else by now, nothing is saved. `known`: the entries of this slot that the user has seen.
    #[allow(clippy::too_many_arguments)]
    pub fn take(
        &self,
        person: String,
        medicine: String,
        slot: Option<String>,
        dose: Option<String>,
        shown: Option<String>,
        instant: Option<String>,
        note: Option<String>,
        known: Vec<String>,
    ) -> Result<String> {
        let (p, medicine) = (id(&person)?, id(&medicine)?);
        let dose = dose.map(|d| parse_dose(&d)).transpose()?;
        let mut core = self.fresh()?;
        let at = Self::moment(&core, instant)?;
        let mut take = Take { medicine, dose, slot, at, note, known };
        if let (None, Some(shown)) = (&take.dose, shown) {
            let planned = core.planned_dose(&p, &take)?;
            if text::dose(&planned) != shown {
                return Err(Error::Refused("the plan has just changed; nothing was saved, look again").into());
            }
            take.dose = Some(planned);
        }
        let saved = core.take(&p, take, "ui")?;
        Ok(self::shown(&core, &p, &saved)?.to_string())
    }
    pub fn skip(&self, person: String, slot: String, reason: Option<String>, known: Vec<String>) -> Result<String> {
        let p = id(&person)?;
        let mut core = self.fresh()?;
        let saved = core.skip(&p, &slot, reason.as_deref(), None, &known, "ui")?;
        Ok(shown(&core, &p, &saved)?.to_string())
    }

    // ---- records ----

    /// Medicines with their plans, and what is current.
    pub fn medicines(&self, person: String) -> Result<String> {
        let (core, p) = (self.fresh()?, id(&person)?);
        let (state, today) = (core.state(&p)?, core.today());
        let zone = core.zone().to_owned();
        let plans: Vec<Json> = state
            .regimens()
            .into_iter()
            .map(|r| {
                let words: Vec<Json> = r
                    .versions
                    .iter()
                    .map(|v| {
                        let how = if v.stopped { "stopped".into() } else { text::schedule(&v.schedule, &zone) };
                        json!({"from": v.from, "until": v.until, "dose": text::dose(&v.dose), "schedule": how,
                            "stopped": v.stopped, "reason": v.reason})
                    })
                    .collect();
                // Which of `words` counts today. The last one can begin next month.
                let now = r.on(today).and_then(|now| r.versions.iter().rposition(|v| v == now));
                json!({"current": r.is_current(today), "now": now, "words": words, "plan": r})
            })
            .collect();
        let medicines = shown_all(&core, &p, state.list("MedicineDefined"), false)?;
        Ok(json!({"medicines": medicines, "plans": plans}).to_string())
    }

    /// `state` is `active`, `none_known` or `not_recorded`; the headline says the same in words. Never an empty list.
    pub fn allergies(&self, person: String) -> Result<String> {
        use hl_core::Allergies::*;
        let (core, p) = (self.fresh()?, id(&person)?);
        let found = core.state(&p)?.allergies();
        let headline = found.headline();
        let (state, list) = match found {
            Active { allergies } => ("active", allergies),
            NoneKnown { event } => ("none_known", vec![*event]),
            NotRecorded => ("not_recorded", vec![]),
        };
        let list = shown_all(&core, &p, list, true)?;
        Ok(json!({"state": state, "headline": headline, "records": list}).to_string())
    }

    /// All that counts of some types, newest first. No types means everything.
    pub fn records(&self, person: String, types: Vec<String>, private: bool, limit: u32) -> Result<String> {
        let (core, p) = (self.fresh()?, id(&person)?);
        let mut list = core.state(&p)?.timeline();
        list.reverse();
        // What programs read is asked for by its type. Among the others it would hide what people wrote.
        let wanted = |kind: &String| if types.is_empty() { kind != "AccessLogged" } else { types.contains(kind) };
        list.retain(|r| wanted(&r.kind) && (private || !is_private(&r.collection)));
        let more = list.len() > limit as usize;
        list.truncate(limit as usize);
        Ok(json!({"records": shown_all(&core, &p, list, private)?, "more": more}).to_string())
    }
    /// One entry as it counts now, or null.
    pub fn record(&self, person: String, record: String) -> Result<String> {
        let (core, p) = (self.fresh()?, id(&person)?);
        let found = core.state(&p)?.record(&id(&record)?);
        Ok(found.map(|r| shown(&core, &p, &r)).transpose()?.unwrap_or(Json::Null).to_string())
    }
    pub fn appointments(&self, person: String) -> Result<String> {
        let (core, p) = (self.fresh()?, id(&person)?);
        Ok(json!({"appointments": core.state(&p)?.appointments()}).to_string())
    }
    /// Still open: diagnoses, implants, symptoms and recommendations.
    pub fn open_items(&self, person: String) -> Result<String> {
        let (core, p) = (self.fresh()?, id(&person)?);
        let s = core.state(&p)?;
        Ok(json!({
            "diagnoses": shown_all(&core, &p, s.active_diagnoses(), false)?,
            "implants": shown_all(&core, &p, s.implants(), false)?,
            "symptoms": shown_all(&core, &p, s.open_symptoms(), false)?,
            "recommendations": shown_all(&core, &p, s.open_recommendations(), false)?,
        })
        .to_string())
    }
    /// The entry as first written, then everything that changed it.
    pub fn history(&self, person: String, record: String) -> Result<String> {
        let (core, p) = (self.fresh()?, id(&person)?);
        let list = core.state(&p)?.history(&id(&record)?);
        Ok(json!({"history": shown_all(&core, &p, list, true)?}).to_string())
    }
    /// The lines from which the user picks for the emergency card. Private entries are never among them.
    pub fn card(&self, person: String) -> Result<String> {
        let (core, p) = (self.fresh()?, id(&person)?);
        let (state, today) = (core.state(&p)?, core.today());
        let mut lines = Vec::new();
        let mut add = |section: &str, key: &str, text: String| {
            lines.push(json!({"section": section, "key": key, "text": text}));
        };
        let words = core.words(&p, false)?;
        let allergies = state.allergies();
        let headline = allergies.headline();
        if let hl_core::Allergies::Active { allergies } = allergies {
            for a in allergies {
                add("allergies", &a.id, words.label(&a));
            }
        } else {
            add("allergies", "allergies", headline.into());
        }
        for r in state.regimens().into_iter().filter(|r| r.is_current(today)) {
            let name = text::clean(r.medicine_name.as_deref().unwrap_or("unknown medicine"));
            let text = match (&r.conflict, r.on(today)) {
                (Some(_), _) => format!("{name}: contradicting plans"),
                (None, Some(v)) => {
                    format!("{name}: {}, {}", text::dose(&v.dose), text::schedule(&v.schedule, core.zone()))
                }
                (None, None) => {
                    let day = |v: &hl_core::DoseVersion| hl_core::time::date(&v.from);
                    let next = r.versions.iter().find(|v| !v.stopped && day(v).is_some_and(|d| d > today));
                    let next = next.map_or(r.start.as_str(), |v| &v.from);
                    // It was taken before and is not taken now. The card must not read as if it were.
                    let paused = r.versions.iter().any(|v| day(v).is_some_and(|d| d <= today));
                    format!("{name}: {}from {next}", if paused { "paused, again " } else { "" })
                }
            };
            add("medicines", &r.id, text);
        }
        let contacts = state.list("ContactRecorded");
        let sections =
            [("diagnoses", state.active_diagnoses()), ("implants", state.implants()), ("contacts", contacts)];
        for (section, list) in sections {
            for r in list.iter().filter(|r| !is_private(&r.collection)) {
                add(section, &r.id, words.short_line(r));
            }
        }
        for d in state.details().iter().filter(|d| d.field == "blood_type") {
            let values: Vec<&str> = d.values.iter().filter_map(Json::as_str).collect();
            add("details", "blood_type", values.join(" / "));
        }
        Ok(json!({"name": core.person_info(&p)?.name, "lines": lines}).to_string())
    }

    /// Saves one entry. `data` is the JSON of the type, as in `hl add TYPE --json -`.
    pub fn add(
        &self,
        person: String,
        kind: String,
        data: String,
        instant: Option<String>,
        refs: Vec<String>,
    ) -> Result<String> {
        let p = id(&person)?;
        let refs = refs.iter().map(|r| id(r)).collect::<Result<Vec<_>>>()?;
        let mut data = parse(&data)?;
        let mut core = self.fresh()?;
        core.complete_form(&kind, &mut data)?;
        let draft = Draft::from_json(&kind, &data, "ui")?;
        let at = Self::moment(&core, instant)?;
        let saved = core.add(&p, draft.at(at).refs(refs))?;
        Ok(shown(&core, &p, &saved)?.to_string())
    }
    /// `data` replaces all data of the entry. `seen` is the data that the user began with: if somebody changed it since,
    /// nothing is saved, because the new entry would hide theirs without a word.
    pub fn correct(
        &self,
        person: String,
        record: String,
        seen: String,
        data: String,
        reason: Option<String>,
    ) -> Result<String> {
        let (p, record, seen, mut data) = (id(&person)?, id(&record)?, parse(&seen)?, parse(&data)?);
        let mut core = self.fresh()?;
        let now = core.state(&p)?.record(&record).ok_or_else(|| usage("this entry is not here"))?;
        if now.data != seen || now.retracted {
            return Err(Error::Refused("somebody just changed this entry; nothing was saved, look again").into());
        }
        core.complete_correction(&now.kind, &mut data, &seen)?;
        let saved = core.correct(&p, &record, &data, reason.as_deref(), "ui")?;
        Ok(shown(&core, &p, &saved)?.to_string())
    }
    pub fn retract(&self, person: String, record: String, reason: Option<String>) -> Result<()> {
        self.fresh()?.retract(&id(&person)?, &id(&record)?, reason.as_deref(), "ui")?;
        Ok(())
    }

    /// Everything that contradicts itself, with all versions. Only a person chooses.
    pub fn conflicts(&self, person: String) -> Result<String> {
        let (core, p) = (self.fresh()?, id(&person)?);
        let state = core.state(&p)?;
        let mut out = Vec::new();
        for c in state.conflicts() {
            let list = c.events.iter().filter_map(|e| state.record(&parse_id(e)?)).collect();
            out.push(json!({"about": c.about, "subject": c.subject, "choices": shown_all(&core, &p, list, true)?}));
        }
        Ok(json!({"conflicts": out}).to_string())
    }
    pub fn resolve(&self, person: String, events: Vec<String>, keep: Vec<String>) -> Result<()> {
        let ids = |list: &[String]| list.iter().map(|t| id(t)).collect::<Result<Vec<_>>>();
        let (events, keep) = (ids(&events)?, ids(&keep)?);
        self.fresh()?.resolve(&id(&person)?, &events, &keep, None, "ui")?;
        Ok(())
    }

    // ---- files ----

    pub fn attach(
        &self,
        person: String,
        name: String,
        media_type: String,
        data: Vec<u8>,
        about: Option<String>,
    ) -> Result<String> {
        let p = id(&person)?;
        let about = about.map(|a| id(&a)).transpose()?;
        let mut core = self.fresh()?;
        let saved = core.attach(&p, &name, &media_type, &data, about, "ui")?;
        Ok(shown(&core, &p, &saved)?.to_string())
    }
    /// Only for showing it. It is never written to the disk of the phone without encryption.
    pub fn file(&self, person: String, record: String) -> Result<Vec<u8>> {
        Ok(hl_core::attachment(&self.core, &self.http, &id(&person)?, &id(&record)?)?)
    }
    /// `format` is `json` or `fhir`. The result is not encrypted; ask before calling this.
    pub fn export(&self, person: String, format: String, private: bool) -> Result<String> {
        let (core, p) = (self.fresh()?, id(&person)?);
        match format.as_str() {
            "json" => Ok(format!("{:#}\n", core.export_json(&p, private)?)),
            "fhir" => Ok(core.export_fhir(&p)?),
            _ => Err(usage("there is no such format")),
        }
    }

    // ---- account and devices ----

    pub fn connect(&self, server: String) -> Result<()> {
        Ok(hl_core::connect(&self.core, &self.http, &server, None)?)
    }
    pub fn sync(&self) -> Result<String> {
        let report = hl_core::sync(&self.core, &self.http)?;
        let failed = report.failed.iter().map(|(who, why)| ((who != "account").then(|| who.clone()), why.clone()));
        *self.failed.lock().unwrap_or_else(PoisonError::into_inner) = failed.collect();
        let problems: Vec<Json> = report
            .problems
            .iter()
            .map(|(id, p)| json!({"person": id, "text": p.to_string(), "serious": p.is_serious()}))
            .collect();
        Ok(json!({"sent": report.sent, "received": report.received, "problems": problems, "ended": report.ended,
            "failed": report.failed, "claims": report.claims})
        .to_string())
    }
    /// What the last sync found, how much waits, and whether losing this phone would lose everything.
    pub fn status(&self) -> Result<String> {
        let mut core = self.fresh()?;
        let mut unsent = core.unsent_passkeys()?;
        for p in core.people() {
            let p = id(&p.id)?;
            unsent += core.unsent(&p)? + core.unsent_files(&p)?;
        }
        let failed = self.failed.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let found = core.sync_problems().into_iter().map(|(p, t)| (p.map(hex::encode), t));
        let problems: Vec<Json> = found.chain(failed).map(|(p, t)| json!({"person": p, "text": t})).collect();
        let backed_up = core.is_backed_up()?;
        Ok(json!({"server": core.server(), "unsent": unsent, "problems": problems, "backed_up": backed_up,
            "account": hex::encode(core.account_id())})
        .to_string())
    }
    /// The content of a new recovery file. Whoever has it and a copy of the data can open everything. It opens nothing
    /// before `add_recovery`: store it first and read it back, so that no file counts that nobody has.
    pub fn new_recovery(&self) -> Result<Vec<u8>> {
        Ok(hl_core::new_recovery(&self.core)?.encode().as_bytes().to_vec())
    }
    /// `stored` is what the file holds now.
    pub fn add_recovery(&self, stored: Vec<u8>) -> Result<()> {
        let file = RecoveryFile::decode(&Zeroizing::new(stored)).map_err(Error::from)?;
        Ok(hl_core::add_recovery(&self.core, Some(&self.http), &file)?)
    }
    pub fn save_backup(&self, path: String) -> Result<()> {
        Ok(self.fresh()?.save_backup(Path::new(&path))?)
    }

    pub fn passkey_options(&self) -> Result<Passkey> {
        Ok(hl_core::passkey_options(Some(&self.core), &self.http)?.into())
    }
    /// False: ask again, as in `Place::create_with_passkey`.
    pub fn add_passkey(&self, request: Passkey, credential: String, again: Option<String>) -> Result<bool> {
        let new = NewPasskey::read(&request.into(), Zeroizing::new(credential), again.map(Zeroizing::new))?;
        let Some(new) = new else { return Ok(false) };
        hl_core::add_passkey(&self.core, &self.http, &new)?;
        Ok(true)
    }
    pub fn devices(&self) -> Result<String> {
        Ok(json!({"devices": self.fresh()?.devices()?}).to_string())
    }
    /// Lets in the device whose code was scanned. Ask for biometrics first.
    pub fn approve_device(&self, code: String) -> Result<()> {
        let code = hex::decode(code.trim()).map_err(|_| usage("this is not the code of a new device"))?;
        Ok(hl_core::approve_pairing(&self.core, &self.http, &code)?)
    }
    pub fn remove_device(&self, name: String) -> Result<()> {
        let device = self.fresh()?.find_device(&name)?;
        Ok(hl_core::remove_device(&self.core, &self.http, &device)?)
    }

    // ---- sharing ----

    pub fn share(&self, person: String, with: String, as_role: String) -> Result<()> {
        Ok(hl_core::share(&self.core, &self.http, &id(&person)?, &account(&with)?, role(&as_role)?)?)
    }
    pub fn accept(&self, person: String) -> Result<()> {
        Ok(hl_core::accept(&self.core, &self.http, &id(&person)?)?)
    }
    pub fn set_role(&self, person: String, member: String, new_role: String) -> Result<()> {
        Ok(hl_core::set_role(&self.core, &self.http, &id(&person)?, &account(&member)?, role(&new_role)?)?)
    }
    pub fn remove_member(&self, person: String, member: String) -> Result<()> {
        Ok(hl_core::remove_member(&self.core, &self.http, &id(&person)?, &account(&member)?)?)
    }
    pub fn leave(&self, person: String) -> Result<()> {
        Ok(hl_core::leave(&self.core, &self.http, &id(&person)?)?)
    }
    /// Deletes a record for good, here and on the server, for everybody it is shared with.
    pub fn delete_record(&self, person: String) -> Result<()> {
        let on_server = self.lock().server().is_some();
        let http = on_server.then_some(&self.http as &dyn hl_core::Transport);
        Ok(hl_core::delete_record(&self.core, http, &id(&person)?)?)
    }
    /// Deletes the account on the server. Clear this device afterwards.
    pub fn delete_account(&self) -> Result<()> {
        Ok(hl_core::delete_account(&self.core, &self.http)?)
    }
    pub fn apps(&self, person: String) -> Result<String> {
        let core = self.fresh()?;
        let one = |a: hl_core::AppInfo| {
            // "Until" includes this day.
            let last = a.until.and_then(|t| t.checked_sub(jiff::SignedDuration::from_secs(1)).ok());
            let last = last.map(|t| core.time_zone().to_datetime(t).date().to_string());
            let titles: Vec<&str> = a.collections.iter().map(|c| hl_core::collection_title(c)).collect();
            json!({"id": a.id, "name": a.name, "write": a.write, "collections": titles, "last_day": last})
        };
        Ok(json!({"apps": core.apps(&id(&person)?)?.into_iter().map(one).collect::<Vec<_>>()}).to_string())
    }
    /// `link` is what the app shows, `last_day` a date. The app gets no more than it asked for.
    #[allow(clippy::too_many_arguments)]
    pub fn connect_app(
        &self,
        person: String,
        link: String,
        collections: Vec<String>,
        write: bool,
        history: bool,
        last_day: String,
    ) -> Result<()> {
        let (p, app) = (id(&person)?, AppRequest::read(&link)?);
        let day = time::date(&last_day).ok_or_else(|| usage("choose the last day"))?;
        let until = self.fresh()?.end_of(day)?;
        let grant = AppGrant { collections: collections.into_iter().collect(), write, history, until };
        Ok(hl_core::grant_app(&self.core, &self.http, &p, &app, &grant)?)
    }
    pub fn revoke_app(&self, person: String, app: String) -> Result<()> {
        Ok(hl_core::revoke_app(&self.core, &self.http, &id(&person)?, &account(&app)?)?)
    }

    // ---- reminders ----

    /// The notifications to schedule in place of all earlier ones.
    pub fn reminders(&self, limit: u32) -> Result<String> {
        let queue = self.fresh()?.reminders(limit as usize)?;
        Ok(json!({"due": queue.due, "reminders": queue.reminders, "end": queue.end}).to_string())
    }
    pub fn reminds_of(&self, person: String) -> Result<bool> {
        Ok(self.fresh()?.reminds_of(&id(&person)?)?)
    }
    pub fn set_reminders(&self, person: String, on: bool) -> Result<()> {
        Ok(self.fresh()?.set_reminders(&id(&person)?, on)?)
    }
    /// "Tell these accounts if a dose of this plan is not logged in time." JSON or null.
    pub fn alert(&self, person: String, plan: String) -> Result<String> {
        Ok(json!(self.fresh()?.alert(&id(&person)?, &id(&plan)?)?).to_string())
    }
    /// No accounts switches it off.
    pub fn set_alert(&self, person: String, plan: String, grace_minutes: u32, accounts: Vec<String>) -> Result<()> {
        let alert = (!accounts.is_empty()).then_some(Alert { grace_minutes, accounts });
        Ok(self.fresh()?.set_alert(&id(&person)?, &id(&plan)?, alert)?)
    }
    /// For the notification extension: syncs, then finds out what a push is about. `None`: keep the neutral text.
    pub fn alert_text(&self, timer: String) -> Result<Option<String>> {
        let timer = id(&timer)?;
        // Without a connection it may still know the answer.
        let _ = hl_core::sync(&self.core, &self.http);
        Ok(self.fresh()?.alert_text(&timer).map(|a| json!(a).to_string()))
    }
    /// `platform` is `apns` or `fcm`. No token: no pushes to this phone.
    pub fn set_push(&self, platform: String, token: Option<String>) -> Result<()> {
        Ok(hl_core::set_push(&self.core, &self.http, token.as_deref().map(|t| (platform.as_str(), t)))?)
    }
}

/// The times of the entries on the clock of this phone, like that of the slot.
fn here(core: &Core, mut slot: hl_core::Slot) -> hl_core::Slot {
    for e in &mut slot.entries {
        if let Some(at) = time::utc(&e.at).and_then(|at| Moment::new(at, core.zone()).ok()) {
            e.local = at.local;
        }
    }
    slot
}
/// The amount of each entry in words; empty if none was written.
fn amounts(slot: &hl_core::Slot) -> Vec<String> {
    slot.entries.iter().map(|e| e.dose.as_ref().map(text::dose).unwrap_or_default()).collect()
}
fn doses(list: &[hl_core::Dose]) -> String {
    list.iter().map(text::dose).collect::<Vec<_>>().join(" or ")
}
