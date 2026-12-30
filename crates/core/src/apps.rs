//! Third-party apps, section 10. An app has keys of its own and no account. The user gives it the keys of some
//! collections of one record. With those it uses this same crate, and the same rules, as a member's device.
use crate::{
    Core, Draft, Env, Error, Result,
    backup::Place,
    model::{APP, Model, Person},
    sync::{Session, lock, rotation, stamp, sync},
    text::clean,
};
use hl_account::{Rights, Role, build};
use hl_crypto::{Hash, hash::app_id, keys, sign::SignPk};
use hl_log::{Item, State};
use hl_schema::{Id, Map, Read, Value, base64url, cbor, time};
use hl_store::SecretStore;
use hl_sync::Transport;
use jiff::Timestamp;
use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
    sync::Mutex,
};

/// What a link of an app begins with.
const LINK: &str = "anamnesis://connect/";
/// The longest link has 1,800 characters and fits in one QR code.
const LONGEST: usize = 2200;
const LONGEST_NAME: usize = 60;
/// The tool named in the entry that says that an app was connected.
const CONNECT: &str = "connect";

/// Collections that a client offers, if an app asks for them. `private` is not switched on by itself.
pub const OFFERED: [&str; 6] = ["medicines", "symptoms", "care", "background", "notes", "private"];

/// What is in a collection, for the person who decides about it.
pub fn collection_title(name: &str) -> &str {
    match name {
        "medicines" => "Medicines and doses",
        "symptoms" => "Symptoms, measurements and how days were",
        "care" => "Appointments, visits, diagnoses, tests and vaccinations",
        "background" => "Allergies, implants, family history, lifestyle and personal details",
        "notes" => "Notes, and the names of files",
        "private" => "Private entries, such as cycle and pregnancy",
        other => other,
    }
}

/// What an app shows as a link or QR code. It holds public keys and wishes, nothing secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRequest {
    /// What the app calls itself. Nobody has checked this.
    pub name: String,
    /// Address of the server that the app talks to.
    pub server: String,
    pub sign_pk: SignPk,
    pub kem_pk: Vec<u8>,
    pub collections: BTreeSet<String>,
    pub write: bool,
}

/// What the user allows. Never more than the app asked for.
#[derive(Debug, Clone)]
pub struct AppGrant {
    pub collections: BTreeSet<String>,
    pub write: bool,
    /// Also what was written before. Otherwise the key of the record changes first.
    pub history: bool,
    /// The first moment at which the access ends.
    pub until: Timestamp,
}

impl AppRequest {
    pub fn id(&self) -> Hash {
        app_id(&self.sign_pk, &self.kem_pk)
    }
    pub fn link(&self) -> String {
        let value = cbor::array([
            cbor::uint(1),
            cbor::text(&self.name),
            cbor::text(&self.server),
            cbor::bytes(self.sign_pk),
            cbor::bytes(&self.kem_pk),
            cbor::array(self.collections.iter().map(cbor::text)),
            Value::Bool(self.write),
        ]);
        format!("{LINK}{}", base64url::encode(&cbor::encode(&value)))
    }
    /// Reads a link, which can come from anywhere.
    pub fn read(link: &str) -> Result<Self> {
        let no = || Error::usage("this is not the link of an app");
        let text = link.trim().strip_prefix(LINK).filter(|t| t.len() <= LONGEST).ok_or_else(no)?;
        let value = base64url::decode(text).and_then(|b| cbor::decode(&b).ok()).ok_or_else(no)?;
        let list = value.as_list().map_err(|_| no())?;
        if list.first().and_then(|v| v.as_u64().ok()).is_some_and(|v| v > 1) {
            return Err(Error::NewerVersion);
        }
        let [_, name, server, sign_pk, kem_pk, collections, write] = list else { return Err(no()) };
        let read = || -> Result<Self> {
            let collections = collections.as_list()?.iter().map(|c| Ok(c.as_str()?.to_owned()));
            Ok(Self {
                name: name_of(name.as_str()?)?,
                server: server.as_str()?.to_owned(),
                sign_pk: sign_pk.as_fixed()?,
                kem_pk: kem_pk.as_blob()?.to_vec(),
                collections: collections.collect::<Result<_>>()?,
                write: write.as_bool().ok_or_else(no)?,
            })
        };
        let r = read().map_err(|_| no())?;
        r.check()?;
        Ok(r)
    }
    fn check(&self) -> Result<()> {
        if self.collections.is_empty() || !self.collections.iter().all(|c| OFFERED.contains(&c.as_str())) {
            return Err(Error::usage(format!("an app asks for some of: {}", OFFERED.join(", "))));
        }
        if !hl_crypto::hash::is_kem_pk(&self.kem_pk) {
            return Err(Error::usage("the key of this app is not valid"));
        }
        Ok(())
    }
}

