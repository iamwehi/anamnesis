//! `anamnesis`: a person's health record for AI agents. It holds an agent key only, so it can read what the
//! user granted and propose changes. There is no command to confirm, accept or delete a record.
mod output;
mod propose;
mod schema;
mod secrets;

use anamnesis_client::{Client, ClientError, Config, Phase, State};
use anamnesis_core::model::{Known, Record, RecordKind, RecordState};
use anamnesis_core::rules::{DoseState, RecordView, clinician_summary, doses_for_day, section_known, symptom_stats};
use clap::{Args, Parser, Subcommand, builder::PossibleValuesParser};
use output::{Failure, Output, record, time};
use propose::Proposals;
use serde_json::{Value, json};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

const AFTER_HELP: &str = "\
Start:
  anamnesis connect --server https://example.org --name \"Claude Code on my laptop\"
  anamnesis confirm \"<six words that the user reads from their phone>\"
  anamnesis list allergy
  anamnesis summary

Reading works offline from an encrypted local copy; `sync` updates it.
Everything you propose waits until the user accepts it in the app.
With --json, stdout holds one JSON object: {\"ok\": true, ...} or {\"ok\": false, \"error\": {...}}.

Exit codes: 0 fine, 1 other, 2 bad usage, 3 not allowed, 4 rule broken, 5 offline.";

#[derive(Parser)]
#[command(name = "anamnesis", version, about = "Read a person's health record, and propose additions for them to confirm", after_help = AFTER_HELP)]
struct Cli {
    /// Print one JSON object instead of text
    #[arg(long, global = true)]
    json: bool,
    /// Folder for the encrypted local copy
    #[arg(long, global = true, env = "ANAMNESIS_HOME", value_name = "FOLDER")]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Ask the user to give this agent access
    ///
    /// Shows a code for the user to enter in the app, where they choose what you may read. After they
    /// approve, ask them for the six words shown on their phone and run `anamnesis confirm`.
    /// Works again after access ended: what was not uploaded is kept and sent as the new agent.
    Connect(ConnectArgs),
    /// Finish connecting with the six words that the user reads from their phone
    ///
    /// Ask the user for the words; nothing on this computer shows them. Wrong words erase the
    /// connection, because they can mean that the server is not honest.
    Confirm {
        /// The six words, as the user gave them
        #[arg(required = true, value_name = "WORDS")]
        words: Vec<String>,
    },
    /// Show the connection: what you may read or propose, until when, and what waits to upload
    Status,
    /// List confirmed records of one kind
    List {
        #[arg(value_name = "KIND", value_parser = kinds())]
        kind: String,
        /// List records of this kind that still wait for the user's decision. They are not facts
        #[arg(long)]
        proposed: bool,
    },
    /// Show one record
    Get { id: String },
    /// Show every version of a record, oldest first
    History { id: String },
    /// Find records that contain a text
    Search { text: String },
    /// Print a summary, allergies first. It says "unknown" where nobody asked
    Summary,
    /// List planned doses of one day and whether they were logged
    Doses {
        /// YYYY-MM-DD; today if left out
        #[arg(long, value_name = "DATE")]
        day: Option<String>,
    },
    /// Current, average and worst severity of a symptom, with how many days were logged
    SymptomStats {
        /// Id of a symptom record
        id: String,
        /// First day, YYYY-MM-DD
        #[arg(long, value_name = "DATE")]
        from: String,
        /// Last day, YYYY-MM-DD
        #[arg(long, value_name = "DATE")]
        to: String,
    },
    /// Propose new records, or a change to one, for the user to confirm in the app
    ///
    /// The file holds one proposal or a list: {"type", "data", "source", "collection", "documents", "note"}.
    /// In a list, "@0" in an id field means the first proposal. To change a record, add
    /// "replaces": {"id", "version_id"}. All are saved, or none. See `anamnesis schema KIND`.
    Propose {
        /// JSON file, or - for standard input
        #[arg(long, value_name = "FILE")]
        file: String,
    },
    /// Print the JSON Schema of a proposal, or the list of kinds
    Schema {
        #[arg(value_name = "KIND", value_parser = kinds())]
        kind: Option<String>,
    },
    /// Upload proposals and fetch changes
    Sync,
    /// Erase the local copy and this agent's keys, with proposals that were not uploaded
    Disconnect,
}

#[derive(Args)]
struct ConnectArgs {
    /// Address of the user's Anamnesis server. Not needed to connect again
    #[arg(long, value_name = "URL")]
    server: Option<String>,
    /// Name that the user sees for this agent. Not needed to connect again
    #[arg(long, value_name = "NAME")]
    name: Option<String>,
    /// Print the code and stop. Show it to the user, then run `anamnesis connect --resume`
    #[arg(long, conflicts_with = "resume")]
    no_wait: bool,
    /// Wait for the answer to a code shown earlier
    #[arg(long, conflicts_with_all = ["server", "name"])]
    resume: bool,
}

fn kinds() -> PossibleValuesParser {
    PossibleValuesParser::new(schema::kinds())
}

const WARNING: &str = "Everything this agent reads from the health record is sent to the agent's own AI provider, under that provider's terms. It leaves the private, encrypted system. Tell the user this before they approve.";
const LOG_WARNING: &str = "The server no longer shows the history that this agent saw before. Go on only if the user knows this and asked to connect again.";
const ASK_WORDS: &str = "Ask the user for the six words shown on their phone, then run: anamnesis confirm \"<six words>\"";

/// Our own words for every kind of error. The client's reason goes along as data, never as our words.
impl From<ClientError> for Failure {
    fn from(e: ClientError) -> Self {
        match e {
            ClientError::Offline => Failure::new(5, "offline", "the server cannot be reached").hint("reading still works from the local copy; run `anamnesis sync` when the connection is back"),
            ClientError::SignedOut => Failure::new(3, "not_connected", "this agent is not connected, or its access has ended").hint("ask the user whether to connect again with `anamnesis connect`"),
            ClientError::NotAllowed(reason) => Failure::new(3, "not_allowed", "this is not allowed").reported(reason).hint("run `anamnesis status` to see what the user granted; only they can change it, in the app"),
            ClientError::Rules(violations) => {
                let line = |v: &anamnesis_core::rules::Violation| {
                    let field = v.field.as_deref().map(|f| format!("{f}: ")).unwrap_or_default();
                    let rule = if v.rule > 0 { format!(" (rule {})", v.rule) } else { String::new() };
                    format!("{field}{}{rule}", v.message)
                };
                Failure::new(4, "rule_broken", "the proposal breaks a rule").details(violations.iter().map(line).collect()).hint("nothing was saved; correct the proposal, or ask the user")
            }
            ClientError::Conflict => Failure::new(4, "conflict", "the record has changed since the version you started from").hint("read the record again with `anamnesis get ID` and base the change on its version_id"),
            ClientError::NotFound => Failure::new(1, "not_found", "there is no such record, or it is outside your access").hint("check the id"),
            ClientError::Integrity(reason) => Failure::new(1, "integrity", "data from the server failed a safety check, and nothing was accepted").reported(reason).hint("stop and tell the user: the server's data may have been tampered with"),
            ClientError::Input(reason) => Failure::usage("something given is not well formed; nothing was changed").reported(reason),
            ClientError::Pairing(reason) => Failure::new(1, "pairing", "the connection request was declined, ran out of time or cannot be used").reported(reason).hint("start again with `anamnesis connect`"),
            ClientError::Storage(reason) => Failure::new(1, "storage", "the local copy or the key store cannot be used at the moment").reported(reason).hint("try again; if the keychain is locked, ask the user to unlock it"),
            ClientError::Unreadable(reason) => Failure::new(1, "unreadable", "the local copy cannot be opened any more, because its key is gone").reported(reason).hint("tell the user; the records are safe on the server. To start again, ask them to delete the data folder, then connect again"),
            ClientError::Other(reason) => Failure::new(1, "other", "the command failed").reported(reason),
        }
    }
}

type R<T> = Result<T, Failure>;

/// What the server last said about the account, in our own words. None while it is open.
/// It is only the server's word, so nothing here tells the agent to erase anything.
fn closed(phase: Phase) -> Option<Failure> {
    Some(match phase {
        Phase::Open => return None,
        Phase::AccessEnded => Failure::new(3, "access_ended", "this agent's access has ended. The local copy can still be read, and proposals that were not uploaded are kept")
            .hint("ask the user whether to connect again. If they agree, run `anamnesis connect --no-wait`; do not run `anamnesis disconnect`, because that erases the proposals"),
        Phase::Frozen => Failure::new(3, "account_frozen", "the user's account is frozen, which stops all changes. The local copy can still be read, and proposals that were not uploaded are kept")
            .hint("tell the user. If they did not freeze it themselves, they should open the app at once. Run `anamnesis sync` when they say that it is open again"),
        Phase::Closing { erase_at } => {
            let message = format!("the user's account is being deleted. The server will erase it at {}. The local copy stays readable", time(erase_at));
            Failure::new(3, "account_closing", message)
                .hint("tell the user, with the date. If they did not ask for this, they can cancel it in the app with their recovery words until then. Run `anamnesis sync` after that")
        }
        Phase::LogChanged => Failure::new(1, "log_changed", "the server no longer shows the history that this agent saw before, so nothing new was accepted. The server may have been restored from a backup or tampered with")
            .hint("stop and tell the user. Do not connect again by yourself: only if the user has checked the app and asks for it, run `anamnesis connect --no-wait`. Proposals that were not uploaded are kept"),
    })
}
/// The words for a failed request. The phase counts only for the kind of error that it causes.
fn failed(client: &Client, e: ClientError) -> Failure {
    let phase = client.phase();
    let caused = match phase {
        Phase::Open => false,
        Phase::LogChanged => matches!(e, ClientError::Integrity(_)),
        Phase::AccessEnded | Phase::Frozen | Phase::Closing { .. } => matches!(e, ClientError::SignedOut | ClientError::NotAllowed(_)),
    };
    closed(phase).filter(|_| caused).unwrap_or_else(|| e.into())
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = match Cli::try_parse() {
        Ok(cli) => cli,
        // clap's own text, except that --json promises JSON for every error.
        Err(e) if e.use_stderr() && std::env::args_os().any(|a| a == "--json") => {
            let text = e.to_string();
            Failure::usage(text.lines().next().unwrap_or("").trim_start_matches("error: ")).hint("run `anamnesis --help`").print(true);
            return ExitCode::from(2);
        }
        Err(e) => e.exit(),
    };
    let as_json = cli.json;
    match run(cli).await.and_then(|o| o.print(as_json)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(f) => {
            f.print(as_json);
            ExitCode::from(f.code)
        }
    }
}

fn data_dir(given: Option<PathBuf>) -> R<PathBuf> {
    if let Some(dir) = given {
        return Ok(dir);
    }
    let home = std::env::home_dir();
    let base = if cfg!(target_os = "macos") {
        home.map(|h| h.join("Library/Application Support"))
    } else if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from)
    } else {
        std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()).map(PathBuf::from).or_else(|| home.map(|h| h.join(".local/share")))
    };
    base.map(|b| b.join("anamnesis-cli")).ok_or_else(|| Failure::usage("no home folder was found; give --data-dir"))
}

