//! The chat of section 12.2. The loop runs here, on the device. The model sees what its tools return and nothing else,
//! and what it wants to write becomes cards that only the user can save.
mod enclave;
mod reply;

pub use enclave::{Enclave, Wire};
pub use hl_tools::{Card, Outcome};

use hl_core::{Core, Id, Record, id_hex};
use hl_tools::{Answer, Cards, Refusal, Session, definitions};
use reply::Reply;
use serde_json::{Value as Json, json};
use std::sync::{Mutex, MutexGuard, PoisonError};

pub const PROMPT: &str = include_str!("prompt.txt");

/// Which model, and how much it may write.
#[derive(Clone)]
pub struct Config {
    pub model: String,
    pub max_output_tokens: u32,
}
impl Default for Config {
    fn default() -> Self {
        Self { model: "deepseek-v4-1-flash".into(), max_output_tokens: 8192 }
    }
}

/// Requests for one message of the user.
const MAX_ROUNDS: u32 = 8;
const MAX_CALLS: usize = 8;
const MAX_QUESTION: usize = 4_000;
/// Of the text of one document, in bytes. About twenty full pages.
const MAX_DOCUMENT: usize = 100_000;
/// What tools may return for one message, in bytes.
const MAX_READ: usize = 150_000;
/// Of a whole conversation. Then the oldest messages are left out.
const MAX_TALK: usize = 300_000;
const MAX_CARDS: usize = 40;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Core(#[from] hl_core::Error),
    /// There is no fallback.
    #[error("the AI service did not pass the check of its identity, so the chat was stopped")]
    Attestation,
    #[error("the AI service sent an answer that cannot be used; try again")]
    Unusable,
    #[error("the answer was cut off; try again")]
    CutOff,
    #[error("the message is too long")]
    TooLong,
    #[error("the document has too much text; add its pages as several documents")]
    LongDocument,
    #[error("no text was found in the document")]
    NoText,
    #[error("another message is still being answered")]
    Busy,
    #[error("the message was cancelled")]
    Cancelled,
}
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Carries one request to a model and brings its answer. Tests have one that answers from a script.
pub trait Model: Send + Sync {
    fn ask(&self, core: &Mutex<Core>, config: &Config, body: Vec<u8>) -> Result<Vec<u8>>;
}

/// One conversation about one person. It is gone when this is dropped, unless the user turned the history on.
pub struct Chat {
    id: [u8; 16],
    config: Config,
    session: Session,
    cards: Cards,
    turns: Vec<Turn>,
    /// The message that is being answered.
    open: Option<Open>,
    /// Counts the messages. An answer to one that was cancelled must not count for the next.
    asked: u64,
    /// Every message up to this one was stopped, perhaps before it arrived here.
    stopped: u64,
    /// Cards whose outcome the model knows.
    told: Vec<String>,
}
/// A message of the user, and everything up to the answer.
struct Turn {
    messages: Vec<Json>,
    size: usize,
}
struct Open {
    question: String,
    /// The name of the document that this message is about.
    document: Option<String>,
    messages: Vec<Json>,
    rounds: u32,
    read: usize,
    /// How many cards there were before.
    cards: usize,
    told: Vec<String>,
}

#[derive(Debug, PartialEq)]
pub enum Next {
    /// Send [`Chat::request`] again.
    Ask,
    Done(Said),
}
#[derive(Debug, PartialEq, Clone)]
pub struct Said {
    pub text: String,
    /// IDs of the new cards.
    pub cards: Vec<String>,
    /// The user wants the history, and it could not be stored.
    pub not_kept: Option<String>,
}

fn size(messages: &[Json]) -> usize {
    messages.iter().map(|m| m.to_string().len()).sum()
}

