//! Keys, sealing and signing for Anamnesis.
//!
//! No primitive is written here. The crate composes Ed25519 (`ed25519-dalek`, strict verification),
//! HPKE (`hpke`), XChaCha20-Poly1305 (`chacha20poly1305`), HKDF-SHA256 (`hkdf`) and BIP-39 (`bip39`).
//! All randomness comes from the operating system; a failure of that source panics.
//!
//! # Unambiguous encoding
//!
//! Everything that is signed, authenticated or hashed is first written as
//! `enc(label, f1, f2, ...)`: the label and then each field, every one as a 4-byte big-endian length
//! followed by its bytes. A label fixes the number, order and type of its fields, so two different
//! inputs never share an encoding.
//!
//! - text and IDs: UTF-8 bytes
//! - `u32`: 4 bytes, big-endian
//! - optional ID: one byte `00` for none, or `01` followed by the ID
//! - keys, hashes and ciphertext: raw bytes, not base64url
//!
//! # Signatures
//!
//! Ed25519 over `enc(label, ...)`. The label separates the domains:
//!
//! | Label | Fields |
//! | --- | --- |
//! | `anamnesis/v1/sig/cert` | exact JSON text |
//! | `anamnesis/v1/sig/revocation` | exact JSON text |
//! | `anamnesis/v1/sig/manifest` | exact JSON text |
//! | `anamnesis/v1/sig/version` | the version fields below, SHA-256 of the ciphertext bytes |
//! | `anamnesis/v1/sig/tombstone` | account, collection, record, author |
//! | `anamnesis/v1/sig/login` | challenge bytes |
//! | `anamnesis/v1/sig/replace-key` | account, old account public key, new account public key, SHA-256 of the new manifest text |
//! | `anamnesis/v1/sig/wrapped-key` | account, principal, purpose, the 80 bytes `enc \|\| ct` |
//!
//! The *version fields* are: format byte, account, collection, record, version, version ID, previous,
//! key version, author. The signature covers a hash of the ciphertext, not the ciphertext, so a
//! purged version still proves its header and author ([`verify_purged`]).
//!
//! The cert, revocation and previous-manifest hashes in a `Manifest`, and `seen_manifest`, are plain
//! SHA-256 of the exact JSON text, without a label: each has its own field, and a signature covers it.
//!
//! # Sealed formats
//!
//! Every format starts with a format byte. Unknown values are refused.
//!
//! | What | Bytes | Associated data |
//! | --- | --- | --- |
//! | Version | `01`, nonce (24), XChaCha20-Poly1305 of the padded text | `enc("anamnesis/v1/record", version fields)` |
//! | Blob | `01`, nonce (24), same | `enc("anamnesis/v1/blob", format byte, account, blob)` |
//! | `PrfWrap` | `01`, nonce (24), ciphertext (48) | `enc("anamnesis/v1/prf-wrap", account, credential ID text)` |
//! | `WrappedKey`, signed | `02`, HPKE encapsulated key (32), ciphertext (48), account-key signature (64) | HPKE `info` = `enc("anamnesis/v1/hpke-wrap", account, principal, purpose)` |
//! | `WrappedKey`, self-wrapped | `03`, nonce (24), ciphertext (48) | `enc("anamnesis/v1/self-wrap", account, principal, purpose)` |
//! | `WrappedKey`, account copy of a collection key | `04`, nonce (24), ciphertext (48) | `enc("anamnesis/v1/account-wrap", account, "account", purpose)` |
//!
//! HPKE is base mode with DHKEM(X25519, HKDF-SHA256), HKDF-SHA256 and ChaCha20-Poly1305.
//!
//! HPKE alone does not show who sealed a key, and the server knows every public key. So there is no
//! unsigned form: use [`AccountKey::wrap_key`] with [`PrincipalSecret::unwrap_signed_key`], and
//! [`PrincipalSecret::self_wrap_key`] for the account key sealed to the recovery key.
//! [`AccountKey::wrap_collection_key`] makes the copy that a holder of the account key opens. The last
//! two are symmetric, so only a holder of the secret can make them. Format `01` was
//! the unsigned form; it was never released and is refused.
//!
//! # Derived keys
//!
//! HKDF-SHA256 with no salt. `info` is one of: `anamnesis/v1/key/account-sign`,
//! `anamnesis/v1/key/record`, `anamnesis/v1/key/blob`, `anamnesis/v1/key/recovery-sign`,
//! `anamnesis/v1/key/recovery-kem`, `anamnesis/v1/key/self-wrap`, `anamnesis/v1/key/account-wrap`,
//! `anamnesis/v1/key/id` (the public ID of a collection key), or
//! `enc("anamnesis/v1/key/prf-wrap", account, credential ID text)`.
//!
//! # Padding
//!
//! The padded text is the real length (4 bytes, big-endian), the data, then zeros. It is all
//! encrypted and authenticated. Sizes below are of the whole sealed value, so the overhead is
//! included and the largest blob is exactly 64 MiB.
//!
//! - **Versions:** 1 KiB, then powers of two up to 64 KiB, then multiples of 64 KiB.
//! - **Blobs:** 64 KiB, then eight equal steps per doubling, so at most 12.5% is added.
//! - Both stop at 64 MiB. [`MAX_PLAINTEXT`] is the largest input.
use anamnesis_protocol::*;
use base64::{Engine, prelude::BASE64_URL_SAFE_NO_PAD};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305, XNonce,
    aead::{Aead, Payload},
};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use hpke::{Deserializable, Kem as _, OpModeR, OpModeS, Serializable};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use zeroize::{Zeroize, ZeroizeOnDrop, Zeroizing};

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("could not decrypt")]
    Decrypt,
    #[error("bad signature")]
    Signature,
    #[error("invalid key or encoding")]
    Invalid,
    #[error("wrong recovery key")]
    Recovery,
    #[error("the account state does not follow the last one seen")]
    History,
}
type R<T> = Result<T, CryptoError>;

