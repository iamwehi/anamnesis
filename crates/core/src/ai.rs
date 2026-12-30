//! What other AI programs on this computer may do (section 12.3), and the place where the app and `hl mcp` meet.
//!
//! Both open the same encrypted database, so there is no port or socket that something else could answer. What waits
//! for the app is sealed besides, because readable health data is never written to the disk.
use crate::{Core, Draft, Error, Result, model::Person};
use hl_crypto::{Secret, hash::label, keys};
use hl_schema::{Id, Map, cbor, id_hex, parse_id};
use hl_store::Tx;
use jiff::{Timestamp, ToSpan};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

const ACCESS: &str = "ai-access/";
const ASKED: &str = "ai-asked/";
/// Unless the user picks another day.
const DAYS: i64 = 30;
/// How long a question can wait. `hl mcp` gives up much earlier; this is for one that was stopped.
const FORGET: i64 = 3600;
const LONGEST_NAME: usize = 100;

/// One AI may read one person's record. `person` is its ID.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AiAccess {
    pub ai: String,
    pub person: String,
    /// It may also propose entries. Each still needs a yes in the app.
    pub write: bool,
    /// The first moment at which it ends.
    pub until: Timestamp,
}

/// A tool call that needs the app.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct AiAsk {
    pub id: String,
    pub ai: String,
    pub person: String,
    pub tool: String,
    pub arguments: Json,
}

#[derive(PartialEq)]
pub enum Told {
    /// The app did not look at it yet.
    Waiting,
    /// The app shows it.
    Shown,
    Answer(Json),
}

#[derive(Serialize, Deserialize)]
struct Stored {
    person: Id,
    at: i64,
    state: State,
    sealed: Vec<u8>,
}
#[derive(PartialEq, Clone, Copy, Serialize, Deserialize)]
enum State {
    Asked,
    Shown,
    Answered,
}

fn damaged() -> Error {
    Error::Damaged("the access of an AI".into())
}
fn access_meta(ai: &str, person: &str) -> String {
    format!("{ACCESS}{person}/{}", hex::encode(ai))
}
fn clean_name(ai: &str) -> Result<String> {
    let ai = crate::text::clean(ai).trim().to_owned();
    match ai.is_empty() || ai.len() > LONGEST_NAME {
        true => Err(Error::usage("the AI needs a name of at most 100 characters")),
        false => Ok(ai),
    }
}
fn sealing_key(vault_key: &Secret, person: &Id, ask: &str) -> Secret {
    keys::kdf(vault_key.expose(), person, &label("hl/v1/local-ask", &[ask.as_bytes()]))
}
fn open(p: &Person, person: &Id, ask: &str, sealed: &[u8]) -> Option<Json> {
    // The key of the record may have changed since.
    let plain = p.keys.as_ref()?.iter().find_map(|(_, k)| {
        keys::decrypt(&sealing_key(k, person, ask), sealed, ask.as_bytes()).ok().map(zeroize::Zeroizing::new)
    })?;
    serde_json::from_slice(&plain).ok()
}
fn stored(tx: &Tx, ask: &str) -> Result<Option<Stored>> {
    tx.meta(&format!("{ASKED}{ask}"))?.map(|b| serde_json::from_slice(&b).map_err(|_| damaged())).transpose()
}

impl Core {
    /// What an AI may do now. Nothing if it was never allowed or the time is over.
    pub fn ai_access(&mut self, ai: &str, person: &Id) -> Result<Option<AiAccess>> {
        let ai = clean_name(ai)?;
        let found = self.db.read(|tx| tx.meta(&access_meta(&ai, &id_hex(person))))?;
        let found: Option<AiAccess> = found.map(|b| serde_json::from_slice(&b)).transpose().map_err(|_| damaged())?;
        Ok(found.filter(|a| self.now() < a.until))
    }
    /// Everything that was allowed, also what has ended.
    pub fn ai_accesses(&mut self) -> Result<Vec<AiAccess>> {
        let list = self.db.read(|tx| tx.metas(ACCESS))?;
        list.iter().map(|(_, b)| serde_json::from_slice(b).map_err(|_| damaged())).collect()
    }
    /// Only the user does this. For 30 days, if no end is given.
    pub fn allow_ai(&mut self, ai: &str, person: &Id, write: bool, until: Option<Timestamp>) -> Result<AiAccess> {
        self.m.person(person)?;
        let now = self.now();
        let until = match until {
            Some(u) => u,
            None => now.checked_add((DAYS * 24).hours()).map_err(|_| Error::usage("the clock is wrong"))?,
        };
        if until <= now {
            return Err(Error::usage("this day is over already"));
        }
        let access = AiAccess { ai: clean_name(ai)?, person: id_hex(person), write, until };
        let bytes = serde_json::to_vec(&access).map_err(|_| damaged())?;
        self.change(|_, tx| Ok(tx.set_meta(&access_meta(&access.ai, &access.person), &bytes)?))?;
        Ok(access)
    }
    pub fn stop_ai(&mut self, ai: &str, person: &Id) -> Result<()> {
        let name = access_meta(&clean_name(ai)?, &id_hex(person));
        self.change(|_, tx| match tx.meta(&name)? {
            Some(_) => Ok(tx.delete_meta(&name)?),
            None => Err(Error::NotFound("this access".into())),
        })
    }

