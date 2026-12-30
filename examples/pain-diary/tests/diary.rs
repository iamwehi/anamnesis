//! The finished program, against a real server, with the interface of the phone apps as the user.
use hl_mobile::{KeeperError, Place, SecretKeeper};
use hl_server::{Config, Server, http, memory::Memory, push::LocalSink};
use std::{
    path::Path,
    process::Command,
    sync::{Arc, Mutex},
};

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
        Ok(())
    }
}

/// Whether it worked, and all that it wrote.
fn diary(folder: &Path, server: &str, args: &[&str]) -> (bool, String) {
    let mut command = Command::new(env!("CARGO_BIN_EXE_pain-diary"));
    command.args(["--data-dir".as_ref(), folder.join("diary").as_os_str()]).args(["--server", server]).args(args);
    let out = command.env("TZ", "Europe/Berlin").output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
}

#[test]
fn a_diary_in_the_users_own_record() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let blobs = Arc::new(object_store::memory::InMemory::new());
    let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), Config::default());
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    runtime.spawn(http::serve(http::Http::new(Arc::new(server), 0), listener, std::future::pending()));
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("phone").display().to_string();
    let user = Place::new(path, url.clone(), "Europe/Berlin".into(), Arc::new(Keys::default())).unwrap();
    let user = user.create().unwrap();
    let mum = user.add_person("Mum".into()).unwrap();
    user.connect(url.clone()).unwrap();
    user.sync().unwrap();
    let diary = |args: &[&str]| diary(folder.path(), &url, args);

    let (worked, text) = diary(&["log", "6", "back"]);
    assert!(!worked && text.contains("nobody has connected"), "{text}");
    let (_, link) = diary(&["connect", "--link"]);
    let day = jiff::ZonedDateTime::now().date().to_string();
    user.connect_app(mum.clone(), link.clone(), vec!["symptoms".into()], true, true, day).unwrap();
    user.sync().unwrap();

    let (worked, text) = diary(&["connect"]);
    assert!(worked && text.contains("Connected."), "{text}");
    let (worked, text) = diary(&["log", "6", "back"]);
    assert!(worked && text.contains("Saved in your health record"), "{text}");
    assert!(!diary(&["log", "11", "back"]).0);
    let (_, text) = diary(&["show"]);
    let year = jiff::ZonedDateTime::now().year().to_string();
    assert!(text.starts_with(&year) && text.contains("Pain") && text.contains("██████ back"), "{text}");
    user.sync().unwrap();
    // Somebody else who saw the link connects a record of their own. The diary stays with its person.
    let path = folder.path().join("other").display().to_string();
    let other = Place::new(path, url.clone(), "Europe/Berlin".into(), Arc::new(Keys::default())).unwrap();
    let other = other.create().unwrap();
    let theirs = other.add_person("Mallory".into()).unwrap();
    other.connect(url.clone()).unwrap();
    let day = jiff::ZonedDateTime::now().date().to_string();
    other.connect_app(theirs.clone(), link.clone(), vec!["symptoms".into()], true, true, day).unwrap();
    assert!(diary(&["log", "9", "knee"]).0);
    other.sync().unwrap();
    assert!(!other.records(theirs, vec![], false, 10).unwrap().contains("knee"));
    // A diary that does not know its person yet does not guess.
    let pin = folder.path().join("diary/person");
    let mums = std::fs::read(&pin).unwrap();
    std::fs::remove_file(&pin).unwrap();
    let (worked, text) = diary(&["log", "9", "hand"]);
    assert!(!worked && text.contains("More than one record"), "{text}");
    std::fs::write(&pin, mums).unwrap();
    user.sync().unwrap();
    assert!(user.records(mum.clone(), vec![], false, 10).unwrap().contains("knee"));
    let seen = user.records(mum.clone(), vec![], false, 10).unwrap();
    assert!(seen.contains("Pain diary (app)"), "{seen}");

    let apps: serde_json::Value = serde_json::from_str(&user.apps(mum.clone()).unwrap()).unwrap();
    user.revoke_app(mum, apps["apps"][0]["id"].as_str().unwrap().into()).unwrap();
    let (worked, text) = diary(&["show"]);
    assert!(!worked && text.contains("pain-diary connect"), "{text}");
}