struct Session {
    client: Arc<Client>,
    keys_in_file: bool,
}
fn open(data_dir: PathBuf, server_url: Option<String>, name: Option<String>) -> R<Session> {
    let (secrets, keys_in_file) = secrets::open(&data_dir).map_err(|e| Failure::new(1, "storage", e))?;
    Ok(Session { client: Client::open(Config { data_dir, server_url, name }, secrets)?, keys_in_file })
}
/// None when this computer never connected; no folder is left behind then.
fn existing(dir: Option<PathBuf>) -> R<Option<Session>> {
    let dir = data_dir(dir)?;
    if dir.join("key-store").exists() { open(dir, None, None).map(Some) } else { Ok(None) }
}
fn not_connected() -> Failure {
    Failure::new(3, "not_connected", "this agent is not connected to a health record").hint("with the user's agreement, run `anamnesis connect --server URL --name NAME`")
}
/// For commands that need an approved and confirmed connection.
fn ready(dir: Option<PathBuf>) -> R<Arc<Client>> {
    let client = existing(dir)?.ok_or_else(not_connected)?.client;
    match client.state() {
        State::Ready => Ok(client),
        State::Unconfirmed => Err(Failure::new(3, "not_confirmed", "the connection is not confirmed yet").hint(ASK_WORDS)),
        State::NoAccount | State::SignedInLocked => Err(not_connected()),
    }
}

