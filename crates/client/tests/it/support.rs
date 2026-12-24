use anamnesis_client::*;
use anamnesis_core::model::*;
use anamnesis_crypto::{self as crypto, AccountKey, CollectionKey, PrincipalSecret, VersionHeader};
use anamnesis_protocol::*;
use anamnesis_server::test_support::{SoftPasskey, TestServer};
use axum::{
    Router,
    body::{Body as HttpBody, Bytes, to_bytes},
    extract::{Request, State as Shared},
    http::StatusCode,
    response::{IntoResponse, Response},
};
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering::SeqCst},
    },
};
use tokio::sync::Notify;

type Lie = Box<dyn FnMut(&str, &mut Value) + Send>;
type Before = Arc<dyn Fn(String) -> std::pin::Pin<Box<dyn Future<Output = ()> + Send>> + Send + Sync>;
struct Gate {
    route: String,
    reached: Arc<Notify>,
    open: Arc<Notify>,
}

/// Between one client and the server.
pub struct Proxy {
    target: String,
    http: reqwest::Client,
    pub offline: AtomicBool,
    /// Changes answers: called with "METHOD /path" and the JSON.
    lie: Mutex<Option<Lie>>,
    /// Served in place of the server's log.
    log: Mutex<Option<Vec<LogEntry>>>,
    /// With `log`: one entry on each page, and the network fails after so many.
    slow: Mutex<Option<usize>>,
    /// The answer to everything.
    canned: Mutex<Option<(u16, Value)>>,
    /// The server does what was asked, but its next answer to this route is lost.
    lose: Mutex<Option<String>>,
    /// The network fails on routes that begin like this, after so many more requests.
    failing: Mutex<Option<(String, usize)>>,
    /// The server does what was asked, but these routes answer like this.
    changed: Mutex<Vec<(String, u16, Value)>>,
    /// The server hears nothing of requests to these routes. The number: how often, then no more.
    refused: Mutex<Vec<(String, u16, Value, usize)>>,
    gate: Mutex<Option<Gate>>,
    /// Runs before each request goes on to the server.
    before: Mutex<Option<Before>>,
    /// "METHOD /path?query body" of everything sent.
    pub sent: Mutex<Vec<String>>,
}
/// The server listens on IPv4 only. `localhost` could also mean another program's `::1` port of the same number.
fn listens_at(url: &str) -> String {
    url.replace("localhost", "127.0.0.1")
}
impl Proxy {
    async fn start(target: &str) -> (Arc<Self>, String) {
        let proxy = Arc::new(Self {
            target: listens_at(target),
            http: reqwest::Client::builder().no_proxy().build().unwrap(),
            offline: AtomicBool::default(),
            lie: Mutex::default(),
            log: Mutex::default(),
            slow: Mutex::default(),
            canned: Mutex::default(),
            lose: Mutex::default(),
            failing: Mutex::default(),
            changed: Mutex::default(),
            refused: Mutex::default(),
            gate: Mutex::default(),
            before: Mutex::default(),
            sent: Mutex::default(),
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().fallback(forward).with_state(proxy.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (proxy, url)
    }
    pub fn lie(&self, f: impl FnMut(&str, &mut Value) + Send + 'static) {
        *self.lie.lock().unwrap() = Some(Box::new(f));
    }
    pub fn honest(&self) {
        *self.lie.lock().unwrap() = None;
        *self.log.lock().unwrap() = None;
        *self.slow.lock().unwrap() = None;
        *self.canned.lock().unwrap() = None;
        *self.failing.lock().unwrap() = None;
        *self.before.lock().unwrap() = None;
        self.changed.lock().unwrap().clear();
        self.refused.lock().unwrap().clear();
    }
    pub fn answer(&self, status: u16, body: Value) {
        *self.canned.lock().unwrap() = Some((status, body));
    }
    pub fn fail_after(&self, route: &str, requests: usize) {
        *self.failing.lock().unwrap() = Some((route.into(), requests));
    }
    pub fn change_answer(&self, route: &str, status: u16, body: Value) {
        self.changed.lock().unwrap().push((route.into(), status, body));
    }
    pub fn refuse(&self, route: &str, status: u16, body: Value, times: usize) {
        self.refused.lock().unwrap().push((route.into(), status, body, times));
    }
    pub fn lose_answer(&self, route: &str) {
        *self.lose.lock().unwrap() = Some(route.into());
    }
    /// Holds the next request to this route back. Returns: "it has arrived", "let it through".
    pub fn hold(&self, route: &str) -> (Arc<Notify>, Arc<Notify>) {
        let (reached, open) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        *self.gate.lock().unwrap() = Some(Gate { route: route.into(), reached: reached.clone(), open: open.clone() });
        (reached, open)
    }
    /// Somebody acts between any two requests of this client.
    pub fn before_each<F: Future<Output = ()> + Send + 'static>(&self, f: impl Fn(String) -> F + Send + Sync + 'static) {
        *self.before.lock().unwrap() = Some(Arc::new(move |route| Box::pin(f(route))));
    }
    pub fn sent_to(&self, route: &str) -> Vec<String> {
        self.sent.lock().unwrap().iter().filter(|r| r.starts_with(route)).cloned().collect()
    }
}
fn take_if<T>(slot: &Mutex<Option<T>>, fits: impl Fn(&T) -> bool) -> Option<T> {
    let mut slot = slot.lock().unwrap();
    if slot.as_ref().is_some_and(fits) { slot.take() } else { None }
}
async fn forward(Shared(proxy): Shared<Arc<Proxy>>, request: Request) -> Response {
    if proxy.offline.load(SeqCst) {
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    }
    let (parts, body) = request.into_parts();
    let body: Bytes = to_bytes(body, usize::MAX).await.unwrap();
    let route = format!("{} {}", parts.method, parts.uri.path().trim_start_matches("/v1"));
    let query = parts.uri.query().unwrap_or_default().to_owned();
    proxy.sent.lock().unwrap().push(format!("{route}?{query} {}", String::from_utf8_lossy(&body)));
    if let Some((status, body)) = proxy.canned.lock().unwrap().as_ref() {
        return (StatusCode::from_u16(*status).unwrap(), body.to_string()).into_response();
    }
    if let Some((_, left)) = proxy.failing.lock().unwrap().as_mut().filter(|(r, _)| route.starts_with(r.as_str())) {
        if *left == 0 {
            return StatusCode::BAD_GATEWAY.into_response();
        }
        *left -= 1;
    }
    if let Some((_, status, body, left)) = proxy.refused.lock().unwrap().iter_mut().find(|r| r.0 == route && r.3 > 0) {
        *left -= 1;
        return (StatusCode::from_u16(*status).unwrap(), body.to_string()).into_response();
    }
    if let Some(gate) = take_if(&proxy.gate, |g| g.route == route) {
        gate.reached.notify_one();
        gate.open.notified().await;
    }
    let before = proxy.before.lock().unwrap().clone();
    if let Some(before) = before {
        before(route.clone()).await;
    }
    let mut headers = parts.headers;
    headers.remove("host");
    headers.remove("content-length");
    let url = format!("{}{}", proxy.target, parts.uri);
    let answer = proxy.http.request(parts.method, url).headers(headers).body(body).send().await.unwrap();
    let status = answer.status();
    let mut bytes = answer.bytes().await.unwrap().to_vec();
    if let Some((_, status, body)) = proxy.changed.lock().unwrap().iter().find(|(r, ..)| *r == route) {
        return (StatusCode::from_u16(*status).unwrap(), body.to_string()).into_response();
    }
    if take_if(&proxy.lose, |r| *r == route).is_some() {
        return StatusCode::BAD_GATEWAY.into_response();
    }
    if let Some(log) = proxy.log.lock().unwrap().as_ref().filter(|_| route == "GET /versions") {
        let after: u64 = query.split('&').find_map(|q| q.strip_prefix("after=")).unwrap().parse().unwrap();
        let mut entries: Vec<_> = log.iter().filter(|e| e.seq > after).collect();
        let mut more = false;
        if let Some(left) = proxy.slow.lock().unwrap().as_mut() {
            if *left == 0 {
                return StatusCode::BAD_GATEWAY.into_response();
            }
            *left -= 1;
            more = entries.len() > 1;
            entries.truncate(1);
        }
        bytes = serde_json::to_vec(&json!({ "entries": entries, "has_more": more })).unwrap();
    }
    if let Some(lie) = proxy.lie.lock().unwrap().as_mut() {
        if let Ok(mut value) = serde_json::from_slice::<Value>(&bytes) {
            lie(&route, &mut value);
            bytes = serde_json::to_vec(&value).unwrap();
        } else if !bytes.is_empty() {
            // A file: shown to the lie as base64.
            let mut value = json!(BASE64_URL_SAFE_NO_PAD.encode(&bytes));
            lie(&route, &mut value);
            bytes = BASE64_URL_SAFE_NO_PAD.decode(value.as_str().unwrap()).unwrap();
        }
    }
    (status, HttpBody::from(bytes)).into_response()
}

pub struct Device {
    pub client: Arc<Client>,
    pub secure: Arc<MemorySecureStore>,
    pub proxy: Arc<Proxy>,
    /// The one that let it in. The platform syncs it between the user's phones.
    pub passkey: Option<Arc<Passkey>>,
    /// Removed with the device.
    _dir: tempfile::TempDir,
    config: Config,
}
impl std::ops::Deref for Device {
    type Target = Arc<Client>;
    fn deref(&self) -> &Arc<Client> {
        &self.client
    }
}
impl Device {
    pub async fn new(server: &TestServer) -> Self {
        Self::make(server, None).await
    }
    /// Only agents have a name.
    pub async fn agent(server: &TestServer, name: &str) -> Self {
        Self::make(server, Some(name.into())).await
    }
    async fn make(server: &TestServer, name: Option<String>) -> Self {
        let (proxy, url) = Proxy::start(&server.url).await;
        let dir = tempfile::tempdir().unwrap();
        let config = Config { data_dir: dir.path().join("data"), server_url: Some(url), name };
        let secure = Arc::new(MemorySecureStore::default());
        let client = Client::open(config.clone(), secure.clone()).unwrap();
        Self { client, secure, proxy, passkey: None, _dir: dir, config }
    }
    /// As after a crash or restart: only the disk and the secure store remain.
    pub fn restart(&mut self) {
        self.client = Client::open(self.config.clone(), self.secure.clone()).unwrap();
    }
    /// The same, and the address and name are not given again.
    pub fn restart_bare(&mut self) {
        let config = Config { server_url: None, name: None, ..self.config.clone() };
        self.client = Client::open(config, self.secure.clone()).unwrap();
    }
    pub fn offline(&self, yes: bool) {
        self.proxy.offline.store(yes, SeqCst);
    }
    pub fn id(&self) -> String {
        self.status().unwrap().me.unwrap().id
    }
    /// The second name is in use after a phone became another one.
    pub fn newest_secret(&self, name: &str) -> Vec<u8> {
        let second = self.secure.get(&format!("{name}2")).unwrap();
        second.or_else(|| self.secure.get(name).unwrap()).unwrap()
    }
    pub fn database(&self) -> Vec<u8> {
        let mut all = Vec::new();
        for f in ["anamnesis.db", "anamnesis.db-wal"] {
            all.extend(std::fs::read(self.config.data_dir.join(f)).unwrap_or_default());
        }
        all
    }
    pub fn open_with(&self, secure: Arc<dyn SecureStore>) -> Result<Arc<Client>> {
        Client::open(self.config.clone(), secure)
    }
    pub fn try_open(&self) -> Result<Arc<Client>> {
        Client::open(self.config.clone(), self.secure.clone())
    }
}

/// When a passkey gives its PRF output.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Prf {
    AtCreation,
    AtSignIn,
    Never,
}
/// As synced by the platform between the user's phones.
pub struct Passkey {
    pub key: SoftPasskey,
    pub output: [u8; 32],
    pub prf: Prf,
}
impl Passkey {
    /// Answers a request to make one.
    pub fn create(server: &TestServer, request: &PasskeyRequest, prf: Prf) -> (Self, String) {
        let (key, credential) = SoftPasskey::register(&start_of(request), &server.url);
        let output = *AccountKey::generate().to_bytes().first_chunk().unwrap();
        let passkey = Self { key, output, prf };
        let answer = if prf == Prf::AtCreation { passkey.with_output(credential) } else { credential.to_string() };
        (passkey, answer)
    }
    /// Answers a request to sign in.
    pub fn sign(&self, request: &PasskeyRequest) -> String {
        let credential = self.key.login(&start_of(request));
        if self.prf == Prf::Never { credential.to_string() } else { self.with_output(credential) }
    }
    fn with_output(&self, mut credential: Value) -> String {
        credential["clientExtensionResults"]["prf"] = json!({ "enabled": true, "results": { "first": BASE64_URL_SAFE_NO_PAD.encode(self.output) } });
        credential.to_string()
    }
}
pub fn start_of(request: &PasskeyRequest) -> PasskeyStart {
    PasskeyStart { ceremony: request.ceremony.clone(), options: serde_json::from_str(&request.options_json).unwrap() }
}

/// As the app does it: asks a second time when it is told to.
pub async fn try_sign_up(server: &TestServer, device: &Device, prf: Prf) -> Result<Passkey> {
    let request = device.begin_sign_up().await?;
    let (passkey, answer) = Passkey::create(server, &request, prf);
    if let PasskeyStep::Confirm(again) = device.finish_sign_up(&request.ceremony, &answer).await? {
        assert_eq!(device.finish_sign_up(&again.ceremony, &passkey.sign(&again)).await?, PasskeyStep::Done);
    }
    Ok(passkey)
}
pub async fn sign_up(server: &TestServer) -> Device {
    let mut device = Device::new(server).await;
    device.passkey = Some(Arc::new(try_sign_up(server, &device, Prf::AtCreation).await.unwrap()));
    assert_eq!(device.state(), State::Ready);
    device
}
pub async fn add_passkey(server: &TestServer, device: &Device, prf: Prf) -> Result<Passkey> {
    let request = device.begin_add_passkey().await?;
    let (passkey, answer) = Passkey::create(server, &request, prf);
    if let PasskeyStep::Confirm(again) = device.finish_add_passkey(&request.ceremony, &answer).await? {
        assert_eq!(device.finish_add_passkey(&again.ceremony, &passkey.sign(&again)).await?, PasskeyStep::Done);
    }
    Ok(passkey)
}
pub async fn sign_in_with(device: &Device, passkey: &Passkey) -> Result<State> {
    let request = device.begin_sign_in().await?;
    device.finish_sign_in(&request.ceremony, &passkey.sign(&request)).await
}
pub async fn sign_in(device: &Device) -> Result<State> {
    sign_in_with(device, device.passkey.as_ref().unwrap()).await
}
/// A phone with the user's passkey that is not in the account yet.
pub async fn phone_of(server: &TestServer, user: &Device) -> Device {
    Device { passkey: user.passkey.clone(), ..Device::new(server).await }
}
/// Another phone of the user, signed in and synced.
pub async fn join(server: &TestServer, user: &Device) -> Device {
    let device = phone_of(server, user).await;
    assert_eq!(sign_in(&device).await.unwrap(), State::Ready);
    device.sync().await.unwrap();
    device
}
/// Everything that "Sign out everywhere else" is for the user, when nothing gets lost.
pub async fn sign_out_others(device: &Device) {
    sign_in(device).await.unwrap();
    assert_eq!(device.check_sign_out_everywhere_else().await.unwrap(), []);
    device.sign_out_everywhere_else().await.unwrap();
}

pub async fn approve(by: &Device, code: &str, grants: &[AgentGrant]) {
    let preview = by.preview_pairing(code).await.unwrap();
    by.approve_pairing(&preview.pairing, grants, None).await.unwrap();
}
pub const GENERAL: [AgentGrant; 1] = [AgentGrant { collection: Collection::General, can_propose: true }];
pub async fn connect(server: &TestServer, by: &Device, name: &str, grants: &[AgentGrant]) -> Device {
    let agent = Device::agent(server, name).await;
    let code = agent.begin_connect().await.unwrap();
    approve(by, &code, grants).await;
    agent.wait_for_approval().await.unwrap();
    agent.confirm_connection(&by.fingerprint().unwrap()).await.unwrap();
    agent
}

// ---- records ----

pub fn term(text: &str) -> Term {
    Term { text: text.into(), language: None, codes: vec![] }
}
pub fn draft(body: Body) -> Draft {
    Draft { collection: Collection::General, source: Source { kind: SourceKind::Myself, person: None, confidence: None }, documents: vec![], note: None, body }
}
pub fn condition(name: &str) -> Draft {
    draft(Body::Condition { value: Condition { name: term(name), status: ConditionStatus::Active, began: None, ended: None, body_site: None, diagnosed_in: None } })
}
pub fn sensitive(name: &str) -> Draft {
    Draft { collection: Collection::Sensitive, ..condition(name) }
}
pub fn course(reason: Option<&str>) -> Draft {
    draft(Body::Course { value: Course { ingredients: vec![term("Ibuprofen")], reasons: reason.into_iter().map(Into::into).collect(), started_by: None, goal: None } })
}
pub fn start(course: &str) -> Draft {
    draft(Body::Regimen {
        value: Regimen {
            course: course.into(),
            change: RegimenChange::Start,
            effective_from: FuzzyDate { start: Some("2026-03-01".into()), end: None, precision: Precision::Day, time_zone: None },
            product: None,
            dose: Some(Quantity { value: "200".into(), unit: "mg".into(), comparator: None }),
            route: None,
            schedule: Some(Schedule { kind: ScheduleKind::Daily { times: vec!["08:00".into()], meals: vec![] }, end: None }),
            instructions: None,
            reason: None,
            because_of: vec![],
            decided_by: Decider::Unknown,
            decided_in: None,
        },
    })
}
pub fn name_of(r: &Record) -> &str {
    match &r.body {
        Body::Condition { value } => &value.name.text,
        _ => panic!("not a condition"),
    }
}
/// Names of all conditions that are facts, sorted.
pub fn names(device: &Client) -> Vec<String> {
    let mut out: Vec<_> = device.list(RecordKind::Condition).unwrap().iter().map(|r| name_of(r).to_owned()).collect();
    out.sort();
    out
}

/// What a user decides about when they look at this version.
pub fn reviewed(r: &Record) -> Reviewed {
    Reviewed { id: r.envelope.id.clone(), version_id: r.envelope.version_id.clone(), edited: None }
}
/// Rejects the waiting proposal of a record.
pub fn reject(device: &Client, id: &str) {
    let waiting = device.proposals().unwrap().into_iter().find(|p| p.proposed.envelope.id == id).unwrap().proposed;
    device.reject(id, &waiting.envelope.version_id).unwrap();
}

// ---- an attacker with one principal's keys ----

/// Uses the secrets of a device or agent without its client, so it can sign anything.
pub struct Rogue {
    pub account: String,
    pub principal: String,
    pub secret: PrincipalSecret,
    pub state: AccountState,
    token: String,
    url: String,
    http: reqwest::Client,
    pub keys: HashMap<String, CollectionKey>,
}
impl Rogue {
    pub async fn new(server: &TestServer, of: &Device) -> Self {
        if of.secure.get("session").unwrap().is_none() {
            of.sync().await.unwrap();
        }
        let secret = of.newest_secret("principal");
        let secret = PrincipalSecret::from_bytes(secret.try_into().unwrap());
        let session: anamnesis_protocol::Session = serde_json::from_slice(&of.secure.get("session").unwrap().unwrap()).unwrap();
        let http = reqwest::Client::builder().no_proxy().build().unwrap();
        let mut rogue = Self {
            account: session.account,
            principal: session.principal.unwrap(),
            secret,
            state: AccountState {
                account: String::new(),
                account_sign_public: String::new(),
                certs: vec![],
                revocations: vec![],
                wrapped_keys: vec![],
                prf_wrap: None,
                passkeys: 1,
                manifest: SignedManifest { manifest: String::new(), signature: String::new() },
            },
            token: session.token,
            url: listens_at(&server.url),
            http,
            keys: HashMap::new(),
        };
        let state = rogue.call("GET", "/account", None).await;
        rogue.state = serde_json::from_value(state).unwrap();
        for w in rogue.state.wrapped_keys.iter().filter(|w| w.principal == rogue.principal && w.purpose != "account") {
            let key = rogue.secret.unwrap_signed_key(&rogue.account, &rogue.state.account_sign_public, w).unwrap();
            rogue.keys.insert(w.purpose.clone(), CollectionKey::from_bytes(key));
        }
        rogue
    }
    pub async fn call(&self, method: &str, path: &str, body: Option<Value>) -> Value {
        let mut request = self.http.request(method.parse().unwrap(), format!("{}/v1{path}", self.url)).bearer_auth(&self.token);
        if let Some(body) = body {
            request = request.json(&body);
        }
        let bytes = request.send().await.unwrap().bytes().await.unwrap();
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    }
    pub async fn log(&self) -> Vec<LogEntry> {
        serde_json::from_value(self.call("GET", "/versions?after=0&limit=1000", None).await["entries"].clone()).unwrap()
    }
    pub async fn push(&self, sealed: &SealedVersion) -> Value {
        self.call("POST", "/versions", Some(json!({ "versions": [sealed] }))).await["results"][0]["outcome"].clone()
    }
    /// A record as this principal could write it, on top of `previous`.
    pub fn record(&self, draft: Draft, previous: Option<&Record>, state: RecordState) -> Record {
        Record {
            envelope: Envelope {
                id: previous.map_or_else(id, |p| p.envelope.id.clone()),
                collection: draft.collection,
                version: previous.map_or(1, |p| p.envelope.version + 1),
                previous: previous.map(|p| p.envelope.version_id.clone()),
                version_id: id(),
                recorded_at: 1_780_000_000_000,
                first_recorded_at: previous.map_or(1_780_000_000_000, |p| p.envelope.first_recorded_at),
                recorded_by: self.principal.clone(),
                source: draft.source,
                state,
                documents: draft.documents,
                note: draft.note,
            },
            body: draft.body,
        }
    }
    pub fn seal(&self, record: &Record, seen: Seen) -> SealedVersion {
        self.seal_as(self.header(record), record, seen)
    }
    /// The header that belongs to this record.
    pub fn header(&self, record: &Record) -> VersionHeader {
        let e = &record.envelope;
        let collection = serde_json::to_value(e.collection).unwrap().as_str().unwrap().to_owned();
        VersionHeader {
            account: self.account.clone(),
            collection,
            record: e.id.clone(),
            version: e.version,
            version_id: e.version_id.clone(),
            previous: e.previous.clone(),
            key_version: 1,
            author: self.principal.clone(),
        }
    }
    /// The signed header may differ from the content.
    pub fn seal_as(&self, header: VersionHeader, record: &Record, seen: Seen) -> SealedVersion {
        self.seal_made(header, record, seen, None)
    }
    /// `made`: as if an import had written it by itself.
    pub fn seal_made(&self, header: VersionHeader, record: &Record, seen: Seen, made: Option<&str>) -> SealedVersion {
        let plain = json!({ "seen_epoch": seen.0, "seen_manifest": seen.1, "seen_seq": seen.2, "seen_hash": seen.3, "record": record, "made": made });
        // Without a grant there is no key: then nobody can read it, and that must not matter.
        let key = self.keys.get(&format!("collection:{}:{}", header.collection, header.key_version)).cloned().unwrap_or_else(CollectionKey::generate);
        crypto::seal_version(header, &key, &self.secret, plain.to_string().as_bytes()).unwrap()
    }
}
/// Epoch, manifest hash, log position and log hash.
pub type Seen = (u64, String, u64, String);
pub fn seen_nothing() -> Seen {
    (0, String::new(), 0, EMPTY.into())
}
pub const EMPTY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";

pub fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
/// A log with correct numbers and hashes: what an evil server can always make.
pub fn chained(items: Vec<LogItem>) -> Vec<LogEntry> {
    let mut hash: Option<String> = None;
    (1..)
        .zip(items)
        .map(|(seq, item)| {
            let next = crypto::chain_hash(hash.as_deref(), &crypto::item_digest(&item).unwrap()).unwrap();
            hash = Some(next.clone());
            LogEntry { seq, hash: next, uploaded_at: 1_790_000_000_000, item }
        })
        .collect()
}
pub fn sealed_of(entry: &LogEntry) -> &SealedVersion {
    match &entry.item {
        LogItem::Version { sealed } => sealed,
        _ => panic!("not a version"),
    }
}
/// Makes the proxy serve this log in place of the server's.
pub fn serve_log(proxy: &Proxy, log: Vec<LogEntry>) {
    *proxy.log.lock().unwrap() = Some(log);
    *proxy.slow.lock().unwrap() = None;
}
/// The same, one entry on each page, until the network fails.
pub fn serve_pages(proxy: &Proxy, log: Vec<LogEntry>, pages: usize) {
    serve_log(proxy, log);
    *proxy.slow.lock().unwrap() = Some(pages);
}
/// A complete account of the attacker's own.
pub struct Impostor {
    pub key: AccountKey,
    pub ring: Vec<(&'static str, CollectionKey)>,
}
impl Impostor {
    pub fn new() -> Self {
        Self { key: AccountKey::generate(), ring: ["general", "sensitive", "wearable_raw"].map(|c| (c, CollectionKey::generate())).into() }
    }
    /// An approval that is consistent in itself, for the keys of a real request.
    pub fn approve(&self, request: &PairingRequest, principal: &str) -> PairingApproval {
        self.approve_as(PrincipalKind::Agent, request, principal)
    }
    pub fn approve_as(&self, kind: PrincipalKind, request: &PairingRequest, principal: &str) -> PairingApproval {
        let account = id();
        let cert = PrincipalCert {
            account: account.clone(),
            principal: principal.into(),
            kind,
            name: request.name.clone(),
            sign_public: request.sign_public.clone(),
            kem_public: request.kem_public.clone(),
            grants: self.ring.iter().map(|(c, _)| Grant { collection: (*c).into(), access: Access::Full }).collect(),
            issued_at: 1_780_000_000_000,
            expires_at: None,
        };
        let cert = self.key.sign_cert(&cert);
        let wrap = |purpose: &str, key: &[u8; 32]| self.key.wrap_key(&account, principal, &request.kem_public, purpose, key).unwrap();
        let mut wrapped_keys = vec![wrap("account", &self.key.to_bytes())];
        wrapped_keys.extend(self.ring.iter().map(|(c, k)| wrap(&format!("collection:{c}:1"), &k.to_bytes())));
        let manifest = self.key.sign_manifest_v1(&Manifest {
            account: account.clone(),
            epoch: 1,
            certs: crypto::cert_hashes(std::slice::from_ref(&cert)),
            revocations: vec![],
            keys: self.ring.iter().map(|(c, k)| ((*c).to_owned(), vec![Some(k.key_id())])).collect(),
            previous: None,
            log_seq: 0,
            log_hash: EMPTY.into(),
            issued_at: 1_780_000_000_000,
        });
        PairingApproval { account_sign_public: self.key.sign_public(), cert, wrapped_keys, manifest }
    }
}
/// The error must say what did not fit, and must not look like a network error.
#[track_caller]
pub fn assert_tampering<T: std::fmt::Debug>(result: Result<T>, why: &str) {
    assert!(matches!(&result, Err(ClientError::Integrity(m)) if m.contains(why)), "expected an integrity error with \"{why}\", got {result:?}");
}
#[track_caller]
pub fn assert_restored<T: std::fmt::Debug>(r: Result<T>) {
    assert!(matches!(r, Err(ClientError::ServerRestored)), "{r:?}");
}
/// As if the thief kept this phone from repairing the account copies.
pub fn no_repair(d: &Device) {
    d.proxy.refuse("POST /account/key-copies", 403, json!({ "code": "not_allowed", "message": "" }), usize::MAX);
}
/// Remembers every answer to this route.
pub fn watch(proxy: &Proxy, route: &'static str) -> Arc<Mutex<Vec<Value>>> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let all = seen.clone();
    proxy.lie(move |r, value| {
        if r == route {
            all.lock().unwrap().push(value.clone());
        }
    });
    seen
}
pub fn attach(a: &Device, title: &str, data: &[u8]) -> Record {
    a.attach_document(title, "letter", Collection::General, vec![FileData { name: "x".into(), media_type: "image/png".into(), data: data.to_vec() }]).unwrap()
}
pub fn blob_of(r: &Record) -> String {
    let Body::Document { value } = &r.body else { panic!("not a document") };
    value.files[0].blob_id.clone()
}
/// What `GET /blobs` lists.
pub async fn on_server(server: &TestServer, by: &Device) -> Vec<String> {
    let list = Rogue::new(server, by).await.call("GET", "/blobs", None).await;
    list["blobs"].as_array().unwrap().iter().map(|b| b["id"].as_str().unwrap().to_owned()).collect()
}
/// What the user's next phone can read.
pub async fn names_on_new_phone(server: &TestServer, user: &Device) -> Vec<String> {
    names(&join(server, user).await.client)
}