type Kem = hpke::kem::X25519HkdfSha256;
type Kdf = hpke::kdf::HkdfSha256;
type HpkeAead = hpke::aead::ChaCha20Poly1305;
type KemPrivate = <Kem as hpke::Kem>::PrivateKey;
type KemPublic = <Kem as hpke::Kem>::PublicKey;
type KemEncapped = <Kem as hpke::Kem>::EncappedKey;

const FORMAT: u8 = 1;
const FORMAT_SIGNED: u8 = 2;
const FORMAT_SELF: u8 = 3;
const FORMAT_ACCOUNT: u8 = 4;
const NONCE: usize = 24;
const TAG: usize = 16;
const LEN: usize = 4;
/// Format byte, nonce, tag and length field of a padded value.
const OVERHEAD: usize = 1 + NONCE + TAG + LEN;
/// `enc || ct` of a wrapped 32-byte key.
const HPKE_KEY: usize = 32 + 32 + TAG;
const MAX_SEALED: usize = 64 << 20;
/// Largest record or blob that can be sealed.
pub const MAX_PLAINTEXT: usize = MAX_SEALED - OVERHEAD;
/// `WrappedKey::principal` of a collection key encrypted under the account key. No real principal may
/// have this ID.
pub const ACCOUNT_PRINCIPAL: &str = "account";
/// Length of the server lookup prefix of a pairing code, counted without hyphens.
pub const PAIRING_PREFIX_LEN: usize = 6;

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Root secret. The account signing key is derived from it with HKDF.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct AccountKey(pub(crate) [u8; 32]);
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct CollectionKey(pub(crate) [u8; 32]);
/// Ed25519 and X25519 secrets of one device, agent or recovery key.
#[derive(Clone, Zeroize, ZeroizeOnDrop)]
pub struct PrincipalSecret {
    pub(crate) sign: [u8; 32],
    pub(crate) kem: [u8; 32],
}

macro_rules! redacted_debug { ($($t:ident),*) => {$(
    impl std::fmt::Debug for $t {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str(concat!(stringify!($t), "(redacted)")) }
    }
)*}}
redacted_debug!(AccountKey, CollectionKey, PrincipalSecret);

// ---- helpers ----

fn random<const N: usize>() -> [u8; N] {
    let mut out = [0; N];
    getrandom::fill(&mut out).expect("the operating system random source failed");
    out
}

fn b64(bytes: &[u8]) -> B64 {
    BASE64_URL_SAFE_NO_PAD.encode(bytes)
}

fn unb64(text: &str) -> R<Vec<u8>> {
    BASE64_URL_SAFE_NO_PAD.decode(text).map_err(|_| CryptoError::Invalid)
}

fn unb64_array<const N: usize>(text: &str) -> R<[u8; N]> {
    unb64(text)?.try_into().map_err(|_| CryptoError::Invalid)
}

/// See "Unambiguous encoding" in the crate docs.
fn encode(label: &str, fields: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + label.len() + fields.iter().map(|f| 4 + f.len()).sum::<usize>());
    for field in std::iter::once(&label.as_bytes()).chain(fields) {
        let len = u32::try_from(field.len()).expect("no field reaches 4 GiB");
        out.extend_from_slice(&len.to_be_bytes());
        out.extend_from_slice(field);
    }
    out
}

fn derive(secret: &[u8], info: &[u8]) -> Zeroizing<[u8; 32]> {
    let mut out = Zeroizing::new([0; 32]);
    Hkdf::<Sha256>::new(None, secret).expand(info, &mut *out).expect("32 bytes is a valid HKDF length");
    out
}

fn sign(secret: &[u8; 32], message: &[u8]) -> B64 {
    b64(&SigningKey::from_bytes(secret).sign(message).to_bytes())
}

fn verify(public: &str, message: &[u8], signature: &str) -> R<()> {
    let key = VerifyingKey::from_bytes(&unb64_array(public)?).map_err(|_| CryptoError::Invalid)?;
    let signature = Signature::from_bytes(&unb64_array(signature)?);
    key.verify_strict(message, &signature).map_err(|_| CryptoError::Signature)
}

fn sign_public(secret: &[u8; 32]) -> B64 {
    b64(SigningKey::from_bytes(secret).verifying_key().as_bytes())
}

/// `format || nonce || ciphertext`
fn aead_seal(format: u8, key: &[u8; 32], aad: &[u8], msg: &[u8]) -> R<Vec<u8>> {
    let nonce: [u8; NONCE] = random();
    aead_seal_with(format, key, aad, msg, nonce)
}

fn aead_seal_with(format: u8, key: &[u8; 32], aad: &[u8], msg: &[u8], nonce: [u8; NONCE]) -> R<Vec<u8>> {
    let body = XChaCha20Poly1305::new(key.into())
        .encrypt(&XNonce::from(nonce), Payload { msg, aad })
        .map_err(|_| CryptoError::Invalid)?;
    let mut out = Vec::with_capacity(1 + NONCE + body.len());
    out.push(format);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&body);
    Ok(out)
}

fn aead_open(format: u8, key: &[u8; 32], aad: &[u8], sealed: &[u8]) -> R<Zeroizing<Vec<u8>>> {
    let (found, rest) = sealed.split_first().ok_or(CryptoError::Invalid)?;
    let (nonce, msg) = rest.split_first_chunk::<NONCE>().ok_or(CryptoError::Invalid)?;
    if *found != format {
        return Err(CryptoError::Invalid);
    }
    XChaCha20Poly1305::new(key.into())
        .decrypt(&XNonce::from(*nonce), Payload { msg, aad })
        .map(Zeroizing::new)
        .map_err(|_| CryptoError::Decrypt)
}