fn server_url(url: &str) -> R<String> {
    let url = url.trim().trim_end_matches('/');
    let local = ["http://localhost", "http://127.0.0.1", "http://[::1]"].iter().filter_map(|l| url.strip_prefix(l)).any(|rest| rest.is_empty() || rest.strip_prefix(':').is_some_and(|p| p.parse::<u16>().is_ok()));
    let secure = url.strip_prefix("https://").is_some_and(|rest| !rest.is_empty() && !rest.contains(['/', '?', '#', '@', '\\', ' ']));
    if local || secure { Ok(url.to_string()) } else { Err(Failure::usage("--server must be an address such as https://example.org, without a path")) }
}
fn day(name: &str, text: &str) -> R<String> {
    let ok = text.len() == 10 && text.parse::<jiff::civil::Date>().is_ok();
    if ok { Ok(text.to_string()) } else { Err(Failure::usage(format!("{name} must be a real date written YYYY-MM-DD"))) }
}
/// Now, in a time zone with an IANA name.
fn now() -> (jiff::ZonedDateTime, String) {
    let now = jiff::ZonedDateTime::now();
    match now.time_zone().iana_name().map(str::to_string) {
        Some(zone) => (now, zone),
        None => (now.with_time_zone(jiff::tz::TimeZone::UTC), "UTC".into()),
    }
}

