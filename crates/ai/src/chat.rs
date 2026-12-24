//! A chat that looks things up in the records, step by step.
//!
//! The model never gets the record. It names a lookup, the app runs it (`Records`), and what the app
//! returns is all that is sent. When a lookup needs the user's approval, `ChatTurn::run` returns
//! `NeedsApproval`; call `run` again once the user has decided.
//!
//! Each step is one JSON object with a fixed form, not the service's tool calls: `README.md` says why.
use crate::answer::{NOT_ADVICE, NOT_FOUND, RULES, Statement, check, parse, statements};
use crate::config::*;
use crate::model::{ChatRequest, Model, Task};
use crate::retrieve::{self, Selection, Shown, Style, break_before, warning_of};
use crate::text::{Text, nonce, visible};
use crate::{AiError, Result, dates};
use anamnesis_core::model::*;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use tokio::sync::watch;

// --- What the app provides ---

/// A read-only lookup. Texts come from the model: match with them, and never show or log them.
#[derive(Debug, Clone, PartialEq)]
pub enum Lookup {
    /// Newest first, about 20 on a page. `page` starts at 1. No `text` and no `kinds` means everything.
    /// Dates are "2026", "2026-03" or "2026-03-21", both ends included.
    Search { text: Option<String>, kinds: Vec<RecordKind>, from: Option<LocalDate>, to: Option<LocalDate>, page: u32 },
    /// The current version, or both sides of a conflict.
    Read { record: Id },
    /// Every version, newest first.
    History { record: Id },
    /// A `Document` with its whole text. Pages are cut here.
    Document { record: Id },
    /// `Measurement` and `DailySummary` records of a kind such as "blood pressure", newest first.
    /// Raw wearable data only with approval.
    Measurements { kind: String, from: Option<LocalDate>, to: Option<LocalDate>, page: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Current,
    /// Two devices changed it differently and the user has not chosen yet.
    InConflict,
    /// An older version.
    Earlier,
}

/// A record that may be sent to the model now.
#[derive(Clone)]
pub struct Found {
    pub record: Record,
    pub standing: Standing,
    /// Ids inside this record that the model may know about. Links to anything else leave no trace,
    /// so a link to a sensitive record belongs here only if the user has approved that record.
    pub links: Vec<Id>,
}

pub enum Outcome {
    Found {
        records: Vec<Found>,
        /// There is another page, counting only what may be sent.
        more: bool,
        /// Something was left out because the user did not share it. The model is not told; the answer is
        /// marked as incomplete.
        withheld: bool,
    },
    /// Stop and ask the user. The same lookup is made again after that.
    NeedsApproval,
}

/// The records could not be read. No details, so that none can reach the model or a log.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LookupFailed;

/// One version of a record.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct RecordRef {
    pub record: Id,
    pub version_id: Id,
}

/// The app's side. Whatever it returns is sent, so its approval check belongs inside.
#[async_trait::async_trait]
pub trait Records: Send + Sync {
    async fn look_up(&self, lookup: &Lookup) -> Result<Outcome, LookupFailed>;
    /// Asked before every request, with all that is about to be sent: `records` with their text, and
    /// `links` that are only known to exist. False ends the turn with `AiError::Changed`. Say false when
    /// an approval ran out, or a record was deleted or became sensitive, while the turn was waiting.
    async fn may_send(&self, records: &[RecordRef], links: &[Id]) -> bool;
}

/// What is going on, for a fixed sentence in the app.
#[derive(Debug, Clone, PartialEq)]
pub enum Progress {
    Thinking,
    /// The kinds the model asked for; empty means all.
    Searching { kinds: Vec<RecordKind> },
    ReadingRecord,
    ReadingHistory,
    ReadingDocument,
    ReadingMeasurements,
    CheckingAnswer,
}

/// An earlier message of the same chat. Leave out what may no longer be sent.
#[derive(Clone)]
pub struct PastMessage {
    pub from_user: bool,
    pub text: String,
}

