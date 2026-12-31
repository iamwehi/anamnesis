//! What the app knows, and how it changes. Nothing here waits: what takes time goes out as a job, and its result comes
//! back as a message. So a test can run the whole app without a window.
use crate::{
    json::{self, Path, list, s, yes},
    kit::Spot,
    pages::{self, Route},
    talk::Talk,
};
use hl_core::{Keyring, SecretStore};
use hl_mcp::Desk;
use hl_mobile::{Failure, Health, KeeperError, Place, SecretKeeper};
use iced::{keyboard, theme::Mode, widget::text_editor};
use serde_json::{Value as Json, json};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
    sync::{Arc, Mutex, PoisonError},
};

/// An error in words the user can act on.
#[derive(Clone, Debug)]
pub struct Problem {
    pub title: String,
    pub text: String,
}
impl Problem {
    pub fn new(title: &str, text: &str) -> Self {
        Self { title: title.into(), text: text.into() }
    }
}
impl Problem {
    fn keyring() -> Self {
        let text = "Your key is in the keyring of the system. Unlock it, or start its service, and try again. \
                    Your records are not damaged.";
        Self::new(NO_KEYRING, text)
    }
    fn stopped() -> Self {
        Self::new("Something went wrong", "This did not end as it should. Close Anamnesis and open it again.")
    }
    pub fn is_keyring(&self) -> bool {
        self.title == NO_KEYRING
    }
}
const NO_KEYRING: &str = "The keyring of this computer does not answer";
/// A mistake in the program must show, and must not leave the app waiting for ever.
pub fn safely<T>(job: impl FnOnce() -> Result<T>) -> Result<T> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)).unwrap_or_else(|_| Err(Problem::stopped()))
}
impl From<Failure> for Problem {
    fn from(f: Failure) -> Self {
        if f.to_string().contains(hl_mobile::NO_KEY) {
            return Self::keyring();
        }
        let title = match &f {
            Failure::Offline { .. } => {
                let text = "This needs an internet connection. Your records still work without one.";
                return Self::new("You are offline", text);
            }
            Failure::Usage { .. } => "Please check this",
            Failure::Refused { .. } => "Not allowed",
            Failure::Conflict { .. } => "Please look again",
            Failure::Server { .. } => "The server did not accept this",
            Failure::Damaged { .. } => "Something in the record is damaged",
            Failure::NoRecord { .. } | Failure::Other { .. } => "Something went wrong",
        };
        Self::new(title, &json::sentence(&f.to_string()))
    }
}
impl From<hl_core::Error> for Problem {
    fn from(e: hl_core::Error) -> Self {
        Failure::from(e).into()
    }
}
pub type Result<T> = std::result::Result<T, Problem>;

/// The keyring of the system, which `hl` uses too.
struct Keys(Keyring);
impl SecretKeeper for Keys {
    fn load(&self) -> std::result::Result<Option<Vec<u8>>, KeeperError> {
        match self.0.load() {
            Ok(secret) => Ok(Some(secret.to_bytes().to_vec())),
            Err(hl_core::StoreError::KeyMissing) => Ok(None),
            Err(_) => Err(KeeperError::Unavailable),
        }
    }
    fn save(&self, secret: Vec<u8>) -> std::result::Result<(), KeeperError> {
        let secret = hl_core::DeviceSecret::from_bytes(&zeroize::Zeroizing::new(secret));
        secret.and_then(|s| self.0.save(&s)).map_err(|_| KeeperError::Unavailable)
    }
    fn delete(&self) -> std::result::Result<(), KeeperError> {
        self.0.delete().map_err(|_| KeeperError::Unavailable)
    }
}

