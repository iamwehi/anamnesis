//! A small client that plays the app's part.
use anamnesis_crypto::*;
use anamnesis_protocol::*;
use anamnesis_server::test_support::TestServer;
use reqwest::{Method, StatusCode};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};

pub fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
pub fn zero_hash() -> String {
    "A".repeat(43)
}
/// Well formed, and the hash of nothing.
pub fn wrong_hash() -> String {
    "B".repeat(42) + "A"
}

#[derive(Clone)]
pub struct Http {
    pub url: String,
    pub client: reqwest::Client,
}
#[derive(Debug)]
pub struct Reply {
    pub status: StatusCode,
    pub body: Value,
}
impl Reply {
    #[track_caller]
    pub fn ok<T: DeserializeOwned>(self) -> T {
        assert!(self.status.is_success(), "{} {}", self.status, self.body);
        serde_json::from_value(self.body).expect("the promised reply type")
    }
    #[track_caller]
    pub fn fails(&self, status: u16, code: &str) {
        assert_eq!(
            (self.status.as_u16(), self.body["code"].as_str()),
            (status, Some(code)),
            "{}",
            self.body
        );
    }
}
impl Http {
    pub fn new(server: &TestServer) -> Self {
        Self {
            url: format!("{}/v1", server.url),
            client: reqwest::Client::new(),
        }
    }
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        token: &str,
        body: Option<&impl Serialize>,
    ) -> Reply {
        let mut request = self.client.request(method, format!("{}{path}", self.url));
        if !token.is_empty() {
            request = request.bearer_auth(token);
        }
        if let Some(body) = body {
            request = request.json(body);
        }
        let response = request.send().await.expect("a response");
        let status = response.status();
        let bytes = response.bytes().await.expect("a body");
        Reply {
            status,
            body: serde_json::from_slice(&bytes).unwrap_or(Value::Null),
        }
    }
    pub async fn get(&self, path: &str, token: &str) -> Reply {
        self.send(Method::GET, path, token, None::<&()>).await
    }
    pub async fn delete(&self, path: &str, token: &str) -> Reply {
        self.send(Method::DELETE, path, token, None::<&()>).await
    }
    pub async fn post(&self, path: &str, token: &str, body: &impl Serialize) -> Reply {
        self.send(Method::POST, path, token, Some(body)).await
    }
    pub async fn login(&self, principal: &str, secret: &PrincipalSecret) -> Reply {
        let challenge: Challenge = self.post("/auth/challenge", "", &()).await.ok();
        let signature = secret.sign_challenge(&challenge.challenge).unwrap();
        let login = KeyLogin {
            challenge_id: challenge.challenge_id,
            principal: principal.into(),
            signature,
        };
        self.post("/auth/key", "", &login).await
    }
    pub async fn push(&self, token: &str, versions: Vec<SealedVersion>) -> Vec<PushOutcome> {
        let reply: PushResponse = self
            .post("/versions", token, &PushRequest { versions })
            .await
            .ok();
        reply.results.into_iter().map(|r| r.outcome).collect()
    }
    pub async fn push_one(&self, token: &str, version: &SealedVersion) -> PushOutcome {
        self.push(token, vec![version.clone()]).await.remove(0)
    }
    pub async fn pull(&self, token: &str, after: u64) -> PullResponse {
        self.get(&format!("/versions?after={after}"), token)
            .await
            .ok()
    }
}

pub struct Principal {
    pub id: String,
    pub secret: PrincipalSecret,
    pub token: String,
}
impl Principal {
    pub fn new() -> Self {
        Self {
            id: id(),
            secret: PrincipalSecret::generate(),
            token: String::new(),
        }
    }
}

pub struct Account {
    pub http: Http,
    pub id: String,
    pub key: AccountKey,
    /// From passkey sign-up. Lasts 5 minutes.
    pub passkey_token: String,
    /// Its passkey.
    pub credential_id: String,
    pub device: Principal,
    pub certs: Vec<SignedCert>,
    pub revocations: Vec<SignedRevocation>,
    /// All versions of each key, oldest first.
    pub keys: BTreeMap<String, Vec<CollectionKey>>,
    /// Names and versions of the keys that nobody can open.
    pub lost: BTreeSet<(String, usize)>,
    /// The manifest that the server holds.
    pub current: Option<SignedManifest>,
}