fn name_of(name: &str) -> Result<String> {
    let name = clean(name).trim().to_owned();
    match name.is_empty() || name.chars().count() > LONGEST_NAME {
        true => Err(Error::usage("an app needs a name of at most 60 characters")),
        false => Ok(name),
    }
}

/// What the entry says that was written when an app was connected.
pub(crate) struct Noted {
    pub name: String,
    pub until: Timestamp,
}

/// Everyone who can read the record finds the name and the end of each app in it, so that not only the device that
/// connected it can end it. Only an owner or editor can say this, because only they connect apps. The last word counts. One that
/// was taken back counts only if there is no other: an app must never be left without an end.
pub(crate) fn noted(items: &[Item], state: &State) -> BTreeMap<Hash, Noted> {
    let mut notes: Vec<&Item> = items
        .iter()
        .filter(|i| i.event.kind == "AccessLogged" && matches!(i.rights, Rights::Role(Role::Owner | Role::Editor)))
        .collect();
    let counts = |i: &Item| state.record(&i.event.id).is_some_and(|r| !r.retracted);
    notes.sort_by_key(|i| (counts(i), i.event.clock, i.event.id));
    let one = |i: &&Item| {
        let text = |f: &str| i.event.data.get(f).and_then(Value::as_text);
        let app = i.event.data.get("app").filter(|_| text("tool") == Some(CONNECT))?.as_fixed().ok()?;
        Some((app, Noted { name: name_of(text("accessor")?).ok()?, until: text("until")?.parse().ok()? }))
    };
    notes.iter().filter_map(one).collect()
}

/// An app whose time is over and that this account may disconnect.
pub(crate) fn ended(m: &Model, p: &Person) -> Option<Hash> {
    if !matches!(p.role(&m.me), Some(Role::Owner | Role::Editor)) {
        return None;
    }
    let now = m.env.now();
    p.vault.apps.iter().map(|a| a.app_id).find(|a| p.app_notes.get(a).is_some_and(|n| n.until <= now))
}