/// Stops a turn from another thread. Clones stop the same turn.
#[derive(Clone)]
pub struct Cancel(Arc<watch::Sender<bool>>);
impl Cancel {
    pub fn new() -> Self {
        Self(Arc::new(watch::Sender::new(false)))
    }
    pub fn cancel(&self) {
        self.0.send_replace(true);
    }
    async fn cancelled(&self) {
        // The sender lives in `self`, so waiting cannot fail.
        let _ = self.0.subscribe().wait_for(|stop| *stop).await;
    }
}
impl Default for Cancel {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ChatStep {
    Answer(ChatAnswer),
    /// The app knows what for: it said so in `look_up`. Call `run` again after the user's decision.
    NeedsApproval,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChatAnswer {
    /// Ready to show, one statement per line.
    pub text: String,
    /// Records to link to.
    pub cites: Vec<Id>,
    /// Everything the model saw for this answer, cited or not. The answer can hold something of any of them.
    pub seen: Vec<RecordRef>,
    /// False when something was not shared, did not fit, was not looked at, or failed its check and was removed.
    pub complete: bool,
    /// The user did not share something that a lookup matched.
    pub withheld: bool,
    /// False when `text` has no statement from the records.
    pub supported: bool,
}

// --- Fixed sentences ---

pub const EMERGENCY: &str = "If this is happening now and may be an emergency, call your local emergency number.";
pub const NOT_SHARED: &str = "Nothing that you shared with this chat answers this.";
pub const HELP: &str = "Ask about something in your records, such as a medicine, a result or a visit.";
const QUESTIONS: &str = "You could ask your clinician: ";

const URGENT: &[&str] = &[
    "chest pain", "can't breathe", "cannot breathe", "cant breathe", "can't breath", "trouble breathing", "struggling to breathe", "short of breath", "suicide", "suicidal", "kill myself", "end my life",
    "overdose", "overdosed", "took too many", "unconscious", "passed out", "seizure", "stroke", "heart attack", "face drooping", "severe bleeding", "won't stop bleeding", "coughing blood", "vomiting blood",
    "anaphylaxis", "throat is closing", "throat closing",
];

/// The fixed emergency sentence, if the message has words that call for it. Works without a network, so
/// the app can show it at once, also when the chat fails. English only; the model covers other languages.
pub fn emergency_note(message: &str) -> Option<&'static str> {
    let message = Text::new(&message.replace('\u{2019}', "'"));
    URGENT.iter().any(|w| message.norm().contains(w)).then_some(EMERGENCY)
}

/// The model picks questions for the clinician from here and words none itself.
#[derive(Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Ask {
    WhatItMeans,
    WhetherToChange,
    SideEffect,
    TakenTogether,
    NextStep,
    WhenToComeBack,
}
impl Ask {
    fn words(self) -> &'static str {
        match self {
            Self::WhatItMeans => "What does this mean for me?",
            Self::WhetherToChange => "Should anything about my treatment change?",
            Self::SideEffect => "Could this be a side effect?",
            Self::TakenTogether => "Can I take these together?",
            Self::NextStep => "What should happen next?",
            Self::WhenToComeBack => "When should I come back?",
        }
    }
}

// --- What the model says ---

#[derive(Deserialize, Serialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Tool {
    SearchRecords,
    ReadRecord,
    RecordHistory,
    ReadDocument,
    Measurements,
}
#[derive(Deserialize, Serialize, Clone)]
struct Call {
    tool: Tool,
    text: Option<String>,
    types: Vec<RecordKind>,
    from: Option<String>,
    to: Option<String>,
    record: Option<String>,
    page: Option<u32>,
}
#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Next {
    LookUp,
    Answer,
}
#[derive(Deserialize)]
struct Reply {
    next: Next,
    lookups: Vec<Call>,
    asks_for_medical_judgement: bool,
    may_be_an_emergency: bool,
    questions_for_clinician: Vec<Ask>,
    statements: Vec<Statement>,
}

