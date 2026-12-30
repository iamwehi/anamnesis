//! What the chat needs from the record besides its tools: signed requests to the relay, and the optional history.
use crate::{Core, Draft, Error, Result};
use hl_schema::{Id, Map, cbor, id_hex};
use hl_sync::Request;
use serde::Serialize;
use std::collections::BTreeMap;

/// Longer texts are stored in several parts. An entry has a largest size.
const PART: usize = 3_000;
fn history_meta(person: &Id) -> String {
    format!("chat/{}", id_hex(person))
}

/// Of a request that the SDK of the AI service sends.
pub type SignedHeaders = Vec<(&'static str, String)>;

#[derive(Serialize)]
pub struct ChatMessage {
    pub id: String,
    /// `user` or `assistant`.
    pub from: String,
    pub text: String,
}
#[derive(Serialize)]
pub struct SavedChat {
    pub id: String,
    /// When it began, on the clock of that place.
    pub began: String,
    pub messages: Vec<ChatMessage>,
}

impl Core {
    /// Section 8.2 for a request to the AI relay. The signature covers an empty body, because the real one is sealed
    /// for the enclave later. `offset`: what to add to our clock, if the server said that it is wrong.
    pub fn sign_for_ai(&mut self, path: &str, offset: i64) -> Result<SignedHeaders> {
        let now: u64 = self.now().as_second().try_into().unwrap_or(0);
        let nonce = self.m.env.bytes()?;
        let time = now.saturating_add_signed(offset);
        let key = &self.m.device.sign;
        let message = hl_crypto::request::Request { method: "POST", path, body: &[], time, nonce };
        let signature = message.sign(key);
        let signature = hl_sync::Signature { account: self.m.me, key: key.public(), time, nonce, signature };
        let request = Request { method: "POST", path: path.into(), signature: Some(signature), body: vec![] };
        Ok(request.signature.as_ref().map_or_else(Vec::new, hl_sync::signature_headers))
    }
    /// What the relay said instead of an answer, and the offset for one more try.
    pub fn ai_refusal(&self, status: u16, body: &[u8]) -> (Error, Option<i64>) {
        let (error, time) = hl_sync::refusal(status, body);
        let time = time.filter(|_| error.code() == "clock").and_then(|t| i64::try_from(t).ok());
        // `repeated`: the SDK sent the same request again after the enclave had changed its key. A new signature helps.
        let again = (error.code() == "repeated").then_some(0);
        let offset = time.map(|t| t.saturating_sub(self.now().as_second())).or(again);
        (error.into(), offset)
    }

    /// Whether chats about this person are kept, by this device. Off at first.
    pub fn keeps_chats(&mut self, person: &Id) -> Result<bool> {
        self.m.person(person)?;
        Ok(self.db.read(|tx| tx.meta(&history_meta(person)))?.is_some())
    }
    pub fn keep_chats(&mut self, person: &Id, on: bool) -> Result<()> {
        let role = self.m.person(person)?.role(&self.m.me);
        if on && !matches!(role, Some(crate::Role::Owner | crate::Role::Editor)) {
            return Err(Error::Refused("only an owner or an editor can keep chats in this record"));
        }
        let name = history_meta(person);
        self.change(|_, tx| {
            let done = if on { tx.set_meta(&name, &[]) } else { tx.delete_meta(&name) };
            Ok(done?)
        })
    }
    /// Everyone who can read the record can read these too.
    pub fn save_chat(&mut self, person: &Id, chat: &[u8; 16], messages: &[(&str, &str)]) -> Result<()> {
        let mut drafts = Vec::new();
        for (from, text) in messages {
            let mut rest = *text;
            while !rest.is_empty() {
                let mut end = rest.len().min(PART);
                while !rest.is_char_boundary(end) {
                    end -= 1;
                }
                let (part, more) = rest.split_at(end);
                rest = more;
                let data = Map::from([
                    ("chat".into(), cbor::bytes(chat)),
                    ("from".into(), cbor::text(*from)),
                    ("text".into(), cbor::text(part)),
                ]);
                drafts.push(Draft::new("ChatMessageAdded", data, "chat"));
            }
        }
        self.add_all(person, drafts).map(drop)
    }
    /// The newest first.
    pub fn chats(&self, person: &Id) -> Result<Vec<SavedChat>> {
        let mut all: BTreeMap<String, SavedChat> = BTreeMap::new();
        for r in self.state(person)?.list("ChatMessageAdded") {
            let text = |name: &str| r.data[name].as_str().unwrap_or_default().to_owned();
            let began = r.at["local"].as_str().unwrap_or_default().to_owned();
            let chat =
                all.entry(text("chat")).or_insert_with(|| SavedChat { id: text("chat"), began, messages: vec![] });
            match chat.messages.last_mut() {
                // The parts of one long text.
                Some(last) if last.from == "assistant" && text("from") == "assistant" => last.text += &text("text"),
                _ => chat.messages.push(ChatMessage { id: r.id.clone(), from: text("from"), text: text("text") }),
            }
        }
        let mut out: Vec<SavedChat> = all.into_values().collect();
        out.sort_by(|a, b| b.began.cmp(&a.began));
        Ok(out)
    }
    /// Takes the messages of one chat out of the record, all or none. After the next sync their content is gone from the
    /// server too, and then from the devices of everyone else.
    pub fn delete_chat(&mut self, person: &Id, chat: &str) -> Result<()> {
        self.refresh()?;
        let p = self.m.person(person)?;
        let list = p.state.list("ChatMessageAdded");
        let ids = list.iter().filter(|r| r.data["chat"].as_str() == Some(chat));
        let ids: Vec<Id> = ids.filter_map(|r| hl_schema::parse_id(&r.id)).collect();
        if ids.is_empty() {
            return Err(Error::NotFound("this chat".into()));
        }
        let drafts = ids.iter().map(|id| {
            let target = cbor::bytes(p.state.name_of(id));
            let data = Map::from([("target".into(), target), ("places".into(), crate::write::places_of(p, id))]);
            Draft::new("EventRetracted", data, "chat")
        });
        let drafts = drafts.collect();
        let later = |tx: &hl_store::Tx| {
            ids.iter().try_for_each(|id| Ok(tx.set_meta(&crate::sync::erase_meta(person, id), &[])?))
        };
        self.add_with(person, drafts, |_| Ok(()), later).map(drop)
    }
}
