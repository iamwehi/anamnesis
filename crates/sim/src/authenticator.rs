//! A password manager for tests: passkeys with ES256 and the PRF extension. A clone is another phone with the same
//! synced passkeys.
use aws_lc_rs::{
    digest, hmac,
    rand::SystemRandom,
    signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair},
};
use hl_schema::base64url::{decode, encode};
use serde_json::{Value as Json, json};
use std::sync::Arc;

#[derive(Clone)]
struct Passkey {
    id: Vec<u8>,
    user: String,
    key: Arc<EcdsaKeyPair>,
    prf: [u8; 32],
}

#[derive(Clone)]
pub struct Authenticator {
    passkeys: Vec<Passkey>,
    pub provider: [u8; 16],
    pub origin: String,
    /// What it returns for the PRF extension when a passkey is made, and at a login.
    pub prf: (bool, bool),
}

fn sha(bytes: &[u8]) -> Vec<u8> {
    digest::digest(&digest::SHA256, bytes).as_ref().to_vec()
}
fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    aws_lc_rs::rand::fill(&mut out).expect("random numbers");
    out
}

impl Authenticator {
    pub fn new(provider: u8) -> Self {
        Self { passkeys: vec![], provider: [provider; 16], origin: "http://localhost".into(), prf: (true, true) }
    }

    fn client_data(&self, kind: &str, options: &Json) -> Vec<u8> {
        json!({"type": kind, "challenge": options["challenge"], "origin": self.origin, "crossOrigin": false})
            .to_string()
            .into_bytes()
    }
    /// User present and verified, synced, and `more`.
    fn data(rp: &Json, more: u8, rest: &[u8]) -> Vec<u8> {
        let mut out = sha(rp.as_str().expect("a domain").as_bytes());
        out.push(0b0001_1101 | more);
        out.extend([0; 4]);
        out.extend(rest);
        out
    }
    fn results(&self, passkey: &Passkey, options: &Json, give: bool) -> Json {
        let Some(input) = options.pointer("/extensions/prf/eval/first").and_then(Json::as_str) else {
            return json!({});
        };
        if !give {
            return json!({"prf": {"enabled": true}});
        }
        let salt = sha(&[b"WebAuthn PRF\0", &decode(input).expect("base64")[..]].concat());
        let out = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &passkey.prf), &salt);
        json!({"prf": {"enabled": true, "results": {"first": encode(out.as_ref())}}})
    }

    /// `navigator.credentials.create`. Returns the credential as JSON.
    pub fn create(&mut self, options: &str) -> String {
        let options: Json = serde_json::from_str(options).expect("options");
        assert_eq!(options["authenticatorSelection"]["userVerification"], "required");
        assert_eq!(options["authenticatorSelection"]["residentKey"], "required");
        let key = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).expect("a key");
        let user = options["user"]["id"].as_str().expect("a user").to_owned();
        let passkey = Passkey { id: random::<16>().into(), user, key: key.into(), prf: random() };
        let point = passkey.key.public_key().as_ref();
        // COSE: EC2, ES256, P-256, x, y.
        let mut attested = [&self.provider[..], &[0, 16], &passkey.id, &[0xa5, 1, 2, 3, 0x26, 0x20, 1]].concat();
        attested.extend([&[0x21, 0x58, 32], &point[1..33], &[0x22, 0x58, 32], &point[33..]].concat());
        let data = Self::data(&options["rp"]["id"], 0x40, &attested);
        let mut object = b"\xa3cfmtdnonegattStmt\xa0hauthData\x58".to_vec();
        object.push(data.len() as u8);
        object.extend(&data);
        let answer = json!({
            "id": encode(&passkey.id), "rawId": encode(&passkey.id), "type": "public-key",
            "response": {
                "clientDataJSON": encode(&self.client_data("webauthn.create", &options)),
                "attestationObject": encode(&object),
            },
            "clientExtensionResults": self.results(&passkey, &options, self.prf.0),
        });
        self.passkeys.push(passkey);
        answer.to_string()
    }

    /// `navigator.credentials.get`, with the newest passkey that fits.
    pub fn get(&self, options: &str) -> Option<String> {
        let options: Json = serde_json::from_str(options).expect("options");
        assert_eq!(options["userVerification"], "required");
        let allowed = options["allowCredentials"].as_array().cloned().unwrap_or_default();
        let fits = |p: &&Passkey| allowed.is_empty() || allowed.iter().any(|c| c["id"] == encode(&p.id));
        let passkey = self.passkeys.iter().rev().find(fits)?;
        let data = Self::data(&options["rpId"], 0, &[]);
        let client = self.client_data("webauthn.get", &options);
        let message = [&data[..], &sha(&client)].concat();
        let signature = passkey.key.sign(&SystemRandom::new(), &message).expect("a signature");
        Some(
            json!({
                "id": encode(&passkey.id), "rawId": encode(&passkey.id), "type": "public-key",
                "response": {
                    "clientDataJSON": encode(&client),
                    "authenticatorData": encode(&data),
                    "signature": encode(signature.as_ref()),
                    "userHandle": passkey.user,
                },
                "clientExtensionResults": self.results(passkey, &options, self.prf.1),
            })
            .to_string(),
        )
    }
}
