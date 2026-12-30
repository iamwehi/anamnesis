//! The smallest use of the SDK: ask for access, wait for the yes, write one entry, read what is there.
//!
//!     cargo run -p hl-sdk --example first_entry FOLDER SERVER ZONE
use hl_sdk::{App, Failure};
use std::{env, thread::sleep, time::Duration};

fn main() -> Result<(), Failure> {
    let mut words = env::args().skip(1);
    let (Some(folder), Some(server), Some(zone)) = (words.next(), words.next(), words.next()) else {
        return Err(Failure::Usage { text: "first_entry FOLDER SERVER ZONE".into() });
    };
    // A real app keeps its key in the key store of the platform: `App::open` with a `KeyStore`.
    let app = App::open_with_key_file(folder, server, zone)?;

    // Show this as a QR code, or open it as a link. The user decides in Anamnesis.
    println!("{}", app.link("First entry".into(), vec!["symptoms".into()], true)?);
    let person = loop {
        match app.sync() {
            Ok(_) | Err(Failure::NotConnected { .. } | Failure::Offline { .. }) => {}
            Err(e) => return Err(e),
        }
        let mut people = app.people()?;
        // Whoever saw the link can connect a record of their own. Never guess whose it is.
        if people.len() > 1 {
            return Err(Failure::Refused { text: "more than one person has connected this app".into() });
        }
        if let Some(person) = people.pop() {
            break person;
        }
        sleep(Duration::from_secs(1));
    };

    // Numbers are text, so that nothing is rounded. FORMAT.md lists the types and their fields.
    if person.write {
        let data = r#"{"name": "Headache", "severity": "4", "scale_max": "10"}"#;
        app.add(person.id.clone(), "SymptomObserved".into(), data.into(), None)?;
        // Tell the user if something waits or is wrong.
        let synced = app.sync()?;
        println!("sent {}, waiting {}, problems {:?}", synced.sent, synced.waiting, synced.problems);
    }
    for entry in app.entries(person.id, vec!["SymptomObserved".into()])? {
        println!("{entry}");
    }
    Ok(())
}
