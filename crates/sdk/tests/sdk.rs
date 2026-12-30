//! The SDK against a real server, with the interface of the phone apps as the user.
#![allow(clippy::unwrap_used, clippy::panic)]
use hl_mobile::{Health, KeeperError, Place, SecretKeeper};
use hl_sdk::{App, Failure, KeyStore, KeyStoreError};
use hl_server::{Config, Server, http, memory::Memory, push::LocalSink};
use serde_json::{Value as Json, json};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Keys(Mutex<Option<Vec<u8>>>);
impl SecretKeeper for Keys {
    fn load(&self) -> Result<Option<Vec<u8>>, KeeperError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, secret: Vec<u8>) -> Result<(), KeeperError> {
        *self.0.lock().unwrap() = Some(secret);
        Ok(())
    }
    fn delete(&self) -> Result<(), KeeperError> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}
impl KeyStore for Keys {
    fn load(&self) -> Result<Option<Vec<u8>>, KeyStoreError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, secret: Vec<u8>) -> Result<(), KeyStoreError> {
        *self.0.lock().unwrap() = Some(secret);
        Ok(())
    }
    fn delete(&self) -> Result<(), KeyStoreError> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

struct World {
    folder: tempfile::TempDir,
    _runtime: tokio::runtime::Runtime,
    url: String,
    user: Arc<Health>,
    mum: String,
}
impl World {
    fn new() -> Self {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let blobs = Arc::new(object_store::memory::InMemory::new());
        let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), Config::default());
        let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        runtime.spawn(http::serve(http::Http::new(Arc::new(server), 0), listener, std::future::pending()));
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("phone").display().to_string();
        let place = Place::new(path, url.clone(), "Europe/Berlin".into(), Arc::new(Keys::default())).unwrap();
        let user = place.create().unwrap();
        let mum = user.add_person("Mum".into()).unwrap();
        user.connect(url.clone()).unwrap();
        user.sync().unwrap();
        Self { folder, _runtime: runtime, url, user, mum }
    }
    fn app(&self, folder: &str, keys: &Arc<Keys>) -> Result<Arc<App>, Failure> {
        let path = self.folder.path().join(folder).display().to_string();
        App::open(path, self.url.clone(), "Europe/Berlin".into(), keys.clone())
    }
    fn write(&self, kind: &str, data: Json) {
        self.user.add(self.mum.clone(), kind.into(), data.to_string(), None, vec![]).unwrap();
    }
    fn apps(&self) -> Vec<Json> {
        let all: Json = serde_json::from_str(&self.user.apps(self.mum.clone()).unwrap()).unwrap();
        all["apps"].as_array().unwrap().clone()
    }
}
fn names(entries: &[String]) -> Vec<String> {
    let name = |e: &String| {
        let e: Json = serde_json::from_str(e).unwrap();
        e["data"]["name"].as_str().or(e["data"]["text"].as_str()).unwrap().to_owned()
    };
    entries.iter().map(name).collect()
}
fn last_day() -> String {
    jiff::ZonedDateTime::now().date().checked_add(jiff::Span::new().days(30)).unwrap().to_string()
}

