//! Tinfoil through our relay, with sealed bodies (EHBP). There is no other way out and no fallback.
use crate::{Config, Error, Model, Result, lock};
use hl_core::Core;
use std::{sync::Mutex, time::Duration};
use tinfoil::{AttestationRelay, ErrorKind, RouterAttestationRelay, RouterHttpClient, Transport};
use zeroize::Zeroizing;

/// Under the mount point of the relay.
const PATH: &str = "v1/chat/completions";
const MOUNT: &str = "/v1/ai";
const TIMEOUT: Duration = Duration::from_secs(180);
const MAX_ANSWER: usize = 4 << 20;

/// The verified connection of one chat.
pub struct Enclave<W: Wire = Tinfoil> {
    wire: W,
    client: Mutex<Option<W::Client>>,
}
/// What goes over the network. The tests put a recorded enclave in its place.
pub trait Wire: Send + Sync {
    type Client: Send;
    /// Only ever returns a client that seals for an enclave whose proof was checked.
    fn connect(&self) -> Result<Self::Client>;
    /// Status and body.
    fn send(&self, to: &Self::Client, headers: &[(&'static str, String)], body: &[u8]) -> Result<(u16, Vec<u8>)>;
}
pub struct Tinfoil {
    runtime: tokio::runtime::Runtime,
    relay: String,
}

/// The text of the SDK is dropped: it can repeat what a relay answered.
fn error(e: &tinfoil::Error) -> Error {
    match e.kind() {
        ErrorKind::Network => hl_core::Error::Offline.into(),
        ErrorKind::Attestation => Error::Attestation,
        _ => Error::Unusable,
    }
}
fn no_runtime() -> Error {
    hl_core::Error::Refused("the system gave no thread for the chat").into()
}

/// What our relay needs to see: who asks, which model, and how much it may write at most.
#[doc(hidden)]
pub fn headers(core: &Mutex<Core>, c: &Config, offset: i64) -> Result<Vec<(&'static str, String)>> {
    let mut out = lock(core).sign_for_ai(&format!("{MOUNT}/{PATH}"), offset)?;
    out.extend([
        ("content-type", "application/json".into()),
        ("x-tinfoil-model", c.model.clone()),
        ("x-tinfoil-max-output-tokens", c.max_output_tokens.to_string()),
        ("x-tinfoil-completion-count", "1".into()),
    ]);
    Ok(out)
}

impl Enclave {
    /// `server` is the address of our server. Nothing is sent yet.
    pub fn new(server: &str) -> Result<Self> {
        let server = hl_core::check_url(server).map_err(hl_core::Error::from)?;
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build();
        let runtime = runtime.map_err(|_| no_runtime())?;
        Ok(Self::over(Tinfoil { runtime, relay: format!("{server}{MOUNT}") }))
    }
}
impl<W: Wire> Enclave<W> {
    pub fn over(wire: W) -> Self {
        Self { wire, client: Mutex::new(None) }
    }

    fn post(&self, to: &W::Client, core: &Mutex<Core>, c: &Config, body: &[u8], offset: i64) -> Sent {
        let headers = headers(core, c, offset).map_err(|e| (e, None))?;
        match self.wire.send(to, &headers, body).map_err(|e| (e, None))? {
            (200..300, answer) => Ok(answer),
            (status, why) => {
                let (e, offset) = lock(core).ai_refusal(status, &why);
                Err((e.into(), offset))
            }
        }
    }
}
/// With an error, how to change the clock for one more try, if that can help.
type Sent = Result<Vec<u8>, (Error, Option<i64>)>;

impl<W: Wire> Model for Enclave<W> {
    fn ask(&self, core: &Mutex<Core>, config: &Config, body: Vec<u8>) -> Result<Vec<u8>> {
        let old = lock(&self.client).take();
        let client = match old {
            Some(client) => client,
            None => self.wire.connect()?,
        };
        let mut done = self.post(&client, core, config, &body, 0);
        // Only the signature was not accepted: the clock of this device is wrong, or the request arrived twice.
        if let Err((_, Some(offset))) = done {
            done = self.post(&client, core, config, &body, offset);
        }
        // After a failed check, the next message begins with a new check.
        if !matches!(done, Err((Error::Attestation, _))) {
            *lock(&self.client) = Some(client);
        }
        done.map_err(|(e, _)| e)
    }
}

/// Reads an answer that is not longer than it may be.
struct Collected(Vec<u8>);
impl Collected {
    fn add(&mut self, part: &[u8]) -> Result<()> {
        if self.0.len() + part.len() > MAX_ANSWER {
            return Err(Error::Unusable);
        }
        self.0.extend_from_slice(part);
        Ok(())
    }
}

impl Wire for Tinfoil {
    type Client = RouterHttpClient;

    /// Fetches the proofs through our relay, so that Tinfoil does not see the address of this device, and checks them
    /// here.
    fn connect(&self) -> Result<RouterHttpClient> {
        // The enclave can remember the beginning of a conversation, but only for whoever has this secret.
        let mut secret = Zeroizing::new([0; 32]);
        {
            use hl_core::Random;
            hl_core::SystemRandom.fill(&mut *secret).map_err(hl_core::Error::from)?;
        }
        let builder = RouterHttpClient::builder()
            .transport(Transport::Ehbp { proxy_url: Some(self.relay.clone()) })
            .fetch_attestation(AttestationRelay::new(&self.relay).map_err(|e| error(&e))?)
            .fetch_router_attestation(RouterAttestationRelay::new(&self.relay).map_err(|e| error(&e))?)
            .user_cache_secret(hex::encode(*secret))
            .timeout(TIMEOUT);
        self.runtime.block_on(builder.connect()).map_err(|e| error(&e))
    }

    fn send(&self, to: &RouterHttpClient, headers: &[(&'static str, String)], body: &[u8]) -> Result<(u16, Vec<u8>)> {
        let url = to.base_url().join(PATH).map_err(|_| Error::Unusable)?;
        let mut request = to.post(url);
        for (name, value) in headers {
            request = request.header(*name, value);
        }
        self.runtime.block_on(async {
            let mut answer = request.body(body.to_vec()).send().await.map_err(|e| error(&e))?;
            let status = answer.status().as_u16();
            let mut out = Collected(Vec::new());
            loop {
                match answer.chunk().await {
                    Ok(Some(part)) => out.add(&part)?,
                    Ok(None) => return Ok((status, out.0)),
                    // A part that does not fit its seal is not the same as a connection that ended.
                    Err(e) => {
                        let kind = tinfoil::Error::from_reqwest(&e).map(tinfoil::Error::kind);
                        let bad = kind == Some(ErrorKind::Attestation);
                        return Err(if bad { Error::Attestation } else { Error::CutOff });
                    }
                }
            }
        })
    }
}

#[test]
fn an_answer_has_a_largest_size() {
    let mut c = Collected(vec![0; MAX_ANSWER - 1]);
    assert!(c.add(&[1]).is_ok() && matches!(c.add(&[1]), Err(Error::Unusable)));
}
