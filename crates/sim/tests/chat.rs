//! The chat through the real relay to an enclave that answers from a recording. The relay must see nothing readable.
//! The proof of the enclave is checked in `hl-chat`; here its key is simply known.
use aes_gcm::{
    Aes256Gcm,
    aead::{Aead, KeyInit},
};
use axum::{
    body::Body,
    extract::State,
    http::{Request as HttpRequest, Response},
};
use hl_chat::{Chat, Config as Model_, Enclave as Client, Error, Wire, answer};
use hl_core::{Core, Env, parse_id};
use hl_server::{Config, Server, ai, http, memory::Memory, push::LocalSink};
use hpke_aes::{
    Deserializable, Kem, OpModeR, Serializable, aead::AesGcm256, kdf::HkdfSha256, kem::X25519HkdfSha256, setup_receiver,
};
use http_body_util::BodyExt;
use serde_json::{Value as Json, json};
use std::{
    collections::VecDeque,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering::SeqCst},
    },
};

type Private = <X25519HkdfSha256 as Kem>::PrivateKey;

struct Enclave {
    key: Private,
    answers: Mutex<VecDeque<Json>>,
    /// What came in: sealed and opened.
    heard: Mutex<Vec<(Vec<u8>, Json)>>,
}

async fn enclave(State(e): State<Arc<Enclave>>, request: HttpRequest<Body>) -> Response<Body> {
    let (parts, body) = request.into_parts();
    let wire = body.collect().await.unwrap().to_bytes().to_vec();
    let enc = hex::decode(parts.headers["ehbp-encapsulated-key"].to_str().unwrap()).unwrap();
    let encapped = <X25519HkdfSha256 as Kem>::EncappedKey::from_bytes(&enc).unwrap();
    let info = tinfoil_ehbp::HPKE_REQUEST_INFO;
    let mut open =
        setup_receiver::<AesGcm256, HkdfSha256, X25519HkdfSha256>(&OpModeR::Base, &e.key, &encapped, info).unwrap();
    let (mut plain, mut rest) = (Vec::new(), &wire[..]);
    while let Some((length, more)) = rest.split_first_chunk::<4>() {
        let (sealed, more) = more.split_at(u32::from_be_bytes(*length) as usize);
        plain.extend(open.open(sealed, &[]).unwrap());
        rest = more;
    }
    e.heard.lock().unwrap().push((wire, serde_json::from_slice(&plain).unwrap()));

    let mut secret = [0; tinfoil_ehbp::EXPORT_LENGTH];
    open.export(tinfoil_ehbp::EXPORT_LABEL, &mut secret).unwrap();
    let nonce = [9; tinfoil_ehbp::RESPONSE_NONCE_LENGTH];
    let keys = tinfoil_ehbp::derive_response_keys(&secret, &enc, &nonce).unwrap();
    let text = e.answers.lock().unwrap().pop_front().unwrap().to_string();
    let cipher = Aes256Gcm::new_from_slice(&keys.key).unwrap();
    let mut out = Vec::new();
    for (i, part) in text.as_bytes().chunks(700).enumerate() {
        let sealed = cipher.encrypt(&tinfoil_ehbp::compute_nonce(&keys.nonce_base, i as u64).into(), part).unwrap();
        out.extend(u32::try_from(sealed.len()).unwrap().to_be_bytes());
        out.extend(sealed);
    }
    Response::builder()
        .header("ehbp-response-nonce", hex::encode(nonce))
        .header("x-tinfoil-usage-metrics", "prompt=900,completion=100,total=1000,model=m")
        .body(out.into())
        .unwrap()
}

