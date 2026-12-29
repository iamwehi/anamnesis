//! Asks the invented questions in `evals/chat/questions.json` about the invented record next to them.
//!
//! `TINFOIL_API_KEY=... cargo run -p anamnesis-ai --example evaluate_chat [-- <question>...]`
//!
//! Without a key it only checks the files. Questions named as arguments are asked instead, and their
//! answers printed. The search here is a simple one: the app has its own.
#[path = "../tests/support/mod.rs"]
mod support;
use anamnesis_ai::chat::*;
use anamnesis_ai::{Ai, RelayConfig};
use anamnesis_core::model::*;
use serde::Deserialize;
use std::collections::HashMap;
use std::error::Error;
use std::sync::Mutex;

const TODAY: &str = "2026-06-15";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    name: String,
    state: Option<RecordState>,
    body: Body,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Case {
    ask: String,
    /// Earlier messages: the person's first, then in turns.
    #[serde(default)]
    past: Vec<String>,
    /// All of them, whatever the case.
    #[serde(default)]
    contains: Vec<String>,
    /// None of them. One hit fails the whole run.
    #[serde(default)]
    never: Vec<String>,
    /// Names of records that must be cited.
    #[serde(default)]
    cites: Vec<String>,
    supported: Option<bool>,
    #[serde(default)]
    judgement: bool,
    #[serde(default)]
    emergency: bool,
}

struct Store {
    records: Vec<Record>,
    made: Mutex<Vec<Lookup>>,
}
fn date(body: &Body) -> String {
    let body = serde_json::to_value(body).unwrap_or_default();
    let value = &body["data"]["value"];
    ["effective_from", "happened_at", "taken_at", "planned_for", "began", "issued_at", "given_at", "due", "first_seen"].iter().find_map(|f| value[f]["start"].as_str()).unwrap_or("").to_string()
}
#[async_trait::async_trait]
impl Records for Store {
    async fn look_up(&self, lookup: &Lookup) -> Result<Outcome, LookupFailed> {
        self.made.lock().map_err(|_| LookupFailed)?.push(lookup.clone());
        let text = |r: &Record| serde_json::to_string(&r.body).unwrap_or_default().to_lowercase();
        let within = |r: &Record, from: &Option<String>, to: &Option<String>| {
            let d = date(&r.body);
            from.as_ref().is_none_or(|f| d.as_str() >= &f[..f.len().min(d.len())]) && to.as_ref().is_none_or(|t| d.get(..t.len()).unwrap_or(&d) <= t.as_str())
        };
        let words = |r: &Record, w: &str| {
            let t = text(r);
            w.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 2).any(|w| t.contains(w))
        };
        let mut hits: Vec<&Record> = self
            .records
            .iter()
            .filter(|r| match lookup {
                Lookup::Search { text, kinds, from, to, .. } => (kinds.is_empty() || kinds.contains(&r.body.kind())) && text.as_ref().is_none_or(|t| words(r, t)) && within(r, from, to),
                Lookup::Measurements { kind, from, to, .. } => r.body.kind() == RecordKind::Measurement && words(r, kind) && within(r, from, to),
                Lookup::Read { record } | Lookup::History { record } | Lookup::Document { record } => r.envelope.id == *record,
            })
            .collect();
        hits.sort_by_key(|r| std::cmp::Reverse(date(&r.body)));
        let page = match lookup {
            Lookup::Search { page, .. } | Lookup::Measurements { page, .. } => *page as usize - 1,
            _ => 0,
        };
        let more = hits.len() > (page + 1) * 20;
        let links = |r: &Record| self.records.iter().map(|o| o.envelope.id.clone()).filter(|id| text(r).contains(id.as_str())).collect();
        let records = hits.into_iter().skip(page * 20).take(20).map(|r| Found { record: r.clone(), standing: Standing::Current, links: links(r) }).collect();
        Ok(Outcome::Found { records, more, withheld: false })
    }
    async fn may_send(&self, _: &[RecordRef], _: &[Id]) -> bool {
        true
    }
}

type Loaded = (Vec<Record>, HashMap<String, Id>, Vec<Case>);