const KINDS: &[RecordKind] = {
    use RecordKind::*;
    &[
        Product, Course, Regimen, Intake, Provider, Appointment, Visit, Recommendation, Allergy, Condition, Symptom, SymptomEntry, LabResult, Measurement, Vaccination, Procedure, Imaging, Implant,
        FamilyHistory, Habit, SectionStatus, Document, Stream, DailySummary, Session, DeviceAlert,
    ]
};

fn schema(must_answer: bool) -> Value {
    let maybe = |kind: &str| json!({ "type": [kind, "null"] });
    let lookup = json!({
        "type": "object",
        "properties": {
            "tool": { "type": "string", "enum": ["search_records", "read_record", "record_history", "read_document", "measurements"] },
            "text": maybe("string"), "types": { "type": "array", "items": { "type": "string", "enum": KINDS } },
            "from": maybe("string"), "to": maybe("string"), "record": maybe("string"), "page": maybe("integer"),
        },
        "required": ["tool", "text", "types", "from", "to", "record", "page"], "additionalProperties": false,
    });
    json!({
        "type": "object",
        "properties": {
            "next": { "type": "string", "enum": if must_answer { vec!["answer"] } else { vec!["look_up", "answer"] } },
            "lookups": { "type": "array", "items": lookup },
            "asks_for_medical_judgement": { "type": "boolean", "description": "The person asks for a diagnosis, an interpretation, urgency, safety or what to do" },
            "may_be_an_emergency": { "type": "boolean", "description": "The person's own message describes signs of an emergency" },
            "questions_for_clinician": { "type": "array", "items": { "type": "string", "enum": ["what_it_means", "whether_to_change", "side_effect", "taken_together", "next_step", "when_to_come_back"] } },
            "statements": statements(),
        },
        "required": ["next", "lookups", "asks_for_medical_judgement", "may_be_an_emergency", "questions_for_clinician", "statements"], "additionalProperties": false,
    })
}

const STEPS: &str = r#"You are in a chat with this person. You do not have their records: look things up first. Each reply is one step.

next = "look_up": fill lookups with one to four of these, and leave statements empty. Ask for all you need at once.
- search_records: text (a few words, or null), types, from, to, page. Short matches, newest first. Medicines are course (what is taken) and regimen (dose, schedule and each change).
- read_record: record (an id such as "r3"). One record in full.
- record_history: record. Its earlier versions.
- read_document: record, page. The text of a scanned document.
- measurements: text (such as "blood pressure", "weight" or "steps"), from, to, page.
Dates are YYYY, YYYY-MM or YYYY-MM-DD. Set what a lookup does not need to null or an empty list. Records may use other words or another language than the person: if a search finds nothing, try another word or only a type.

next = "answer": fill statements, at most eight, in the language of the message, and leave lookups empty. If what you found does not answer the message, use no statements.

Lines that start with # come from the app. You see only what the person shares with this chat, so never say that something does not exist or that this is everything.
A record with a standing is not a plain fact: say what it is.
Earlier messages only help you understand what the person means. Look facts up again before you state them.
questions_for_clinician: up to three that fit, when the person asks for medical judgement. Else empty."#;

// --- The turn ---

struct Item {
    id: Id,
    /// None while the model only knows that it exists.
    version_id: Option<Id>,
    text: String,
    warning: Option<String>,
    label: Option<&'static str>,
}

/// One message on its way to an answer. Keep it in memory only, and drop it when the chat is closed.
pub struct ChatTurn {
    model: Arc<dyn Model>,
    message: String,
    today: LocalDate,
    past: String,
    /// The alias of item 0 is "r1".
    items: Vec<Item>,
    /// The item that stands for a record: its newest version.
    current: HashMap<Id, usize>,
    /// Lookups and results as the model reads them.
    log: String,
    done: HashSet<String>,
    waiting: VecDeque<(Call, Lookup)>,
    /// Lookups with a page that was not looked at, and that page.
    unread: HashMap<String, u32>,
    rounds: u32,
    requests: u32,
    /// Replies that were cut short or did not follow the form.
    unusable: u32,
    cut: bool,
    withheld: bool,
    finished: bool,
}

fn alias(i: usize) -> String {
    format!("r{}", i + 1)
}

