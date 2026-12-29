//! Tinfoil over EHBP through our relay. There is no other transport and no fallback.
use crate::config::{self, LONGEST_WAIT, MAX_RESPONSE_BYTES, MAX_WAITS, REQUEST_TIMEOUT};
use crate::model::{ChatRequest, Image, Model, Page, Task};
use crate::{AiError, InputFile, RelayConfig, Result};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fmt::Write;
use std::time::Duration;
use tinfoil::{AttestationRelay, Error, ErrorKind, RouterAttestationRelay, RouterHttpClient, Transport};

#[derive(Clone)]
pub(crate) struct Request {
    /// Under the relay's mount point, such as `v1/chat/completions`.
    pub path: &'static str,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}

/// Why there is no reply, and when to try again if the other side said so.
pub(crate) struct Failure {
    pub error: AiError,
    pub retry_after: Option<Duration>,
}
impl From<AiError> for Failure {
    fn from(error: AiError) -> Self {
        Self { error, retry_after: None }
    }
}
impl From<Failure> for AiError {
    fn from(failure: Failure) -> Self {
        failure.error
    }
}

/// Carries one request. Separate from `TinfoilModel` so tests can use a plain local server:
/// a verified enclave cannot be faked.
#[async_trait::async_trait]
pub(crate) trait Carrier: Send + Sync {
    /// The body of a 2xx response.
    async fn post(&self, request: Request) -> Result<Vec<u8>, Failure>;
}

pub(crate) struct Enclave {
    http: RouterHttpClient,
    bearer_token: String,
}

/// The SDK's own text is dropped: it can repeat what a relay answered.
fn sdk_error(error: &Error) -> AiError {
    match error.kind() {
        ErrorKind::Network => AiError::Offline,
        ErrorKind::Attestation => AiError::Attestation("its identity check failed".into()),
        _ => AiError::Service("unexpected reply".into()),
    }
}

/// The body is not read: an error reply need not come from the enclave, and it could repeat content.
fn status_error(status: u16) -> AiError {
    match status {
        401 => AiError::SignedOut,
        402 => AiError::Refused("the AI service is not available for this server at the moment".into()),
        403 => AiError::Refused("this account may not use the AI service".into()),
        413 => AiError::BadInput("the file is too large".into()),
        429 => AiError::Refused("too many requests; wait a minute and try again".into()),
        _ => AiError::Service(format!("HTTP {status}")),
    }
}

impl Enclave {
    pub(crate) async fn connect(config: RelayConfig) -> Result<Self> {
        let relay = format!("{}/v1/tinfoil", config.server_url.trim_end_matches('/'));
        let mut secret = String::with_capacity(64);
        for byte in config.cache_secret {
            let _ = write!(secret, "{byte:02x}");
        }
        let http = RouterHttpClient::builder()
            .transport(Transport::Ehbp { proxy_url: Some(format!("{relay}/proxy")) })
            .fetch_attestation(AttestationRelay::new(&relay).map_err(|e| sdk_error(&e))?)
            .fetch_router_attestation(RouterAttestationRelay::new(&relay).map_err(|e| sdk_error(&e))?)
            .user_cache_secret(secret)
            .timeout(REQUEST_TIMEOUT)
            .connect()
            .await
            .map_err(|e| sdk_error(&e))?;
        Ok(Self { http, bearer_token: config.bearer_token })
    }
}

#[async_trait::async_trait]
impl Carrier for Enclave {
    async fn post(&self, request: Request) -> Result<Vec<u8>, Failure> {
        let url = self.http.base_url().join(request.path).map_err(|_| AiError::Service("bad path".into()))?;
        let mut builder = self.http.post(url).bearer_auth(&self.bearer_token);
        for (name, value) in request.headers {
            builder = builder.header(name, value);
        }
        let response = builder.body(request.body).send().await.map_err(|e| sdk_error(&e))?;
        read_body(response).await
    }
}

pub(crate) async fn read_body(mut response: tinfoil::reqwest::Response) -> Result<Vec<u8>, Failure> {
    if !response.status().is_success() {
        let status = response.status().as_u16();
        let seconds = response.headers().get("retry-after").and_then(|v| v.to_str().ok()?.parse().ok());
        return Err(Failure { error: status_error(status), retry_after: seconds.filter(|_| status == 429).map(Duration::from_secs) });
    }
    let mut body = Vec::new();
    loop {
        match response.chunk().await {
            Ok(Some(part)) if body.len() + part.len() > MAX_RESPONSE_BYTES => {
                return Err(AiError::BadInput("the pages are too large to read at once; scan the document in parts".into()).into());
            }
            Ok(Some(part)) => body.extend_from_slice(&part),
            Ok(None) => return Ok(body),
            // A part that does not authenticate is an attestation error; anything else was cut short.
            Err(e) => {
                return Err(match Error::from_reqwest(&e).map(Error::kind) {
                    Some(ErrorKind::Attestation) => AiError::Attestation("the reply failed its check".into()),
                    _ => AiError::Incomplete,
                }
                .into());
            }
        }
    }
}

pub(crate) struct TinfoilModel<C>(pub C);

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
}