    /// Everyone who can see the record can see which AI looked at what.
    pub fn log_ai_access(&mut self, person: &Id, ai: &str, tool: &str, collections: &[String]) -> Result<()> {
        let list = cbor::array(collections.iter().map(|c| cbor::text(c.as_str())));
        let data = Map::from([
            ("accessor".into(), cbor::text(clean_name(ai)?)),
            ("tool".into(), cbor::text(tool)),
            ("collections".into(), list),
        ]);
        self.add(person, Draft::new("AccessLogged", data, "mcp")).map(drop)
    }

    // ---- `hl mcp` asks, the app answers

    fn put_ask(&mut self, person: &Id, id: &str, state: State, what: &Json) -> Result<()> {
        let at = self.now().as_second();
        self.change(|m, tx| {
            // Nobody waits for this answer any more.
            if state == State::Answered && stored(tx, id)?.is_none() {
                return Ok(());
            }
            let locked = Error::Refused("the key of this record does not open here");
            let p = m.person(person)?;
            let key = p.keys.as_ref().and_then(|k| k.newest().ok()).map(|(_, k)| sealing_key(k, person, id));
            let plain = zeroize::Zeroizing::new(serde_json::to_vec(what).map_err(|_| damaged())?);
            let sealed = keys::encrypt(&key.ok_or(locked)?, &plain, id.as_bytes(), m.env.random.as_mut())?;
            let new = Stored { person: *person, at, state, sealed };
            let bytes = serde_json::to_vec(&new).map_err(|_| damaged())?;
            Ok(tx.set_meta(&format!("{ASKED}{id}"), &bytes)?)
        })
    }

    pub fn ask_app(&mut self, person: &Id, ai: &str, tool: &str, arguments: &Json) -> Result<String> {
        let id = id_hex(&self.m.env.bytes()?);
        let ask = AiAsk {
            id: id.clone(),
            ai: clean_name(ai)?,
            person: id_hex(person),
            tool: tool.into(),
            arguments: arguments.clone(),
        };
        self.put_ask(person, &id, State::Asked, &serde_json::to_value(&ask).map_err(|_| damaged())?)?;
        Ok(id)
    }
    /// For the app when it starts: what an earlier run of it showed is not on the screen any more.
    pub fn forget_shown(&mut self) -> Result<()> {
        self.change(|_, tx| {
            for (name, bytes) in tx.metas(ASKED)? {
                if serde_json::from_slice::<Stored>(&bytes).is_ok_and(|s| s.state == State::Shown) {
                    tx.delete_meta(&name)?;
                }
            }
            Ok(())
        })
    }
    /// For the app: what is new. Each is given out once.
    pub fn asked(&mut self) -> Result<Vec<AiAsk>> {
        // Looking is cheap and happens all the time; writing only when there is something.
        if self.db.read(|tx| tx.metas(ASKED))?.is_empty() {
            return Ok(vec![]);
        }
        let now = self.now().as_second();
        self.change(|m, tx| {
            let mut out = Vec::new();
            for (name, bytes) in tx.metas(ASKED)? {
                let id = name.strip_prefix(ASKED).unwrap_or_default();
                let found = serde_json::from_slice::<Stored>(&bytes).ok().filter(|s| (now - s.at).abs() < FORGET);
                let Some(mut s) = found else {
                    tx.delete_meta(&name)?;
                    continue;
                };
                if s.state != State::Asked {
                    continue;
                }
                let ask = m.person(&s.person).ok().and_then(|p| open(p, &s.person, id, &s.sealed));
                let ask = ask.and_then(|a| serde_json::from_value::<AiAsk>(a).ok());
                let Some(ask) = ask.filter(|a| a.id == id && parse_id(&a.person) == Some(s.person)) else {
                    tx.delete_meta(&name)?;
                    continue;
                };
                (s.state, s.sealed) = (State::Shown, vec![]);
                tx.set_meta(&name, &serde_json::to_vec(&s).map_err(|_| damaged())?)?;
                out.push(ask);
            }
            Ok(out)
        })
    }
    /// For the app. Nothing happens if nobody waits any more.
    pub fn answer_ai(&mut self, ask: &AiAsk, answer: &Json) -> Result<()> {
        let person = parse_id(&ask.person).ok_or_else(damaged)?;
        self.put_ask(&person, &ask.id, State::Answered, answer)
    }
    /// For `hl mcp`.
    pub fn told(&mut self, id: &str) -> Result<Told> {
        self.refresh()?;
        let gone = || Error::Refused("the app did not answer");
        let s = self.db.read(|tx| stored(tx, id))?.ok_or_else(gone)?;
        Ok(match s.state {
            State::Asked => Told::Waiting,
            State::Shown => Told::Shown,
            State::Answered => {
                Told::Answer(open(self.m.person(&s.person)?, &s.person, id, &s.sealed).ok_or_else(gone)?)
            }
        })
    }
    /// For `hl mcp`: it does not wait any longer.
    pub fn forget_ask(&mut self, id: &str) -> Result<()> {
        self.change(|_, tx| Ok(tx.delete_meta(&format!("{ASKED}{id}"))?))
    }
}
