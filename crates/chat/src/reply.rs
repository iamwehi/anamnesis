//! What a model sent. It is checked like anything else from the network.
use crate::{Error, Result};
use serde::Deserialize;
use serde_json::{Value as Json, json};

const MAX_TEXT: usize = 40_000;
const MAX_ARGUMENTS: usize = 60_000;
const MAX_REASONING: usize = 200_000;

#[derive(Deserialize)]
struct Completion {
    choices: Vec<Choice>,
}
#[derive(Deserialize)]
struct Choice {
    finish_reason: Option<String>,
    message: Message,
}
#[derive(Deserialize)]
struct Message {
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    tool_calls: Option<Vec<ToolCall>>,
}
#[derive(Deserialize)]
struct ToolCall {
    id: String,
    function: Function,
}
#[derive(Deserialize)]
struct Function {
    name: String,
    /// JSON inside a text.
    arguments: String,
}

pub struct Call {
    pub id: String,
    pub name: String,
    pub arguments: String,
}
pub struct Reply {
    pub text: Option<String>,
    pub calls: Vec<Call>,
    reasoning: Option<String>,
}

impl Reply {
    pub fn read(bytes: &[u8]) -> Result<Self> {
        // The seal does not cover the end of an answer, so only whole JSON counts.
        let mut all: Completion =
            serde_json::from_slice(bytes).map_err(|e| if e.is_eof() { Error::CutOff } else { Error::Unusable })?;
        let choice = all.choices.pop().ok_or(Error::Unusable)?;
        match choice.finish_reason.as_deref() {
            Some("stop" | "tool_calls") => {}
            Some("length") => return Err(Error::CutOff),
            _ => return Err(Error::Unusable),
        }
        let m = choice.message;
        let calls: Vec<Call> = m
            .tool_calls
            .unwrap_or_default()
            .into_iter()
            .map(|c| Call { id: c.id, name: c.function.name, arguments: c.function.arguments })
            .collect();
        let plain = |s: &str| (1..=128).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_graphic());
        let fits = |c: &Call| plain(&c.id) && plain(&c.name) && c.arguments.len() <= MAX_ARGUMENTS;
        let long = |t: &Option<String>, most| t.as_ref().is_some_and(|t| t.len() > most);
        if !calls.iter().all(fits) || long(&m.content, MAX_TEXT) || long(&m.reasoning_content, MAX_REASONING) {
            return Err(Error::Unusable);
        }
        Ok(Self { text: m.content, calls, reasoning: m.reasoning_content })
    }

    pub fn to_json(&self) -> Json {
        let calls: Vec<Json> = self
            .calls
            .iter()
            .map(|c| json!({"id": c.id, "type": "function", "function": {"name": c.name, "arguments": c.arguments}}))
            .collect();
        let mut out = json!({"role": "assistant", "content": self.text, "tool_calls": calls});
        if let Some(r) = &self.reasoning {
            out["reasoning_content"] = r.as_str().into();
        }
        out
    }
}