impl ChatTurn {
    pub(crate) fn new(model: Arc<dyn Model>, message: &str, past: &[PastMessage], today: &str) -> Result<Self> {
        let message = visible(message.trim());
        if message.is_empty() || message.len() > MAX_QUESTION_BYTES {
            return Err(AiError::BadInput(format!("write a message of up to {MAX_QUESTION_BYTES} bytes")));
        }
        if dates::minus_days(today, 0).is_none() {
            return Err(AiError::BadInput("today must be YYYY-MM-DD".into()));
        }
        let mut lines = vec![];
        let mut used = 0;
        for m in past.iter().rev() {
            let line = json!({ "from": if m.from_user { "person" } else { "app" }, "text": visible(&m.text) }).to_string();
            used += line.len();
            if used > MAX_PAST_BYTES {
                break;
            }
            lines.push(line);
        }
        lines.reverse();
        Ok(Self {
            model, message, today: today.into(), past: lines.join("\n"), items: vec![], current: HashMap::new(), log: String::new(), done: HashSet::new(), waiting: VecDeque::new(),
            unread: HashMap::new(), rounds: 0, requests: 0, unusable: 0, cut: false, withheld: false, finished: false,
        })
    }

    /// Goes on until there is an answer or the user has to decide. After `Offline` or a refusal it can be
    /// called again and goes on from the same place. `cancel` ends the turn.
    pub async fn run(&mut self, records: &dyn Records, progress: &(dyn Fn(Progress) + Send + Sync), cancel: &Cancel) -> Result<ChatStep> {
        if self.finished {
            return Err(AiError::Stopped);
        }
        let result = tokio::select! {
            biased;
            () = cancel.cancelled() => Err(AiError::Stopped),
            result = self.steps(records, progress) => result,
        };
        self.finished = matches!(result, Ok(ChatStep::Answer(_)) | Err(AiError::Stopped | AiError::Changed));
        result
    }

    /// Requests made so far. Each counts towards the daily limit of the account.
    pub fn requests(&self) -> u32 {
        self.requests
    }

    async fn steps(&mut self, records: &dyn Records, progress: &(dyn Fn(Progress) + Send + Sync)) -> Result<ChatStep> {
        loop {
            if self.look_up(records, progress).await? {
                return Ok(ChatStep::NeedsApproval);
            }
            if self.requests >= MAX_REQUESTS {
                return Err(AiError::Incomplete);
            }
            let must_answer = self.rounds >= MAX_ROUNDS || self.requests + 1 >= MAX_REQUESTS || self.log.len() >= MAX_CHAT_BYTES;
            let request = self.request(must_answer)?;
            let (sent, links) = self.sent();
            if !records.may_send(&sent, &links).await {
                return Err(AiError::Changed);
            }
            progress(Progress::Thinking);
            self.requests += 1;
            let reply = match self.model.chat(request).await {
                Ok(reply) => parse::<Reply>(&reply),
                // Cut short.
                Err(AiError::Incomplete) => Err(AiError::Incomplete),
                Err(e) => return Err(e),
            };
            let reply = match reply {
                Ok(reply) => reply,
                // Often better the next time, but it costs a request.
                Err(_) if self.unusable < 2 && self.requests < MAX_REQUESTS => {
                    self.unusable += 1;
                    continue;
                }
                Err(e) => return Err(e),
            };
            if reply.next == Next::LookUp && !reply.lookups.is_empty() && !must_answer {
                self.rounds += 1;
                self.plan(reply.lookups);
                continue;
            }
            // Wanted to see more than it may.
            self.cut |= reply.next == Next::LookUp && !reply.lookups.is_empty();
            progress(Progress::CheckingAnswer);
            return Ok(ChatStep::Answer(self.answer(reply)));
        }
    }

    fn sent(&self) -> (Vec<RecordRef>, Vec<Id>) {
        let (mut sent, mut links) = (vec![], vec![]);
        for i in &self.items {
            match &i.version_id {
                Some(v) => sent.push(RecordRef { record: i.id.clone(), version_id: v.clone() }),
                None => links.push(i.id.clone()),
            }
        }
        (sent, links)
    }

