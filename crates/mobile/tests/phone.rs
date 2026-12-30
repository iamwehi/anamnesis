//! What the apps do through the interface: start, log, look, and never see "missed" or an empty allergy list.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use hl_mobile::*;
use serde_json::{Value as Json, json};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Chain(Mutex<Option<Vec<u8>>>);
impl SecretKeeper for Chain {
    fn load(&self) -> Result<Option<Vec<u8>>, KeeperError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, secret: Vec<u8>) -> Result<(), KeeperError> {
        let mut place = self.0.lock().unwrap();
        if place.is_some() {
            return Err(KeeperError::Unavailable);
        }
        *place = Some(secret);
        Ok(())
    }
    fn delete(&self) -> Result<(), KeeperError> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}
fn read(text: String) -> Json {
    assert!(!text.to_lowercase().contains("missed"));
    serde_json::from_str(&text).unwrap()
}

#[test]
fn a_day_on_a_phone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").display().to_string();
    let keeper = Arc::new(Chain::default());
    let open =
        || Place::new(path.clone(), "http://localhost:1".into(), "Europe/Berlin".into(), keeper.clone()).unwrap();
    assert!(!open().has_record());
    assert!(matches!(open().open(), Err(Failure::NoRecord { .. })));
    let h = open().create().unwrap();
    assert_eq!(keeper.load().unwrap().unwrap().len(), 64);
    let mum = h.add_person("Mum".into()).unwrap();
    let dad = h.add_person("Dad".into()).unwrap();

    let a = read(h.allergies(mum.clone()).unwrap());
    assert_eq!((&a["state"], &a["headline"]), (&json!("not_recorded"), &json!("Not recorded")));
    let card = read(h.card(mum.clone()).unwrap());
    assert_eq!(card["lines"][0]["text"], "Not recorded");

    let add = |kind: &str, data: Json| {
        read(h.add(mum.clone(), kind.into(), data.to_string(), None, vec![]).unwrap())["record"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let medicine = add("MedicineDefined", json!({"name": "Losartan"}));
    let schedule =
        json!({"rule": {"kind": "daily"}, "times": [{"at": "08:00"}], "zone": "Europe/Berlin", "follow": "zone"});
    let dose = json!({"amount": "50", "unit": "mg"});
    add("RegimenStarted", json!({"medicine": medicine, "dose": dose, "schedule": schedule, "start": "2026-01-01"}));

    // The day has everyone, each with their own doses.
    let day = read(h.day(Some("2026-06-01".into())).unwrap());
    let people = day["people"].as_array().unwrap();
    assert_eq!(people.len(), 2);
    let of = |id: &str| people.iter().find(|p| p["person"]["id"] == id).unwrap();
    assert_eq!(of(&dad)["slots"], json!([]));
    let slot = &of(&mum)["slots"][0];
    assert_eq!((&slot["state"], &slot["dose"]), (&json!("not logged"), &json!("50 mg")));
    let id = slot["slot"]["id"].as_str().unwrap().to_owned();

    let take =
        |known| h.take(mum.clone(), medicine.clone(), Some(id.clone()), None, Some("50 mg".into()), None, None, known);
    let saved = read(take(vec![]).unwrap());
    // The page shows a dose that the plan does not have any more.
    let other = h.take(mum.clone(), medicine.clone(), Some(id.clone()), None, Some("25 mg".into()), None, None, vec![]);
    assert!(matches!(other, Err(Failure::Refused { .. })));
    // Somebody who has not seen the first entry cannot add a second one.
    assert!(matches!(take(vec![]), Err(Failure::Refused { .. })));
    let seen = read(h.slot(mum.clone(), id.clone()).unwrap());
    assert_eq!(seen["slot"]["entries"].as_array().unwrap().len(), 1);
    take(vec![saved["record"]["id"].as_str().unwrap().into()]).unwrap();
    let day = read(h.day(Some("2026-06-01".into())).unwrap());
    assert!(day.to_string().contains("logged twice"));

    // Another start of the app, and the extension beside it.
    let other = open().open().unwrap();
    assert_eq!(read(other.medicines(mum.clone()).unwrap())["plans"][0]["words"][0]["dose"], "50 mg");
    other
        .add(mum.clone(), "NoteAdded".into(), json!({"text": "from the extension"}).to_string(), None, vec![])
        .unwrap();
    assert!(h.records(mum.clone(), vec!["NoteAdded".into()], false, 10).unwrap().contains("from the extension"));

    // A correction must not hide one that the user has not seen.
    let note = add("NoteAdded", json!({"text": "first"}));
    let correct = |seen: &str, new: &str| {
        let text = |t: &str| json!({ "text": t }).to_string();
        h.correct(mum.clone(), note.clone(), text(seen), text(new), None)
    };
    correct("first", "by someone else").unwrap();
    assert!(matches!(correct("first", "mine"), Err(Failure::Refused { .. })));
    correct("by someone else", "mine").unwrap();

    // A form gives a moment as local time.
    add("AppointmentPlanned", json!({"starts": "2027-02-01T14:30", "clinician": {"name": "Dr. Lee"}}));
    let coming = read(h.appointments(mum.clone()).unwrap());
    assert!(coming.to_string().contains("2027-02-01T13:30:00Z"), "{coming}");
    assert!(read(forms())["groups"].as_array().unwrap().len() > 4);

    assert!(!read(h.reminders(60).unwrap())["reminders"].as_array().unwrap().is_empty());
    let status = read(h.status().unwrap());
    assert_eq!((&status["backed_up"], &status["server"]), (&json!(false), &Json::Null));
    assert!(matches!(h.passkey_options(), Err(Failure::Offline { .. })));
    // A recovery file counts only once it came back from where it was stored.
    let file = h.new_recovery().unwrap();
    assert_eq!(read(h.status().unwrap())["backed_up"], false);
    assert!(h.add_recovery(file[..file.len() / 2].to_vec()).is_err());
    h.add_recovery(file).unwrap();
    assert_eq!(read(h.status().unwrap())["backed_up"], true);
    // A thousand or one? Nobody guesses.
    let dose = |d: &str| h.take(mum.clone(), medicine.clone(), None, Some(d.into()), None, None, None, vec![]);
    assert!(matches!(dose("1.000 [iU]"), Err(Failure::Usage { .. })));
    assert!(matches!(dose("400 mg or 600 mg"), Err(Failure::Usage { .. })));
    dose("0.125 mg").unwrap();
    let file = h.attach(mum.clone(), "a.txt".into(), "text/plain".into(), b"hello".to_vec(), None).unwrap();
    let file = read(file)["record"]["id"].as_str().unwrap().to_owned();
    assert_eq!(h.file(mum.clone(), file).unwrap(), b"hello");
    assert!(h.export(mum, "fhir".into(), false).unwrap().contains("Losartan"));
}

#[test]
fn a_change_that_is_planned_is_not_shown_as_the_dose_of_today() {
    let dir = tempfile::tempdir().unwrap();
    let place = |name: &str| {
        let path = dir.path().join(name).display().to_string();
        Place::new(path, "http://localhost:1".into(), "Europe/Berlin".into(), Arc::new(Chain::default())).unwrap()
    };
    let h = place("a").create().unwrap();
    let mum = h.add_person("Mum".into()).unwrap();
    let add = |kind: &str, data: Json| {
        let saved = h.add(mum.clone(), kind.into(), data.to_string(), None, vec![]).unwrap();
        read(saved)["record"]["id"].as_str().unwrap().to_owned()
    };
    let medicine = add("MedicineDefined", json!({"name": "Prednisone"}));
    let schedule =
        json!({"rule": {"kind": "daily"}, "times": [{"at": "08:00"}], "zone": "Europe/Berlin", "follow": "zone"});
    let dose = |a: &str| json!({"amount": a, "unit": "mg"});
    let plan = json!({"medicine": medicine, "dose": dose("25"), "schedule": schedule, "start": "2026-01-01"});
    let plan = add("RegimenStarted", plan);
    add("RegimenChanged", json!({"regimen": plan, "effective": "2099-01-01", "dose": dose("5")}));
    let plan = read(h.medicines(mum.clone()).unwrap())["plans"][0].clone();
    assert_eq!((&plan["now"], &plan["words"][0]["dose"]), (&json!(0), &json!("25 mg")));

    // Both files open the record on a new phone.
    let recovery = h.new_recovery().unwrap();
    h.add_recovery(recovery.clone()).unwrap();
    let file = dir.path().join("backup");
    h.save_backup(file.display().to_string()).unwrap();
    let new = place("b");
    assert!(new.restore(b"no".to_vec(), recovery.clone(), false).is_err() && !new.has_record());
    let back = new.restore(std::fs::read(file).unwrap(), recovery, false).unwrap();
    assert!(!back.damaged && back.problem.is_none());
    assert_eq!(read(back.health.medicines(mum).unwrap())["plans"][0], plan);
}

#[test]
fn a_name_for_someone_stays_on_this_phone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").display().to_string();
    let keeper = Arc::new(Chain::default());
    let open = || Place::new(path.clone(), "http://localhost:1".into(), "UTC".into(), keeper.clone()).unwrap();
    let h = open().create().unwrap();
    let key = "ab".repeat(32);
    assert!(h.set_name("ab".into(), "Ann".into()).is_err() && h.set_name(key.clone(), "you".into()).is_err());
    h.set_name(key.clone(), " Ann ".into()).unwrap();
    drop(h);
    let h = open().open().unwrap();
    assert_eq!(read(h.people().unwrap())["names"][&key], "Ann");
    h.set_name(key, String::new()).unwrap();
    assert_eq!(read(h.people().unwrap())["names"], json!({}));
}