/// Connects an app to one record. Its keys came from the app directly, as a link or QR code.
pub fn grant_app(
    core: &Mutex<Core>,
    transport: &dyn Transport,
    person: &Id,
    app: &AppRequest,
    grant: &AppGrant,
) -> Result<()> {
    app.check()?;
    let id = app.id();
    if grant.collections.is_empty() || !grant.collections.is_subset(&app.collections) || grant.write && !app.write {
        return Err(Error::usage("an app gets some of what it asked for, and nothing else"));
    }
    // Somebody else may have connected it already, with other rights. A failure here has changed nothing.
    if lock(core).server().is_some() {
        sync(core, transport).map_err(|e| match e {
            Error::Offline => {
                Error::Server("the server cannot be reached, so the app was not connected; try again".into())
            }
            e => e,
        })?;
    }
    let note = {
        let mut core = lock(core);
        core.refresh()?;
        if core.server().is_none() {
            return Err(Error::usage("connect this record to a server first; the app reads it from there"));
        }
        if core.server().map(address) != Some(address(&app.server)) {
            return Err(Error::Refused("this app uses another server than you"));
        }
        if grant.until <= core.now() {
            return Err(Error::usage("this day is over already"));
        }
        let p = core.m.person(person)?;
        allowed(p, &core.m.me)?;
        if p.vault.app(&id).is_some() {
            return Err(Error::Refused("this app is already connected; disconnect it first to change its rights"));
        }
        // First the note: an app without it would never be disconnected by itself. The reverse is harmless.
        let data = Map::from([
            ("accessor".into(), cbor::text(name_of(&app.name)?)),
            ("tool".into(), cbor::text(CONNECT)),
            ("collections".into(), cbor::array(grant.collections.iter().map(cbor::text))),
            ("app".into(), cbor::bytes(id)),
            ("write".into(), Value::Bool(grant.write)),
            ("until".into(), cbor::text(time::utc_text(grant.until))),
        ]);
        core.add(person, Draft::new("AccessLogged", data, "ui"))?.id
    };
    let stamp = stamp(core);
    // "From now on" means that nothing older is under the key that the app gets.
    let mut wanted = None;
    // Whether this device has sent the grant. If the app is there before, somebody else was faster.
    let mut tried = false;
    let done = Session::new(core, transport, &stamp).change_vault(person, |m, p| {
        if let Some(there) = p.vault.app(&id) {
            return match tried && there.write == grant.write && there.collections() == grant.collections {
                true => Ok(None),
                false => Err(Error::Refused(FASTER)),
            };
        }
        allowed(p, &m.me)?;
        if !grant.history && p.vault.epoch < *wanted.get_or_insert(p.vault.epoch + 1) {
            return Ok(Some(rotation(m, p, BTreeSet::new(), BTreeSet::new(), &[])?));
        }
        let keys = p.keys.as_ref().ok_or(Error::Refused("this record is no longer shared with you"))?;
        keys.current()?;
        let new = build::Grant {
            sign_pk: app.sign_pk,
            kem_pk: app.kem_pk.clone(),
            collections: grant.collections.clone(),
            write: grant.write,
            history: grant.history,
        };
        tried = true;
        Ok(Some(build::grant_app(&p.vault, keys, new, &m.device.sign, m.env.random.as_mut())?))
    });
    match done {
        // The note must not change the end that the other one chose.
        Err(Error::Refused(FASTER)) => {
            let note = hl_schema::parse_id(&note).ok_or_else(|| Error::Damaged("an entry without an ID".into()))?;
            lock(core).retract(person, &note, None, "ui")?;
            Err(Error::Refused(FASTER))
        }
        // Perhaps only the answer was lost, so the note stays: an app without one would never be disconnected.
        Err(Error::Offline) => Err(Error::Server(
            "the server did not answer, so the app may or may not be connected; sync, then look at the list of apps"
                .into(),
        )),
        other => other,
    }
}
const FASTER: &str = "somebody else has just connected this app; look at what it may do";

fn allowed(p: &Person, me: &Hash) -> Result<()> {
    match p.role(me) {
        Some(Role::Owner | Role::Editor) => Ok(()),
        _ => Err(Error::Refused("only an owner or editor can connect an app")),
    }
}
fn address(server: &str) -> &str {
    server.trim_end_matches('/')
}

impl Core {
    /// The other side: an app with new keys and nothing to read yet.
    pub fn create_app(directory: &Path, secrets: &dyn SecretStore, env: Env, server: &str) -> Result<Self> {
        Self::make_app(Place::Disk(directory, secrets), env, server)
    }
    /// For simulations.
    pub fn app_in_memory(env: Env, server: &str) -> Result<Self> {
        Self::make_app(Place::Memory, env, server)
    }
    fn make_app(place: Place, env: Env, server: &str) -> Result<Self> {
        Self::make(place, None, env, |tx, secret, _| {
            let k = keys::unlocker(&secret.unlocker);
            tx.set_meta("account", &app_id(&k.sign.public(), &k.kem.public()))?;
            tx.set_meta(APP, &[])?;
            Ok(tx.set_meta("server", address(server).as_bytes())?)
        })
    }
    pub fn is_app(&self) -> bool {
        self.m.is_app
    }
    /// What this app asks its user for.
    pub fn app_request(&self, name: &str, collections: &[&str], write: bool) -> Result<AppRequest> {
        if !self.m.is_app {
            return Err(Error::Refused("this is not an app"));
        }
        let request = AppRequest {
            name: name_of(name)?,
            server: self.server().unwrap_or_default().into(),
            sign_pk: self.m.device.sign.public(),
            kem_pk: self.m.device.kem.public(),
            collections: collections.iter().map(|c| (*c).to_owned()).collect(),
            write,
        };
        request.check()?;
        if request.link().len() > LINK.len() + LONGEST {
            return Err(Error::usage("the name of this app or the address of its server is too long for a link"));
        }
        Ok(request)
    }
    /// The records this app may use now: ID, collections, and whether it may add entries.
    pub fn app_rights(&self) -> BTreeMap<Id, (BTreeSet<String>, bool)> {
        let one = |(id, p): (&Id, &Person)| {
            let app = p.vault.app(&self.m.me)?;
            Some((*id, (app.collections(), app.write)))
        };
        self.m.vaults.iter().filter_map(one).collect()
    }
}