    fn request(&self, must_answer: bool) -> Result<ChatRequest> {
        let nonce = nonce()?;
        let past = if self.past.is_empty() { String::new() } else { format!("# Earlier messages\n{}\n", self.past) };
        let left = if must_answer { "You cannot look up more. Answer now from what you have.".to_string() } else { format!("Rounds of lookups left: {}.", MAX_ROUNDS - self.rounds) };
        Ok(ChatRequest {
            task: Task::Chat,
            system: format!("{RULES}\n\n{STEPS}"),
            user: format!("=== records {nonce} ===\n{past}{}=== end of records {nonce} ===\n\nToday is {}. {left}\nMessage: {}", self.log, self.today, self.message),
            image: None,
            schema: Some(("step", schema(must_answer))),
        })
    }

    /// Checks what the model asks for. Only aliases that it was given lead to a record.
    fn plan(&mut self, calls: Vec<Call>) {
        for mut call in calls.into_iter().take(MAX_LOOKUPS) {
            call.text = call.text.map(|t| visible(t.trim()).chars().take(100).collect::<String>()).filter(|t| !t.is_empty());
            call.page = call.page.filter(|p| (2..=1_000).contains(p));
            let key = json!(call).to_string();
            if !self.done.insert(key.clone()) {
                self.note("You did this lookup already.");
                continue;
            }
            let record = call.record.as_deref().and_then(|a| (0..self.items.len()).find(|i| alias(*i) == a.trim())).map(|i| self.items[i].id.clone());
            let day = |d: &Option<String>| d.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(|d| is_day(d).then(|| d.to_string()));
            let (from, to) = (day(&call.from), day(&call.to));
            if from == Some(None) || to == Some(None) {
                self.note("Not possible: a date must be YYYY, YYYY-MM or YYYY-MM-DD.");
                continue;
            }
            let (from, to, page) = (from.flatten(), to.flatten(), call.page.unwrap_or(1));
            let lookup = match (call.tool, record, call.text.clone()) {
                (Tool::SearchRecords, _, text) => Lookup::Search { text, kinds: call.types.clone(), from, to, page },
                (Tool::Measurements, _, Some(kind)) => Lookup::Measurements { kind, from, to, page },
                (Tool::Measurements, _, None) => {
                    self.note("Not possible: text must name what was measured.");
                    continue;
                }
                (Tool::ReadRecord, Some(record), _) => Lookup::Read { record },
                (Tool::RecordHistory, Some(record), _) => Lookup::History { record },
                (Tool::ReadDocument, Some(record), _) => Lookup::Document { record },
                (_, None, _) => {
                    self.note("Not possible: use the id of a record that you were shown.");
                    continue;
                }
            };
            self.waiting.push_back((call, lookup));
        }
    }

    fn note(&mut self, words: &str) {
        self.log.push_str(&format!("# {words}\n"));
    }

    /// Makes the lookups that are waiting. True if some still wait for the user.
    async fn look_up(&mut self, records: &dyn Records, progress: &(dyn Fn(Progress) + Send + Sync)) -> Result<bool> {
        // Go through all of them first, so that the user is asked once for the whole round.
        let mut i = 0;
        while let Some((_, lookup)) = self.waiting.get(i) {
            progress(match lookup {
                Lookup::Search { kinds, .. } => Progress::Searching { kinds: kinds.clone() },
                Lookup::Read { .. } => Progress::ReadingRecord,
                Lookup::History { .. } => Progress::ReadingHistory,
                Lookup::Document { .. } => Progress::ReadingDocument,
                Lookup::Measurements { .. } => Progress::ReadingMeasurements,
            });
            match records.look_up(lookup).await.map_err(|LookupFailed| AiError::Records)? {
                Outcome::NeedsApproval => i += 1,
                Outcome::Found { records, more, withheld } => {
                    self.withheld |= withheld;
                    if let Some((call, _)) = self.waiting.remove(i) {
                        self.show(&call, records, more);
                    }
                }
            }
        }
        Ok(!self.waiting.is_empty())
    }