/// Where everything is. The same folder as that of `hl`, so that the MCP server finds the app.
#[derive(Clone)]
pub struct Setup {
    pub directory: PathBuf,
    pub server: String,
    /// If the system does not know it.
    pub given_zone: Option<String>,
    pub keeper: Arc<dyn SecretKeeper>,
    /// Home of the user, where the AI programs keep their settings.
    pub home: PathBuf,
}
impl Setup {
    pub fn new(directory: PathBuf, server: String, home: PathBuf) -> Self {
        let keeper = Arc::new(Keys(Keyring::new(&directory)));
        Self { directory, server, given_zone: None, keeper, home }
    }
    /// Never a guess: 08:00 in the wrong zone is a dose at the wrong time.
    pub fn zone(&self) -> Option<String> {
        self.given_zone.clone().or_else(|| jiff::tz::TimeZone::system().iana_name().map(str::to_owned))
    }
    pub fn place(&self) -> Result<Arc<Place>> {
        let zone = self.zone().ok_or_else(|| {
            let text = "Without it, times would be wrong. Set the time zone in the settings of your system, or start the \
                        app with --zone, such as --zone Europe/Berlin.";
            Problem::new("The time zone of this computer is not known", text)
        })?;
        let directory = self.directory.to_string_lossy().into_owned();
        Ok(Place::new(directory, self.server.clone(), zone, self.keeper.clone())?)
    }
    fn settings_file(&self) -> PathBuf {
        self.directory.join("desktop.json")
    }
}

pub type Act = Arc<dyn Fn(&mut App) + Send + Sync>;
/// Gets what the user typed or picked.
pub type Answered = Arc<dyn Fn(&mut App, String) + Send + Sync>;
type Shot = Box<dyn FnOnce(&mut App) + Send>;

#[derive(Clone)]
pub enum Message {
    /// Somebody pressed something.
    Run(Act),
    /// A job is done.
    Once(Arc<Mutex<Option<Shot>>>),
    Key(keyboard::Key, keyboard::Modifiers, bool),
    /// The mouse was used, so the mark of the keyboard goes away.
    Mouse,
    Look(Mode),
    /// Every two seconds.
    Tick,
}
pub fn run(f: impl Fn(&mut App) + Send + Sync + 'static) -> Message {
    Message::Run(Arc::new(f))
}

pub fn once(f: impl FnOnce(&mut App) + Send + 'static) -> Message {
    Message::Once(Arc::new(Mutex::new(Some(Box::new(f)))))
}

pub type PathThen = Box<dyn FnOnce(&mut App, PathBuf) + Send>;
/// What only the outside can do.
pub enum Effect {
    Work(Box<dyn FnOnce() -> Message + Send>),
    /// The part of the page that the keyboard is at.
    Focus(Option<String>),
    OpenFile(&'static str, &'static [&'static str], PathThen),
    SaveFile(&'static str, &'static str, PathThen),
    Copy(String),
    Notify(String, String),
    Top,
    End,
}

#[derive(Clone)]
pub enum Dialog {
    Ask { title: String, text: String, yes: String, serious: bool, field: Option<String>, act: Answered },
    Choose { title: String, value: String, options: Vec<(String, String)>, act: Answered },
}

/// One page, with what the user typed on it and what the core said about it.
pub struct Page {
    pub id: u64,
    pub route: Route,
    pub inputs: Json,
    pub content: Option<Json>,
    pub editors: BTreeMap<String, text_editor::Content>,
    pub dirty: bool,
    /// The user wants to leave it, whatever stands on it.
    left: bool,
    pub talk: Option<Talk>,
    pub picture: Option<iced::widget::image::Handle>,
    pub code: Option<iced::widget::qr_code::Data>,
    /// Number of the newest question to the core. An older answer does not count.
    asked: u64,
}

impl Page {
    /// What would be gone with this page.
    fn loses(&self) -> Option<&'static str> {
        let typed = |names: &[&str]| names.iter().any(|n| !s(&self.inputs, n).trim().is_empty());
        let open = |t: &Talk| list(&t.cards, "cards").iter().any(|c| s(c, "state") == "open");
        let text = "What you typed here is not saved.";
        match &self.route {
            _ if self.left => None,
            Route::Form { .. } | Route::CardForm { .. } => self.dirty.then_some(text),
            Route::SlotOf { .. } | Route::Take { .. } => typed(&["amount", "reason", "note"]).then_some(text),
            Route::Chat(_) | Route::Suggest { .. } if self.talk.as_ref().is_some_and(open) => {
                Some("Some entries of this chat still wait for your yes. They are not saved.")
            }
            _ => None,
        }
    }
}

pub enum Phase {
    Starting,
    Welcome,
    Ready,
    Failed(Problem),
}

/// Nothing about anybody's health.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Settings {
    pub chat: bool,
    pub names_medicines: bool,
    pub percent: u16,
}
impl Default for Settings {
    fn default() -> Self {
        Self { chat: false, names_medicines: false, percent: 100 }
    }
}