fn with_reported(output: Output, reason: Option<String>) -> Output {
    match reason {
        Some(reason) => output.data(json!({ "reported": reason })),
        None => output,
    }
}

/// Records, with how fresh the local copy is.
fn records(client: &Client, found: &[Record], text: &str) -> Output {
    let synced = client.sync_status().last_synced.map(time);
    Output::new(format!("{text}\nLocal copy from {}.", synced.as_deref().unwrap_or("before the first sync")))
        .field("count", found.len())
        .field("last_synced", synced)
        .data(Value::Array(found.iter().map(record).collect()))
}

async fn run(cli: Cli) -> R<Output> {
    let dir = cli.data_dir;
    match cli.command {
        Command::Schema { kind: None } => {
            let kinds: Vec<_> = schema::kinds().collect();
            Ok(Output::new(format!("Kinds of record:\n  {}\nRun `anamnesis schema KIND` for one of them.", kinds.join("\n  "))).field("kinds", kinds))
        }
        Command::Schema { kind: Some(kind) } => {
            let schema = schema::json_schema(&kind).unwrap_or_default();
            Ok(Output::new(serde_json::to_string_pretty(&schema).unwrap_or_default()).field("schema", schema))
        }
        Command::Connect(args) => connect(dir, args, cli.json).await,
        Command::Confirm { words } => confirm(dir, &words.join(" ")).await,
        Command::Status => status(dir),
        Command::List { kind, proposed } => {
            let client = ready(dir)?;
            let wanted: RecordKind = serde_json::from_value(json!(kind)).map_err(|_| Failure::usage("unknown kind"))?;
            let waiting: Vec<Record> = client.proposals()?.into_iter().map(|p| p.proposed).filter(|r| r.body.kind() == wanted).collect();
            if proposed {
                let found = waiting;
                return Ok(records(&client, &found, &format!("{} {kind} proposal(s) wait for the user's decision. They are not facts.", found.len())));
            }
            let found = client.list(wanted)?;
            // Rule 13: nothing recorded is not the same as none.
            let known = section_known(wanted, &client.view());
            let mut text = match known {
                _ if !found.is_empty() => format!("{} confirmed {kind} record(s).", found.len()),
                Known::NoneKnown => format!("The user said that there is nothing to record under {kind}."),
                _ => format!("Nothing you may read is recorded under {kind}. That means unknown, not none."),
            };
            if !waiting.is_empty() {
                text.push_str(&format!("\n{} more wait for the user's decision: anamnesis list {kind} --proposed", waiting.len()));
            }
            Ok(records(&client, &found, &text).field("section", known).field("waiting_for_user", waiting.len()))
        }
        Command::Get { id } => {
            let client = ready(dir)?;
            let r = client.get(&id)?.ok_or(ClientError::NotFound)?;
            let text = if r.envelope.state == RecordState::Confirmed { "Confirmed record." } else { "This record is not confirmed, so it is not a fact." };
            Ok(Output::new(text).data(record(&r)))
        }
        Command::History { id } => {
            let client = ready(dir)?;
            let found = client.history(&id)?;
            if found.is_empty() {
                return Err(ClientError::NotFound.into());
            }
            Ok(records(&client, &found, &format!("{} version(s), oldest first. Only the newest confirmed one is a fact.", found.len())))
        }
        Command::Search { text } => {
            if text.trim().is_empty() {
                return Err(Failure::usage("give a text to search for"));
            }
            let client = ready(dir)?;
            let found = client.search(&text)?;
            Ok(records(&client, &found, &format!("{} record(s) found. Check the state of each: only confirmed ones are facts.", found.len())))
        }
        Command::Summary => {
            let client = ready(dir)?;
            let today = now().0.date().to_string();
            let synced = client.sync_status().last_synced.map(time);
            Ok(Output::new("Summary of the confirmed records that you may read.").field("last_synced", synced).data(json!(clinician_summary(&today, &client.view()))))
        }
        Command::Doses { day: asked } => {
            let (now, zone) = now();
            let date = asked.map(|d| day("--day", &d)).transpose()?.unwrap_or_else(|| now.date().to_string());
            let client = ready(dir)?;
            let doses = doses_for_day(&date, &zone, now.timestamp().as_millisecond(), &client.view());
            let doses: Vec<Value> = doses
                .into_iter()
                .map(|d| {
                    let state = match d.state {
                        DoseState::Upcoming => "upcoming",
                        DoseState::NotLogged => "not_logged",
                        DoseState::Taken => "taken",
                        DoseState::PartlyTaken => "partly_taken",
                        DoseState::Skipped => "skipped",
                    };
                    let local = jiff::Timestamp::from_millisecond(d.planned_for).ok().map(|t| t.to_zoned_datetime(now.time_zone().clone()).strftime("%Y-%m-%dT%H:%M").to_string());
                    json!({ "name": d.name, "planned_for": local, "approximate_time": d.approximate, "dose": d.dose, "state": state, "course": d.course, "regimen": d.regimen, "product": d.product, "intake": d.intake })
                })
                .collect();
            let text = format!("{} planned dose(s) on {date}, {zone} time. \"not_logged\" does not mean skipped. As-needed medicines are not listed.", doses.len());
            Ok(Output::new(text).field("day", date).field("time_zone", zone).field("count", doses.len()).data(Value::Array(doses)))
        }
        Command::SymptomStats { id, from, to } => {
            let (from, to) = (day("--from", &from)?, day("--to", &to)?);
            if from > to {
                return Err(Failure::usage("--from must not be after --to"));
            }
            let client = ready(dir)?;
            let view = client.view();
            match view.get(&id).map(|r| r.body.kind()) {
                None => return Err(ClientError::NotFound.into()),
                Some(RecordKind::Symptom) => {}
                Some(_) => return Err(Failure::usage("that record is not a symptom")),
            }
            let s = symptom_stats(&id, &from, &to, &view);
            let text = format!("Logged on {} of {} days. Days without an entry are unknown, not free of symptoms.", s.days_logged, s.days_in_range);
            Ok(Output::new(text).data(json!({ "current": s.current, "average": s.average, "worst": s.worst, "days_logged": s.days_logged, "days_in_range": s.days_in_range })))
        }
        Command::Propose { file } => propose(dir, &file).await,
        Command::Sync => {
            let client = ready(dir)?;
            let s = client.sync().await.map_err(|e| failed(&client, e))?;
            let untrusted = client.problems()?.len();
            let mut text = format!("Synced. {} waiting to upload, {} conflict(s).", s.waiting, s.conflicts);
            if s.problem.is_some() {
                text.push_str("\nSomething needs attention; the reported reason is below.");
            }
            if untrusted > 0 {
                text.push_str(&format!("\n{untrusted} version(s) failed a check or were refused by the server, and are not facts. Tell the user."));
            }
            let output = Output::new(text).field("last_synced", s.last_synced.map(time)).field("waiting", s.waiting).field("conflicts", s.conflicts).field("untrusted_versions", untrusted);
            Ok(with_reported(output, s.problem))
        }
        Command::Disconnect => {
            existing(dir)?.ok_or_else(not_connected)?.client.disconnect().await?;
            Ok(Output::new("The local copy and this agent's keys are erased. Ask the user to remove this agent in the app too: that ends its access on the server.").field("status", "disconnected"))
        }
    }
}