#[derive(Deserialize)]
struct Converted {
    status: String,
    document: ConvertedDocument,
}
#[derive(Deserialize)]
struct ConvertedDocument {
    pages: Vec<ConvertedPage>,
}
#[derive(Deserialize)]
struct ConvertedPage {
    page: usize,
    #[serde(default)]
    text: String,
    /// Missing when the page could not be drawn.
    #[serde(default)]
    image: String,
}

/// EHBP does not authenticate the end of a reply, so a reply counts only if its JSON is whole.
fn whole<'a, T: Deserialize<'a>>(body: &'a [u8]) -> Result<T> {
    serde_json::from_slice(body).map_err(|e| if e.is_eof() { AiError::Incomplete } else { AiError::Service("unexpected reply".into()) })
}

#[async_trait::async_trait]
impl<C: Carrier> Model for TinfoilModel<C> {
    async fn read_pdf(&self, file: &InputFile) -> Result<Vec<Page>> {
        let boundary = crate::text::nonce()?;
        let mut body = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"document.pdf\"\r\nContent-Type: application/pdf\r\n\r\n"
        )
        .into_bytes();
        body.extend_from_slice(&file.data);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        let reply = self
            .0
            .post(Request {
                path: "v1/convert/file?mode=images",
                headers: vec![("content-type", format!("multipart/form-data; boundary={boundary}"))],
                body,
            })
            .await?;
        let converted: Converted = whole(&reply)?;
        if converted.status != "success" {
            return Err(AiError::Service("the document could not be read".into()));
        }
        let pages = converted.document.pages;
        if pages.is_empty() || pages.iter().enumerate().any(|(i, p)| p.page != i + 1) {
            return Err(AiError::Incomplete);
        }
        // Without its image, only the text layer is left, and that is not what the user sees.
        if pages.iter().any(|p| p.image.is_empty()) {
            return Err(AiError::Incomplete);
        }
        Ok(pages.into_iter().map(|p| Page { image: Image { media_type: "image/png".into(), base64: p.image }, layer: p.text }).collect())
    }

    async fn chat(&self, request: ChatRequest) -> Result<String> {
        let model = config::choice(request.task);
        let user = match request.image {
            None => json!(request.user),
            Some(image) => json!([
                { "type": "text", "text": request.user },
                { "type": "image_url", "image_url": { "url": format!("data:{};base64,{}", image.media_type, image.base64) } },
            ]),
        };
        let mut body = json!({
            "model": model.id,
            "messages": [{ "role": "system", "content": request.system }, { "role": "user", "content": user }],
            "reasoning_effort": model.reasoning_effort,
            "max_completion_tokens": model.max_output_tokens,
            "temperature": 0,
        });
        if let Some(tokens) = model.image_tokens {
            // Not in Tinfoil's guides, but its Gemma deployment is started with `--trust-request-mm-kwargs`.
            body["mm_processor_kwargs"] = json!({ "max_soft_tokens": tokens });
        }
        if let Some((name, schema)) = request.schema {
            body["response_format"] = json!({ "type": "json_schema", "json_schema": { "name": name, "strict": true, "schema": schema } });
        }
        let post = Request {
            path: "v1/chat/completions",
            headers: vec![
                ("content-type", "application/json".into()),
                // Let the relay apply quotas without seeing the body; the enclave checks them against it.
                ("x-tinfoil-model", model.id.into()),
                ("x-tinfoil-max-output-tokens", model.max_output_tokens.to_string()),
                ("x-tinfoil-completion-count", "1".into()),
            ],
            body: Value::to_string(&body).into_bytes(),
        };
        let mut waits = 0;
        let reply = loop {
            match self.0.post(post.clone()).await {
                Ok(reply) => break reply,
                // One page of many: waiting is better than throwing the other pages away.
                Err(Failure { retry_after: Some(wait), .. }) if request.task == Task::Transcribe && waits < MAX_WAITS && wait <= LONGEST_WAIT => {
                    waits += 1;
                    tokio::time::sleep(wait).await;
                }
                Err(failure) => return Err(failure.into()),
            }
        };
        let mut completion: Completion = whole(&reply)?;
        let Some(choice) = completion.choices.pop() else { return Err(AiError::Incomplete) };
        match (choice.finish_reason.as_deref(), choice.message.content) {
            (Some("stop"), Some(content)) if !content.trim().is_empty() => Ok(content),
            (Some("content_filter"), _) => Err(AiError::Service("the model refused".into())),
            _ => Err(AiError::Incomplete),
        }
    }
}
