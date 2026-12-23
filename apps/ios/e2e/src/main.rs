//! Runs a real server with an account whose first device and AI agent live in this process. The iOS app in the
//! simulator is the second device. The UI test gives commands over HTTP on this Mac only (`GET /command/argument`):
//!
//! - `server`: the address of the server
//! - `approve/CODE`: lets in the app that shows this code; answers with the six words to compare
//! - `words`: the recovery words
//! - `propose/NAME`: the agent suggests a condition
//! - `write/NAME`: the first device adds a condition, and syncs
//! - `show`: syncs, then the state and the records of the first device
//!
//! All data is invented.

use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_protocol::PasskeyStart;
use anamnesis_server::test_support::{SoftPasskey, TestServer};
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
/// Planned for the first and last minute of the day, so one dose is always still to come.
fn regimen(course: &str) -> Draft {
    let schedule = ScheduleKind::Daily { times: vec!["00:01".into(), "23:59".into()], meals: vec![] };
    draft(Body::Regimen {
        value: Regimen {
            course: course.into(),
            change: RegimenChange::Start,
            effective_from: FuzzyDate { start: Some("2026-01-01".into()), end: None, precision: Precision::Day, time_zone: None },
            product: None,
            dose: Some(Quantity { value: "200".into(), unit: "mg".into(), comparator: None }),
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

async fn show(device: &Client) -> Outcome<String> {
    let mut out = String::new();
    // Fails when the account was closed to this device, which is one of the things to see.
    match device.sync().await {
        Ok(_) => writeln!(out, "synced")?,
        Err(_) => writeln!(out, "sync failed")?,
    }
    writeln!(out, "phase {:?}", device.phase())?;
    for kind in [RecordKind::Condition, RecordKind::Course, RecordKind::Regimen, RecordKind::Intake] {
        for record in device.list(kind)? {
            writeln!(out, "record {}", serde_json::to_string(&record.body)?)?;
        }
    }
    for p in device.principals()? {
        writeln!(out, "principal {} agent={} ended={}", p.name, p.is_agent, p.ended)?;
    }
    Ok(out)
}

#[tokio::main]
async fn main() -> Outcome {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir()?;

    let first = open(dir.path(), &server.url, "First device")?;
    let request = first.begin_sign_up().await?;
    let start = PasskeyStart { ceremony: request.ceremony.clone(), options: serde_json::from_str(&request.options_json)? };
    let (_passkey, credential) = SoftPasskey::register(&start, &server.url);
    let account = first.finish_sign_up(&request.ceremony, &credential.to_string()).await?;
    first.create(condition("Test hay fever"))?;
    let medicine = Course { ingredients: vec![term("Testafen")], reasons: vec![], started_by: None, goal: None };
    let medicine = first.create(draft(Body::Course { value: medicine }))?;
    first.create(regimen(&medicine.envelope.id))?;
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
                "words" => account.recovery_words.clone(),
                "approve" => {
                    let preview = first.preview_pairing(rest).await?;
                    first.approve_pairing(&preview.pairing, &[], None).await?;
                    first.fingerprint().ok_or("no fingerprint")?
                }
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