fn key_from(plain: Zeroizing<Vec<u8>>) -> R<[u8; 32]> {
    plain.as_slice().try_into().map_err(|_| CryptoError::Decrypt)
}

#[derive(Clone, Copy)]
enum Padding {
    Version,
    Blob,
}

/// Size of the sealed value for `len` bytes of data.
fn bucket(padding: Padding, len: usize) -> R<usize> {
    if len > MAX_PLAINTEXT {
        return Err(CryptoError::Invalid);
    }
    let need = len + OVERHEAD;
    Ok(match padding {
        Padding::Version if need <= 64 << 10 => need.next_power_of_two().max(1 << 10),
        Padding::Version => need.next_multiple_of(64 << 10),
        Padding::Blob if need <= 64 << 10 => 64 << 10,
        Padding::Blob => need.next_multiple_of(need.next_power_of_two() / 16),
    })
}

fn pad(padding: Padding, data: &[u8]) -> R<Zeroizing<Vec<u8>>> {
    let size = bucket(padding, data.len())? - (OVERHEAD - LEN);
    let mut out = Zeroizing::new(Vec::with_capacity(size));
    let len = u32::try_from(data.len()).map_err(|_| CryptoError::Invalid)?;
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(data);
    out.resize(size, 0);
    Ok(out)
}

fn unpad(padding: Padding, padded: &[u8]) -> R<Vec<u8>> {
    let (len, rest) = padded.split_first_chunk::<LEN>().ok_or(CryptoError::Decrypt)?;
    let len = u32::from_be_bytes(*len) as usize;
    let (data, zeros) = rest.split_at_checked(len).ok_or(CryptoError::Decrypt)?;
    let sized = bucket(padding, len).is_ok_and(|b| b == padded.len() + OVERHEAD - LEN);
    if !sized || zeros.iter().any(|b| *b != 0) {
        return Err(CryptoError::Decrypt);
    }
    Ok(data.to_vec())
}

fn hpke_info(account: &str, principal: &str, purpose: &str) -> Vec<u8> {
    encode("anamnesis/v1/hpke-wrap", &[account.as_bytes(), principal.as_bytes(), purpose.as_bytes()])
}

/// `enc || ct`
fn hpke_seal(account: &str, principal: &str, kem_public: &str, purpose: &str, key: &[u8; 32]) -> R<Vec<u8>> {
    let public = KemPublic::from_bytes(&unb64_array::<32>(kem_public)?).map_err(|_| CryptoError::Invalid)?;
    let info = hpke_info(account, principal, purpose);
    let (encapped, body) = hpke::single_shot_seal::<HpkeAead, Kdf, Kem>(&OpModeS::Base, &public, &info, key, b"")
        .map_err(|_| CryptoError::Invalid)?;
    Ok([encapped.to_bytes().as_slice(), &body].concat())
}

fn wrapped_signing_bytes(account: &str, principal: &str, purpose: &str, body: &[u8]) -> Vec<u8> {
    encode("anamnesis/v1/sig/wrapped-key", &[account.as_bytes(), principal.as_bytes(), purpose.as_bytes(), body])
}

fn self_wrap_aad(account: &str, principal: &str, purpose: &str) -> Vec<u8> {
    encode("anamnesis/v1/self-wrap", &[account.as_bytes(), principal.as_bytes(), purpose.as_bytes()])
}

fn account_wrap_aad(account: &str, purpose: &str) -> R<Vec<u8>> {
    if !purpose.starts_with("collection:") {
        return Err(CryptoError::Invalid);
    }
    Ok(encode("anamnesis/v1/account-wrap", &[account.as_bytes(), ACCOUNT_PRINCIPAL.as_bytes(), purpose.as_bytes()]))
}

// ---- keys ----

