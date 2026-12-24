//! The model behind a trait, so the logic runs without a network.
use crate::{InputFile, Result};
use serde_json::Value;

/// What a request is for; `config.rs` maps it to a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Task {
    /// Image to text.
    Transcribe,
    /// Document text to fields.
    Extract,
    /// Records to an answer or a brief.
    Answer,
    /// One step of a chat: look something up, or answer.
    Chat,
}

/// An image as sent to the model.
#[derive(Clone, PartialEq)]
pub struct Image {
    pub media_type: String,
    pub base64: String,
}

#[derive(Clone)]
pub struct ChatRequest {
    pub task: Task,
    pub system: String,
    pub user: String,
    pub image: Option<Image>,
    /// Name and JSON schema that the reply must follow.
    pub schema: Option<(&'static str, Value)>,
}

/// One PDF page from the document service.
#[derive(Clone, PartialEq)]
pub struct Page {
    /// The page as a reader sees it. This is what counts.
    pub image: Image,
    /// Text inside the file, to compare with. It can hold what the page does not show. Empty for a scan.
    pub layer: String,
}

#[async_trait::async_trait]
pub trait Model: Send + Sync {
    /// Every page of a PDF, in order. Fails rather than returning some of them.
    async fn read_pdf(&self, file: &InputFile) -> Result<Vec<Page>>;
    /// One complete reply. Fails if it was cut short.
    async fn chat(&self, request: ChatRequest) -> Result<String>;
}