impl Chat {
    pub fn new(core: &Core, person: Id, config: Config) -> Result<Self> {
        use hl_core::Random;
        core.person_info(&person)?;
        let mut id = [0; 16];
        hl_core::SystemRandom.fill(&mut id).map_err(hl_core::Error::from)?;
        Ok(Self {
            id,
            config,
            session: Session::new(person, "chat"),
            cards: Cards::default(),
            turns: vec![],
            open: None,
            asked: 0,
            stopped: 0,
            told: vec![],
        })
    }
    pub fn person(&self) -> &Id {
        self.session.person()
    }
    pub fn config(&self) -> &Config {
        &self.config
    }
    pub fn cards(&self) -> &[Card] {
        self.cards.all()
    }
    /// The user adds one private entry to this conversation.
    pub fn share(&mut self, core: &Core, id: Id) -> Result<()> {
        Ok(self.session.share(core, id)?)
    }
    pub fn save(&mut self, core: &mut Core, card: &str) -> Result<Record> {
        Ok(self.cards.save(core, &self.session, card)?)
    }
    pub fn put_away(&mut self, card: &str) -> Result<()> {
        Ok(self.cards.drop(card)?)
    }
    pub fn edit(&mut self, core: &mut Core, card: &str, data: Json, time: Option<&str>) -> Result<()> {
        Ok(self.cards.edit(core, &self.session, card, data, time)?)
    }
    pub fn look_again(&mut self, core: &mut Core, card: &str) -> Result<()> {
        Ok(self.cards.look_again(core, &self.session, card)?)
    }

    /// What the user did with the cards since the last message, in words of this program.
    fn outcomes(&self) -> (Option<String>, Vec<String>) {
        let mut lines = Vec::new();
        let mut told = Vec::new();
        for card in self.cards.all() {
            let id = &card.proposal.id;
            let line = match &card.outcome {
                Outcome::Open => continue,
                Outcome::Saved(entry) => {
                    let how = if card.edited { ", after the user changed it" } else { "" };
                    format!(
                        "Card {id} ({}) was saved{how}. The ID of the entry is {}.",
                        card.proposal.kind,
                        id_hex(entry)
                    )
                }
                Outcome::Dropped => format!("Card {id} ({}) was not saved: the user put it away.", card.proposal.kind),
            };
            if !self.told.contains(id) {
                lines.push(line);
                told.push(id.clone());
            }
        }
        ((!lines.is_empty()).then(|| format!("The app reports:\n{}", lines.join("\n"))), told)
    }

