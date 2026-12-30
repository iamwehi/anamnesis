//! Request signatures, section 8.2.
use crate::{
    Hash, Result, label, sha256,
    sign::{self, Sig, SignKey, SignPk},
};

pub struct Request<'a> {
    pub method: &'a str,
    /// Path and query, as sent.
    pub path: &'a str,
    pub body: &'a [u8],
    pub time: u64,
    pub nonce: [u8; 16],
}

impl Request<'_> {
    fn message(&self) -> Vec<u8> {
        self.message_with(&sha256(self.body))
    }
    fn message_with(&self, body: &Hash) -> Vec<u8> {
        let (method, path) = (self.method.as_bytes(), self.path.as_bytes());
        let parts: [&[u8]; 7] = [method, &[0], path, &[0], body, &self.time.to_be_bytes(), &self.nonce];
        label("hl/v1/request", &parts)
    }
    pub fn sign(&self, key: &SignKey) -> Sig {
        key.sign(&self.message())
    }
    pub fn verify(&self, key: &SignPk, signature: &Sig) -> Result<()> {
        sign::verify(key, &self.message(), signature)
    }
    /// Before the body arrives, with the hash that it is said to have.
    pub fn verify_before_body(&self, body: &Hash, key: &SignPk, signature: &Sig) -> Result<()> {
        sign::verify(key, &self.message_with(body), signature)
    }
}

/// Signed once by the key of a passkey: this is its account. A phone that signs in checks it, because the server could
/// otherwise answer with an account that it made itself.
#[cfg(feature = "keys")]
pub fn prove_passkey(passkey: &SignKey, account: &Hash) -> Sig {
    passkey.sign(&label("hl/v1/passkey", &[account]))
}
pub fn check_passkey(passkey: &SignPk, account: &Hash, proof: &Sig) -> Result<()> {
    sign::verify(passkey, &label("hl/v1/passkey", &[account]), proof)
}