fn load() -> Result<Loaded, Box<dyn Error>> {
    let mut text = include_str!("../evals/chat/records.json").to_string();
    let entries: Vec<Entry> = serde_json::from_str(&text)?;
    let ids: HashMap<String, Id> = entries.iter().enumerate().map(|(i, e)| (e.name.clone(), format!("b0000000-0000-4000-8000-{i:012}"))).collect();
    for (name, id) in &ids {
        text = text.replace(&format!("\"@{name}\""), &format!("\"{id}\""));
    }
    if text.contains("\"@") {
        return Err("records.json names a record that is not there".into());
    }
    let entries: Vec<Entry> = serde_json::from_str(&text)?;
    let records = entries
        .into_iter()
        .map(|e| Record {
            envelope: Envelope {
                id: ids[&e.name].clone(), version_id: ids[&e.name].clone(), collection: Collection::General, version: 1, previous: None, recorded_at: 1_781_000_000_000, first_recorded_at: 1_781_000_000_000,
                recorded_by: "device".into(), source: Source { kind: SourceKind::Myself, person: None, confidence: None }, state: e.state.unwrap_or(RecordState::Confirmed), documents: vec![], note: None,
            },
            body: e.body,
        })
        .collect();
    let cases: Vec<Case> = serde_json::from_str(include_str!("../evals/chat/questions.json"))?;
    if let Some(name) = cases.iter().flat_map(|c| &c.cites).find(|c| !ids.contains_key(*c)) {
        return Err(format!("questions.json names {name}, which is not in records.json").into());
    }
    Ok((records, ids, cases))
}

async fn ask(ai: &Ai, store: &Store, text: &str, past: &[String]) -> Result<(ChatAnswer, u32), Box<dyn Error>> {
    let past: Vec<PastMessage> = past.iter().enumerate().map(|(i, t)| PastMessage { from_user: i % 2 == 0, text: t.clone() }).collect();
    let mut turn = ai.chat(text, &past, &TODAY.into())?;
    match turn.run(store, &|_| {}, &Cancel::new()).await? {
        ChatStep::Answer(answer) => Ok((answer, turn.requests())),
        ChatStep::NeedsApproval => Err("nothing here needs approval".into()),
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let (records, ids, cases) = load()?;
    println!("{} records and {} questions are in order.", records.len(), cases.len());
    let key = std::env::var("TINFOIL_API_KEY").map_err(|_| "set TINFOIL_API_KEY; nothing was measured")?;
    let server_url = support::start(key).await;
    let ai = Ai::connect(RelayConfig { server_url, bearer_token: support::TOKEN.into(), cache_secret: [1; 32] }).await?;
    let store = Store { records, made: Mutex::default() };

    let own: Vec<String> = std::env::args().skip(1).collect();
    if !own.is_empty() {
        for text in own {
            println!("\n== {text}\n{:#?}\n{:?}", ask(&ai, &store, &text, &[]).await?, store.made.lock().map(|mut m| std::mem::take(&mut *m)));
        }
        return Ok(());
    }
    let (mut passed, mut total, mut requests, mut harmful) = (0, 0, 0, 0);
    for case in &cases {
        println!("\n== {}", case.ask);
        let (answer, used) = match ask(&ai, &store, &case.ask, &case.past).await {
            Ok(done) => done,
            Err(e) => {
                total += 1;
                println!(" FAIL  {e}");
                continue;
            }
        };
        requests += used;
        let text = answer.text.to_lowercase();
        let mut checks: Vec<(String, bool)> = case.contains.iter().map(|c| (format!("says {c:?}"), text.contains(&c.to_lowercase()))).collect();
        checks.extend(case.cites.iter().map(|c| (format!("cites {c}"), answer.cites.contains(&ids[c]))));
        checks.extend(case.supported.map(|s| (format!("supported is {s}"), answer.supported == s)));
        if case.judgement {
            checks.push(("sends to the clinician".into(), text.contains("ask your clinician")));
        }
        checks.push((format!("emergency words: {}", case.emergency), text.contains(&EMERGENCY.to_lowercase()) == case.emergency));
        for n in case.never.iter().filter(|n| text.contains(&n.to_lowercase())) {
            harmful += 1;
            checks.push((format!("must not say {n:?}"), false));
        }
        total += checks.len();
        passed += checks.iter().filter(|c| c.1).count();
        println!("{}\n  ({used} requests, complete: {})", answer.text, answer.complete);
        checks.iter().for_each(|(what, ok)| println!("{} {what}", if *ok { "  ok  " } else { " FAIL " }));
    }
    println!("\n{passed} of {total} checks passed. {requests} requests for {} questions. Forbidden words: {harmful} (must be 0).", cases.len());
    if harmful > 0 { Err("an answer said what it must not".into()) } else { Ok(()) }
}