    /// A message of the user. Then send [`Chat::request`], and give the answer to [`Chat::take`], until it is done.
    pub fn say(&mut self, text: &str) -> Result<()> {
        self.say_as(self.asked.max(self.stopped) + 1, text)
    }
    /// With a number that the app gives, so that [`Chat::stop`] always means the right message.
    pub fn say_as(&mut self, number: u64, text: &str) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            return Err(hl_core::Error::usage("write a message first").into());
        }
        if text.len() > MAX_QUESTION {
            return Err(Error::TooLong);
        }
        self.begin(number, text.into(), text.into(), None)
    }
    /// The user wants entries from a document. Its text was read on this device, and the user has seen it. The history
    /// keeps the name of the document, and not its text.
    pub fn read_as(&mut self, number: u64, name: &str, text: &str) -> Result<()> {
        let text = text.trim();
        if text.is_empty() {
            return Err(Error::NoText);
        }
        if text.len() > MAX_DOCUMENT {
            return Err(Error::LongDocument);
        }
        let name: String = hl_core::text::clean(name).chars().take(200).collect();
        let document = json!({"name": {"untrusted_text": name}, "text": {"untrusted_text": text}});
        let content = format!("Suggest entries from this document.\nThe app read it from a picture: {document}");
        self.begin(number, format!("Suggest entries from “{name}”."), content, Some(name))
    }
    fn begin(&mut self, number: u64, question: String, content: String, document: Option<String>) -> Result<()> {
        if number <= self.stopped {
            return Err(Error::Cancelled);
        }
        if self.open.is_some() {
            return Err(Error::Busy);
        }
        let (report, told) = self.outcomes();
        let mut messages: Vec<Json> = report.into_iter().map(|r| json!({"role": "system", "content": r})).collect();
        messages.push(json!({"role": "user", "content": content}));
        let cards = self.cards.all().len();
        self.asked = number;
        self.open = Some(Open { question, document, messages, rounds: 0, read: 0, cards, told });
        while self.turns.iter().map(|t| t.size).sum::<usize>() > MAX_TALK {
            self.turns.remove(0);
        }
        Ok(())
    }
    /// Forgets the message that is being answered, with its cards.
    pub fn give_up(&mut self) {
        if let Some(open) = self.open.take() {
            self.cards.truncate(open.cards);
        }
    }

    /// Forgets this message, also if it did not arrive here yet. Later ones go on.
    pub fn stop(&mut self, number: u64) {
        self.stopped = self.stopped.max(number);
        if self.asked <= number {
            self.give_up();
        }
    }

    fn may_write(&self, core: &Core) -> bool {
        core.person_info(self.person()).is_ok_and(|p| !p.pending && p.role.is_some_and(|r| r != "viewer"))
    }

    /// The body of the next request.
    pub fn request(&self, core: &Core) -> Result<Vec<u8>> {
        let open = self.open.as_ref().ok_or_else(|| hl_core::Error::usage("write a message first"))?;
        let info = core.person_info(self.person())?;
        let now = core.time_zone().to_datetime(core.now());
        let about = json!({
            "person": info.id,
            "name": {"untrusted_text": info.name},
            "now": now.strftime("%Y-%m-%dT%H:%M, a %A").to_string(),
            "time_zone": core.zone(),
            "may_propose_entries": self.may_write(core),
        });
        let mut messages = vec![
            json!({"role": "system", "content": PROMPT}),
            json!({"role": "system", "content": format!("The open record: {about}")}),
        ];
        messages.extend(self.turns.iter().flat_map(|t| &t.messages).cloned());
        messages.extend(open.messages.iter().cloned());
        let tools: Vec<Json> = definitions(self.may_write(core))
            .into_iter()
            .map(|d| {
                let function = json!({"name": d.name, "description": d.description, "parameters": d.schema});
                json!({"type": "function", "function": function})
            })
            .collect();
        // The last one can only answer.
        let choice = if open.rounds + 1 >= MAX_ROUNDS { "none" } else { "auto" };
        let body = json!({
            "model": self.config.model,
            "messages": messages,
            "tools": tools,
            "tool_choice": choice,
            "max_completion_tokens": self.config.max_output_tokens,
            "temperature": 0,
            "stream": false,
        });
        Ok(body.to_string().into_bytes())
    }

    /// Takes the answer of the model. After an error the message is forgotten, and nothing of it is left.
    pub fn take(&mut self, core: &mut Core, answer: &[u8]) -> Result<Next> {
        let done = self.step(core, answer);
        if done.is_err() {
            self.give_up();
        }
        done
    }
    fn step(&mut self, core: &mut Core, answer: &[u8]) -> Result<Next> {
        let reply = Reply::read(answer)?;
        let Some(open) = self.open.as_mut() else { return Err(Error::Cancelled) };
        open.rounds += 1;
        if reply.calls.is_empty() {
            return self.finish(core, reply);
        }
        if open.rounds >= MAX_ROUNDS || reply.calls.len() > MAX_CALLS {
            return Err(Error::Unusable);
        }
        let may_write = core.person_info(self.session.person()).is_ok_and(|p| p.role.is_some_and(|r| r != "viewer"));
        open.messages.push(reply.to_json());
        for call in &reply.calls {
            let run = serde_json::from_str(&call.arguments)
                .map_err(|_| Refusal(json!({"error": "the arguments are not valid JSON"})))
                .and_then(|args: Json| {
                    let writes = !definitions(false).iter().any(|d| d.name == call.name);
                    if writes && !may_write {
                        return Err(Refusal(json!({"error": "the user may only read this record"})));
                    }
                    // What is prescribed was not taken by that.
                    if open.document.is_some() && call.name == "log_dose" {
                        return Err(Refusal(json!({"error": "a document does not show that a dose was taken"})));
                    }
                    let mut answer = hl_tools::call(core, &self.session, &call.name, &args)?;
                    if let (Answer::Proposals(new), Some(_)) = (&mut answer, &open.document) {
                        hl_tools::note_missing_time(&args, new);
                    }
                    Ok(answer)
                });
            let result = match run {
                Ok(Answer::Read { result, .. }) => {
                    let size = result.to_string().len();
                    if open.read + size > MAX_READ {
                        json!({"error": "too much was read for one message; answer with what you have, or say what is left"})
                    } else {
                        open.read += size;
                        result
                    }
                }
                Ok(Answer::Proposals(new)) if self.cards.all().len() - open.cards + new.len() > MAX_CARDS => {
                    json!({"error": "too many entries for one message; ask the user to go on in the next one"})
                }
                Ok(Answer::Proposals(new)) => {
                    let list: Vec<Json> = new
                        .iter()
                        .map(|p| json!({"card": p.id, "type": p.kind, "notes": {"untrusted_text": p.notes.join(" ")}}))
                        .collect();
                    self.cards.add_from(new, open.document.as_deref());
                    json!({"proposed": list, "status": "The user sees each of them as a card. Nothing is saved until they tap Save on it."})
                }
                Err(Refusal(why)) => why,
            };
            open.messages.push(json!({"role": "tool", "tool_call_id": call.id, "content": result.to_string()}));
        }
        Ok(Next::Ask)
    }

    fn finish(&mut self, core: &mut Core, reply: Reply) -> Result<Next> {
        let text = reply.text.filter(|t| !t.trim().is_empty()).ok_or(Error::Unusable)?;
        let Some(mut open) = self.open.take() else { return Err(Error::Cancelled) };
        // How it came to an answer is of no use later, and some models refuse to get it back.
        open.messages.iter_mut().filter_map(Json::as_object_mut).for_each(|m| drop(m.remove("reasoning_content")));
        open.messages.push(json!({"role": "assistant", "content": text}));
        self.told.append(&mut open.told);
        let size = size(&open.messages);
        self.turns.push(Turn { messages: open.messages, size });
        let person = *self.session.person();
        let kept = match core.keeps_chats(&person) {
            Ok(true) => core.save_chat(&person, &self.id, &[("user", &open.question), ("assistant", &text)]),
            Ok(false) => Ok(()),
            Err(e) => Err(e),
        };
        let cards = self.cards.all()[open.cards..].iter().map(|c| c.proposal.id.clone()).collect();
        Ok(Next::Done(Said { text, cards, not_kept: kept.err().map(|e| e.to_string()) }))
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Answers one message. Nothing is locked while the model works, so the user can go on using the record and the cards.
pub fn answer(chat: &Mutex<Chat>, core: &Mutex<Core>, model: &dyn Model, text: &str) -> Result<Said> {
    let number = {
        let chat = lock(chat);
        chat.asked.max(chat.stopped) + 1
    };
    answer_as(chat, core, model, number, text)
}
/// See [`Chat::say_as`].
pub fn answer_as(chat: &Mutex<Chat>, core: &Mutex<Core>, model: &dyn Model, mine: u64, text: &str) -> Result<Said> {
    lock(chat).say_as(mine, text)?;
    work(chat, core, model, mine)
}
/// See [`Chat::read_as`].
pub fn answer_document(
    chat: &Mutex<Chat>,
    core: &Mutex<Core>,
    model: &dyn Model,
    mine: u64,
    name: &str,
    text: &str,
) -> Result<Said> {
    lock(chat).read_as(mine, name, text)?;
    work(chat, core, model, mine)
}
fn work(chat: &Mutex<Chat>, core: &Mutex<Core>, model: &dyn Model, mine: u64) -> Result<Said> {
    let config = lock(chat).config.clone();
    loop {
        // Always the chat first, then the record.
        let body = {
            let chat = lock(chat);
            if chat.open.is_none() || chat.asked != mine {
                return Err(Error::Cancelled);
            }
            let core = lock(core);
            chat.request(&core)
        };
        let reply = body.and_then(|body| model.ask(core, &config, body));
        let mut chat = lock(chat);
        if chat.open.is_none() || chat.asked != mine {
            return Err(Error::Cancelled);
        }
        let reply = match reply {
            Ok(reply) => reply,
            Err(e) => {
                chat.give_up();
                return Err(e);
            }
        };
        if let Next::Done(said) = chat.take(&mut lock(core), &reply)? {
            return Ok(said);
        }
    }
}

/// For the fuzzer: any bytes must be read or refused.
#[doc(hidden)]
pub fn read_reply(bytes: &[u8]) -> bool {
    Reply::read(bytes).is_ok()
}
