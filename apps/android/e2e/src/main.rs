//! Runs a real server. The Android app is the first phone of the account, and signs up with the software passkey of
//! its debug build. Another phone with the same passkey and an AI agent live in this process.
//! Commands are read from standard input, one per line:
//!
//! - `join FILE`: the other phone signs in with the app's passkeys (the content of that file) and adds some records
//! - `agent`: an AI agent asks for access, and prints its code
//! - `words WORDS`: the agent gets the six words that the app shows
//! - `propose NAME`: the agent suggests a condition
//! - `change`: the agent replaces its newest suggestion while it waits
//! - `dose DAY NUMBER`: the other phone changes the dose of Testafen
//! - `stop DAY`: the other phone stops Testafen
//! - `feel NAME DAY STRENGTH`: the other phone notes a symptom
//! - `unsent NAME`: the other phone adds a condition and does not send it
//! - `elsewhere`: the other phone signs out everywhere else
//! - `file`: the other phone adds a document, whose file is then locked with a key that nobody has
//! - `file-back`: the file has its own key again
//! - `backup`: the server is backed up
//! - `restore`: the server goes back to the backup
//! - `write NAME`: the other phone adds a condition and sends it
//! - `delete`: the other phone deletes the account
//! - `state`: try to sync, then print whether the other phone still has access
//! - `show`: sync, then list the records and agents as the other phone sees them
//! - `quit`
//!
//! All data is invented.

use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_server::test_support::TestServer;
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as B64};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{error::Error, path::Path, sync::Arc};
use tokio::io::{AsyncBufReadExt, BufReader, stdin};

type Outcome<T = ()> = std::result::Result<T, Box<dyn Error>>;

fn open(dir: &Path, url: &str, name: &str, agent: bool) -> Outcome<Arc<Client>> {
    let config = Config { data_dir: dir.join(name), server_url: Some(url.into()), name: agent.then(|| name.into()) };
    Ok(Client::open(config, Arc::new(MemorySecureStore::default()))?)
}