impl AccountKey {
    pub fn generate() -> Self {
        Self(random())
    }
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0
    }
    pub fn from_bytes(b: [u8; 32]) -> Self {
        Self(b)
    }
    fn signing_secret(&self) -> Zeroizing<[u8; 32]> {
        derive(&self.0, b"anamnesis/v1/key/account-sign")
    }
    pub fn sign_public(&self) -> B64 {
        sign_public(&self.signing_secret())
    }
    pub fn sign_cert(&self, c: &PrincipalCert) -> SignedCert {
        let cert = serde_json::to_string(c).expect("a cert always serialises");
        let signature = sign(&self.signing_secret(), &encode("anamnesis/v1/sig/cert", &[cert.as_bytes()]));
        SignedCert { cert, signature }
    }
    pub fn sign_revocation(&self, r: &Revocation) -> SignedRevocation {
        let revocation = serde_json::to_string(r).expect("a revocation always serialises");
        let signature = sign(&self.signing_secret(), &encode("anamnesis/v1/sig/revocation", &[revocation.as_bytes()]));
        SignedRevocation { revocation, signature }
    }
    /// Signs the account state. The caller must first have verified the state it builds on: signing
    /// an unchecked list from the server would make the server's changes genuine.
    pub fn sign_manifest_v1(&self, m: &Manifest) -> SignedManifest {
        let manifest = serde_json::to_string(m).expect("a manifest always serialises");
        let signature = sign(&self.signing_secret(), &encode("anamnesis/v1/sig/manifest", &[manifest.as_bytes()]));
        SignedManifest { manifest, signature }
    }
    /// Seals a key to one principal (HPKE) and signs it, so the server cannot substitute a key of its own.
    pub fn wrap_key(&self, account: &str, principal: &str, kem_public: &str, purpose: &str, key: &[u8; 32]) -> R<WrappedKey> {
        let body = hpke_seal(account, principal, kem_public, purpose, key)?;
        let message = wrapped_signing_bytes(account, principal, purpose, &body);
        let signature = SigningKey::from_bytes(&self.signing_secret()).sign(&message).to_bytes();
        let sealed = b64(&[&[FORMAT_SIGNED], body.as_slice(), &signature].concat());
        Ok(WrappedKey { principal: principal.into(), purpose: purpose.into(), sealed })
    }
    fn collection_wrap_secret(&self) -> Zeroizing<[u8; 32]> {
        derive(&self.0, b"anamnesis/v1/key/account-wrap")
    }
    /// Encrypts a collection key under the account key, for whoever unlocks the account by passkey or
    /// recovery. `purpose` must be `collection:<name>:<key_version>`.
    pub fn wrap_collection_key(&self, account: &str, purpose: &str, key: &[u8; 32]) -> R<WrappedKey> {
        let aad = account_wrap_aad(account, purpose)?;
        let sealed = b64(&aead_seal(FORMAT_ACCOUNT, &self.collection_wrap_secret(), &aad, key)?);
        Ok(WrappedKey { principal: ACCOUNT_PRINCIPAL.into(), purpose: purpose.into(), sealed })
    }
    /// Opens a key from [`AccountKey::wrap_collection_key`]. Refuses every other format and principal.
    pub fn unwrap_collection_key(&self, account: &str, w: &WrappedKey) -> R<[u8; 32]> {
        if w.principal != ACCOUNT_PRINCIPAL {
            return Err(CryptoError::Invalid);
        }
        let aad = account_wrap_aad(account, &w.purpose)?;
        key_from(aead_open(FORMAT_ACCOUNT, &self.collection_wrap_secret(), &aad, &unb64(&w.sealed)?)?)
    }
}

impl CollectionKey {
    pub fn generate() -> Self {
        Self(random())
    }
    /// Names this key in `Manifest::keys`. It is one-way and separate from every encryption key, so
    /// the server may see it.
    pub fn key_id(&self) -> B64 {
        b64(&*derive(&self.0, b"anamnesis/v1/key/id"))
    }
    pub fn to_bytes(&self) -> [u8; 32] {
        self.0
    }
    pub fn from_bytes(b: [u8; 32]) -> Self {
        Self(b)
    }
}

impl PrincipalSecret {
    pub fn generate() -> Self {
        Self { sign: random(), kem: random() }
    }
    /// The Ed25519 seed, then the X25519 secret.
    pub fn to_bytes(&self) -> [u8; 64] {
        let mut out = [0; 64];
        out[..32].copy_from_slice(&self.sign);
        out[32..].copy_from_slice(&self.kem);
        out
    }
    pub fn from_bytes(mut b: [u8; 64]) -> Self {
        let mut out = Self { sign: [0; 32], kem: [0; 32] };
        out.sign.copy_from_slice(&b[..32]);
        out.kem.copy_from_slice(&b[32..]);
        b.zeroize();
        out
    }
    pub fn sign_public(&self) -> B64 {
        sign_public(&self.sign)
    }
    fn kem_private(&self) -> KemPrivate {
        KemPrivate::from_bytes(&self.kem).expect("any 32 bytes are an X25519 secret")
    }
    pub fn kem_public(&self) -> B64 {
        b64(&Kem::sk_to_pk(&self.kem_private()).to_bytes())
    }
    /// `challenge` is base64url of at least 16 bytes.
    pub fn sign_challenge(&self, challenge: &str) -> R<B64> {
        Ok(sign(&self.sign, &challenge_bytes(challenge)?))
    }
    fn hpke_open(&self, account: &str, w: &WrappedKey, body: &[u8]) -> R<[u8; 32]> {
        let (encapped, body) = body.split_at_checked(32).ok_or(CryptoError::Invalid)?;
        let encapped = KemEncapped::from_bytes(encapped).map_err(|_| CryptoError::Invalid)?;
        let info = hpke_info(account, &w.principal, &w.purpose);
        hpke::single_shot_open::<HpkeAead, Kdf, Kem>(&OpModeR::Base, &self.kem_private(), &encapped, &info, body, b"")
            .map_err(|_| CryptoError::Decrypt)
            .and_then(|plain| key_from(Zeroizing::new(plain)))
    }
    /// Authorises replacing the account key, with the current recovery key. `manifest` is the first one
    /// signed by the new account key; its text covers the epoch, the old manifest, certs, revocations,
    /// key IDs and log head. Refuses equal keys.
    pub fn sign_key_replacement(&self, account: &str, old_sign_public: &str, new_sign_public: &str, manifest: &SignedManifest) -> R<B64> {
        Ok(sign(&self.sign, &replacement_bytes(account, old_sign_public, new_sign_public, manifest)?))
    }
    /// Opens a key from [`AccountKey::wrap_key`] after checking its signature. Refuses every other format.
    pub fn unwrap_signed_key(&self, account: &str, account_sign_public: &str, w: &WrappedKey) -> R<[u8; 32]> {
        let sealed = unb64(&w.sealed)?;
        let Some((&FORMAT_SIGNED, rest)) = sealed.split_first() else { return Err(CryptoError::Invalid) };
        let (body, signature) = rest.split_at_checked(HPKE_KEY).ok_or(CryptoError::Invalid)?;
        verify(account_sign_public, &wrapped_signing_bytes(account, &w.principal, &w.purpose, body), &b64(signature))?;
        self.hpke_open(account, w, body)
    }
    /// Seals a key so that only this principal can make or open it. Meant for the account key and the
    /// recovery key: after a recovery there is no other way to know that the account key is genuine.
    pub fn self_wrap_key(&self, account: &str, principal: &str, purpose: &str, key: &[u8; 32]) -> R<WrappedKey> {
        let sealed = aead_seal(FORMAT_SELF, &self.self_wrap_secret(), &self_wrap_aad(account, principal, purpose), key)?;
        Ok(WrappedKey { principal: principal.into(), purpose: purpose.into(), sealed: b64(&sealed) })
    }
    /// Opens a key from [`PrincipalSecret::self_wrap_key`]. Refuses every other format.
    pub fn self_unwrap_key(&self, account: &str, w: &WrappedKey) -> R<[u8; 32]> {
        let aad = self_wrap_aad(account, &w.principal, &w.purpose);
        key_from(aead_open(FORMAT_SELF, &self.self_wrap_secret(), &aad, &unb64(&w.sealed)?)?)
    }
    fn self_wrap_secret(&self) -> Zeroizing<[u8; 32]> {
        derive(&*Zeroizing::new(self.to_bytes()), b"anamnesis/v1/key/self-wrap")
    }
}