async fn connect(dir: Option<PathBuf>, args: ConnectArgs, as_json: bool) -> R<Output> {
    let url = args.server.as_deref().map(server_url).transpose()?;
    let name = args.name.map(|n| n.trim().to_string());
    if name.as_ref().is_some_and(|n| !(1..=60).contains(&n.chars().count()) || n.chars().any(char::is_control)) {
        return Err(Failure::usage("--name must have 1 to 60 characters"));
    }
    let dir = data_dir(dir)?;
    let first_time = || Failure::usage("to connect for the first time, give --server and --name");
    let session = match (&url, &name) {
        (Some(_), Some(_)) => open(dir, url.clone(), name.clone()).map_err(|f| match f.code {
            3 => Failure::new(3, "other_server", "this agent belongs to an account on another server").hint("leave out --server to connect to the same one again. For another account, ask the user for another --data-dir"),
            _ => f,
        })?,
        // Someone who gives one of them forgot the other, unless the client still has it.
        _ if args.resume => existing(Some(dir))?.ok_or_else(not_connected)?,
        _ if url.is_none() && name.is_none() => existing(Some(dir))?.ok_or_else(first_time)?,
        _ => return Err(first_time()),
    };
    let client = session.client;
    let again = match (client.state(), client.phase()) {
        (State::Ready, Phase::AccessEnded | Phase::LogChanged) => true,
        (State::Ready, phase) => {
            return Err(closed(phase).unwrap_or_else(|| Failure::new(1, "already_connected", "this agent is already connected").hint("run `anamnesis sync`; if access has ended since, it says how to go on")));
        }
        (State::Unconfirmed, _) => return Err(Failure::new(3, "not_confirmed", "the user already approved this agent").hint(ASK_WORDS)),
        (State::NoAccount | State::SignedInLocked, _) if url.is_none() && !args.resume => return Err(first_time()),
        (State::NoAccount | State::SignedInLocked, _) => false,
    };
    let log_warning = (client.phase() == Phase::LogChanged).then_some(LOG_WARNING);
    if !args.resume {
        let code = client.begin_connect().await?;
        let file_warning = session.keys_in_file.then_some(secrets::FILE_WARNING);
        let mut next = "The user opens the app, chooses to connect an AI agent and enters this code within 10 minutes.".to_string();
        if args.no_wait {
            next.push_str(" Then run: anamnesis connect --resume");
        }
        let mut text = format!("WARNING: {WARNING}\n");
        for w in [file_warning, log_warning].into_iter().flatten() {
            text.push_str(&format!("WARNING: {w}\n"));
        }
        text.push_str(&format!("Code: {code}\n{next}"));
        if args.no_wait {
            return Ok(Output::new(text).field("status", "waiting_for_approval").field("code", code).field("warning", WARNING).field("key_store_warning", file_warning).field("log_warning", log_warning).field("next", next));
        }
        // The user needs the code now. With --json it goes to stderr, because stdout holds one object.
        if as_json {
            eprintln!("{text}");
        } else {
            println!("{text}\nWaiting...");
            let _ = std::io::stdout().flush();
        }
    }
    client.wait_for_approval().await.map_err(|e| match e {
        // Only this refusal ends the request.
        ClientError::NotAllowed(_) if again && client.pending_join().is_ok_and(|code| code.is_none()) => {
            Failure::new(3, "other_account", "the approval came from another account than the one whose records are here, so it was not used. The records and proposals here are unchanged")
                .hint("tell the user. For the same account, run `anamnesis connect --no-wait` again. For another account, ask the user for another --data-dir")
        }
        ClientError::Pairing(_) if again => Failure::new(1, "pairing", "the connection request was declined or ran out of time. The records and proposals here are unchanged").hint("ask the user before you run `anamnesis connect --no-wait` again"),
        e => e.into(),
    })?;
    Ok(Output::new(format!("Approved.\n{ASK_WORDS}")).field("status", "approved_not_confirmed").field("warning", WARNING).field("next", ASK_WORDS))
}