/// The real server on a port of this computer.
fn server() -> (String, tokio::runtime::Runtime) {
    use hl_server::{Config, RelyingParty, Server, http, memory::Memory, push::LocalSink};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let url = format!("http://localhost:{}", listener.local_addr().unwrap().port());
    let relying_party =
        RelyingParty { id: "localhost".into(), origins: vec![url.clone()], apple_apps: vec![], android_app: None };
    let blobs = Arc::new(object_store::memory::InMemory::new());
    let config = Config { relying_party, ..Config::default() };
    let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), config);
    runtime.spawn(http::serve(http::Http::new(Arc::new(server), 0), listener, std::future::pending()));
    (url, runtime)
}

fn copy(p: &Passkey) -> Passkey {
    Passkey { ceremony: p.ceremony.clone(), options: p.options.clone() }
}

/// Start with a passkey, write, lose the phone, and sign in on a new one. The app does nothing but sync.
#[test]
fn a_passkey_alone_brings_the_record_back() {
    let (url, _runtime) = server();
    // Some password managers give the key at creation, others only when signing in.
    for at_creation in [true, false] {
        let mut manager = hl_sim::Authenticator::new(1);
        (manager.origin, manager.prf) = (url.clone(), (at_creation, true));
        let phone = || {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("data").display().to_string();
            let place = Place::new(path, url.clone(), "Europe/Berlin".into(), Arc::new(Chain::default())).unwrap();
            (dir, place)
        };
        let (_old, place) = phone();
        let request = place.passkey_options().unwrap();
        let credential = manager.create(&request.options);
        let first = place.create_with_passkey(copy(&request), credential.clone(), None).unwrap();
        assert_eq!(first.is_some(), at_creation);
        let h = first.unwrap_or_else(|| {
            let again = manager.get(&place.ask_again(copy(&request), credential.clone()).unwrap());
            place.create_with_passkey(request, credential, again).unwrap().unwrap()
        });
        let status = |h: &Health| read(h.status().unwrap());
        assert_eq!((&status(&h)["server"], &status(&h)["unsent"]), (&json!(url), &json!(1)), "the passkey waits");
        let person = h.add_person("Mum".into()).unwrap();
        h.add(person.clone(), "SymptomObserved".into(), json!({"name": "Cough"}).to_string(), None, vec![]).unwrap();
        h.sync().unwrap();
        assert_eq!((&status(&h)["unsent"], &status(&h)["problems"]), (&json!(0), &json!([])));

        let (_new, place) = phone();
        let request = place.sign_in_options().unwrap();
        let credential = manager.get(&request.options).unwrap();
        let h = place.sign_in(request, credential).unwrap();
        h.sync().unwrap();
        let found = h.records(person, vec![], false, 10).unwrap();
        assert!(found.contains("Cough"), "{found}");
    }
}