fn recovery_principal(entropy: &[u8]) -> PrincipalSecret {
    PrincipalSecret {
        sign: *derive(entropy, b"anamnesis/v1/key/recovery-sign"),
        kem: *derive(entropy, b"anamnesis/v1/key/recovery-kem"),
    }
}

/// 24 BIP-39 words, and the recovery principal they derive.
pub fn new_recovery_key() -> (String, PrincipalSecret) {
    let entropy = Zeroizing::new(random::<32>());
    let words = bip39::Mnemonic::from_entropy(&*entropy).expect("32 bytes make 24 words");
    (words.to_string(), recovery_principal(&*entropy))
}

/// Ignores case and extra white space. The word list and checksum are enforced.
pub fn recovery_from_words(words: &str) -> R<PrincipalSecret> {
    let words = Zeroizing::new(words.to_lowercase());
    if words.split_whitespace().count() != 24 {
        return Err(CryptoError::Recovery);
    }
    let words = bip39::Mnemonic::parse_in_normalized(bip39::Language::English, &words).map_err(|_| CryptoError::Recovery)?;
    Ok(recovery_principal(&Zeroizing::new(words.to_entropy())))
}

fn prf_secret(account: &str, credential_id: &str, prf_output: &[u8]) -> R<Zeroizing<[u8; 32]>> {
    if prf_output.len() < 32 {
        return Err(CryptoError::Invalid);
    }
    Ok(derive(prf_output, &encode("anamnesis/v1/key/prf-wrap", &[account.as_bytes(), credential_id.as_bytes()])))
}

fn prf_aad(account: &str, credential_id: &str) -> Vec<u8> {
    encode("anamnesis/v1/prf-wrap", &[account.as_bytes(), credential_id.as_bytes()])
}

/// `prf_output` must be at least 32 bytes, which is what WebAuthn returns.
pub fn prf_wrap(account: &str, credential_id: &str, prf_output: &[u8], key: &AccountKey) -> R<PrfWrap> {
    let secret = prf_secret(account, credential_id, prf_output)?;
    let sealed = aead_seal(FORMAT, &secret, &prf_aad(account, credential_id), &key.0)?;
    Ok(PrfWrap { credential_id: credential_id.into(), sealed: b64(&sealed) })
}

pub fn prf_unwrap(account: &str, prf_output: &[u8], w: &PrfWrap) -> R<AccountKey> {
    let secret = prf_secret(account, &w.credential_id, prf_output)?;
    key_from(aead_open(FORMAT, &secret, &prf_aad(account, &w.credential_id), &unb64(&w.sealed)?)?).map(AccountKey)
}

// ---- statements ----

/// Checks the signature, then parses. The caller must still check the account, expiry, revocation and
/// grants. Refuses certs whose public keys are malformed.
pub fn verify_cert(account_sign_public: &str, c: &SignedCert) -> R<PrincipalCert> {
    verify(account_sign_public, &encode("anamnesis/v1/sig/cert", &[c.cert.as_bytes()]), &c.signature)?;
    let cert: PrincipalCert = serde_json::from_str(&c.cert).map_err(|_| CryptoError::Invalid)?;
    let key = VerifyingKey::from_bytes(&unb64_array(&cert.sign_public)?).map_err(|_| CryptoError::Invalid)?;
    unb64_array::<32>(&cert.kem_public)?;
    if key.is_weak() { Err(CryptoError::Invalid) } else { Ok(cert) }
}

/// Checks the signature, then parses. The caller must still check the account.
pub fn verify_revocation(account_sign_public: &str, r: &SignedRevocation) -> R<Revocation> {
    verify(account_sign_public, &encode("anamnesis/v1/sig/revocation", &[r.revocation.as_bytes()]), &r.signature)?;
    serde_json::from_str(&r.revocation).map_err(|_| CryptoError::Invalid)
}