#[test]
fn from_the_link_to_the_end() {
    let w = World::new();
    w.write("SymptomObserved", json!({"name": "Cough"}));
    w.write("NoteAdded", json!({"text": "for me only"}));
    w.user.sync().unwrap();
    let keys = Arc::new(Keys::default());
    let app = w.app("app", &keys).unwrap();
    assert!(matches!(app.sync(), Err(Failure::NotConnected { .. })));
    assert!(app.people().unwrap().is_empty());

    let wants = vec!["symptoms".to_owned(), "notes".into(), "private".into()];
    let link = app.link("Pain\u{202e} diary".into(), wants, true).unwrap();
    let asked: Json = serde_json::from_str(&hl_mobile::app_request(link.clone()).unwrap()).unwrap();
    assert_eq!((asked["name"].as_str(), asked["write"].as_bool()), (Some("Pain diary"), Some(true)));
    let ids: Vec<_> = asked["collections"].as_array().unwrap().iter().map(|c| c["id"].as_str().unwrap()).collect();
    assert_eq!(ids, ["symptoms", "notes", "private"]);
    // The user gives less than the app wants.
    let give = |collections: &[&str], day: &str| {
        let list = collections.iter().map(|c| (*c).to_owned()).collect();
        w.user.connect_app(w.mum.clone(), link.clone(), list, true, true, day.into())
    };
    assert!(give(&["medicines"], &last_day()).is_err(), "more than it asked for");
    assert!(give(&[], &last_day()).is_err() && give(&["symptoms"], "2020-01-01").is_err());
    assert!(give(&["symptoms"], "").is_err(), "an access always has an end");
    give(&["symptoms"], &last_day()).unwrap();
    let shown = &w.apps()[0];
    assert_eq!((shown["name"].as_str(), shown["last_day"].as_str()), (Some("Pain diary"), Some(last_day().as_str())));

    app.sync().unwrap();
    let people = app.people().unwrap();
    let [mum] = &people[..] else { panic!("{people:?}") };
    assert_eq!((mum.name.as_str(), mum.write, &mum.collections[..]), ("", true, &["symptoms".to_owned()][..]));
    assert_eq!(names(&app.entries(mum.id.clone(), vec![]).unwrap()), ["Cough"]);

    let pain = json!({"name": "Pain", "severity": "6"}).to_string();
    let id = app.add(mum.id.clone(), "SymptomObserved".into(), pain, Some("2026-01-31T08:15:00Z".into())).unwrap();
    assert!(app.add(mum.id.clone(), "NoteAdded".into(), json!({"text": "x"}).to_string(), None).is_err());
    assert_eq!(app.sync().unwrap().sent, 1);
    app.correct(mum.id.clone(), id.clone(), json!({"name": "Pain", "severity": "7"}).to_string(), None).unwrap();
    // The app forgets nothing when it starts again.
    drop(app);
    let app = w.app("app", &keys).unwrap();
    app.sync().unwrap();
    w.user.sync().unwrap();
    let seen = w.user.records(w.mum.clone(), vec!["SymptomObserved".into()], false, 10).unwrap();
    assert!(seen.contains("Pain diary (app)") && seen.contains("7"), "{seen}");
    app.retract(mum.id.clone(), id, Some("wrong".into())).unwrap();
    app.sync().unwrap();

    app.add(mum.id.clone(), "SymptomObserved".into(), json!({"name": "Late"}).to_string(), None).unwrap();
    // The user ends it. What the app wrote stays, and what it writes afterwards stays with it.
    w.user.sync().unwrap();
    w.user.revoke_app(w.mum.clone(), w.apps()[0]["id"].as_str().unwrap().into()).unwrap();
    w.write("SymptomObserved", json!({"name": "Fever"}));
    w.user.sync().unwrap();
    assert_eq!(app.sync().unwrap().waiting, 1, "the user of the app has to hear of it");
    assert!(app.people().unwrap().is_empty());
    assert!(!names(&app.entries(mum.id.clone(), vec![]).unwrap()).contains(&"Fever".to_owned()));
    assert!(app.add(mum.id.clone(), "SymptomObserved".into(), json!({"name": "x"}).to_string(), None).is_err());
}

#[test]
fn a_folder_belongs_to_one_app_and_one_server() {
    let w = World::new();
    let keys = Arc::new(Keys::default());
    w.app("app", &keys).unwrap();
    let path = w.folder.path().join("app").display().to_string();
    assert!(App::open(path.clone(), "https://other.invalid".into(), "Europe/Berlin".into(), keys.clone()).is_err());
    assert!(App::open(path, "http://example.com".into(), "Europe/Berlin".into(), keys).is_err(), "not encrypted");
    // The keys of another app do not open it, and the record of a person is not an app.
    assert!(w.app("app", &Arc::new(Keys::default())).is_err());
    let app = w.app("other", &Arc::new(Keys::default())).unwrap();
    assert!(app.link("Diary".into(), vec!["audit".into()], false).is_err());
    assert!(app.link("Diary".into(), vec!["chat".into()], false).is_err());
    assert!(app.link(" ".into(), vec!["notes".into()], false).is_err());
    for wrong in ["", "anamnesis://connect/", "anamnesis://connect/AAAA", "https://example.com"] {
        assert!(hl_mobile::app_request(wrong.into()).is_err());
    }
}

#[test]
fn a_key_file_is_enough_where_there_is_no_key_store() {
    let w = World::new();
    let path = w.folder.path().join("file").display().to_string();
    let open = || App::open_with_key_file(path.clone(), w.url.clone(), "Europe/Berlin".into()).unwrap();
    let link = |a: &App| a.link("Diary".into(), vec!["notes".into()], false).unwrap();
    assert_eq!(link(&open()), link(&open()));
}

#[test]
fn a_name_is_shown_to_those_who_may_see_it() {
    let w = World::new();
    w.write("PersonDetailsUpdated", json!({"display_name": "Pia"}));
    let app = w.app("app", &Arc::new(Keys::default())).unwrap();
    let link = app.link("Diary".into(), vec!["background".into()], false).unwrap();
    w.user.connect_app(w.mum.clone(), link, vec!["background".into()], false, true, last_day()).unwrap();
    app.sync().unwrap();
    assert_eq!(app.people().unwrap()[0].name, "Pia");
}
