//! The passkey of `DebugPasskeys.swift`: the same seed gives the same key and the same PRF output, as if the passkey had
//! been synced from the first phone to the app in the simulator.

use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD as BASE64};
use p256::ecdsa::{Signature, SigningKey, signature::Signer};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

pub struct Passkey {
    key: SigningKey,
    id: Vec<u8>,
    secret: Vec<u8>,
    origin: String,
    user: String,
}

fn sha256(data: &[u8]) -> Vec<u8> {
    Sha256::digest(data).to_vec()
}
/// For a key of 32 bytes.
fn hmac(key: &[u8], data: &[u8]) -> Vec<u8> {
    let pad = |byte: u8| (0..64).map(|i| key.get(i).copied().unwrap_or(0) ^ byte).collect::<Vec<u8>>();
    sha256(&[pad(0x5c), sha256(&[pad(0x36), data.to_vec()].concat())].concat())
}
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

impl Passkey {
    pub fn new(seed: &str, origin: &str) -> Self {
        let derive = |usage: &str| sha256(format!("anamnesis-debug-passkey/{usage}/{seed}").as_bytes());
        let key = SigningKey::from_slice(&derive("key")).expect("a valid key");
        Self { key, id: derive("id"), secret: derive("prf"), origin: origin.into(), user: String::new() }
    }
    /// The app needs it for its answers, as a synced passkey has it.
    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn register(&mut self, options: &str) -> Result<String, serde_json::Error> {
        let options: Value = serde_json::from_str(options)?;
        self.user = text(&options["user"]["id"]).to_owned();
        let point = self.key.verifying_key().to_sec1_point(false);
        let point = point.as_bytes();
        let cose = [&[0xa5, 1, 2, 3, 0x26, 0x20, 1, 0x21, 0x58, 32], &point[1..33], &[0x22, 0x58, 32], &point[33..]].concat();
        let data = [self.data(text(&options["rp"]["id"]), 0x45), vec![0; 16], vec![0, 32], self.id.clone(), cose].concat();
        let length = u16::try_from(data.len()).expect("short").to_be_bytes();
        let attestation = [&b"\xa3\x63fmt\x64none\x67attStmt\xa0\x68authData\x59"[..], &length, &data].concat();
        let response = json!({
            "clientDataJSON": BASE64.encode(self.client_data("webauthn.create", &options)), "attestationObject": BASE64.encode(attestation), "transports": ["internal"],
        });
        Ok(self.answer(response, &options))
    }

    pub fn sign(&self, options: &str) -> Result<String, serde_json::Error> {
        let options: Value = serde_json::from_str(options)?;
        let (client, data) = (self.client_data("webauthn.get", &options), self.data(text(&options["rpId"]), 0x05));
        let signature: Signature = self.key.sign(&[data.clone(), sha256(&client)].concat());
        let response = json!({
            "clientDataJSON": BASE64.encode(client), "authenticatorData": BASE64.encode(data), "signature": BASE64.encode(signature.to_der().as_bytes()), "userHandle": self.user,
        });
        Ok(self.answer(response, &options))
    }

    fn answer(&self, response: Value, options: &Value) -> String {
        let salt = BASE64.decode(text(&options["extensions"]["prf"]["eval"]["first"])).unwrap_or_default();
        let output = hmac(&self.secret, &sha256(&[b"WebAuthn PRF\0", &salt[..]].concat()));
        let id = BASE64.encode(&self.id);
        json!({
            "id": id, "rawId": id, "type": "public-key", "authenticatorAttachment": "platform", "response": response,
            "clientExtensionResults": { "prf": { "enabled": true, "results": { "first": BASE64.encode(output) } } },
        })
        .to_string()
    }
    fn data(&self, relying_party: &str, flags: u8) -> Vec<u8> {
        [sha256(relying_party.as_bytes()), vec![flags, 0, 0, 0, 0]].concat()
    }
    fn client_data(&self, kind: &str, options: &Value) -> Vec<u8> {
        json!({ "type": kind, "challenge": options["challenge"], "origin": self.origin, "crossOrigin": false }).to_string().into_bytes()
    }
}
