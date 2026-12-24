//! Runs a real server with an account whose first phone and AI agent live in this process. The iOS app in the
//! simulator is the second phone, with the same passkey. The UI test gives commands over HTTP on this Mac only
//! (`GET /command/argument`):
//!
//! - `server`: the address of the server
//! - `user`: the user handle inside the passkey
//! - `propose/NAME`: the agent suggests a condition
//! - `write/NAME`: the first phone adds a condition, and syncs
//! - `lower`: the first phone lowers the dose of the medicine, and syncs
//! - `feel/N`: the first phone notes the headache with strength N, and syncs
//! - `unsent/NAME`: the first phone adds a condition and does not sync
//! - `again`: the first phone signs in again and syncs
//! - `elsewhere`: the first phone signs everyone else out
//! - `lose`, `found`: the first phone adds a letter, and the key of its picture is said to be another one, or is right again
//! - `save`, `restore`: a backup of the server, and going back to it
//! - `small`: the address of another server, which takes only 5 entries a day
//! - `show`: syncs, then the state and the records of the first phone
//!
//! All data is invented.

mod passkey;

use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_server::test_support::TestServer;
use passkey::Passkey;
use std::{error::Error, fmt::Write, path::Path, sync::Arc};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

type Outcome<T = ()> = std::result::Result<T, Box<dyn Error>>;

fn open(dir: &Path, url: &str, name: &str) -> Outcome<Arc<Client>> {
    let config = Config { data_dir: dir.join(name), server_url: Some(url.into()), name: Some(name.into()) };
    Ok(Client::open(config, Arc::new(MemorySecureStore::default()))?)
}

fn term(text: &str) -> Term {
    Term { text: text.into(), language: None, codes: vec![] }
}
fn draft(body: Body) -> Draft {
    let source = Source { kind: SourceKind::Myself, person: None, confidence: None };
    Draft { collection: Collection::General, source, documents: vec![], note: None, body }
}
fn condition(name: &str) -> Draft {
    draft(Body::Condition {
        value: Condition { name: term(name), status: ConditionStatus::Active, began: None, ended: None, body_site: None, diagnosed_in: None },
    })
}
fn headache(symptom: &str, strength: u8) -> Draft {
    let happened_at = FuzzyDate { start: Some("2026-06-01T08:00".into()), end: None, precision: Precision::Minute, time_zone: Some("UTC".into()) };
    draft(Body::SymptomEntry {
        value: SymptomEntry { symptom: symptom.into(), happened_at, severity: Some(strength), count: None, triggers: vec![], related: vec![] },
    })
}
fn regimen(course: &str, change: RegimenChange, from: &str, dose: &str) -> Draft {
    let schedule = ScheduleKind::Daily { times: vec!["08:00".into()], meals: vec![] };
    draft(Body::Regimen {
        value: Regimen {
            course: course.into(),
            change,
            effective_from: FuzzyDate { start: Some(from.into()), end: None, precision: Precision::Day, time_zone: None },
            product: None,
            dose: Some(Quantity { value: dose.into(), unit: "mg".into(), comparator: None }),
            route: None,
            schedule: Some(Schedule { kind: schedule, end: None }),
            instructions: None,
            reason: None,
            because_of: vec![],
            decided_by: Decider::Unknown,
            decided_in: None,
        },
    })
}

const TABLES: [&str; 12] = [
    "accounts", "passkeys", "principals", "retired_principals", "sessions", "wrapped_keys", "account_keys", "account_key_copies", "records", "log",
    "blobs", "usage",
];
async fn sql(server: &TestServer, text: String) -> Outcome {
    sqlx::raw_sql(sqlx::AssertSqlSafe(text)).execute(server.database()).await?;
    Ok(())
}
async fn save(server: &TestServer) -> Outcome {
    let copy: String = TABLES.iter().map(|t| format!("CREATE TABLE saved.{t} AS TABLE public.{t};")).collect();
    sql(server, format!("DROP SCHEMA IF EXISTS saved CASCADE; CREATE SCHEMA saved; {copy}")).await
}
async fn restore(server: &TestServer) -> Outcome {
    let copy: String = TABLES.iter().map(|t| format!("INSERT INTO public.{t} OVERRIDING SYSTEM VALUE SELECT * FROM saved.{t};")).collect();
    sql(server, format!("DELETE FROM public.accounts; {copy}")).await
}

async fn show(device: &Client) -> Outcome<String> {
    let mut out = String::new();
    // Fails when the account was closed to this device, which is one of the things to see.
    match device.sync().await {
        Ok(_) => writeln!(out, "synced")?,
        Err(problem) => writeln!(out, "sync failed: {problem:?}")?,
    }
    writeln!(out, "state {:?}", device.phase())?;
    writeln!(out, "waiting {}", device.sync_status().waiting)?;
    for kind in [RecordKind::Condition, RecordKind::Allergy, RecordKind::Course, RecordKind::Regimen, RecordKind::Symptom, RecordKind::SymptomEntry] {
        for record in device.list(kind)? {
            writeln!(out, "record {}", serde_json::to_string(&record.body)?)?;
        }
    }
    Ok(out)
}