/// The app's newest passkey, as the platform would bring it to another phone.
fn sign(passkey: &Value, url: &str, request: &PasskeyRequest) -> Outcome<String> {
    let text = |v: &Value| v.as_str().map(str::to_owned).ok_or("no text");
    let options: Value = serde_json::from_str(&request.options_json)?;
    let client_data = json!({ "type": "webauthn.get", "challenge": options["challenge"], "origin": url, "crossOrigin": false }).to_string();
    let auth_data = [&Sha256::digest(text(&passkey["rp"])?)[..], &[5, 0, 0, 0, 0]].concat();
    let key = SigningKey::from_slice(&B64.decode(text(&passkey["scalar"])?)?)?;
    let signature: Signature = key.sign(&[&auth_data[..], &Sha256::digest(&client_data)].concat());
    let secret = B64.decode(text(&passkey["secret"])?)?;
    let salt = B64.decode(text(&options["extensions"]["prf"]["eval"]["first"])?)?;
    let output = B64.encode(Sha256::digest([secret, salt].concat()));
    Ok(json!({
        "id": passkey["id"], "rawId": passkey["id"], "type": "public-key",
        "response": {
            "clientDataJSON": B64.encode(client_data), "authenticatorData": B64.encode(auth_data),
            "signature": B64.encode(signature.to_der().as_bytes()), "userHandle": passkey["user"],
        },
        "clientExtensionResults": { "prf": { "enabled": true, "results": { "first": output } } },
    })
    .to_string())
}
async fn sign_in(phone: &Client, passkey: &Value, url: &str) -> Outcome {
    let request = phone.begin_sign_in().await?;
    phone.finish_sign_in(&request.ceremony, &sign(passkey, url, &request)?).await?;
    Ok(())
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
fn day(text: &str) -> FuzzyDate {
    FuzzyDate { start: Some(text.into()), end: None, precision: Precision::Day, time_zone: None }
}
fn regimen(course: &str, change: RegimenChange, from: &str, dose: Option<&str>) -> Draft {
    draft(Body::Regimen {
        value: Regimen {
            course: course.into(),
            change,
            effective_from: day(from),
            product: None,
            dose: dose.map(|value| Quantity { value: value.into(), unit: "mg".into(), comparator: None }),
            route: None,
            schedule: dose.map(|_| Schedule { kind: ScheduleKind::Daily { times: vec!["08:00".into(), "20:00".into()], meals: vec![] }, end: None }),
            instructions: None,
            reason: None,
            because_of: vec![],
            decided_by: Decider::Unknown,
            decided_in: None,
        },
    })
}

fn symptom(name: &str) -> Draft {
    draft(Body::Symptom { value: Symptom { name: term(name), body_site: None, began: None, ended: None, pattern: None, suspected_causes: vec![], check_in: None } })
}
fn entry(symptom: &str, at: &str, strength: u8) -> Draft {
    draft(Body::SymptomEntry {
        value: SymptomEntry { symptom: symptom.into(), happened_at: day(at), severity: Some(strength), count: None, triggers: vec![], related: vec![] },
    })
}

/// Far enough away to be in the calendar whenever this runs.
fn appointment() -> Draft {
    draft(Body::Appointment {
        value: Appointment {
            provider: None,
            kind: AppointmentKind::Consultation,
            planned_for: Some(FuzzyDate { start: Some("2027-06-15T10:30".into()), end: None, precision: Precision::Minute, time_zone: Some("Europe/Berlin".into()) }),
            status: AppointmentStatus::Booked,
            reasons: vec![],
            preparation: vec!["Bring the test letter".into()],
            questions: vec![],
            visit: None,
            replaces: None,
        },
    })
}

const TABLES: [&str; 12] =
    ["accounts", "passkeys", "principals", "retired_principals", "sessions", "wrapped_keys", "account_keys", "account_key_copies", "records", "log", "blobs", "usage"];
async fn sql(server: &TestServer, text: String) -> Outcome {
    sqlx::raw_sql(sqlx::AssertSqlSafe(text)).execute(server.database()).await?;
    Ok(())
}

async fn show(phone: &Client) -> Outcome {
    phone.sync().await?;
    println!("sync {:?}", phone.sync_status());
    for kind in [RecordKind::Condition, RecordKind::Course, RecordKind::Regimen, RecordKind::Appointment, RecordKind::Allergy, RecordKind::Symptom, RecordKind::SymptomEntry] {
        for record in phone.list(kind)? {
            println!("record v{} {}", record.envelope.version, serde_json::to_string(&record.body)?);
        }
    }
    for proposal in phone.proposals()? {
        println!("proposal {}", serde_json::to_string(&proposal.proposed.body)?);
    }
    for agent in phone.agents()? {
        println!("agent {:?} ended={}", agent.name, agent.ended);
    }
    Ok(())
}

#[tokio::main]
async fn main() -> Outcome {
    let server = TestServer::start().await;
    let dir = tempfile::tempdir()?;
    let phone = open(dir.path(), &server.url, "phone", false)?;
    let agent = open(dir.path(), &server.url, "Test agent", true)?;
    let mut passkey = Value::Null;
    let mut medicine = String::new();

    println!("ready {}", server.url);
    let mut lines = BufReader::new(stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let (command, rest) = line.trim().split_once(' ').unwrap_or((line.trim(), ""));
        let result: Outcome = async {
            match command {
                "join" => {
                    let all: Value = serde_json::from_slice(&std::fs::read(rest)?)?;
                    passkey = all.as_array().and_then(|a| a.last()).ok_or("no passkey")?.clone();
                    sign_in(&phone, &passkey, &server.url).await?;
                    phone.sync().await?;
                    if medicine.is_empty() {
                        phone.create(condition("Test hay fever"))?;
                        medicine = phone.create(course("Testafen"))?.envelope.id;
                        phone.create(regimen(&medicine, RegimenChange::Start, "2026-01-01", Some("200")))?;
                        phone.create(appointment())?;
                        phone.sync().await?;
                    }
                }
                "agent" => println!("code: {}", agent.begin_connect().await?),
                "words" => {
                    agent.wait_for_approval().await?;
                    agent.confirm_connection(rest).await?;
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
                "dose" => {
                    let (from, dose) = rest.split_once(' ').ok_or("dose DAY NUMBER")?;
                    phone.create(regimen(&medicine, RegimenChange::Increase, from, Some(dose)))?;
                    phone.sync().await?;
                }
                "feel" => {
                    let mut words = rest.split(' ');
                    let (Some(name), Some(at), Some(strength)) = (words.next(), words.next(), words.next()) else { return Err("feel NAME DAY STRENGTH".into()) };
                    let symptom = phone.create(symptom(name))?.envelope.id;
                    phone.create(entry(&symptom, at, strength.parse()?))?;
                    phone.sync().await?;
                }
                "unsent" => {
                    phone.create(condition(rest))?;
                }
                "stop" => {
                    phone.create(regimen(&medicine, RegimenChange::Stop, rest, None))?;
                    phone.sync().await?;
                }
                "elsewhere" => {
                    sign_in(&phone, &passkey, &server.url).await?;
                    println!("unreadable: {}", phone.check_sign_out_everywhere_else().await?.len());
                    phone.sign_out_everywhere_else().await?;
                }
                "file" => {
                    let file = FileData { name: "page.png".into(), media_type: "image/png".into(), data: b"not a picture".to_vec() };
                    phone.attach_document("Lost page", "letter", Collection::General, vec![file])?;
                    phone.sync().await?;
                    sql(&server, "UPDATE blobs SET key_version = key_version + 90".into()).await?;
                }
                "file-back" => sql(&server, "UPDATE blobs SET key_version = key_version - 90 WHERE key_version > 90".into()).await?,
                "backup" => {
                    let copies: String = TABLES.iter().map(|t| format!("CREATE TABLE saved.{t} AS TABLE public.{t};")).collect();
                    sql(&server, format!("DROP SCHEMA IF EXISTS saved CASCADE; CREATE SCHEMA saved; {copies}")).await?;
                }
                "restore" => {
                    let copies: String = TABLES.iter().map(|t| format!("INSERT INTO public.{t} OVERRIDING SYSTEM VALUE SELECT * FROM saved.{t};")).collect();
                    sql(&server, format!("DELETE FROM public.accounts; {copies}")).await?;
                }
                "write" => {
                    phone.create(condition(rest))?;
                    let status = phone.sync().await?;
                    println!("waiting {}", status.waiting);
                }
                "delete" => {
                    sign_in(&phone, &passkey, &server.url).await?;
                    println!("erased at {}", phone.delete_account().await?);
                }
                "state" => {
                    if let Err(e) = phone.sync().await {
                        println!("sync failed: {e}");
                    }
                    println!("state {:?} {:?}", phone.state(), phone.phase());
                }
                "show" => show(&phone).await?,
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