async fn confirm(dir: Option<PathBuf>, words: &str) -> R<Output> {
    let client = existing(dir)?.ok_or_else(not_connected)?.client;
    match client.state() {
        State::Unconfirmed => {}
        State::Ready => return Ok(Output::new("Already confirmed.").field("status", "connected")),
        State::NoAccount | State::SignedInLocked => return Err(not_connected()),
    }
    // The client's reasons are not passed on: nothing here may help to guess the words.
    client.confirm_connection(words).await.map_err(|e| match e {
        ClientError::Input(_) => Failure::usage("these are not six words from the word list").hint("ask the user to read the six words on their phone again; nothing was changed"),
        // It was connected before, and still is what it was.
        ClientError::Pairing(_) if client.state() == State::Ready => {
            Failure::new(1, "words_do_not_match", "the words do not match, so the new connection was dropped. The records here and the proposals that were not uploaded are kept. The server may have connected this agent to someone else's account")
                .hint("tell the user, and that they should remove the new agent in the app. Connect again only if they ask for it")
        }
        ClientError::Pairing(_) => Failure::new(1, "words_do_not_match", "the words do not match, so the connection was erased. The server may have connected this agent to someone else's account")
            .hint("tell the user, and that they should remove this agent in the app. To try again, run `anamnesis connect`"),
        e => failed(&client, e),
    })?;
    Ok(Output::new("Connected. Read allergies first: anamnesis list allergy").field("status", "connected").field("warning", WARNING))
}