/// With the same passkey as the app.
async fn sign_in(device: &Client, passkey: &Passkey) -> Outcome {
    let request = device.begin_sign_in().await?;
    device.finish_sign_in(&request.ceremony, &passkey.sign(&request.options_json)?).await?;
    Ok(())
}

#[tokio::main]
async fn main() -> Outcome {
    let server = TestServer::start().await;
    let small = TestServer::start_with(|c| c.limits.log_entries_per_day = 5).await;
    let dir = tempfile::tempdir()?;

    let first = open(dir.path(), &server.url, "First device")?;
    let mut passkey = Passkey::new("first", &server.url);
    let request = first.begin_sign_up().await?;
    let answer = passkey.register(&request.options_json)?;
    if first.finish_sign_up(&request.ceremony, &answer).await? != PasskeyStep::Done {
        return Err("the passkey was not accepted at once".into());
    }
    first.create(condition("Test hay fever"))?;
    let medicine = Course { ingredients: vec![term("Testafen")], reasons: vec![], started_by: None, goal: None };
    let medicine = first.create(draft(Body::Course { value: medicine }))?;
    first.create(regimen(&medicine.envelope.id, RegimenChange::Start, "2026-01-01", "200"))?;
    let symptom = Symptom { name: term("Test headache"), began: None, ended: None, body_site: None, pattern: None, suspected_causes: vec![], check_in: None };
    let symptom = first.create(draft(Body::Symptom { value: symptom }))?;
    first.sync().await?;

    let agent = open(dir.path(), &server.url, "Test agent")?;
    let code = agent.begin_connect().await?;
    let preview = first.preview_pairing(&code).await?;
    first.approve_pairing(&preview.pairing, &[AgentGrant { collection: Collection::General, can_propose: true }], None).await?;
    agent.wait_for_approval().await?;
    agent.confirm_connection(&first.fingerprint().ok_or("no fingerprint")?).await?;

    let control = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    println!("ready http://127.0.0.1:{}", control.local_addr()?.port());
    loop {
        let (mut stream, _) = control.accept().await?;
        let mut buffer = vec![0; 4096];
        let length = stream.read(&mut buffer).await?;
        let text = String::from_utf8_lossy(&buffer[..length]).into_owned();
        let path = text.split(' ').nth(1).unwrap_or("/").trim_start_matches('/').to_owned();
        let (command, rest) = path.split_once('/').unwrap_or((&path, ""));
        let result: Outcome<String> = async {
            Ok(match command {
                "server" => server.url.clone(),
                "user" => passkey.user().to_owned(),
                "propose" => {
                    agent.sync().await?;
                    agent.propose_all(vec![condition(rest)])?;
                    agent.sync().await?;
                    "ok".into()
                }
                "write" => {
                    first.create(condition(rest))?;
                    first.sync().await?;
                    "ok".into()
                }
                "lower" => {
                    first.create(regimen(&medicine.envelope.id, RegimenChange::Decrease, "2026-02-01", "100"))?;
                    first.sync().await?;
                    "ok".into()
                }
                "feel" => {
                    first.create(headache(&symptom.envelope.id, rest.parse()?))?;
                    first.sync().await?;
                    "ok".into()
                }
                "unsent" => {
                    first.create(condition(rest))?;
                    "ok".into()
                }
                "again" => {
                    sign_in(&first, &passkey).await?;
                    first.sync().await?;
                    "ok".into()
                }
                "elsewhere" => {
                    sign_in(&first, &passkey).await?;
                    first.sync().await?;
                    let lost = first.check_sign_out_everywhere_else().await?;
                    first.sign_out_everywhere_else().await?;
                    lost.len().to_string()
                }
                "lose" => {
                    let picture = FileData { name: "letter.png".into(), media_type: "image/png".into(), data: b"invented".to_vec() };
                    first.attach_document("Test letter", "letter", Collection::General, vec![picture])?;
                    first.sync().await?;
                    sql(&server, "UPDATE public.blobs SET key_version = key_version + 90".into()).await?;
                    "ok".into()
                }
                "found" => {
                    sql(&server, "UPDATE public.blobs SET key_version = key_version - 90 WHERE key_version > 90".into()).await?;
                    "ok".into()
                }
                "save" => {
                    save(&server).await?;
                    "ok".into()
                }
                "restore" => {
                    restore(&server).await?;
                    "ok".into()
                }
                "small" => small.url.clone(),
                "show" => show(&first).await?,
                _ => return Err("unknown command".into()),
            })
        }
        .await;
        let (status, body) = match result {
            Ok(body) => ("200 OK", body),
            Err(e) => ("500 Failed", e.to_string()),
        };
        println!("{command}: {status}");
        stream.write_all(format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await?;
    }
}
