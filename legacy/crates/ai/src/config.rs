//! Every model choice and limit, in one place.
//!
//! From <https://docs.tinfoil.sh/models/available-models> and `/models/recommended`, 2026-12-23.
//! Quality on medical documents has not been measured: run `examples/evaluate.rs` with a key first.
use crate::model::Task;
use std::time::Duration;

pub struct ModelChoice {
    pub id: &'static str,
    /// Values differ by model; an unsupported one is a 400 error.
    pub reasoning_effort: &'static str,
    pub max_output_tokens: u32,
    /// Tokens that one image is turned into, at most.
    pub image_tokens: Option<u32>,
}

/// 256K context, reads images. Tinfoil's recommendation for documents and OCR.
const READER: &str = "gemma4-31b";
/// 131K context, text only. Tinfoil's recommendation for general chat.
const WRITER: &str = "gpt-oss-120b";

/// Gemma 4 takes 70, 140, 280, 560 or 1,120 tokens for an image. The default of 280 shrinks an A4 page
/// to about 670 x 910 pixels; the model card advises the most for documents and small print.
pub fn choice(task: Task) -> ModelChoice {
    match task {
        Task::Transcribe => ModelChoice { id: READER, reasoning_effort: "none", max_output_tokens: 8_000, image_tokens: Some(1_120) },
        Task::Extract => ModelChoice { id: READER, reasoning_effort: "low", max_output_tokens: 32_000, image_tokens: None },
        Task::Answer | Task::Chat => ModelChoice { id: WRITER, reasoning_effort: "medium", max_output_tokens: 8_000, image_tokens: None },
    }
}

/// Documented limit of the document service: 50 MB a file. Lower here: a phone uploads this.
pub const MAX_FILE_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_FILES: usize = 10;
/// Ours: Tinfoil documents no limit on pages. Every page is one request, and the server allows an
/// account 200 requests a day.
pub const MAX_PAGES: usize = 40;
/// Pages read at the same time. The server lets an account have 6 AI requests open.
pub const PAGES_AT_ONCE: usize = 3;
/// Tinfoil's lowest tier allows our whole server 30 requests a minute to the reading model, so a long
/// document can meet the limit. A page then waits as long as it is told to, but not longer than this.
pub const LONGEST_WAIT: Duration = Duration::from_secs(61);
pub const MAX_WAITS: u32 = 3;
/// Bytes of document text for one extraction: at most about 100K tokens, well inside 256K.
pub const MAX_DOCUMENT_BYTES: usize = 200_000;
/// Bytes of record text for one answer: about 25K tokens of English and at most about 75K of any
/// script, so prompt and answer fit in 131K.
pub const MAX_RECORD_BYTES: usize = 75_000;
pub const MAX_QUESTION_BYTES: usize = 4_000;

/// Times that a chat model may look things up for one message, then it must answer.
pub const MAX_ROUNDS: u32 = 5;
/// Requests for one message, with those for replies that could not be used.
pub const MAX_REQUESTS: u32 = 8;
/// Lookups in one round. Several at once save requests.
pub const MAX_LOOKUPS: usize = 4;
/// Record text for one message. Every request of a message sends it again.
pub const MAX_CHAT_BYTES: usize = 60_000;
/// Record text from one lookup.
pub const MAX_LOOKUP_BYTES: usize = 16_000;
/// One text, such as a note, in a list of matches.
pub const MAX_SHORT_BYTES: usize = 300;
/// One page of a document's text.
pub const PAGE_BYTES: usize = 8_000;
/// Earlier messages, newest first.
pub const MAX_PAST_BYTES: usize = 12_000;
/// The SDK leaves this to the caller.
pub const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(180);