/// A passkey that the server refuses cannot sign in. The app must say so, not only the report of that one sync.
#[test]
fn a_refused_passkey_is_a_problem_that_stays() {
    let (url, _runtime) = server();
    let mut manager = hl_sim::Authenticator::new(1);
    manager.origin = "http://elsewhere.example".into();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").display().to_string();
    let place = Place::new(path, url, "Europe/Berlin".into(), Arc::new(Chain::default())).unwrap();
    let request = place.passkey_options().unwrap();
    let credential = manager.create(&request.options);
    let h = place.create_with_passkey(request, credential, None).unwrap().unwrap();
    for _ in 0..2 {
        h.sync().unwrap();
        let status = read(h.status().unwrap());
        assert_eq!((&status["unsent"], &status["backed_up"]), (&json!(1), &json!(false)));
        assert!(status["problems"][0]["text"].as_str().unwrap().contains("passkey cannot sign in"), "{status}");
    }
}

#[test]
fn a_chat_on_a_phone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").display().to_string();
    let place =
        Place::new(path, "http://localhost:1".into(), "Europe/Berlin".into(), Arc::new(Chain::default())).unwrap();
    let h = place.create().unwrap();
    let mum = h.add_person("Mum".into()).unwrap();
    // Without an account on a server there is nobody to ask.
    assert!(matches!(h.clone().open_chat(mum.clone()), Err(Failure::Usage { .. })));
    let arguments = json!({"person": mum, "name": "Headache", "severity": "6", "scale_max": "10"}).to_string();
    let call = json!({"id": "1", "function": {"name": "log_symptom", "arguments": arguments}});
    let answers = [
        json!({"choices": [{"finish_reason": "tool_calls", "message": {"content": null, "tool_calls": [call]}}]}),
        json!({"choices": [{"finish_reason": "stop", "message": {"content": "Is this right?"}}]}),
    ];
    let chat = h.clone().rehearse_chat(mum.clone(), answers.iter().map(Json::to_string).collect()).unwrap();
    h.keep_chats(mum.clone(), true).unwrap();
    let said = read(chat.say(1, "She has a headache".into()).unwrap());
    let symptoms =
        || read(h.records(mum.clone(), vec!["SymptomObserved".into()], false, 9).unwrap())["records"].clone();
    assert_eq!((&said["text"], symptoms()), (&json!("Is this right?"), json!([])));
    let card = said["cards"][0].as_str().unwrap().to_owned();
    let seen = read(chat.cards().unwrap())["cards"][0].clone();
    assert_eq!(
        (&seen["state"], &seen["person_name"], &seen["title"]),
        (&json!("open"), &json!("Mum"), &json!("Symptom"))
    );
    let mut data = seen["data"].clone();
    data["severity"] = "7".into();
    chat.edit(card.clone(), data.to_string(), Some("2026-06-01T06:00:00Z".into())).unwrap();
    chat.save(card.clone()).unwrap();
    assert!(chat.save(card).is_err());
    let saved = symptoms();
    let r = &saved[0]["record"];
    assert_eq!((&r["data"]["severity"], &r["source"]), (&json!("7"), &json!("chat")));
    assert!(r["at"]["local"].as_str().unwrap().starts_with("2026-06-01T08:00"));
    // The list of answers is empty now, like a phone without a network.
    assert!(matches!(chat.say(2, "Hello".into()), Err(Failure::Offline { .. })));
    let kept = read(h.chats(mum.clone()).unwrap());
    assert_eq!(kept["chats"][0]["messages"].as_array().unwrap().len(), 2);
    h.delete_chat(mum.clone(), kept["chats"][0]["id"].as_str().unwrap().into()).unwrap();
    assert_eq!(read(h.chats(mum).unwrap()), json!({"chats": []}));
}