fn is_id(id: &str) -> bool {
    id.len() == 36 && id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

fn status(dir: Option<PathBuf>) -> R<Output> {
    let Some(Session { client, keys_in_file }) = existing(dir)? else {
        return Ok(Output::new("Not connected.").field("state", "not_connected"));
    };
    let s = client.status()?;
    // `s.fingerprint` stays out: an agent could pass it to `confirm` instead of asking the user.
    let ended = closed(client.phase()).filter(|_| s.state == State::Ready);
    let (state, mut text) = match s.state {
        State::Ready => match &ended {
            None => ("connected", "Connected.".to_string()),
            Some(f) => (f.name, format!("Attention: {}.\nnext: {}", f.message, f.hint.as_deref().unwrap_or(""))),
        },
        State::Unconfirmed => ("approved_not_confirmed", format!("Approved, but not confirmed. {ASK_WORDS}")),
        State::NoAccount | State::SignedInLocked => ("not_connected", "Not connected.".to_string()),
    };
    let expires = s.me.as_ref().and_then(|m| m.expires_at).map(time);
    let synced = s.sync.last_synced.map(time);
    for (label, value) in [("Server", &s.server_url), ("Access ends", &expires), ("Last synced", &synced)] {
        if let Some(v) = value {
            text.push_str(&format!("\n{label}: {v}"));
        }
    }
    let grants: Vec<Value> = s.me.iter().flat_map(|m| &m.grants).map(|g| json!({ "collection": g.collection, "can_propose": g.can_propose })).collect();
    for g in &grants {
        text.push_str(&format!("\nMay read{}: {}", if g["can_propose"] == true { " and propose" } else { "" }, g["collection"].as_str().unwrap_or("")));
    }
    text.push_str(&format!("\nWaiting to upload: {}", s.sync.waiting));
    if keys_in_file {
        text.push_str(&format!("\nWARNING: {}", secrets::FILE_WARNING));
    }
    Ok(Output::new(text)
        .field("state", state)
        .field("next", ended.and_then(|f| f.hint))
        .field("server", s.server_url)
        .field("agent_id", s.me.map(|m| m.id).filter(|id| is_id(id)))
        .field("grants", grants)
        .field("access_ends", expires)
        .field("last_synced", synced)
        .field("waiting", s.sync.waiting)
        .field("conflicts", s.sync.conflicts)
        .field("key_store", if keys_in_file { "file" } else { "keychain" })
        // A name and a reason are words that someone else may have chosen.
        .data(json!({ "name": s.name, "reported": s.sync.problem })))
}

async fn propose(dir: Option<PathBuf>, file: &str) -> R<Output> {
    const LARGEST: u64 = 4 * 1024 * 1024;
    let mut text = String::new();
    let read = match file {
        "-" => std::io::stdin().take(LARGEST + 1).read_to_string(&mut text),
        path => std::fs::File::open(path).and_then(|f| f.take(LARGEST + 1).read_to_string(&mut text)),
    };
    read.map_err(|e| Failure::usage(format!("the file cannot be read ({})", e.kind())))?;
    if text.len() as u64 > LARGEST {
        return Err(Failure::usage("the file is larger than 4 MB"));
    }
    let proposals = propose::read(&text)?;
    let client = ready(dir)?;
    let saved = match proposals {
        Proposals::New(drafts) => client.propose_all(drafts)?,
        Proposals::Edit { replaces, mut draft, collection } => {
            let current = client.get(&replaces.id)?.ok_or(ClientError::NotFound)?;
            draft.collection = collection.unwrap_or(current.envelope.collection);
            vec![client.propose_edit(&replaces.id, &replaces.version_id, *draft)?]
        }
    };
    // The proposal is safe locally: failing from here on would make an agent propose it twice.
    let (uploaded, problem, failure) = match client.sync().await {
        Ok(s) => (s.waiting == 0, s.problem, None),
        Err(e) => {
            let mut f = failed(&client, e);
            (false, f.reported.take(), Some(f))
        }
    };
    let mut text = format!("{} proposal(s) saved. They are not facts until the user accepts them in the app.", saved.len());
    if !uploaded {
        text.push_str("\nNot uploaded yet. Do not propose again; run `anamnesis sync` later.");
    }
    if let Some(f) = &failure {
        text.push_str(&format!("\nReason: {}.", f.message));
        if let Some(hint) = &f.hint {
            text.push_str(&format!("\nnext: {hint}"));
        }
    }
    let mut proposed = vec![];
    for r in &saved {
        let kind = serde_json::to_value(r.body.kind()).unwrap_or_default();
        text.push_str(&format!("\n{} {}", kind.as_str().unwrap_or(""), r.envelope.id));
        proposed.push(json!({ "id": r.envelope.id, "version_id": r.envelope.version_id, "type": kind }));
    }
    let output = Output::new(text).field("proposed", proposed).field("uploaded", uploaded).field("upload_error", failure.map(|f| json!({ "code": f.name, "message": f.message, "hint": f.hint })));
    Ok(with_reported(output, problem))
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::CommandFactory;

    #[test]
    fn the_command_line_is_sound_and_cannot_decide_for_the_user() {
        Cli::command().debug_assert();
        let names: Vec<String> = Cli::command().get_subcommands().map(|c| c.get_name().to_string()).collect();
        assert_eq!(names, ["connect", "confirm", "status", "list", "get", "history", "search", "summary", "doses", "symptom-stats", "propose", "schema", "sync", "disconnect"]);
    }

    #[test]
    fn server_addresses_and_days() {
        for good in ["https://a.example", "https://a.example:8443/", "http://localhost:3000", "http://127.0.0.1:1"] {
            assert!(server_url(good).is_ok(), "{good}");
        }
        for bad in ["http://a.example", "https://", "https://a.example/x", "http://localhost.evil.example", "http://localhost:1@evil.example", "https://u@a.example", "a.example", "http://127.0.0.1.evil.example"] {
            assert_eq!(server_url(bad).unwrap_err().code, 2, "{bad}");
        }
        assert!(day("x", "2026-02-30").is_err() && day("x", "2026-2-3").is_err() && day("x", "2026-02-03").is_ok());
    }
}
