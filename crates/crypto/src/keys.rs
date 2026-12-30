//! Key derivation, section 4.3.
use crate::{Error, Hash, Random, Result, Secret, h, label, seal::KemKey, sha256, sign::SignKey};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use hl_schema::{Id, cbor};

pub fn kdf(ikm: &[u8], salt: &[u8], info: &[u8]) -> Secret {
    let mut out = [0; 32];
    // 32 bytes is always a valid length for HKDF-SHA-256, the only way `expand` can fail.
    let valid = hkdf::Hkdf::<sha2::Sha256>::new(Some(salt), ikm).expand(info, &mut out).is_ok();
    debug_assert!(valid);
    let secret = Secret::new(out);
    zeroize::Zeroize::zeroize(&mut out);
    secret
}

/// The two keys of a device, passkey or recovery file.
pub struct Unlocker {
    pub kem: KemKey,
    pub sign: SignKey,
}

pub fn unlocker(secret: &Secret) -> Unlocker {
    Unlocker {
        kem: KemKey::from_seed(&kdf(secret.expose(), b"", b"hl/v1/unlocker/kem")),
        sign: SignKey::from_seed(kdf(secret.expose(), b"", b"hl/v1/unlocker/sign").expose()),
    }
}

pub fn account_kem(account_key: &Secret) -> KemKey {
    KemKey::from_seed(&kdf(account_key.expose(), b"", b"hl/v1/account/kem"))
}

pub fn collection_key(vault_key: &Secret, vault: &Id, collection: &str, epoch: u32) -> Secret {
    let info = label("hl/v1/collection", &[collection.as_bytes(), &[0], &epoch.to_be_bytes()]);
    kdf(vault_key.expose(), vault, &info)
}

pub fn key_id(collection_key: &Secret) -> Hash {
    h("hl/v1/key-id", collection_key.expose())
}

pub fn vault_chain_key(vault_key: &Secret, vault: &Id) -> Secret {
    kdf(vault_key.expose(), vault, b"hl/v1/vault/chain")
}
/// Published with every new vault key, so that a member cannot give two keys to two people.
pub fn vault_key_commit(vault_key: &Secret, vault: &Id) -> Hash {
    sha256(&label("hl/v1/vault/commit", &[vault, vault_key.expose()]))
}
pub fn account_chain_key(account_key: &Secret) -> Secret {
    kdf(account_key.expose(), b"", b"hl/v1/account/chain")
}

/// The input every passkey is asked to evaluate.
pub fn prf_input() -> Hash {
    sha256(b"hl/v1/prf")
}

pub fn pairing_key(secret: &Secret, pairing: &Id) -> Secret {
    kdf(secret.expose(), pairing, b"hl/v1/pairing")
}

pub fn timer_id(vault_key: &Secret, vault: &Id, slot: &str) -> Id {
    let key = kdf(vault_key.expose(), vault, &label("hl/v1/timer", &[slot.as_bytes()]));
    let mut id = [0; 16];
    id.copy_from_slice(&key.expose()[..16]);
    id
}
pub fn timer_cancel(vault_key: &Secret, vault: &Id, slot: &str) -> Secret {
    kdf(vault_key.expose(), vault, &label("hl/v1/timer-cancel", &[slot.as_bytes()]))
}

/// A fresh 24-byte nonce, then XChaCha20-Poly1305.
pub fn encrypt(key: &Secret, plaintext: &[u8], aad: &[u8], random: &mut dyn Random) -> Result<Vec<u8>> {
    let mut nonce = [0; 24];
    random.fill(&mut nonce)?;
    encrypt_with(key, &nonce, plaintext, aad)
}

pub(crate) fn encrypt_with(key: &Secret, nonce: &[u8; 24], msg: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let sealed = XChaCha20Poly1305::new(key.expose().into())
        .encrypt(nonce.into(), Payload { msg, aad })
        .map_err(|_| Error::TooLarge)?;
    Ok([nonce.as_slice(), &sealed].concat())
}

pub fn decrypt(key: &Secret, data: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    let (nonce, msg) = data.split_first_chunk::<24>().ok_or(Error::Decrypt)?;
    XChaCha20Poly1305::new(key.expose().into()).decrypt(nonce.into(), Payload { msg, aad }).map_err(|_| Error::Decrypt)
}

fn chain_aad(id: &[u8], epoch: u32) -> Vec<u8> {
    cbor::encode(&cbor::array([cbor::bytes(id), cbor::uint(epoch.into())]))
}

/// The previous epoch's key under the new one. `chain_key` is derived from the new key, `id` is the account or vault.
pub fn chain(chain_key: &Secret, id: &[u8], epoch: u32, previous: &Secret, random: &mut dyn Random) -> Result<Vec<u8>> {
    encrypt(chain_key, previous.expose(), &chain_aad(id, epoch), random)
}
pub fn open_chain(chain_key: &Secret, id: &[u8], epoch: u32, sealed: &[u8]) -> Result<Secret> {
    let plain = zeroize::Zeroizing::new(decrypt(chain_key, sealed, &chain_aad(id, epoch))?);
    Secret::from_slice(&plain)
}
