//! A sample of an app by somebody else. It keeps a pain diary in the user's own health record, next to what doctors
//! and family wrote there, and it never sees more than the symptoms.
//!
//! ```sh
//! pain-diary connect          # shows a QR code, then waits for the user's yes in Anamnesis
//! pain-diary log 6 back       # pain of 6 out of 10 in the back
//! pain-diary show             # the last entries, also those of other programs
//! ```
use clap::{Parser, Subcommand};
use hl_sdk::{App, Failure, Person};
use serde_json::{Value as Json, json};
use std::{path::PathBuf, process::ExitCode, sync::Arc, time::Duration};

const NAME: &str = "Pain diary";

#[derive(Parser)]
#[command(about = "A sample third-party app: a pain diary in your own health record")]
struct Cli {
    /// Folder for the data of this app
    #[arg(long, default_value = "pain-diary-data")]
    data_dir: PathBuf,
    #[arg(long, env = "HL_SERVER", default_value = "https://anamnesis.powehi.dev")]
    server: String,
    #[command(subcommand)]
    command: Command,
}
#[derive(Subcommand)]
enum Command {
    /// Ask for access to a record
    Connect {
        /// Only show the link, and do not wait
        #[arg(long)]
        link: bool,
    },
    /// Write down pain, from 0 to 10
    Log {
        #[arg(value_parser = clap::value_parser!(u8).range(0..=10))]
        severity: u8,
        /// Where it hurts
        place: String,
    },
    /// The last entries
    Show,
}

fn main() -> ExitCode {
    match run(&Cli::parse()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: &Cli) -> Result<(), Failure> {
    let Some(zone) = jiff::tz::TimeZone::system().iana_name().map(str::to_owned) else {
        return Err(Failure::Usage { text: "Set the time zone of this computer first.".into() });
    };
    // A real app has its own key store: the Keychain, or the Android Keystore.
    let app = App::open_with_key_file(cli.data_dir.display().to_string(), cli.server.clone(), zone)?;
    match &cli.command {
        Command::Connect { link } => connect(cli, &app, *link),
        Command::Log { severity, place } => log(cli, &app, *severity, place),
        Command::Show => show(cli, &app),
    }
}

/// Whose diary this is: the one person who connected it, remembered from then on. Anyone who saw the link could connect
/// a record of their own, and the diary must never write there.
fn find(cli: &Cli, app: &App) -> Result<Option<Person>, Failure> {
    let file = cli.data_dir.join("person");
    let mut people = app.people()?;
    if let Ok(id) = std::fs::read_to_string(&file) {
        // If their access has ended, nobody takes their place.
        return Ok(people.into_iter().find(|p| p.id == id));
    }
    if people.len() > 1 {
        let text = "More than one record was connected to this diary. Somebody else may have seen its link. Start again \
                    with another --data-dir, and show the link to nobody.";
        return Err(Failure::Refused { text: text.into() });
    }
    let Some(person) = people.pop() else { return Ok(None) };
    std::fs::write(file, &person.id).map_err(|e| Failure::Other { text: format!("cannot save: {e}") })?;
    Ok(Some(person))
}

fn connect(cli: &Cli, app: &Arc<App>, only_link: bool) -> Result<(), Failure> {
    // Only what the diary needs. The user can still give less.
    let link = app.link(NAME.into(), vec!["symptoms".into()], true)?;
    if only_link {
        println!("{link}");
        return Ok(());
    }
    if let Ok(code) = qrcode::QrCode::new(&link) {
        println!("{}", code.render::<qrcode::render::unicode::Dense1x2>().build());
    }
    println!("In Anamnesis, open the record and choose Sharing, Connect an app. Scan this, or paste:\n\n{link}\n");
    loop {
        match app.sync() {
            Ok(_) if find(cli, app)?.is_some() => break,
            Ok(_) | Err(Failure::NotConnected { .. } | Failure::Offline { .. }) => {}
            Err(e) => return Err(e),
        }
        std::thread::sleep(Duration::from_secs(3));
    }
    println!("Connected.");
    Ok(())
}

/// The record that the user chose. Before every use: the access may have ended.
fn person(cli: &Cli, app: &App) -> Result<Person, Failure> {
    match app.sync() {
        Ok(synced) => synced.problems.iter().for_each(|p| eprintln!("Attention: {p}")),
        Err(Failure::Offline { text }) => eprintln!("Offline: {text}"),
        Err(e) => return Err(e),
    }
    let text = "This diary is not connected, or its access has ended. Run `pain-diary connect`.";
    find(cli, app)?.ok_or_else(|| Failure::NotConnected { text: text.into() })
}

fn log(cli: &Cli, app: &App, severity: u8, place: &str) -> Result<(), Failure> {
    let person = person(cli, app)?;
    if !person.write {
        return Err(Failure::Refused { text: "You let this diary read, but not write.".into() });
    }
    let data = json!({"name": "Pain", "body_site": place, "severity": severity.to_string(), "scale_max": "10"});
    app.add(person.id, "SymptomObserved".into(), data.to_string(), None)?;
    match app.sync() {
        Ok(_) => println!("Saved in your health record."),
        Err(Failure::Offline { .. }) => println!("Saved here. It is sent as soon as there is a connection."),
        Err(e) => return Err(e),
    }
    Ok(())
}

/// Numbers are text in the record, so that nothing is rounded.
fn number(value: &Json) -> usize {
    let text = value.as_str().map_or_else(|| value.to_string(), str::to_owned);
    text.split('.').next().and_then(|t| t.parse().ok()).unwrap_or(0)
}

fn show(cli: &Cli, app: &App) -> Result<(), Failure> {
    let person = person(cli, app)?;
    let entries = app.entries(person.id, vec!["SymptomObserved".into()])?;
    let entries = entries.iter().filter_map(|e| serde_json::from_str::<Json>(e).ok());
    // Somebody chose another entry instead of these.
    let entries: Vec<Json> = entries.filter(|e| e["set_aside"] != true).take(20).collect();
    if entries.is_empty() {
        println!("Nothing is written down yet.");
    }
    for e in entries {
        let data = &e["data"];
        let text = |name: &str| data[name].as_str().unwrap_or_default().to_owned();
        let bar = "█".repeat(number(&data["severity"]).min(10));
        let when = e["at"]["local"].as_str().unwrap_or_default().replace('T', " ");
        let unsure = if e["versions"].is_array() { "  (there are contradicting versions)" } else { "" };
        println!("{when}  {:<20} {bar} {}{unsure}", text("name"), text("body_site"));
    }
    Ok(())
}