/// Checks the signature, then parses, then checks the form:
///
/// - the epoch starts at 1, and `previous` is absent exactly there
/// - all hashes and key IDs are 32 bytes; certs and revocations are in strict order
/// - every collection has a key, and no key ID appears twice, in one collection or in two
/// - the log hash is all zeros exactly at sequence 0
///
/// The caller must still check the account and match the certs, revocations, keys and log. Use
/// [`verify_next_manifest`] when an earlier manifest is known.
pub fn verify_signed_manifest(account_sign_public: &str, m: &SignedManifest) -> R<Manifest> {
    verify(account_sign_public, &encode("anamnesis/v1/sig/manifest", &[m.manifest.as_bytes()]), &m.signature)?;
    let manifest: Manifest = serde_json::from_str(&m.manifest).map_err(|_| CryptoError::Invalid)?;
    let key_ids = || manifest.keys.values().flatten();
    for hash in manifest.certs.iter().chain(&manifest.revocations).chain(&manifest.previous).chain(key_ids()) {
        unb64_array::<32>(hash)?;
    }
    let ordered = |hashes: &[B64]| hashes.is_sorted_by(|a, b| a < b);
    let unique_keys = key_ids().collect::<BTreeSet<_>>().len() == key_ids().count();
    let empty_log = unb64_array::<32>(&manifest.log_hash)? == [0; 32];
    let well_formed = manifest.epoch > 0
        && manifest.previous.is_none() == (manifest.epoch == 1)
        && ordered(&manifest.certs)
        && ordered(&manifest.revocations)
        && manifest.keys.values().all(|ids| !ids.is_empty())
        && unique_keys
        && empty_log == (manifest.log_seq == 0);
    if well_formed { Ok(manifest) } else { Err(CryptoError::Invalid) }
}

/// Verifies `new` and checks that it can follow `known`, the last manifest this client accepted:
///
/// - same account
/// - the same epoch only with the same text; never a lower one
/// - one epoch later: `previous` is the hash of `known`. After a larger step this cannot be checked
/// - certs, revocations, collections and key IDs are only ever added, and key IDs only at the end
/// - the log position does not go back, and has the same hash if it is the same position
///
/// Returns the new manifest. The server must also require exactly the next epoch. A failure with a
/// good signature is [`CryptoError::History`] and means that the server served a wrong state.
pub fn verify_next_manifest(account_sign_public: &str, known: &SignedManifest, new: &SignedManifest) -> R<Manifest> {
    let old = verify_signed_manifest(account_sign_public, known)?;
    let next = verify_signed_manifest(account_sign_public, new)?;
    let kept = |old: &[B64], next: &[B64]| old.iter().all(|hash| next.binary_search(hash).is_ok());
    let step = match next.epoch.checked_sub(old.epoch) {
        None => false,
        Some(0) => known.manifest == new.manifest,
        Some(1) => next.previous == Some(manifest_hash(known)),
        Some(_) => true,
    };
    let follows = step
        && old.account == next.account
        && kept(&old.certs, &next.certs)
        && kept(&old.revocations, &next.revocations)
        && old.keys.iter().all(|(name, ids)| next.keys.get(name).is_some_and(|n| n.starts_with(ids)))
        && old.log_seq <= next.log_seq
        && (old.log_seq != next.log_seq || old.log_hash == next.log_hash);
    if follows { Ok(next) } else { Err(CryptoError::History) }
}

/// SHA-256 of the exact manifest text, for `Manifest::previous` and for `seen_manifest`.
pub fn manifest_hash(m: &SignedManifest) -> B64 {
    b64(&Sha256::digest(m.manifest.as_bytes()))
}

/// Hash of one cert, as listed in `Manifest::certs`.
pub fn cert_hash(c: &SignedCert) -> B64 {
    b64(&Sha256::digest(c.cert.as_bytes()))
}

/// Hash of one revocation, as listed in `Manifest::revocations`.
pub fn revocation_hash(r: &SignedRevocation) -> B64 {
    b64(&Sha256::digest(r.revocation.as_bytes()))
}

/// The whole `Manifest::certs` list: sorted, without duplicates. Build it and compare with it.
pub fn cert_hashes(certs: &[SignedCert]) -> Vec<B64> {
    certs.iter().map(cert_hash).collect::<BTreeSet<_>>().into_iter().collect()
}

/// The whole `Manifest::revocations` list: sorted, without duplicates.
pub fn revocation_hashes(revocations: &[SignedRevocation]) -> Vec<B64> {
    revocations.iter().map(revocation_hash).collect::<BTreeSet<_>>().into_iter().collect()
}

fn replacement_bytes(account: &str, old_sign_public: &str, new_sign_public: &str, manifest: &SignedManifest) -> R<Vec<u8>> {
    let (old, new) = (unb64_array::<32>(old_sign_public)?, unb64_array::<32>(new_sign_public)?);
    if old == new {
        return Err(CryptoError::Invalid);
    }
    Ok(encode("anamnesis/v1/sig/replace-key", &[account.as_bytes(), &old, &new, &Sha256::digest(manifest.manifest.as_bytes())]))
}

/// Checks a signature from [`PrincipalSecret::sign_key_replacement`]. `recovery_sign_public` and
/// `old_sign_public` must be the stored ones, not values from the request. This does not check the
/// manifest's own signature or content: see `docs/round-3.md`.
pub fn verify_key_replacement(
    recovery_sign_public: &str,
    account: &str,
    old_sign_public: &str,
    new_sign_public: &str,
    manifest: &SignedManifest,
    signature: &str,
) -> R<()> {
    verify(recovery_sign_public, &replacement_bytes(account, old_sign_public, new_sign_public, manifest)?, signature)
}

fn challenge_bytes(challenge: &str) -> R<Vec<u8>> {
    let raw = unb64(challenge)?;
    if raw.len() < 16 { Err(CryptoError::Invalid) } else { Ok(encode("anamnesis/v1/sig/login", &[&raw])) }
}

pub fn verify_challenge(sign_public: &str, challenge: &str, signature: &str) -> R<()> {
    verify(sign_public, &challenge_bytes(challenge)?, signature)
}

// ---- record versions ----

