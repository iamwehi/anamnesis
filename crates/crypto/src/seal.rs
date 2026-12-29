//! HPKE with X-Wing, section 4.4.
use crate::{Error, Random, Result, Secret, secret::Rng, sha256};
use hl_schema::{Id, cbor};
use hpke::{Deserializable, Kem, OpModeR, OpModeS, Serializable, aead::ChaCha20Poly1305, kdf::HkdfSha256, kem::XWing};
use zeroize::Zeroizing;

pub const SEALED_LEN: usize = 1120 + 48;
pub const KEM_PK_LEN: usize = 1216;

pub struct KemKey(<XWing as Kem>::PrivateKey);

impl KemKey {
    pub fn from_seed(seed: &Secret) -> Self {
        match <XWing as Kem>::PrivateKey::from_bytes(seed.expose()) {
            Ok(key) => Self(key),
            // The only error is a wrong length, and the type fixes the length.
            Err(_) => unreachable!("an X-Wing seed has 32 bytes"),
        }
    }
    pub fn public(&self) -> Vec<u8> {
        XWing::sk_to_pk(&self.0).to_bytes().to_vec()
    }
}

/// What a sealed key is for. It is bound into the ciphertext.
pub enum Purpose<'a> {
    AccountKey { epoch: u32 },
    VaultKey { vault: &'a Id, epoch: u32 },
    AppKey { vault: &'a Id, epoch: u32, collection: &'a str },
}

impl Purpose<'_> {
    pub fn info(&self) -> &'static str {
        match self {
            Self::AccountKey { .. } => "hl/v1/seal/account-key",
            Self::VaultKey { .. } => "hl/v1/seal/vault-key",
            Self::AppKey { .. } => "hl/v1/seal/app-key",
        }
    }
    pub fn aad(&self, recipient: &[u8]) -> Vec<u8> {
        let to = cbor::bytes(sha256(recipient));
        let epoch = |e: &u32| cbor::uint((*e).into());
        cbor::encode(&match self {
            Self::AccountKey { epoch: e } => cbor::array([epoch(e), to]),
            Self::VaultKey { vault, epoch: e } => cbor::array([cbor::bytes(vault), epoch(e), to]),
            Self::AppKey { vault, epoch: e, collection } => {
                cbor::array([cbor::bytes(vault), epoch(e), cbor::text(*collection), to])
            }
        })
    }
}

pub fn seal(recipient: &[u8], purpose: &Purpose, key: &Secret, random: &mut dyn Random) -> Result<Vec<u8>> {
    let pk = <XWing as Kem>::PublicKey::from_bytes(recipient).map_err(|_| Error::Malformed)?;
    let mut rng = Rng { source: random, failed: false };
    let (enc, ct) = hpke::single_shot_seal_with_rng::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeS::Base,
        &pk,
        purpose.info().as_bytes(),
        key.expose(),
        &purpose.aad(recipient),
        &mut rng,
    )
    .map_err(|_| Error::Malformed)?;
    if rng.failed {
        return Err(Error::Random);
    }
    Ok([enc.to_bytes().as_slice(), &ct].concat())
}

pub fn open(key: &KemKey, purpose: &Purpose, sealed: &[u8]) -> Result<Secret> {
    if sealed.len() != SEALED_LEN {
        return Err(Error::Malformed);
    }
    let (enc, ct) = sealed.split_at(1120);
    let enc = <XWing as Kem>::EncappedKey::from_bytes(enc).map_err(|_| Error::Malformed)?;
    let plain = hpke::single_shot_open::<ChaCha20Poly1305, HkdfSha256, XWing>(
        &OpModeR::Base,
        &key.0,
        &enc,
        purpose.info().as_bytes(),
        ct,
        &purpose.aad(&key.public()),
    )
    .map_err(|_| Error::Decrypt)?;
    Secret::from_slice(&Zeroizing::new(plain))
}
