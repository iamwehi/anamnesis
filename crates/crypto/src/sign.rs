use crate::{Error, Result};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

pub type SignPk = [u8; 32];
pub type Sig = [u8; 64];

/// An Ed25519 key. `ed25519-dalek` erases it on drop.
pub struct SignKey(SigningKey);

impl SignKey {
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(seed))
    }
    pub fn public(&self) -> SignPk {
        self.0.verifying_key().to_bytes()
    }
    pub fn sign(&self, message: &[u8]) -> Sig {
        self.0.sign(message).to_bytes()
    }
}

/// Strict verification: refuses weak keys and signatures with more than one valid form.
pub fn verify(key: &SignPk, message: &[u8], signature: &Sig) -> Result<()> {
    VerifyingKey::from_bytes(key)
        .and_then(|k| k.verify_strict(message, &Signature::from_bytes(signature)))
        .map_err(|_| Error::Signature)
}