/// Seals for a key that the test knows. Everything around it is the real client.
struct Sealed {
    runtime: Arc<tokio::runtime::Runtime>,
    client: tinfoil_ehbp::Client,
    connected: AtomicU32,
    /// Sends the first request twice, as the SDK does after the enclave changed its key.
    twice: AtomicBool,
    /// Pretends that the seal of the next answer is broken.
    broken: AtomicBool,
}
struct Link(Arc<Sealed>);
impl Wire for Link {
    type Client = ();
    fn connect(&self) -> Result<(), Error> {
        self.0.connected.fetch_add(1, SeqCst);
        Ok(())
    }
    fn send(&self, _: &(), headers: &[(&'static str, String)], body: &[u8]) -> Result<(u16, Vec<u8>), Error> {
        let once = || {
            self.0.runtime.block_on(async {
                let mut request = self.0.client.post("/v1/ai/v1/chat/completions").unwrap();
                for (name, value) in headers {
                    request = request.header(*name, value).unwrap();
                }
                let request = request.header("x-tinfoil-enclave-url", "https://inference.tinfoil.sh").unwrap();
                let answer = request.body(body.to_vec()).send().await.map_err(|_| Error::Unusable)?;
                Ok::<_, Error>((answer.status().as_u16(), answer.bytes().to_vec()))
            })
        };
        if self.0.broken.swap(false, SeqCst) {
            return Err(Error::Attestation);
        }
        let first = once()?;
        if first.0 == 200 && self.0.twice.swap(false, SeqCst) { once() } else { Ok(first) }
    }
}

fn recorded(person: &str) -> VecDeque<Json> {
    let args = json!({"person": person, "name": "SECRETCOUGH"}).to_string();
    let call = json!({"id": "call_1", "type": "function", "function": {"name": "log_symptom", "arguments": args}});
    let long = format!("I prepared an entry for SECRETCOUGH. {}", "Please check it. ".repeat(100));
    [
        json!({"choices": [{"finish_reason": "tool_calls", "message": {"content": null, "tool_calls": [call]}}]}),
        json!({"choices": [{"finish_reason": "stop", "message": {"content": long}}]}),
        json!({"choices": [{"finish_reason": "stop", "message": {"content": "Hello."}}]}),
    ]
    .into()
}

#[test]
fn a_chat_through_the_relay() {
    let runtime = Arc::new(tokio::runtime::Runtime::new().unwrap());
    let bind = || runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let (theirs, ours) = (bind(), bind());
    let instead = theirs.local_addr().unwrap();
    let settings = ai::Settings {
        instead: Some(instead),
        plan: ai::Plan { tokens_per_month: 3500 },
        ..ai::Settings::new("our-key".into())
    };
    let config = Config { ai: Some(settings), ..Config::default() };
    let blobs = Arc::new(object_store::memory::InMemory::new());
    let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), config);
    let url = format!("http://{}", ours.local_addr().unwrap());
    runtime.spawn(http::serve(http::Http::new(Arc::new(server), 0), ours, std::future::pending()));

    let mut env = Env::system(Some("Europe/Berlin".into())).unwrap();
    let wrong = Arc::new(AtomicI64::new(0));
    let skew = wrong.clone();
    env.clock = Box::new(move || jiff::Timestamp::now() + jiff::SignedDuration::from_secs(skew.load(SeqCst)));
    let mut core = Core::in_memory(env).unwrap();
    let person = core.add_person("SECRETNAME", "cli").unwrap().id;
    let core = Mutex::new(core);
    hl_core::connect(&core, &hl_core::Http::new(&url).unwrap(), &url, None).unwrap();

    let (key, public) = X25519HkdfSha256::derive_keypair(&[5; 32]);
    let e = Arc::new(Enclave { key, answers: Mutex::new(recorded(&person)), heard: Mutex::default() });
    let app = axum::Router::new().fallback(enclave).with_state(e.clone());
    runtime.spawn(async { axum::serve(theirs, app).await.unwrap() });
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let client = tinfoil_ehbp::Client::with_public_key_hex_and_http_client(
        &url,
        &hex::encode(public.to_bytes()),
        reqwest::Client::new(),
    );
    let wire = Arc::new(Sealed {
        runtime: runtime.clone(),
        client: client.unwrap(),
        connected: AtomicU32::new(0),
        twice: AtomicBool::new(false),
        broken: AtomicBool::new(false),
    });
    let model = Client::over(Link(wire.clone()));
    // Two hours wrong: the server says its time, and the second try is right.
    wrong.store(7200, SeqCst);

    let chat = Mutex::new(Chat::new(&core.lock().unwrap(), parse_id(&person).unwrap(), Model_::default()).unwrap());
    let said = answer(&chat, &core, &model, "She has a SECRETCOUGH").unwrap();
    assert!(said.text.len() > 1500 && said.cards.len() == 1);
    let saved = chat.lock().unwrap().save(&mut core.lock().unwrap(), &said.cards[0]).unwrap();
    assert_eq!(saved.data["name"], "SECRETCOUGH");
    {
        let heard = e.heard.lock().unwrap();
        assert_eq!(heard.len(), 2);
        for (wire, opened) in heard.iter() {
            assert!(opened.to_string().contains("SECRETCOUGH") && opened.to_string().contains("SECRETNAME"));
            for word in [&b"SECRET"[..], b"messages", person.as_bytes()] {
                assert!(!wire.windows(word.len()).any(|w| w == word));
            }
        }
    }
    wrong.store(0, SeqCst);
    // A broken seal ends the message, and the next one begins with a new check of the enclave.
    assert_eq!(wire.connected.load(SeqCst), 1);
    wire.broken.store(true, SeqCst);
    assert!(matches!(answer(&chat, &core, &model, "Hello"), Err(Error::Attestation)));
    // A request that arrived twice is refused the second time. Signed again, it goes through.
    e.answers
        .lock()
        .unwrap()
        .push_front(json!({"choices": [{"finish_reason": "stop", "message": {"content": "Lost."}}]}));
    wire.twice.store(true, SeqCst);
    assert_eq!(answer(&chat, &core, &model, "Hello").unwrap().text, "Hello.");
    assert_eq!(wire.connected.load(SeqCst), 2);
    // 4,000 of 3,500 tokens are used: the relay says no, in words for the user.
    let why = answer(&chat, &core, &model, "Hello").unwrap_err().to_string();
    assert!(why.contains("used up for this month"), "{why}");
}