pub fn grant(collection: &str, access: Access) -> Grant {
    Grant {
        collection: collection.into(),
        access,
    }
}
pub fn cert(
    account: &str,
    principal: &Principal,
    kind: PrincipalKind,
    grants: Vec<Grant>,
) -> PrincipalCert {
    PrincipalCert {
        account: account.into(),
        principal: principal.id.clone(),
        kind,
        name: match kind {
            PrincipalKind::Agent => "Test".into(),
            PrincipalKind::Device => String::new(),
        },
        sign_public: principal.secret.sign_public(),
        kem_public: principal.secret.kem_public(),
        grants,
        issued_at: 1,
        expires_at: None,
    }
}

impl Account {
    pub async fn create(server: &TestServer) -> Self {
        let (mut account, setup) = Self::prepare(server).await;
        account.set_up(&setup).await.ok::<AccountState>();
        account.current = Some(setup.manifest);
        let device = &mut account.device;
        let session: Session = account.http.login(&device.id, &device.secret).await.ok();
        assert_eq!(
            (&session.account, session.principal.as_ref()),
            (&account.id, Some(&device.id))
        );
        device.token = session.token;
        account
    }

    /// Everything up to the `PUT /account` request.
    pub async fn prepare(server: &TestServer) -> (Self, AccountSetup) {
        Self::prepare_for(server, server.passkey_session().await).await
    }
    pub async fn prepare_for(server: &TestServer, session: Session) -> (Self, AccountSetup) {
        let mut account = Self {
            credential_id: server.credential_id(&session).await,
            http: Http::new(server),
            id: session.account,
            key: AccountKey::generate(),
            passkey_token: session.token,
            device: Principal::new(),
            certs: vec![],
            revocations: vec![],
            keys: ["general", "sensitive"]
                .map(|c| (c.to_owned(), vec![CollectionKey::generate()]))
                .into(),
            lost: BTreeSet::new(),
            current: None,
        };
        account.certs = vec![account.key.sign_cert(&cert(
            &account.id,
            &account.device,
            PrincipalKind::Device,
            vec![],
        ))];
        let mut wrapped_keys = vec![account.copy("general"), account.copy("sensitive")];
        wrapped_keys.extend(account.wraps_for(&account.device, &["general", "sensitive"]));
        let key = account.key.to_bytes();
        let device = &account.device;
        wrapped_keys.push(
            account
                .key
                .wrap_key(
                    &account.id,
                    &device.id,
                    &device.secret.kem_public(),
                    "account",
                    &key,
                )
                .unwrap(),
        );
        let setup = AccountSetup {
            account_sign_public: account.key.sign_public(),
            certs: account.certs.clone(),
            wrapped_keys,
            prf_wrap: prf(&account.id, &account.credential_id, 1, &account.key),
            manifest: account.key.sign_manifest_v1(&account.next_manifest()),
        };
        (account, setup)
    }
    pub async fn set_up(&self, setup: &AccountSetup) -> Reply {
        self.http
            .send(Method::PUT, "/account", &self.passkey_token, Some(setup))
            .await
    }

