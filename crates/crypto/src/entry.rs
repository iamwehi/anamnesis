//! Log entries, section 4.5.
use crate::{
    Error, Hash, Result, h, label,
    sign::{self, Sig, SignPk},
};
#[cfg(feature = "keys")]
use crate::{Random, Secret, keys, sign::SignKey};
use hl_schema::{Id, Read, Value, cbor};

/// The three sizes a padded event can have. One byte is always taken by the marker.
pub const SIZES: [usize; 3] = [512, 2048, 8192];
/// Nonce and tag.
const OVERHEAD: usize = 24 + 16;

#[derive(Clone, PartialEq, Eq)]
pub struct Entry {
    pub header: Vec<u8>,
    pub signature: Sig,
    /// `None` after the body was deleted. The header still proves the chain.
    pub body: Option<Vec<u8>>,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Header {
    pub log: Id,
    pub seq: u64,
    pub prev: Hash,
    pub key_id: Hash,
    pub body_hash: Hash,
}

impl Header {
    fn fields(&self) -> Vec<Value> {
        vec![
            cbor::uint(1),
            cbor::bytes(self.log),
            cbor::uint(self.seq),
            cbor::bytes(self.prev),
            cbor::bytes(self.key_id),
        ]
    }
    pub fn encode(&self) -> Vec<u8> {
        let mut fields = self.fields();
        fields.push(cbor::bytes(self.body_hash));
        cbor::encode(&Value::Array(fields))
    }
    /// Binds the ciphertext to its log, position and key.
    pub fn body_aad(&self) -> Vec<u8> {
        label("hl/v1/body", &[&cbor::encode(&Value::Array(self.fields()))])
    }
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let value = cbor::decode(bytes)?;
        let fields = value.as_list()?;
        match fields.first().map(Read::as_u64) {
            Some(Ok(1)) => {}
            Some(Ok(n)) if n > 1 => return Err(Error::NewerVersion),
            _ => return Err(Error::Malformed),
        }
        let [_, log, seq, prev, key_id, body_hash] = fields else { return Err(Error::Malformed) };
        Ok(Self {
            log: log.as_fixed()?,
            seq: seq.as_u64()?,
            prev: prev.as_fixed()?,
            key_id: key_id.as_fixed()?,
            body_hash: body_hash.as_fixed()?,
        })
    }
}

pub fn header_hash(header: &[u8]) -> Hash {
    h("hl/v1/header", header)
}
pub fn body_hash(body: &[u8]) -> Hash {
    h("hl/v1/body-hash", body)
}

impl Entry {
    pub fn verify_signature(&self, key: &SignPk) -> Result<()> {
        sign::verify(key, &label("hl/v1/entry", &[&self.header]), &self.signature)
    }

    /// A body that is there must be the signed one and have one of the three sizes.
    pub fn verify_body(&self, header: &Header) -> Result<()> {
        match &self.body {
            Some(body) if body_hash(body) != header.body_hash => Err(Error::Hash),
            Some(body) if !SIZES.contains(&body.len().saturating_sub(OVERHEAD)) => Err(Error::Malformed),
            _ => Ok(()),
        }
    }

    pub fn to_value(&self) -> Value {
        cbor::array([
            cbor::bytes(&self.header),
            cbor::bytes(self.signature),
            self.body.as_ref().map_or(Value::Null, cbor::bytes),
        ])
    }
    pub fn from_value(value: &Value) -> Result<Self> {
        let [header, signature, body] = value.as_list()? else { return Err(Error::Malformed) };
        Ok(Self {
            header: header.as_blob()?.to_vec(),
            signature: signature.as_fixed()?,
            body: if body.is_null() { None } else { Some(body.as_blob()?.to_vec()) },
        })
    }
}

pub fn pad(plaintext: &[u8]) -> Result<Vec<u8>> {
    let size = SIZES.into_iter().find(|s| plaintext.len() < *s).ok_or(Error::TooLarge)?;
    let mut out = Vec::with_capacity(size);
    out.extend(plaintext);
    out.push(0x80);
    out.resize(size, 0);
    Ok(out)
}

pub fn unpad(padded: &[u8]) -> Result<&[u8]> {
    if !SIZES.contains(&padded.len()) {
        return Err(Error::Padding);
    }
    let end = padded.iter().rposition(|b| *b != 0).ok_or(Error::Padding)?;
    let plain = &padded[..end];
    // The smallest size that fits is the only valid one.
    let smallest = SIZES.into_iter().find(|s| plain.len() < *s);
    if padded[end] != 0x80 || smallest != Some(padded.len()) {
        return Err(Error::Padding);
    }
    Ok(plain)
}

/// Where the next entry of a log goes.
#[cfg(feature = "keys")]
#[derive(Clone, Copy)]
pub struct Position {
    pub log: Id,
    pub seq: u64,
    pub prev: Hash,
}

#[cfg(feature = "keys")]
pub fn seal(
    at: Position,
    collection_key: &Secret,
    sign: &SignKey,
    event: &[u8],
    random: &mut dyn Random,
) -> Result<Entry> {
    let mut nonce = [0; 24];
    random.fill(&mut nonce)?;
    seal_with(at, collection_key, sign, event, &nonce)
}

#[cfg(feature = "keys")]
pub(crate) fn seal_with(at: Position, key: &Secret, sign: &SignKey, event: &[u8], nonce: &[u8; 24]) -> Result<Entry> {
    let mut header = Header { log: at.log, seq: at.seq, prev: at.prev, key_id: keys::key_id(key), body_hash: [0; 32] };
    let padded = zeroize::Zeroizing::new(pad(event)?);
    let body = keys::encrypt_with(key, nonce, &padded, &header.body_aad())?;
    header.body_hash = body_hash(&body);
    let header = header.encode();
    let signature = sign.sign(&label("hl/v1/entry", &[&header]));
    Ok(Entry { header, signature, body: Some(body) })
}

/// Decryption and padding. The caller has already checked chain, signature and body hash.
#[cfg(feature = "keys")]
pub fn open_body(header: &Header, body: &[u8], collection_key: &Secret) -> Result<Vec<u8>> {
    let padded = zeroize::Zeroizing::new(keys::decrypt(collection_key, body, &header.body_aad())?);
    Ok(unpad(&padded)?.to_vec())
}