#[derive(Debug, Clone, PartialEq)]
pub struct VersionHeader {
    pub account: Id,
    pub collection: String,
    pub record: Id,
    pub version: u32,
    pub version_id: Id,
    pub previous: Option<Id>,
    pub key_version: u32,
    pub author: Id,
}

macro_rules! header_from { ($($t:ty),*) => {$(
    impl From<&$t> for VersionHeader {
        fn from(v: &$t) -> Self {
            Self {
                account: v.account.clone(),
                collection: v.collection.clone(),
                record: v.record.clone(),
                version: v.version,
                version_id: v.version_id.clone(),
                previous: v.previous.clone(),
                key_version: v.key_version,
                author: v.author.clone(),
            }
        }
    }
)*}}
header_from!(SealedVersion, PurgedVersion);

impl VersionHeader {
    fn encode(&self, label: &str, extra: &[&[u8]]) -> Vec<u8> {
        let previous = match &self.previous {
            None => vec![0],
            Some(id) => [&[1], id.as_bytes()].concat(),
        };
        let (version, key_version) = (self.version.to_be_bytes(), self.key_version.to_be_bytes());
        let mut fields: Vec<&[u8]> = vec![
            &[FORMAT],
            self.account.as_bytes(),
            self.collection.as_bytes(),
            self.record.as_bytes(),
            &version,
            self.version_id.as_bytes(),
            &previous,
            &key_version,
            self.author.as_bytes(),
        ];
        fields.extend_from_slice(extra);
        encode(label, &fields)
    }
    fn aad(&self) -> Vec<u8> {
        self.encode("anamnesis/v1/record", &[])
    }
    fn signing_bytes(&self, ciphertext: &[u8]) -> Vec<u8> {
        self.signing_bytes_from_hash(&Sha256::digest(ciphertext).into())
    }
    fn signing_bytes_from_hash(&self, ciphertext_sha256: &[u8; 32]) -> Vec<u8> {
        self.encode("anamnesis/v1/sig/version", &[ciphertext_sha256])
    }
}

/// Pads to a size bucket, encrypts with the header as associated data, then signs.
pub fn seal_version(h: VersionHeader, key: &CollectionKey, author: &PrincipalSecret, plaintext: &[u8]) -> R<SealedVersion> {
    seal_version_with(h, key, author, plaintext, random())
}

fn seal_version_with(h: VersionHeader, key: &CollectionKey, author: &PrincipalSecret, plaintext: &[u8], nonce: [u8; NONCE]) -> R<SealedVersion> {
    let secret = derive(&key.0, b"anamnesis/v1/key/record");
    let ciphertext = aead_seal_with(FORMAT, &secret, &h.aad(), &pad(Padding::Version, plaintext)?, nonce)?;
    let signature = sign(&author.sign, &h.signing_bytes(&ciphertext));
    Ok(SealedVersion {
        account: h.account,
        collection: h.collection,
        record: h.record,
        version: h.version,
        version_id: h.version_id,
        previous: h.previous,
        key_version: h.key_version,
        author: h.author,
        ciphertext: b64(&ciphertext),
        signature,
    })
}

/// Checks the signature first. The caller has already checked the author's certificate.
pub fn open_version(v: &SealedVersion, key: &CollectionKey, author_sign_public: &str) -> R<Vec<u8>> {
    let ciphertext = unb64(&v.ciphertext)?;
    let header = VersionHeader::from(v);
    verify(author_sign_public, &header.signing_bytes(&ciphertext), &v.signature)?;
    let secret = derive(&key.0, b"anamnesis/v1/key/record");
    unpad(Padding::Version, &aead_open(FORMAT, &secret, &header.aad(), &ciphertext)?)
}

pub fn verify_version(v: &SealedVersion, author_sign_public: &str) -> R<()> {
    verify(author_sign_public, &VersionHeader::from(v).signing_bytes(&unb64(&v.ciphertext)?), &v.signature)
}

/// Drops the ciphertext and keeps what [`verify_purged`] and [`item_digest`] need. Checks no signature.
pub fn purge_version(v: &SealedVersion) -> R<PurgedVersion> {
    let ciphertext_sha256 = b64(&Sha256::digest(unb64(&v.ciphertext)?));
    let (h, signature) = (VersionHeader::from(v), v.signature.clone());
    Ok(PurgedVersion {
        account: h.account,
        collection: h.collection,
        record: h.record,
        version: h.version,
        version_id: h.version_id,
        previous: h.previous,
        key_version: h.key_version,
        author: h.author,
        ciphertext_sha256,
        signature,
    })
}

/// Checks that the author signed a version with this header and ciphertext hash. The caller must also
/// require a valid tombstone by a device for the same account, collection and record.
pub fn verify_purged(p: &PurgedVersion, author_sign_public: &str) -> R<()> {
    let hash = unb64_array(&p.ciphertext_sha256)?;
    verify(author_sign_public, &VersionHeader::from(p).signing_bytes_from_hash(&hash), &p.signature)
}

fn tombstone_bytes(account: &str, collection: &str, record: &str, author: &str) -> Vec<u8> {
    encode("anamnesis/v1/sig/tombstone", &[account.as_bytes(), collection.as_bytes(), record.as_bytes(), author.as_bytes()])
}

pub fn sign_tombstone(account: &str, collection: &str, record: &str, author: &str, s: &PrincipalSecret) -> Tombstone {
    Tombstone {
        account: account.into(),
        collection: collection.into(),
        record: record.into(),
        author: author.into(),
        signature: sign(&s.sign, &tombstone_bytes(account, collection, record, author)),
    }
}

/// The caller must also check that the author is a device.
pub fn verify_tombstone(t: &Tombstone, author_sign_public: &str) -> R<()> {
    verify(author_sign_public, &tombstone_bytes(&t.account, &t.collection, &t.record, &t.author), &t.signature)
}