    fn purpose(&self, collection: &str) -> String {
        format!("collection:{collection}:{}", self.keys[collection].len())
    }
    fn key_bytes(&self, collection: &str) -> [u8; 32] {
        self.keys[collection].last().unwrap().to_bytes()
    }
    /// The account copy of a collection's current key.
    pub fn copy(&self, collection: &str) -> WrappedKey {
        self.key
            .wrap_collection_key(
                &self.id,
                &self.purpose(collection),
                &self.key_bytes(collection),
            )
            .unwrap()
    }
    pub fn wraps_for(&self, principal: &Principal, collections: &[&str]) -> Vec<WrappedKey> {
        let wrap = |name: &&str| {
            let kem = principal.secret.kem_public();
            self.key
                .wrap_key(
                    &self.id,
                    &principal.id,
                    &kem,
                    &self.purpose(name),
                    &self.key_bytes(name),
                )
                .unwrap()
        };
        collections.iter().map(wrap).collect()
    }
    /// The manifest that follows the current one, for the state in `self`.
    pub fn next_manifest(&self) -> Manifest {
        let current = self
            .current
            .as_ref()
            .map(|m| verify_signed_manifest(&self.key.sign_public(), m).unwrap());
        let (epoch, log_seq, log_hash) =
            current.map_or((0, 0, zero_hash()), |m| (m.epoch, m.log_seq, m.log_hash));
        Manifest {
            account: self.id.clone(),
            epoch: epoch + 1,
            certs: cert_hashes(&self.certs),
            revocations: revocation_hashes(&self.revocations),
            keys: self
                .keys
                .iter()
                .map(|(name, keys)| (name.clone(), key_ids(name, keys, &self.lost)))
                .collect(),
            previous: self.current.as_ref().map(manifest_hash),
            log_seq,
            log_hash,
            issued_at: 1,
        }
    }
    /// To rotate, push to `keys` first.
    pub fn next_update(
        &self,
        certs: Vec<SignedCert>,
        revocations: Vec<SignedRevocation>,
        wrapped_keys: Vec<WrappedKey>,
    ) -> AccountUpdate {
        let manifest = Manifest {
            certs: cert_hashes(&[self.certs.clone(), certs.clone()].concat()),
            revocations: revocation_hashes(
                &[self.revocations.clone(), revocations.clone()].concat(),
            ),
            ..self.next_manifest()
        };
        let manifest = self.key.sign_manifest_v1(&manifest);
        AccountUpdate {
            certs,
            revocations,
            wrapped_keys,
            manifest,
        }
    }
    pub async fn send(&self, update: &AccountUpdate) -> Reply {
        self.http
            .post("/account/update", &self.device.token, update)
            .await
    }
    /// Sends an update that must succeed and follows it.
    pub async fn apply(&mut self, update: AccountUpdate) -> AccountState {
        let state = self.send(&update).await.ok();
        self.certs.extend(update.certs);
        self.revocations.extend(update.revocations);
        self.current = Some(update.manifest);
        state
    }

    /// Adds an agent with the device's session, or a device with the passkey's, and signs it in.
    pub async fn add(&mut self, kind: PrincipalKind, grants: Vec<Grant>) -> Principal {
        let mut added = Principal::new();
        let names: Vec<&str> = grants.iter().map(|g| g.collection.as_str()).collect();
        let keys = self.wraps_for(&added, &names);
        let signed = self
            .key
            .sign_cert(&cert(&self.id, &added, kind, grants.clone()));
        let update = self.next_update(vec![signed], vec![], keys);
        match kind {
            PrincipalKind::Agent => drop(self.apply(update).await),
            PrincipalKind::Device => self.enrol(update).await,
        }
        added.token = self
            .http
            .login(&added.id, &added.secret)
            .await
            .ok::<Session>()
            .token;
        added
    }
    /// Sends an update with the passkey session, and follows it.
    pub async fn enrol(&mut self, update: AccountUpdate) {
        self.http
            .post("/account/update", &self.passkey_token, &update)
            .await
            .ok::<AccountState>();
        self.certs.extend(update.certs);
        self.current = Some(update.manifest);
    }
    /// For a principal that has written nothing.
    pub fn revocation(&self, principal: &str) -> SignedRevocation {
        self.revocation_at(principal, (0, zero_hash()))
    }
    pub fn revocation_at(&self, principal: &str, position: (u64, String)) -> SignedRevocation {
        self.key.sign_revocation(&Revocation {
            account: self.id.clone(),
            principal: principal.into(),
            revoked_at: 1,
            log_seq: position.0,
            log_hash: position.1,
        })
    }
    /// The end of the log.
    pub async fn head(&self) -> (u64, String) {
        let entries = self.http.pull(&self.device.token, 0).await.entries;
        entries
            .last()
            .map_or((0, zero_hash()), |e| (e.seq, e.hash.clone()))
    }
    pub async fn revoke(&mut self, principal: &str) {
        let revocation = self.revocation_at(principal, self.head().await);
        self.apply(self.next_update(vec![], vec![revocation], vec![]))
            .await;
    }
    pub async fn rotate(&mut self, collection: &str) -> AccountState {
        self.keys
            .get_mut(collection)
            .unwrap()
            .push(CollectionKey::generate());
        let mut keys = self.wraps_for(&self.device, &[collection]);
        keys.push(self.copy(collection));
        self.apply(self.next_update(vec![], vec![], keys)).await
    }

