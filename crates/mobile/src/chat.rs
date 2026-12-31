//! The built-in chat of section 12.2.
use crate::{Failure, Health, Result, id, parse, usage};
use hl_chat::{Card, Chat, Config, Enclave, Model};
use hl_core::{Core, Error, Id, time};
use serde_json::{Value as Json, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, MutexGuard, PoisonError},
};

fn failure(e: hl_chat::Error) -> Failure {
    let text = e.to_string();
    match e {
        hl_chat::Error::Core(e) => e.into(),
        hl_chat::Error::Attestation => Failure::Refused { text },
        hl_chat::Error::TooLong | hl_chat::Error::LongDocument | hl_chat::Error::NoText | hl_chat::Error::Busy => {
            Failure::Usage { text }
        }
        hl_chat::Error::Unusable | hl_chat::Error::CutOff => Failure::Server { text },
        hl_chat::Error::Cancelled => Failure::Other { text },
    }
}

/// Answers from a list and sends nothing. For the demo and for tests.
struct Rehearsed(Mutex<VecDeque<String>>);
impl Model for Rehearsed {
    fn ask(&self, _: &Mutex<Core>, _: &Config, _: Vec<u8>) -> hl_chat::Result<Vec<u8>> {
        let next = self.0.lock().unwrap_or_else(PoisonError::into_inner).pop_front();
        next.map(String::into_bytes).ok_or(hl_chat::Error::Core(Error::Offline))
    }
}

/// One chat about one person. When the app lets go of it, its text is gone.
#[derive(uniffi::Object)]
pub struct Conversation {
    health: Arc<Health>,
    person: Id,
    chat: Mutex<Chat>,
    model: Box<dyn Model>,
}

impl Conversation {
    fn chat(&self) -> MutexGuard<'_, Chat> {
        self.chat.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn open(health: Arc<Health>, person: &str, model: Box<dyn Model>) -> Result<Arc<Self>> {
        let person = id(person)?;
        let chat = Chat::new(&*health.fresh()?, person, Config::default()).map_err(failure)?;
        Ok(Arc::new(Self { health, person, chat: Mutex::new(chat), model }))
    }
}
fn said(answer: hl_chat::Result<hl_chat::Said>) -> Result<String> {
    let said = answer.map_err(failure)?;
    Ok(json!({"text": said.text, "cards": said.cards, "not_kept": said.not_kept}).to_string())
}
fn shown(core: &Core, cards: &[Card]) -> Result<Vec<Json>> {
    Ok(cards.iter().map(|c| c.shown(core)).collect::<hl_core::Result<_>>()?)
}

#[uniffi::export]
impl Health {
    /// Nothing is sent before the first message.
    pub fn open_chat(self: Arc<Self>, person: String) -> Result<Arc<Conversation>> {
        let server = self.fresh()?.server().map(str::to_owned);
        let server = server.ok_or_else(|| usage("the chat needs an account on a server"))?;
        let model = Enclave::new(&server).map_err(failure)?;
        Conversation::open(self, &person, Box::new(model))
    }
    /// A chat whose answers are given, in the form of the AI service. It uses no network.
    pub fn rehearse_chat(self: Arc<Self>, person: String, answers: Vec<String>) -> Result<Arc<Conversation>> {
        Conversation::open(self, &person, Box::new(Rehearsed(Mutex::new(answers.into()))))
    }
    /// Whether new chats about this person are kept by this phone. They are encrypted like the rest of the record, and
    /// everyone who can read the record can read them.
    pub fn keeps_chats(&self, person: String) -> Result<bool> {
        Ok(self.fresh()?.keeps_chats(&id(&person)?)?)
    }
    pub fn keep_chats(&self, person: String, on: bool) -> Result<()> {
        Ok(self.fresh()?.keep_chats(&id(&person)?, on)?)
    }
    pub fn chats(&self, person: String) -> Result<String> {
        Ok(json!({"chats": self.fresh()?.chats(&id(&person)?)?}).to_string())
    }
    pub fn delete_chat(&self, person: String, chat: String) -> Result<()> {
        Ok(self.fresh()?.delete_chat(&id(&person)?, &chat)?)
    }
}

#[uniffi::export]
impl Conversation {
    /// Sends one message and waits for the answer. The record and the cards can be used meanwhile. `number` grows with
    /// each message.
    pub fn say(&self, number: u64, text: String) -> Result<String> {
        drop(self.health.fresh()?);
        said(hl_chat::answer_as(&self.chat, &self.health.core, &*self.model, number, &text))
    }
    /// Like `say`, for the text of a document that was read on this device and that the user has seen. Entries come
    /// back as cards.
    pub fn suggest(&self, number: u64, name: String, text: String) -> Result<String> {
        drop(self.health.fresh()?);
        said(hl_chat::answer_document(&self.chat, &self.health.core, &*self.model, number, &name, &text))
    }
    /// Forgets the message with this number, also if it did not arrive yet. What was sent is sent.
    pub fn stop(&self, number: u64) {
        self.chat().stop(number);
    }
    /// All cards of this chat, as they are now.
    pub fn cards(&self) -> Result<String> {
        let chat = self.chat();
        let core = self.health.lock();
        Ok(json!({"cards": shown(&core, chat.cards())?}).to_string())
    }
    /// The user said yes to this card.
    pub fn save(&self, card: String) -> Result<()> {
        let mut chat = self.chat();
        chat.save(&mut *self.health.fresh()?, &card).map(drop).map_err(failure)
    }
    pub fn put_away(&self, card: String) -> Result<()> {
        self.chat().put_away(&card).map_err(failure)
    }
    /// `data` replaces all data of the card. Without `instant` its time stays.
    pub fn edit(&self, card: String, data: String, instant: Option<String>) -> Result<()> {
        let data = parse(&data)?;
        let mut chat = self.chat();
        let mut core = self.health.fresh()?;
        let local = match instant {
            None => None,
            Some(text) => {
                let at = time::utc(&text).ok_or_else(|| usage("this is not a time"))?;
                Some(core.time_zone().to_datetime(at).strftime("%Y-%m-%dT%H:%M").to_string())
            }
        };
        chat.edit(&mut core, &card, data, local.as_deref()).map_err(failure)
    }
    /// After a save was refused because something was logged meanwhile.
    pub fn look_again(&self, card: String) -> Result<()> {
        let mut chat = self.chat();
        chat.look_again(&mut *self.health.fresh()?, &card).map_err(failure)
    }
    /// The user lets this chat, and no other, read one private entry.
    pub fn share(&self, record: String) -> Result<()> {
        let mut chat = self.chat();
        chat.share(&*self.health.fresh()?, id(&record)?).map_err(failure)
    }
    pub fn person(&self) -> String {
        hl_core::id_hex(&self.person)
    }
}