// ---- log ----

/// SHA-256(signing bytes || signature), base64url. The value is the same before and after a purge.
/// This does not check any signature.
pub fn item_digest(item: &LogItem) -> R<B64> {
    let (bytes, signature) = match item {
        LogItem::Version { sealed } => (VersionHeader::from(sealed).signing_bytes(&unb64(&sealed.ciphertext)?), &sealed.signature),
        LogItem::Deleted { tombstone: t } => (tombstone_bytes(&t.account, &t.collection, &t.record, &t.author), &t.signature),
        LogItem::Purged { purged: p } => (VersionHeader::from(p).signing_bytes_from_hash(&unb64_array(&p.ciphertext_sha256)?), &p.signature),
    };
    Ok(b64(&Sha256::new().chain_update(bytes).chain_update(unb64_array::<64>(signature)?).finalize()))
}

/// SHA-256(previous || digest). The first previous hash is 32 zero bytes.
pub fn chain_hash(previous: Option<&str>, digest: &str) -> R<B64> {
    let previous = previous.map_or(Ok([0; 32]), unb64_array::<32>)?;
    Ok(b64(&Sha256::new().chain_update(previous).chain_update(unb64_array::<32>(digest)?).finalize()))
}

// ---- blobs ----

fn blob_aad(account: &str, blob: &str) -> Vec<u8> {
    encode("anamnesis/v1/blob", &[&[FORMAT], account.as_bytes(), blob.as_bytes()])
}

/// Blobs are not signed: anyone with the collection key can make one. Keep a hash of the sealed bytes
/// in the signed record that names the blob.
pub fn seal_blob(account: &str, blob: &str, key: &CollectionKey, data: &[u8]) -> R<Vec<u8>> {
    seal_blob_with(account, blob, key, data, random())
}

fn seal_blob_with(account: &str, blob: &str, key: &CollectionKey, data: &[u8], nonce: [u8; NONCE]) -> R<Vec<u8>> {
    let secret = derive(&key.0, b"anamnesis/v1/key/blob");
    aead_seal_with(FORMAT, &secret, &blob_aad(account, blob), &pad(Padding::Blob, data)?, nonce)
}

pub fn open_blob(account: &str, blob: &str, key: &CollectionKey, data: &[u8]) -> R<Vec<u8>> {
    let secret = derive(&key.0, b"anamnesis/v1/key/blob");
    unpad(Padding::Blob, &aead_open(FORMAT, &secret, &blob_aad(account, blob), data)?)
}

// ---- codes compared by people ----

/// 16 Crockford base32 characters of SHA-256 over kind and both public keys, as XXXX-XXXX-XXXX-XXXX.
/// The first 6 are the server lookup prefix; the approver recomputes and compares all 16.
///
/// The hash input is `enc("anamnesis/v1/pairing-code", kind, sign_public text, kem_public text)`.
pub fn pairing_code(kind: PrincipalKind, sign_public: &str, kem_public: &str) -> String {
    let kind = match kind {
        PrincipalKind::Device => "device",
        PrincipalKind::Agent => "agent",
        PrincipalKind::Recovery => "recovery",
    };
    let hash = Sha256::digest(encode("anamnesis/v1/pairing-code", &[kind.as_bytes(), sign_public.as_bytes(), kem_public.as_bytes()]));
    let mut code = String::with_capacity(19);
    for (i, index) in take_bits::<5>(&hash).take(16).enumerate() {
        if i > 0 && i % 4 == 0 {
            code.push('-');
        }
        code.push(char::from(CROCKFORD[index]));
    }
    code
}

/// The 16 characters of a typed code, without hyphens: ignores case, spaces and hyphens and reads O as
/// 0 and I or L as 1. `None` if it is not a full code.
pub fn normalize_pairing_code(typed: &str) -> Option<String> {
    let code: String = typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            c => c,
        })
        .collect();
    (code.len() == 16 && code.bytes().all(|b| CROCKFORD.contains(&b))).then_some(code)
}

/// The first [`PAIRING_PREFIX_LEN`] characters without hyphens, for `PairingRequest::code_prefix`.
pub fn pairing_prefix(code: &str) -> Option<String> {
    normalize_pairing_code(code).map(|mut c| {
        c.truncate(PAIRING_PREFIX_LEN);
        c
    })
}

/// Whether the code the user typed belongs to exactly these keys. The approver must call this.
pub fn pairing_code_matches(typed: &str, kind: PrincipalKind, sign_public: &str, kem_public: &str) -> bool {
    let expected = normalize_pairing_code(&pairing_code(kind, sign_public, kem_public));
    expected.is_some() && normalize_pairing_code(typed) == expected
}

/// Six words from the account signing key, compared by eye after pairing.
///
/// The first 66 bits of `SHA-256(enc("anamnesis/v1/account-fingerprint", key text))`, as BIP-39 words.
pub fn account_fingerprint(account_sign_public: &str) -> String {
    let hash = Sha256::digest(encode("anamnesis/v1/account-fingerprint", &[account_sign_public.as_bytes()]));
    let list = bip39::Language::English.word_list();
    take_bits::<11>(&hash).take(6).map(|i| list[i]).collect::<Vec<_>>().join(" ")
}

/// Big-endian groups of `N` bits.
fn take_bits<const N: usize>(bytes: &[u8]) -> impl Iterator<Item = usize> + '_ {
    (0..bytes.len() * 8 / N).map(|group| {
        (group * N..(group + 1) * N).fold(0, |acc, bit| acc << 1 | usize::from(bytes[bit / 8] >> (7 - bit % 8) & 1))
    })
}

#[cfg(test)]
mod tests;
