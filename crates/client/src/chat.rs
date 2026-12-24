//! Chats with the private AI: what is stored, what the user has approved, and one message at a time.
//! What may be sent is decided in `gate.rs`. See docs/chat.md.
//!
//! Chats are only in this device's encrypted database. Approvals are only in memory.
use crate::{
    Client,
    client::*,
    db,
    gate::{self, Allowed, Book, Decisions, Gate},
    types::{ClientError, Result},
};
use anamnesis_ai::{
    Ai, AiError,
    chat::{Cancel, ChatAnswer, ChatStep, ChatTurn as Engine, Lookup, LookupFailed, Outcome, PastMessage, Progress, RecordRef, Records},
    config::MAX_QUESTION_BYTES,
};
use anamnesis_core::model::*;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicI64, AtomicU64, Ordering::SeqCst},
    },
    time::{Duration, Instant},
};

/// An approval ends after this long without a message.
const APPROVAL_ENDS: Duration = Duration::from_secs(60 * 60);
/// What the AI reads in place of an earlier answer that had nothing from the records. The real one can say
/// that something was not shared.
const NO_ANSWER: &str = "Nothing was found.";

#[derive(Debug, Clone, PartialEq)]
pub struct ChatInfo {
    pub id: Id,
    /// None until the user gives one.
    pub name: Option<String>,
    pub created_at: Timestamp,
    pub used_at: Timestamp,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub id: Id,
    pub from_user: bool,
    pub text: String,
    pub cites: Vec<Id>,
    pub complete: bool,
    /// Something matched that the user did not share. The AI does not know.
    pub withheld: bool,
    pub used_sensitive: bool,
    pub at: Timestamp,
}
/// One version of one record. The title is for the screen only.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalItem {
    pub record: Id,
    pub version_id: Id,
    /// Empty when the record has no name of its own.
    pub title: String,
    pub kind: RecordKind,
    pub date: Option<String>,
    pub earlier: bool,
}
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovalRequest {
    pub id: Id,
    pub items: Vec<ApprovalItem>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalScope {
    ThisAnswer,
    ThisChat,
}
#[derive(Debug, Clone, PartialEq)]
pub enum ChatTurn {
    Answer(ChatMessage),
    NeedsApproval(ApprovalRequest),
    Stopped,
}
#[derive(Debug, thiserror::Error)]
pub enum ChatError {
    #[error(transparent)]
    Client(#[from] ClientError),
    #[error(transparent)]
    Ai(#[from] AiError),
}
type ChatResult<T> = std::result::Result<T, ChatError>;
pub type OnProgress = Arc<dyn Fn(Progress) + Send + Sync>;

/// When the user last did something in a chat. The wall clock can be set back and the other one can stop
/// while the phone sleeps, so both must agree that it was not long ago.
#[derive(Clone, Copy)]
struct Used {
    wall: i64,
    steady: Instant,
}
/// Everything in memory about one open chat.
struct Session {
    /// "For this chat".
    allowed: Allowed,
    used: Used,
    turn: Option<Turn>,
    running: Option<(u64, Cancel)>,
}
/// A message without an answer yet.
struct Turn {
    /// The user's message.
    message: Id,
    /// None when the AI has to start over. The decisions stay: it is still the same answer.
    engine: Option<Engine>,
    desk: Arc<Desk>,
    request: Option<ApprovalRequest>,
    progress: OnProgress,
}

/// The chats of one account on this device.
pub struct Chats {
    client: Arc<Client>,
    open: Arc<Mutex<HashMap<Id, Session>>>,
    runs: AtomicU64,
    skipped: Arc<AtomicI64>,
}

/// What the AI reaches the records through, for one message.
struct Desk {
    client: Arc<Client>,
    decisions: Mutex<Decisions>,
    used: Mutex<Used>,
    skipped: Arc<AtomicI64>,
    /// What the earlier answers that are sent along were made from. The new answer may repeat their words, so
    /// it counts as made from the same records.
    past: Vec<RecordRef>,
}
fn used_now() -> Used {
    Used { wall: now(), steady: Instant::now() }
}
fn over(used: Used, skipped: &AtomicI64) -> bool {
    let limit = i64::try_from(APPROVAL_ENDS.as_millis()).unwrap_or(0);
    let wall = now().saturating_add(skipped.load(SeqCst)).saturating_sub(used.wall);
    // A minute back is a clock being corrected.
    !(-60_000..limit).contains(&wall) || used.steady.elapsed() >= APPROVAL_ENDS
}
impl Desk {
    fn over(&self) -> bool {
        over(*lock(&self.used), &self.skipped)
    }
}
#[async_trait::async_trait]
impl Records for Desk {
    async fn look_up(&self, lookup: &Lookup) -> std::result::Result<Outcome, LookupFailed> {
        if self.over() {
            lock(&self.decisions).allowed.clear();
        }
        self.client.reader(|db| gate::look_up(db, &mut lock(&self.decisions), lookup)).map_err(|_| LookupFailed)
    }
    async fn may_send(&self, records: &[RecordRef], links: &[Id]) -> bool {
        let allowed = if self.over() { Allowed::new() } else { lock(&self.decisions).allowed.clone() };
        let may = self.client.reader(|db| {
            let book = Book::load(db)?;
            let gate = Gate::new(&book, &allowed);
            Ok(gate.all_pass(db, records)? && gate.all_pass(db, &self.past)? && links.iter().all(|id| gate.may_know(id)))
        });
        may.unwrap_or(false)
    }
}

/// Ends a run, also when the app drops the call.
struct Running<'a> {
    chats: &'a Chats,
    chat: Id,
    run: u64,
}
impl Drop for Running<'_> {
    fn drop(&mut self) {
        let mut open = lock(&self.chats.open);
        if let Some(s) = open.get_mut(&self.chat).filter(|s| s.running.as_ref().is_some_and(|r| r.0 == self.run)) {
            s.running = None;
        }
    }
}

fn busy() -> ClientError {
    ClientError::NotAllowed("the last message is still being answered".into())
}
fn from_json<T: serde::de::DeserializeOwned>(s: &str) -> Result<T> {
    serde_json::from_str(s).map_err(|_| ClientError::Storage("a stored chat cannot be read".into()))
}
fn exists(db: &Connection, chat: &str) -> Result<()> {
    let there: bool = db.query_row("SELECT EXISTS (SELECT 1 FROM chats WHERE id = ?1)", [chat], |r| r.get(0))?;
    if there { Ok(()) } else { Err(ClientError::NotFound) }
}
fn messages(db: &Connection, chat: &str) -> Result<Vec<(ChatMessage, bool)>> {
    let mut q = db.prepare_cached("SELECT id, from_user, text, cites, complete, withheld, used_sensitive, at, supported FROM chat_messages WHERE chat = ?1 ORDER BY n")?;
    let rows = q.query_map([chat], |r| {
        let message = ChatMessage {
            id: r.get(0)?,
            from_user: r.get(1)?,
            text: r.get(2)?,
            cites: vec![],
            complete: r.get(4)?,
            withheld: r.get(5)?,
            used_sensitive: r.get(6)?,
            at: r.get(7)?,
        };
        Ok((message, r.get::<_, String>(3)?, r.get::<_, bool>(8)?))
    })?;
    rows.collect::<rusqlite::Result<Vec<_>>>()?.into_iter().map(|(m, cites, supported)| Ok((ChatMessage { cites: from_json(&cites)?, ..m }, supported))).collect()
}
fn seen_for(db: &Connection, message: &str) -> Result<Vec<RecordRef>> {
    let mut q = db.prepare_cached("SELECT record, version_id FROM chat_seen WHERE message = ?1")?;
    Ok(q.query_map([message], |r| Ok(RecordRef { record: r.get(0)?, version_id: r.get(1)? }))?.collect::<rusqlite::Result<_>>()?)
}
/// Earlier questions with their answers. Both stay out when the answer was made from something that may
/// not be sent now: a question without its answer would show that there is something.
fn past(db: &Connection, before: &[(ChatMessage, bool)], gate: &Gate) -> Result<(Vec<PastMessage>, Vec<RecordRef>)> {
    let (mut out, mut all) = (Vec::new(), Vec::new());
    for pair in before.windows(2) {
        let [(question, _), (answer, supported)] = pair else { continue };
        if !question.from_user || answer.from_user {
            continue;
        }
        let seen = seen_for(db, &answer.id)?;
        if !gate.all_pass(db, &seen)? {
            continue;
        }
        all.extend(seen);
        out.push(PastMessage { from_user: true, text: question.text.clone() });
        out.push(PastMessage { from_user: false, text: if *supported { answer.text.clone() } else { NO_ANSWER.into() } });
    }
    Ok((out, all))
}

impl Chats {
    pub fn new(client: Arc<Client>) -> Self {
        Self { client, open: Arc::default(), runs: AtomicU64::default(), skipped: Arc::default() }
    }
    /// For tests: approvals end as if this much more time had passed. It can only end them sooner.
    #[doc(hidden)]
    pub fn pass_time(&self, time: Duration) {
        self.skipped.fetch_add(i64::try_from(time.as_millis()).unwrap_or(i64::MAX), SeqCst);
    }

    /// Quietly: a chat is not a change to the records.
    fn db<T>(&self, f: impl FnOnce(&Transaction) -> Result<T>) -> Result<T> {
        self.client.me()?.device_key()?;
        self.client.with_db_quietly(|db| {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            let out = f(&tx)?;
            tx.commit()?;
            Ok(out)
        })
    }

    // ---- the list ----

    pub fn list(&self) -> Result<Vec<ChatInfo>> {
        self.db(|db| {
            let mut q = db.prepare_cached("SELECT id, name, created_at, used_at FROM chats ORDER BY used_at DESC, rowid DESC")?;
            Ok(q.query_map([], |r| Ok(ChatInfo { id: r.get(0)?, name: r.get(1)?, created_at: r.get(2)?, used_at: r.get(3)? }))?.collect::<rusqlite::Result<_>>()?)
        })
    }
    pub fn start(&self) -> Result<Id> {
        let id = new_id();
        self.db(|db| Ok(db.execute("INSERT INTO chats (id, created_at, used_at) VALUES (?1, ?2, ?2)", params![id, now()])?))?;
        Ok(id)
    }
    /// An empty name removes it.
    pub fn rename(&self, chat: &str, name: &str) -> Result<()> {
        let name = Some(clean_name(name)).filter(|n| !n.is_empty());
        self.db(|db| {
            exists(db, chat)?;
            db.execute("UPDATE chats SET name = ?2 WHERE id = ?1", params![chat, name])?;
            Ok(())
        })
    }
    /// Oldest first.
    pub fn messages(&self, chat: &str) -> Result<Vec<ChatMessage>> {
        self.db(|db| {
            exists(db, chat)?;
            Ok(messages(db, chat)?.into_iter().map(|m| m.0).collect())
        })
    }
    pub fn delete(&self, chat: &str) -> Result<()> {
        self.close(chat);
        self.db(|db| {
            db.execute("DELETE FROM chat_seen WHERE message IN (SELECT id FROM chat_messages WHERE chat = ?1)", [chat])?;
            db.execute("DELETE FROM chat_messages WHERE chat = ?1", [chat])?;
            db.execute("DELETE FROM chats WHERE id = ?1", [chat])?;
            Ok(())
        })
    }
    pub fn delete_all(&self) -> Result<()> {
        self.close_all();
        self.db(|db| Ok(db.execute_batch(db::NO_CHATS)?))
    }

    // ---- approvals ----

    /// Ends every approval of this chat and stops a message on its way.
    pub fn close(&self, chat: &str) {
        if let Some((_, cancel)) = lock(&self.open).remove(chat).and_then(|s| s.running) {
            cancel.cancel();
        }
    }
    pub fn close_all(&self) {
        for (_, cancel) in lock(&self.open).drain().filter_map(|(_, s)| s.running) {
            cancel.cancel();
        }
    }
    /// Stops the message on its way. The approvals for this chat stay.
    pub fn stop(&self, chat: &str) {
        if let Some(s) = lock(&self.open).get_mut(chat) {
            s.turn = None;
            if let Some((_, cancel)) = &s.running {
                cancel.cancel();
            }
        }
    }
    /// The question that waits for the user.
    pub fn pending(&self, chat: &str) -> Option<ApprovalRequest> {
        lock(&self.open).get(chat).and_then(|s| s.turn.as_ref()).and_then(|t| t.request.clone())
    }
    /// `allowed` are version ids of the request; none of them means that nothing is shared. Returns the chat:
    /// call `answer` next. `Conflict` when the request is not waiting any more.
    pub fn decide(&self, request: &str, allowed: &[Id], scope: ApprovalScope) -> Result<Id> {
        let mut open = lock(&self.open);
        let waits = |s: &Session| s.turn.as_ref().and_then(|t| t.request.as_ref()).is_some_and(|r| r.id == request);
        let (chat, session) = open.iter_mut().find(|(_, s)| waits(s)).ok_or(ClientError::Conflict)?;
        let turn = session.turn.as_mut().ok_or(ClientError::Conflict)?;
        let items = turn.request.as_ref().map(|r| r.items.clone()).unwrap_or_default();
        if allowed.iter().any(|v| !items.iter().any(|i| i.version_id == *v)) {
            return Err(ClientError::Input("only what was asked for can be shared".into()));
        }
        // What was approved too long ago does not live on with this decision.
        if over(session.used, &self.skipped) {
            session.allowed.clear();
            lock(&turn.desk.decisions).allowed.clear();
        }
        session.used = self.used();
        *lock(&turn.desk.used) = session.used;
        let mut decisions = lock(&turn.desk.decisions);
        decisions.refuse_all |= allowed.is_empty();
        for item in items {
            if allowed.contains(&item.version_id) {
                if scope == ApprovalScope::ThisChat {
                    session.allowed.insert(item.version_id.clone(), item.record.clone());
                }
                decisions.allowed.insert(item.version_id, item.record);
            } else {
                decisions.refused.insert(item.version_id);
            }
        }
        turn.request = None;
        Ok(chat.clone())
    }
    fn used(&self) -> Used {
        let used = used_now();
        Used { wall: used.wall.saturating_add(self.skipped.load(SeqCst)), ..used }
    }

    // ---- messages ----

    /// Stores the user's message. Call `answer` next. A message that still waits for an approval stays
    /// without an answer.
    pub fn add_message(&self, chat: &str, text: &str) -> Result<()> {
        let text = text.trim();
        if text.is_empty() || text.len() > MAX_QUESTION_BYTES {
            return Err(ClientError::Input(format!("write a message of up to {MAX_QUESTION_BYTES} bytes")));
        }
        let mut open = lock(&self.open);
        if open.get(chat).is_some_and(|s| s.running.is_some()) {
            return Err(busy());
        }
        self.db(|db| {
            exists(db, chat)?;
            let sql = "INSERT INTO chat_messages (id, chat, from_user, text, cites, complete, withheld, supported, used_sensitive, at) VALUES (?1, ?2, 1, ?3, '[]', 1, 0, 1, 0, ?4)";
            db.execute(sql, params![new_id(), chat, text, now()])?;
            db.execute("UPDATE chats SET used_at = ?2 WHERE id = ?1", params![chat, now()])?;
            Ok(())
        })?;
        if let Some(s) = open.get_mut(chat) {
            s.turn = None;
        }
        Ok(())
    }

    /// Answers the last message, if it has no answer. Goes on where it stopped when it can. Returns the same
    /// request again while the user has not decided.
    pub async fn answer(&self, ai: &Ai, chat: &str, today: &LocalDate, progress: Option<OnProgress>) -> ChatResult<ChatTurn> {
        let run = self.runs.fetch_add(1, SeqCst);
        let cancel = Cancel::new();
        let mut turn = {
            let mut open = lock(&self.open);
            if open.get(chat).is_some_and(|s| s.running.is_some()) {
                return Err(busy().into());
            }
            let session = open.entry(chat.to_owned()).or_insert_with(|| Session { allowed: Allowed::new(), used: self.used(), turn: None, running: None });
            if over(session.used, &self.skipped) {
                session.allowed.clear();
                // Its decisions are as old.
                session.turn = session.turn.take().filter(|t| t.request.is_some());
            }
            if let Some(request) = session.turn.as_ref().and_then(|t| t.request.clone()) {
                return Ok(ChatTurn::NeedsApproval(request));
            }
            session.used = self.used();
            let mut turn = match session.turn.take() {
                Some(turn) => turn,
                None => self.new_turn(chat, session, progress.clone())?,
            };
            if let Some(progress) = progress {
                turn.progress = progress;
            }
            *lock(&turn.desk.used) = session.used;
            if turn.engine.is_none() {
                turn.engine = Some(self.engine(ai, chat, &turn, &session.allowed, today)?);
            }
            session.running = Some((run, cancel.clone()));
            turn
        };
        let _running = Running { chats: self, chat: chat.to_owned(), run };

        let engine = turn.engine.as_mut().ok_or(AiError::Incomplete)?;
        let result = engine.run(&*turn.desk, &*turn.progress, &cancel).await;
        match result {
            Ok(ChatStep::Answer(answer)) => match self.store(chat, &turn, answer) {
                Ok(message) => Ok(ChatTurn::Answer(message)),
                // The chat was deleted meanwhile.
                Err(ClientError::NotFound) => Ok(ChatTurn::Stopped),
                Err(e) => Err(e.into()),
            },
            Ok(ChatStep::NeedsApproval) => {
                let items = std::mem::take(&mut lock(&turn.desk.decisions).asked);
                if items.is_empty() {
                    return Err(ClientError::Other("nothing was asked for".into()).into());
                }
                let request = ApprovalRequest { id: new_id(), items };
                turn.request = Some(request.clone());
                Ok(if self.keep(chat, run, turn) { ChatTurn::NeedsApproval(request) } else { ChatTurn::Stopped })
            }
            Err(AiError::Stopped) => Ok(ChatTurn::Stopped),
            // It starts over, and what needs approval is asked for again.
            Err(e @ (AiError::Changed | AiError::Records)) => Err(e.into()),
            Err(e) => {
                if !matches!(e, AiError::Offline | AiError::Refused(_)) {
                    turn.engine = None;
                    lock(&turn.desk.decisions).asked.clear();
                }
                self.keep(chat, run, turn);
                Err(e.into())
            }
        }
    }
    /// False when the chat was closed or the message stopped.
    fn keep(&self, chat: &str, run: u64, turn: Turn) -> bool {
        let mut open = lock(&self.open);
        let session = open.get_mut(chat).filter(|s| s.running.as_ref().is_some_and(|(r, _)| *r == run));
        session.map(|s| s.turn = Some(turn)).is_some()
    }
    fn new_turn(&self, chat: &str, session: &Session, progress: Option<OnProgress>) -> Result<Turn> {
        let (message, past) = self.db(|db| {
            exists(db, chat)?;
            let all = messages(db, chat)?;
            let Some(((last, _), before)) = all.split_last().filter(|((last, _), _)| last.from_user) else {
                return Err(ClientError::NotAllowed("there is no message to answer".into()));
            };
            let book = Book::load(db)?;
            Ok((last.id.clone(), past(db, before, &Gate::new(&book, &session.allowed))?.1))
        })?;
        let desk = Desk {
            client: self.client.clone(),
            decisions: Mutex::new(Decisions { allowed: session.allowed.clone(), ..Decisions::default() }),
            used: Mutex::new(session.used),
            skipped: self.skipped.clone(),
            past,
        };
        Ok(Turn { message, engine: None, desk: Arc::new(desk), request: None, progress: progress.unwrap_or_else(|| Arc::new(|_| ())) })
    }
    fn engine(&self, ai: &Ai, chat: &str, turn: &Turn, allowed: &Allowed, today: &LocalDate) -> ChatResult<Engine> {
        let (text, past) = self.db(|db| {
            let mut before = messages(db, chat)?;
            let at = before.iter().position(|(m, _)| m.id == turn.message).ok_or(ClientError::NotFound)?;
            before.truncate(at + 1);
            let text = before.pop().map(|(m, _)| m.text).unwrap_or_default();
            let book = Book::load(db)?;
            let (past, seen) = past(db, &before, &Gate::new(&book, allowed))?;
            // `may_send` checks what `desk` holds, so nothing else may go along.
            Ok((text, if seen.iter().all(|s| turn.desk.past.contains(s)) { past } else { vec![] }))
        })?;
        Ok(ai.chat(&text, &past, today)?)
    }
    fn store(&self, chat: &str, turn: &Turn, a: ChatAnswer) -> Result<ChatMessage> {
        self.db(|db| {
            exists(db, chat)?;
            let book = Book::load(db)?;
            let nothing = Allowed::new();
            let seen: Vec<RecordRef> = a.seen.iter().chain(&turn.desk.past).collect::<HashSet<_>>().into_iter().cloned().collect();
            // It may have been deleted while the AI was writing.
            let decisions = lock(&turn.desk.decisions);
            if !Gate::new(&book, &decisions.allowed).all_pass(db, &seen)? {
                return Err(ClientError::Conflict);
            }
            let used_sensitive = !Gate::new(&book, &nothing).all_pass(db, &seen)?;
            let message = ChatMessage { id: new_id(), from_user: false, text: a.text, cites: a.cites, complete: a.complete, withheld: a.withheld, used_sensitive, at: now() };
            let cites = serde_json::to_string(&message.cites).map_err(|_| ClientError::Other("the answer cannot be stored".into()))?;
            let m = &message;
            let sql = "INSERT INTO chat_messages (id, chat, from_user, text, cites, complete, withheld, supported, used_sensitive, at) VALUES (?1, ?2, 0, ?3, ?4, ?5, ?6, ?7, ?8, ?9)";
            db.execute(sql, params![m.id, chat, m.text, cites, m.complete, m.withheld, a.supported, m.used_sensitive, m.at])?;
            for s in &seen {
                db.execute("INSERT INTO chat_seen (message, record, version_id) VALUES (?1, ?2, ?3)", [&m.id, &s.record, &s.version_id])?;
            }
            db.execute("UPDATE chats SET used_at = ?2 WHERE id = ?1", params![chat, m.at])?;
            Ok(message)
        })
    }
}