pub struct App {
    pub setup: Setup,
    pub phase: Phase,
    pub stack: Vec<Page>,
    pub health: Option<Arc<Health>>,
    pub desk: Arc<Mutex<Option<Desk>>>,
    /// Another window of the app answers the AIs.
    pub second: bool,
    pub people: Json,
    pub status: Json,
    pub asks: Json,
    pub book: Json,
    pub sync_problem: Option<Problem>,
    pub problem: Option<Problem>,
    pub dialog: Option<Dialog>,
    pub answer: String,
    pub settings: Settings,
    pub focus: Option<Spot>,
    pub busy: bool,
    /// The page whose entry is being saved.
    saving: Option<u64>,
    /// While the result of a write is handled: the page that it came from.
    origin: Option<u64>,
    /// This computer shows no notifications.
    pub silent: bool,
    /// Why reminders could not be planned.
    pub no_reminders: Option<Problem>,
    /// There was a sync since the record was opened.
    pub synced: bool,
    pub dark: bool,
    effects: Vec<Effect>,
    next: u64,
    /// Reminders whose time had come and that were said, or that the user could see when the app began.
    told: Option<BTreeSet<String>>,
    planned: Json,
    syncing: bool,
    again: bool,
    looking: bool,
    refreshing: u64,
    ticks: u64,
}

