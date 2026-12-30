//! Attachments, section 4.6.
use crate::{Error, Hash, Random, Result, Secret, sha256};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, aead::Aead};

pub const MAX_FILE: usize = 25 * 1000 * 1000;
const CHUNK: usize = 64 * 1024;
const TAG: usize = 16;
const PREFIX: usize = 19;

fn nonce(prefix: &[u8], index: u32, last: bool) -> [u8; 24] {
    let mut n = [0; 24];
    n[..PREFIX].copy_from_slice(prefix);
    n[PREFIX..23].copy_from_slice(&index.to_be_bytes());
    n[23] = last.into();
    n
}

/// What `AttachmentAdded` stores besides the blob's ID.
pub struct FileKey {
    pub key: Secret,
    pub size: u64,
    pub sha256: Hash,
}

pub fn encrypt(plaintext: &[u8], random: &mut dyn Random) -> Result<(Vec<u8>, FileKey)> {
    if plaintext.len() > MAX_FILE {
        return Err(Error::FileTooLarge);
    }
    let key = Secret::random(random)?;
    let mut out = vec![0; PREFIX];
    random.fill(&mut out)?;
    let prefix = out.clone();
    let cipher = XChaCha20Poly1305::new(key.expose().into());
    // An empty file still has one chunk, so its size is hidden too.
    let count = plaintext.len().div_ceil(CHUNK).max(1);
    for i in 0..count {
        let mut chunk = plaintext[i * CHUNK..plaintext.len().min((i + 1) * CHUNK)].to_vec();
        chunk.resize(CHUNK, 0);
        let sealed = cipher.encrypt(&nonce(&prefix, i as u32, i + 1 == count).into(), chunk.as_slice());
        out.extend(sealed.map_err(|_| Error::FileTooLarge)?);
    }
    Ok((out, FileKey { key, size: plaintext.len() as u64, sha256: sha256(plaintext) }))
}

pub fn decrypt(blob: &[u8], file: &FileKey) -> Result<Vec<u8>> {
    let (prefix, sealed) = blob.split_at_checked(PREFIX).ok_or(Error::Malformed)?;
    let size = usize::try_from(file.size).ok().filter(|s| *s <= MAX_FILE).ok_or(Error::FileTooLarge)?;
    let count = size.div_ceil(CHUNK).max(1);
    if sealed.len() != count * (CHUNK + TAG) {
        return Err(Error::Malformed);
    }
    let cipher = XChaCha20Poly1305::new(file.key.expose().into());
    let mut out = Vec::with_capacity(count * CHUNK);
    for (i, chunk) in sealed.chunks(CHUNK + TAG).enumerate() {
        let plain = cipher.decrypt(&nonce(prefix, i as u32, i + 1 == count).into(), chunk);
        out.extend(plain.map_err(|_| Error::Decrypt)?);
    }
    if out[size..].iter().any(|b| *b != 0) {
        return Err(Error::Padding);
    }
    out.truncate(size);
    if sha256(&out) != file.sha256 {
        return Err(Error::Hash);
    }
    Ok(out)
}
