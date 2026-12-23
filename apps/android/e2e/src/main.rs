//! Runs a real server with an account whose first device and AI agent live in this process.
//! The Android app is the second device. Commands are read from standard input, one per line:
//!
//! - `approve CODE`: let in the app that shows this code, and print the six words to compare
//! - `propose NAME`: the agent suggests a condition
//! - `change`: the agent replaces its newest suggestion while it waits
//! - `show`: sync, then list the first device's records, proposals and devices
//! - `quit`
//!
//! All data is invented.

use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_protocol::PasskeyStart;
use anamnesis_server::test_support::{SoftPasskey, TestServer};
use std::{error::Error, path::Path, sync::Arc};
use tokio::io::{AsyncBufReadExt, BufReader, stdin};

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
fn course(name: &str) -> Draft {
    draft(Body::Course { value: Course { ingredients: vec![term(name)], reasons: vec![], started_by: None, goal: None } })
}
/// Planned for the first and last minute of the day, so one dose is always still to come.
fn regimen(course: &str) -> Draft {
    draft(Body::Regimen {
        value: Regimen {
            course: course.into(),
            change: RegimenChange::Start,
            effective_from: FuzzyDate { start: Some("2026-01-01".into()), end: None, precision: Precision::Day, time_zone: None },
            product: None,
            dose: Some(Quantity { value: "200".into(), unit: "mg".into(), comparator: None }),
            route: None,
            schedule: Some(Schedule { kind: ScheduleKind::Daily { times: vec!["00:01".into(), "23:59".into()], meals: vec![] }, end: None }),
            instructions: None,
            reason: None,
            because_of: vec![],
            decided_by: Decider::Unknown,
            decided_in: None,
        },
    })
}

async fn show(device: &Client) -> Outcome {
    device.sync().await?;
    println!("sync {:?}", device.sync_status());
    for kind in [RecordKind::Condition, RecordKind::Course, RecordKind::Regimen, RecordKind::Intake] {
        for record in device.list(kind)? {
            println!("record v{} {}", record.envelope.version, serde_json::to_string(&record.body)?);
        }
    }
    for proposal in device.proposals()? {
        println!("proposal {}", serde_json::to_string(&proposal.proposed.body)?);
    }
    for p in device.principals()? {
        println!("principal {:?} agent={} ended={}", p.name, p.is_agent, p.ended);
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Outcome {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir()?;

    let first = open(dir.path(), &server.url, "First device")?;
    let request = first.begin_sign_up().await?;
    let start = PasskeyStart { ceremony: request.ceremony.clone(), options: serde_json::from_str(&request.options_json)? };
    let (_passkey, credential) = SoftPasskey::register(&start, &server.url);
    first.finish_sign_up(&request.ceremony, &credential.to_string()).await?;
    first.create(condition("Test hay fever"))?;
    let medicine = first.create(course("Testafen"))?;
    first.create(regimen(&medicine.envelope.id))?;
    first.sync().await?;

    let agent = open(dir.path(), &server.url, "Test agent")?;
    let code = agent.begin_connect().await?;
    let preview = first.preview_pairing(&code).await?;
    first.approve_pairing(&preview.pairing, &[AgentGrant { collection: Collection::General, can_propose: true }], None).await?;
    agent.wait_for_approval().await?;
    agent.confirm_connection(&first.fingerprint().ok_or("no fingerprint")?).await?;

    println!("ready {}", server.url);
    let mut lines = BufReader::new(stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let (command, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let result: Outcome = async {
            match command {
                "approve" => {
                    let preview = first.preview_pairing(rest).await?;
                    println!("asking: {:?} agent={}", preview.name, preview.is_agent);
                    first.approve_pairing(&preview.pairing, &[], None).await?;
                    println!("words: {}", first.fingerprint().ok_or("no fingerprint")?);
                }
                "propose" => {
                    agent.sync().await?;
                    agent.propose_all(vec![condition(rest)])?;
                    agent.sync().await?;
                }
                "change" => {
                    agent.sync().await?;
                    let old = agent.proposals()?.pop().ok_or("nothing waits")?.proposed;
                    let Body::Condition { value } = &old.body else { return Err("not a condition".into()) };
                    let new = condition(&format!("{} (changed)", value.name.text));
                    agent.propose_edit(&old.envelope.id, &old.envelope.version_id, new)?;
                    agent.sync().await?;
                }
                "show" => show(&first).await?,
                "quit" | "" => {}
                _ => return Err("unknown command".into()),
            }
            Ok(())
        }
        .await;
        match result {
            Ok(()) => println!("done {command}"),
            Err(e) => println!("failed {command}: {e}"),
        }
        if command == "quit" {
            break;
        }
    }
    Ok(())
}