    /// The version that follows `previous`, or the first one of a new record.
    pub fn version(
        &self,
        author: &Principal,
        collection: &str,
        previous: Option<&SealedVersion>,
    ) -> SealedVersion {
        self.version_with(author, collection, previous, |_| {})
    }
    pub fn version_with(
        &self,
        author: &Principal,
        collection: &str,
        previous: Option<&SealedVersion>,
        change: impl FnOnce(&mut VersionHeader),
    ) -> SealedVersion {
        let mut header = VersionHeader {
            account: self.id.clone(),
            collection: collection.into(),
            record: previous.map_or_else(id, |p| p.record.clone()),
            version: previous.map_or(1, |p| p.version + 1),
            version_id: id(),
            previous: previous.map(|p| p.version_id.clone()),
            key_version: self.keys[collection].len() as u32,
            author: author.id.clone(),
        };
        change(&mut header);
        seal_version(
            header,
            self.keys[collection].last().unwrap(),
            &author.secret,
            b"{\"test\":true}",
        )
        .unwrap()
    }
    pub fn tombstone(&self, author: &Principal, version: &SealedVersion) -> Tombstone {
        sign_tombstone(
            &self.id,
            &version.collection,
            &version.record,
            &author.id,
            &author.secret,
        )
    }
}

/// As a manifest lists them.
pub fn key_ids(
    name: &str,
    keys: &[CollectionKey],
    lost: &BTreeSet<(String, usize)>,
) -> Vec<Option<B64>> {
    let id = |(index, key): (usize, &CollectionKey)| {
        (!lost.contains(&(name.to_owned(), index + 1))).then(|| key.key_id())
    };
    keys.iter().enumerate().map(id).collect()
}

pub fn prf(account: &str, credential_id: &str, epoch: u64, key: &AccountKey) -> PrfWrap {
    prf_wrap(account, credential_id, &[9; 32], epoch, key).unwrap()
}

/// A key that is well formed on the outside, which is all the server can check.
pub fn fake_key(principal: &str, purpose: &str) -> WrappedKey {
    WrappedKey {
        principal: principal.into(),
        purpose: purpose.into(),
        sealed: "A".repeat(108),
    }
}

/// Recomputes the whole chain, as a device does.
#[track_caller]
pub fn check_chain(entries: &[LogEntry]) {
    let mut previous: Option<String> = None;
    for (index, entry) in entries.iter().enumerate() {
        assert_eq!(entry.seq, index as u64 + 1, "the sequence has no gaps");
        let hash = chain_hash(previous.as_deref(), &item_digest(&entry.item).unwrap()).unwrap();
        assert_eq!(hash, entry.hash);
        previous = Some(hash);
    }
}

#[track_caller]
pub fn refused(outcome: &PushOutcome, expected: &str) {
    assert_eq!(
        outcome,
        &PushOutcome::Refused {
            reason: expected.into()
        }
    );
}

pub async fn put(http: &Http, token: &str, blob: &str, collection: &str, data: Vec<u8>) -> Reply {
    let url = format!(
        "{}/blobs/{blob}?collection={collection}&key_version=1",
        http.url
    );
    let response = http
        .client
        .put(url)
        .bearer_auth(token)
        .body(data)
        .send()
        .await
        .unwrap();
    Reply {
        status: response.status(),
        body: response.json().await.unwrap_or_default(),
    }
}