    fn show(&mut self, call: &Call, found: Vec<Found>, more: bool) {
        let asked: serde_json::Map<String, Value> = match json!(call) {
            Value::Object(o) => o.into_iter().filter(|(_, v)| !v.is_null() && v.as_array().is_none_or(|a| !a.is_empty())).collect(),
            _ => Default::default(),
        };
        self.note(&format!("Lookup {}", Value::Object(asked)));
        let page = call.page.unwrap_or(1);
        let search = json!(Call { page: None, ..call.clone() }).to_string();
        let terms = retrieve::terms(call.text.as_deref().unwrap_or(""));
        let short = matches!(call.tool, Tool::SearchRecords | Tool::Measurements);
        let (mut used, mut any, mut next, mut left_out) = (0, false, more, false);
        for f in found {
            // The user said no to it.
            if f.record.envelope.state == RecordState::Rejected {
                continue;
            }
            let version = &f.record.envelope;
            let known = self.items.iter().position(|i| i.id == version.id && i.version_id.as_ref().is_none_or(|v| *v == version.version_id));
            let own = known.unwrap_or(self.items.len());
            // Links are given their aliases only once it is certain that the record is sent.
            let mut next_free = self.items.len().max(own + 1);
            let mut linked: Vec<(Id, usize)> = vec![];
            for id in &f.links {
                if *id == version.id || linked.iter().any(|(l, _)| l == id) {
                    continue;
                }
                let at = self.current.get(id).copied().unwrap_or(next_free);
                next_free += usize::from(at == next_free);
                linked.push((id.clone(), at));
            }
            let label = label_of(&f);
            let mut extra = vec![("recorded_on", Value::from(dates::from_millis(version.recorded_at)))];
            if let Some(label) = label {
                extra.push(("standing", Value::from(label)));
            }
            let documents: Vec<String> = version.documents.iter().filter_map(|d| linked.iter().find(|(id, _)| id == d)).map(|(_, i)| alias(*i)).collect();
            if !documents.is_empty() {
                extra.push(("documents", json!(documents)));
            }
            let style = Style {
                alias: &|id| if id == version.id { Some(alias(own)) } else { linked.iter().find(|(l, _)| l == id).map(|(_, i)| alias(*i)) },
                terms: &terms,
                most: if short { MAX_SHORT_BYTES } else { 4_000 },
                unknown: None,
            };
            let line = match (&f.record.body, call.tool) {
                (Body::Document { value }, Tool::ReadDocument) => {
                    let text = visible(value.text.as_deref().unwrap_or(""));
                    let pages = pages_of(&text);
                    let Some(text) = pages.get(page as usize - 1) else { continue };
                    next = (page as usize) < pages.len();
                    let mut line = json!({ "id": alias(own), "record": "document", "text": text });
                    if let Some(label) = label {
                        line["standing"] = label.into();
                    }
                    line.to_string()
                }
                (_, Tool::ReadDocument) => continue,
                // The text of a document has its own lookup; a search shows the part that matched.
                (Body::Document { .. }, Tool::ReadRecord | Tool::RecordHistory) => retrieve::line(&f.record, &alias(own), &style, &["text"], extra),
                _ => retrieve::line(&f.record, &alias(own), &style, &[], extra),
            };
            if used + line.len() > MAX_LOOKUP_BYTES || self.log.len() + line.len() > MAX_CHAT_BYTES {
                left_out = true;
                continue;
            }
            used += line.len() + 1;
            any = true;
            if known.is_none() {
                self.items.push(Item { id: version.id.clone(), version_id: None, text: String::new(), warning: None, label: None });
            }
            for (id, i) in linked {
                if i >= self.items.len() {
                    self.items.push(Item { id: id.clone(), version_id: None, text: String::new(), warning: None, label: None });
                    self.current.insert(id, i);
                }
            }
            if f.standing != Standing::Earlier || !self.current.contains_key(&version.id) {
                self.current.insert(version.id.clone(), own);
            }
            let item = &mut self.items[own];
            item.version_id = Some(version.version_id.clone());
            item.warning = warning_of(&f.record.body);
            // A label stays: what was once shown as doubtful is not a plain fact later in the same answer.
            item.label = label.or(item.label);
            item.text.push_str(&line);
            item.text.push('\n');
            self.log.push_str(&line);
            self.log.push('\n');
        }
        if !any && !left_out {
            self.note("Nothing found.");
        }
        if left_out {
            self.cut = true;
            self.note("Some results did not fit. Search for less at a time.");
        }
        if next {
            self.note(&format!("There is more: page {}.", page + 1));
            self.unread.insert(search, page + 1);
        } else if self.unread.get(&search).is_some_and(|p| *p == page) {
            self.unread.remove(&search);
        }
    }