impl App {
    pub fn new(setup: Setup) -> Self {
        let saved: Option<Json> =
            std::fs::read(setup.settings_file()).ok().and_then(|b| serde_json::from_slice(&b).ok());
        let settings = saved.map_or_else(Settings::default, |v| Settings {
            chat: yes(&v, "chat"),
            names_medicines: yes(&v, "names_medicines"),
            percent: json::n(&v, "percent").clamp(75, 250) as u16,
        });
        let mut app = Self {
            setup,
            phase: Phase::Starting,
            stack: vec![],
            health: None,
            desk: Arc::default(),
            second: false,
            people: Json::Null,
            status: Json::Null,
            asks: json!([]),
            book: serde_json::from_str(&hl_mobile::forms()).unwrap_or_default(),
            sync_problem: None,
            problem: None,
            dialog: None,
            answer: String::new(),
            settings,
            focus: None,
            busy: false,
            saving: None,
            origin: None,
            silent: false,
            no_reminders: None,
            synced: false,
            dark: false,
            effects: vec![],
            next: 0,
            told: None,
            planned: Json::Null,
            syncing: false,
            again: false,
            looking: false,
            refreshing: 0,
            ticks: 0,
        };
        app.start();
        app
    }
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }
    pub fn effect(&mut self, e: Effect) {
        self.effects.push(e);
    }

    pub fn update(&mut self, message: Message) {
        match message {
            Message::Run(act) => act(self),
            Message::Once(shot) => {
                let shot = shot.lock().unwrap_or_else(PoisonError::into_inner).take();
                if let Some(shot) = shot {
                    shot(self);
                }
            }
            Message::Key(key, with, free) => self.key(&key, with, free),
            Message::Mouse => self.focus = None,
            Message::Look(mode) => self.dark = mode == Mode::Dark,
            Message::Tick => self.tick(),
        }
        // The control may be gone, or a question may stand in front of it.
        if let Some(at) = self.focus.take() {
            self.focus = crate::view::targets(self).into_iter().map(|(spot, _)| spot).find(|spot| *spot == at);
        }
    }

    // ---- jobs ----

    /// Runs a job away from the window. `then` gets the result.
    pub fn work<T: Send + 'static>(
        &mut self,
        job: impl FnOnce() -> T + Send + 'static,
        then: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        self.effects.push(Effect::Work(Box::new(move || {
            let result = job();
            once(move |app| then(app, result))
        })));
    }
    /// With the open record. After the record was cleared, no result of an older job counts.
    pub fn with<T: Send + 'static>(
        &mut self,
        job: impl FnOnce(&Arc<Health>) -> Result<T> + Send + 'static,
        then: impl FnOnce(&mut App, Result<T>) + Send + 'static,
    ) {
        let Some(health) = self.health.clone() else { return };
        let same = Arc::downgrade(&health);
        self.work(
            move || safely(|| job(&health)),
            move |app, result| {
                if app.health.as_ref().is_some_and(|h| std::ptr::eq(Arc::as_ptr(h), same.as_ptr())) {
                    then(app, result);
                }
            },
        );
    }
    /// Anything that changes the record. One at a time, so that a second click cannot save twice. The user may be on
    /// another page when it ends: then `then` closes the page that it came from, and no other.
    pub fn write<T: Send + 'static>(
        &mut self,
        job: impl FnOnce(&Arc<Health>) -> Result<T> + Send + 'static,
        then: impl FnOnce(&mut App, T) + Send + 'static,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        let page = self.page().map(|p| p.id);
        self.saving = page;
        self.with(job, move |app, result| {
            (app.busy, app.saving) = (false, None);
            match result {
                Ok(t) => {
                    app.origin = page;
                    then(app, t);
                    app.origin = None;
                }
                Err(p) => app.problem = Some(p),
            }
            // Also after an error: when somebody else was faster, the page has to show what they wrote.
            app.refresh();
            app.sync();
        });
    }

    // ---- start and end ----

    pub fn start(&mut self) {
        self.phase = Phase::Starting;
        let setup = self.setup.clone();
        let open = move || -> Result<_> {
            let place = setup.place()?;
            Ok(if place.has_record() { Some(place.open()?) } else { None })
        };
        self.work(
            move || safely(open),
            |app, found| match found {
                Ok(Some(health)) => app.begin(health),
                Ok(None) => {
                    app.phase = Phase::Welcome;
                    app.reset(Route::Start);
                }
                Err(p) => app.phase = Phase::Failed(p),
            },
        );
    }
    /// From now on there is an open record.
    pub fn begin(&mut self, health: Arc<Health>) {
        self.idle();
        self.health = Some(health);
        self.phase = Phase::Ready;
        self.told = None;
        self.open_desk();
        self.reset(Route::Today);
        self.refresh();
        self.sync();
    }
    /// No job of the record before counts any more, so nobody waits for one.
    fn idle(&mut self) {
        (self.busy, self.syncing, self.again, self.looking, self.synced) = (false, false, false, false, false);
        (self.saving, self.no_reminders) = (None, None);
    }
    /// For the first pages: a call that ends with an open record.
    pub fn enter(&mut self, job: impl FnOnce(&Place) -> Result<Arc<Health>> + Send + 'static) {
        if self.busy {
            return;
        }
        self.busy = true;
        let setup = self.setup.clone();
        self.work(
            move || safely(|| job(&*setup.place()?)),
            |app, result| {
                app.busy = false;
                match result {
                    Ok(health) => app.begin(health),
                    Err(p) => app.problem = Some(p),
                }
            },
        );
    }
    fn open_desk(&mut self) {
        let (directory, desk) = (self.setup.directory.clone(), self.desk.clone());
        let open = move || -> Result<bool> {
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            if desk.is_none() {
                *desk = Desk::open(&directory)?;
            }
            Ok(desk.is_some())
        };
        self.work(open, |app, mine| match mine {
            Ok(mine) => app.second = !mine,
            Err(p) => app.problem = Some(p),
        });
    }
    /// Takes everything off this computer. Only files that belong to the record: somebody may have chosen a folder with
    /// other things in it.
    pub fn erase(&mut self) {
        self.stop_talk();
        self.idle();
        let health = self.health.take();
        self.people = Json::Null;
        self.status = Json::Null;
        self.asks = json!([]);
        self.sync_problem = None;
        self.phase = Phase::Starting;
        self.reset(Route::Start);
        let (setup, desk) = (self.setup.clone(), self.desk.clone());
        let clear = move || -> Result<()> {
            *desk.lock().unwrap_or_else(PoisonError::into_inner) = None;
            let directory = setup.directory.to_string_lossy().into_owned();
            // The time zone does not matter here, and may be the reason why nothing opens.
            let place = Place::new(directory, setup.server.clone(), "UTC".into(), setup.keeper.clone())?;
            health.map_or(Ok(()), |h| h.close()).and_then(|()| place.erase()).map_err(|_| {
                let text = "Close other programs that use them, check that the keyring of this computer is unlocked, and try again.";
                Problem::new("The records could not be cleared", text)
            })?;
            match std::fs::remove_file(setup.settings_file()) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Problem::new(
                    "The settings could not be cleared",
                    "Close other programs that use them, and try again.",
                )),
                _ => Ok(()),
            }
        };
        self.settings = Settings { percent: self.settings.percent, ..Settings::default() };
        self.work(
            move || safely(clear),
            |app, done| match done {
                Ok(()) => app.phase = Phase::Welcome,
                Err(p) => app.phase = Phase::Failed(p),
            },
        );
    }

    // ---- what everybody sees ----

    pub fn refresh(&mut self) {
        self.refreshing += 1;
        let mine = self.refreshing;
        let look = |h: &Arc<Health>| -> Result<_> {
            Ok((read(&h.people()?), read(&h.status()?), read(&h.reminders(hl_core::ANDROID_LIMIT as u32)?)))
        };
        self.with(look, move |app, result| {
            // A newer one is on its way.
            if mine != app.refreshing {
                return;
            }
            match result {
                Ok((people, status, planned)) => {
                    app.people = people;
                    app.status = status;
                    app.planned = planned;
                }
                Err(p) => app.problem = Some(p),
            }
            app.look();
            app.reload();
        });
    }
    /// Fetches the content of the page again. What the user typed stays.
    pub fn reload(&mut self) {
        self.next += 1;
        let asked = self.next;
        let Some(page) = self.stack.last_mut() else { return };
        page.asked = asked;
        let (id, route, inputs) = (page.id, page.route.clone(), page.inputs.clone());
        self.with(
            move |h| pages::content(h, &route, &inputs),
            move |app, result| {
                let Some(page) = app.stack.iter_mut().find(|p| p.id == id && p.asked == asked) else {
                    return;
                };
                match result {
                    Ok(content) => {
                        let first = page.content.is_none();
                        page.content = Some(content);
                        pages::arrived(app, id, first);
                    }
                    Err(p) => app.problem = Some(p),
                }
            },
        );
    }

    pub fn sync(&mut self) {
        if s(&self.status, "server").is_empty() && !self.status.is_null() {
            return;
        }
        if self.syncing {
            self.again = true;
            return;
        }
        self.syncing = true;
        let sync = |h: &Arc<Health>| -> Result<_> {
            if s(&read(&h.status()?), "server").is_empty() {
                return Ok(false);
            }
            h.sync()?;
            Ok(true)
        };
        self.with(sync, |app, result| {
            app.syncing = false;
            let changed = !matches!(result, Ok(false));
            app.synced |= matches!(result, Ok(true));
            app.sync_problem = result.err();
            if std::mem::take(&mut app.again) {
                app.sync();
            }
            if changed {
                app.refresh();
            }
        });
    }
    pub fn connect(&mut self) {
        let server = self.setup.server.trim_end_matches('/').to_owned();
        self.write(move |h| Ok(h.connect(server)?), |_, ()| {});
    }

    pub fn list(&self) -> &[Json] {
        list(&self.people, "people")
    }
    pub fn person(&self, id: &str) -> Option<&Json> {
        self.list().iter().find(|p| s(p, "id") == id)
    }
    pub fn writable(&self) -> impl Iterator<Item = &Json> {
        self.list().iter().filter(|p| can_write(p))
    }
    /// The name that this computer knows for an account or a device.
    pub fn name(&self, key: &str) -> String {
        match self.people["names"][key].as_str() {
            Some(name) => name.into(),
            None => format!("Account {}", key.get(..8).unwrap_or(key)),
        }
    }
    pub fn form(&self, kind: &str) -> Option<&Json> {
        let groups = list(&self.book, "groups").iter().flat_map(|g| list(g, "forms"));
        groups.chain(list(&self.book, "actions")).find(|f| s(f, "type") == kind)
    }

    // ---- pages ----

    pub fn page(&self) -> Option<&Page> {
        self.stack.last()
    }
    pub fn page_mut(&mut self) -> Option<&mut Page> {
        self.stack.last_mut()
    }
    fn push(&mut self, route: Route) {
        self.next += 1;
        let inputs = pages::inputs(self, &route);
        self.stack.push(Page {
            id: self.next,
            route,
            inputs,
            content: None,
            editors: BTreeMap::new(),
            dirty: false,
            left: false,
            talk: None,
            picture: None,
            code: None,
            asked: 0,
        });
        self.focus = None;
        pages::opened(self);
        self.effect(Effect::Top);
        self.reload();
    }
    pub fn go(&mut self, route: Route) {
        self.push(route);
    }
    pub fn replace(&mut self, route: Route) {
        if self.strayed() {
            return;
        }
        self.stack.pop();
        self.push(route);
    }
    /// Whether the user went to another page while something was saved. Then only the page that it came from goes.
    fn strayed(&mut self) -> bool {
        let Some(origin) = self.origin else { return false };
        if self.page().is_some_and(|p| p.id == origin) {
            return false;
        }
        self.stack.retain(|p| p.id != origin);
        true
    }
    pub fn reset(&mut self, route: Route) {
        if self.strayed() {
            return;
        }
        self.stop_talk();
        self.stack.clear();
        self.dialog = None;
        self.push(route);
    }
    pub fn back(&mut self) {
        if self.strayed() {
            return;
        }
        self.careful(|app| {
            app.close();
            app.effect(Effect::Top);
            app.reload();
        });
    }
    fn close(&mut self) {
        if self.stack.len() > 1 {
            if let Some(mut talk) = self.stack.pop().and_then(|p| p.talk) {
                talk.close();
            }
            self.focus = None;
        }
    }
    /// Leaves the pages of an entry, to where the person came from.
    pub fn finish(&mut self) {
        if self.strayed() {
            return;
        }
        while self.stack.len() > 1 && self.stack.last().is_some_and(|p| p.route.is_entry()) {
            self.close();
        }
        self.effect(Effect::Top);
        self.reload();
    }
    pub fn tab(&mut self, route: Route) {
        self.careful(move |app| app.reset(route.clone()));
    }
    /// What was typed and not saved is not thrown away without a question.
    fn careful(&mut self, act: impl Fn(&mut App) + Send + Sync + 'static) {
        let loses = self.page().and_then(Page::loses).filter(|_| self.origin.is_none());
        if loses.is_some() && self.busy && self.saving == self.page().map(|p| p.id) {
            // It is being saved right now. If that fails, what was typed must still be here.
            return;
        }
        if let Some(what) = loses {
            self.ask("Leave without saving?", what, "Leave", true, None, move |app, _| {
                // The user has said yes, so nothing asks again.
                if let Some(p) = app.page_mut() {
                    p.left = true;
                }
                act(app);
            });
        } else {
            act(self);
        }
    }
    /// A chat ends with its page, with everything that it was allowed to see.
    fn stop_talk(&mut self) {
        for page in &mut self.stack {
            if let Some(mut talk) = page.talk.take() {
                talk.close();
            }
        }
    }

    pub fn input(&self, path: &[String]) -> &Json {
        self.page().map_or(&Json::Null, |p| json::at(&p.inputs, path))
    }
    pub fn set(&mut self, path: &Path, value: Json) {
        if let Some(p) = self.page_mut() {
            json::set(&mut p.inputs, path, value);
            p.dirty = true;
        }
    }
    /// The inputs of a page have simple names; only forms go deeper.
    pub fn get(&self, name: &str) -> &Json {
        self.page().map_or(&Json::Null, |p| &p.inputs[name])
    }
    pub fn get_all(&self) -> &Json {
        self.page().map_or(&Json::Null, |p| &p.inputs)
    }
    pub fn text(&self, name: &str) -> String {
        self.get(name).as_str().unwrap_or_default().trim().to_owned()
    }

    pub fn ask(
        &mut self,
        title: &str,
        text: &str,
        yes: &str,
        serious: bool,
        field: Option<(&str, &str)>,
        act: impl Fn(&mut App, String) + Send + Sync + 'static,
    ) {
        self.focus = None;
        self.answer = field.map(|(_, value)| value.to_owned()).unwrap_or_default();
        if field.is_some() {
            self.effect(Effect::Focus(Some("answer".into())));
        }
        self.dialog = Some(Dialog::Ask {
            title: title.into(),
            text: text.into(),
            yes: yes.into(),
            serious,
            field: field.map(|(label, _)| label.to_owned()),
            act: Arc::new(act),
        });
    }
    pub fn save_settings(&mut self, settings: Settings) {
        self.settings = settings;
        let file = self.setup.settings_file();
        let text =
            json!({"chat": settings.chat, "names_medicines": settings.names_medicines, "percent": settings.percent});
        self.work(
            move || std::fs::write(file, text.to_string()),
            |app, done| {
                if done.is_err() {
                    app.problem = Some(Problem::new("The settings could not be saved", "Is the disk full?"));
                }
            },
        );
    }

    // ---- keyboard ----

    /// Every control can be reached with Tab and used with Enter or the space bar.
    fn key(&mut self, key: &keyboard::Key, with: keyboard::Modifiers, free: bool) {
        use keyboard::key::{Key, Named};
        match key {
            Key::Named(Named::Tab) => {
                let targets = crate::view::targets(self);
                if targets.is_empty() {
                    return;
                }
                let last = targets.len() - 1;
                let here = self.focus.as_ref().and_then(|f| targets.iter().position(|(spot, _)| spot == f));
                let next = match (here, with.shift()) {
                    (None, false) => 0,
                    (None, true) => last,
                    (Some(i), false) => {
                        if i >= last {
                            0
                        } else {
                            i + 1
                        }
                    }
                    (Some(i), true) => {
                        if i == 0 {
                            last
                        } else {
                            (i - 1).min(last)
                        }
                    }
                };
                let Some((spot, target)) = targets.into_iter().nth(next) else { return };
                self.focus = Some(spot);
                let field = match target {
                    crate::kit::Target::Field(id) => Some(id),
                    crate::kit::Target::Press(_) => None,
                };
                self.effect(Effect::Focus(field));
            }
            Key::Named(Named::Enter | Named::Space) if free => {
                let Some(at) = self.focus.clone() else { return };
                let target = crate::view::targets(self).into_iter().find(|(spot, _)| *spot == at);
                if let Some((_, crate::kit::Target::Press(message))) = target {
                    self.update(message);
                }
            }
            Key::Named(Named::Escape) => {
                self.focus = None;
                if self.problem.take().is_none() && self.dialog.take().is_none() {
                    self.back();
                }
            }
            Key::Character(c) if with.command() => {
                let step: i32 = match c.as_str() {
                    "+" | "=" => 25,
                    "-" => -25,
                    "0" => 100 - i32::from(self.settings.percent),
                    _ => return,
                };
                self.resize(step);
            }
            _ => {}
        }
    }
    pub fn resize(&mut self, step: i32) {
        let percent = (i32::from(self.settings.percent) + step).clamp(75, 250) as u16;
        self.save_settings(Settings { percent, ..self.settings });
    }

    // ---- while the app runs ----

    fn tick(&mut self) {
        self.ticks += 1;
        if self.health.is_none() {
            return;
        }
        if self.second && self.ticks.is_multiple_of(5) {
            // The other window may be closed by now.
            self.open_desk();
        }
        self.look();
        self.remind();
        if self.ticks.is_multiple_of(30) {
            // If it is not known just now, the last one stays.
            if let Some(zone) = self.setup.zone() {
                self.with(move |h| Ok(h.set_zone(zone)?), |_, _| {});
            }
            if s(&self.status, "server").is_empty() {
                // `hl` may have written something.
                self.refresh();
            } else {
                self.sync();
            }
        }
    }

    /// What the AI programs on this computer ask for.
    fn look(&mut self) {
        if self.looking || self.second {
            return;
        }
        self.looking = true;
        let desk = self.desk.clone();
        let look = move |h: &Arc<Health>| -> Result<_> {
            let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(desk) = desk.as_mut() else { return Ok((false, json!([]))) };
            Ok(h.with(|core| {
                let new = desk.look(core)?;
                let entries = desk.list().iter().map(|e| {
                    let cards = e.cards().iter().map(|c| c.shown(core)).collect::<hl_core::Result<Vec<_>>>()?;
                    Ok(json!({"ai": e.ask.ai, "cards": cards}))
                });
                Ok((new, Json::Array(entries.collect::<hl_core::Result<_>>()?)))
            })?)
        };
        self.with(look, |app, result| {
            app.looking = false;
            match result {
                Ok((new, asks)) => {
                    app.asks = asks;
                    if new {
                        let text = "An AI program wants to write something down. Nothing is saved before you say yes.";
                        app.effect(Effect::Notify("Please confirm".into(), text.into()));
                    }
                }
                // Two times a second minute would be too much: the page says it once.
                Err(p) if app.problem.is_none() && app.page().is_some_and(|p| p.route == Route::Asks) => {
                    app.problem = Some(p);
                }
                Err(_) => {}
            }
        });
    }
    /// Acts on a card of an AI program.
    pub fn at_desk(
        &mut self,
        act: impl FnOnce(&mut Desk, &mut hl_core::Core) -> hl_core::Result<()> + Send + 'static,
        then: impl FnOnce(&mut App, ()) + Send + 'static,
    ) {
        let desk = self.desk.clone();
        self.write(
            move |h| {
                let mut desk = desk.lock().unwrap_or_else(PoisonError::into_inner);
                let Some(desk) = desk.as_mut() else {
                    return Err(Problem::new("Another window is open", "Answer the AI program there."));
                };
                Ok(h.with(|core| act(desk, core))?)
            },
            then,
        );
    }

    #[cfg(test)]
    pub fn syncing_for_test(&mut self) {
        (self.syncing, self.looking) = (true, true);
    }
    #[cfg(test)]
    pub fn plan_for_test(&mut self, planned: Json) {
        self.planned = planned;
    }
    /// The desktop has no alarms that work without the app. While it runs, it looks at the clock.
    fn remind(&mut self) {
        let now = jiff::Timestamp::now();
        let come = |r: &Json| s(r, "instant").parse::<jiff::Timestamp>().is_ok_and(|t| t <= now);
        let waiting = list(&self.planned, "reminders").iter().any(come);
        let first = self.told.is_none() && !self.planned.is_null();
        if !waiting && !first {
            return;
        }
        // Someone may have logged the dose since. The core knows what is still open.
        let fresh = |h: &Arc<Health>| -> Result<_> { Ok(read(&h.reminders(hl_core::ANDROID_LIMIT as u32)?)) };
        self.with(fresh, move |app, result| {
            let planned = match result {
                Ok(planned) => planned,
                Err(p) => {
                    app.no_reminders = Some(p);
                    return;
                }
            };
            app.no_reminders = None;
            let due: Vec<(String, String)> = list(&planned, "due")
                .iter()
                .map(|r| {
                    let text = if app.settings.names_medicines { "text" } else { "short_text" };
                    (s(r, "id").to_owned(), s(r, text).to_owned())
                })
                .collect();
            app.planned = planned;
            // What was open when the app began stands on the first page.
            let begins = app.told.is_none();
            let told = app.told.get_or_insert_default();
            let new: Vec<_> = due.into_iter().filter(|(id, _)| told.insert(id.clone())).collect();
            if !begins {
                for (_, text) in new {
                    app.effect(Effect::Notify("Anamnesis".into(), text));
                }
                app.reload();
            }
        });
    }
}

/// Every answer of the core is JSON.
pub fn read(text: &str) -> Json {
    serde_json::from_str(text).unwrap_or_default()
}
pub fn can_write(p: &Json) -> bool {
    !yes(p, "pending") && !matches!(s(p, "role"), "" | "viewer")
}
pub fn can_edit(p: &Json) -> bool {
    !yes(p, "pending") && matches!(s(p, "role"), "owner" | "editor")
}
pub fn is_owner(p: &Json) -> bool {
    s(p, "role") == "owner"
}
pub fn can_add(p: &Json, form: &Json) -> bool {
    can_edit(p) || (can_write(p) && yes(form, "logger"))
}