    fn answer(&self, reply: Reply) -> ChatAnswer {
        let shown = self.items.iter().enumerate().filter(|(_, i)| !i.text.is_empty());
        let shown = shown.map(|(n, i)| Shown { id: i.id.clone(), alias: alias(n), text: i.text.clone(), warning: i.warning.clone(), label: i.label }).collect();
        let checked = check(&Selection { shown, left_out: false }, reply.statements);
        let supported = !checked.lines.is_empty();
        let mut lines = vec![];
        if reply.may_be_an_emergency || emergency_note(&self.message).is_some() {
            lines.push(EMERGENCY.to_string());
        }
        lines.extend(checked.lines);
        if !supported {
            let nothing_asked = self.rounds == 0 && !checked.removed && !reply.asks_for_medical_judgement;
            lines.push(if self.withheld { NOT_SHARED } else if nothing_asked { HELP } else { NOT_FOUND }.into());
        }
        if reply.asks_for_medical_judgement {
            lines.push(NOT_ADVICE.into());
            let mut asks: Vec<&str> = vec![];
            for a in reply.questions_for_clinician {
                if !asks.contains(&a.words()) && asks.len() < 3 {
                    asks.push(a.words());
                }
            }
            if !asks.is_empty() {
                lines.push(format!("{QUESTIONS}{}", asks.join(" ")));
            }
        }
        ChatAnswer {
            text: lines.join("\n"),
            cites: checked.cites,
            seen: self.sent().0,
            complete: !checked.removed && !self.cut && !self.withheld && self.unread.is_empty(),
            withheld: self.withheld,
            supported,
        }
    }
}

fn label_of(f: &Found) -> Option<&'static str> {
    match (f.record.envelope.state, f.standing) {
        (RecordState::EnteredInError, _) => Some("marked as an error"),
        (RecordState::Proposed | RecordState::Rejected, _) => Some("not confirmed"),
        (RecordState::Confirmed, Standing::InConflict) => Some("two versions disagree"),
        (RecordState::Confirmed, Standing::Earlier) => Some("earlier version"),
        (RecordState::Confirmed, Standing::Current) => None,
    }
}

fn is_day(d: &str) -> bool {
    let full = match d.len() {
        4 => format!("{d}-01-01"),
        7 => format!("{d}-01"),
        10 => d.to_string(),
        _ => return false,
    };
    full.bytes().enumerate().all(|(i, b)| if i == 4 || i == 7 { b == b'-' } else { b.is_ascii_digit() }) && dates::minus_days(&full, 0).is_some_and(|same| same == full)
}

/// Pages end at a line where possible, and never inside a number.
fn pages_of(text: &str) -> Vec<&str> {
    let (mut pages, mut rest) = (vec![], text);
    while rest.len() > PAGE_BYTES {
        let mut most = PAGE_BYTES;
        while !rest.is_char_boundary(most) {
            most -= 1;
        }
        let line = rest[..most].rfind('\n').map(|i| i + 1).filter(|i| *i > PAGE_BYTES / 2);
        let end = line.unwrap_or_else(|| break_before(rest, most));
        let end = if end == 0 { most } else { end };
        pages.push(&rest[..end]);
        rest = &rest[end..];
    }
    if !rest.trim().is_empty() {
        pages.push(rest);
    }
    pages
}
