//! Signed admin entries of the account and vault logs, section 5.
#[cfg(feature = "keys")]
use crate::sign::SignKey;
use crate::{
    Error, Hash, Result, h, label,
    sign::{self, Sig, SignPk},
};
use hl_schema::{Read, Value, cbor};

#[derive(Clone, PartialEq, Eq)]
pub struct SignedAdmin {
    pub entry: Vec<u8>,
    pub signer: SignPk,
    pub signature: Sig,
}

pub struct AdminEntry {
    pub seq: u64,
    pub prev: Hash,
    pub operation: String,
    pub payload: Value,
}

pub fn admin_hash(entry: &[u8]) -> Hash {
    h("hl/v1/admin", entry)
}

impl SignedAdmin {
    #[cfg(feature = "keys")]
    pub fn sign(seq: u64, prev: Hash, operation: &str, payload: &Value, key: &SignKey) -> Self {
        let entry = cbor::encode(&cbor::array([
            cbor::uint(1),
            cbor::uint(seq),
            cbor::bytes(prev),
            cbor::text(operation),
            cbor::bytes(cbor::encode(payload)),
        ]));
        let signature = key.sign(&label("hl/v1/admin-sig", &[&entry]));
        Self { entry, signer: key.public(), signature }
    }

    pub fn hash(&self) -> Hash {
        admin_hash(&self.entry)
    }

    /// Checks the shape and the signature. Whether the signer may do this is for the account crate.
    pub fn open(&self) -> Result<AdminEntry> {
        let value = cbor::decode(&self.entry)?;
        let fields = value.as_list()?;
        match fields.first().map(Read::as_u64) {
            Some(Ok(1)) => {}
            Some(Ok(n)) if n > 1 => return Err(Error::NewerVersion),
            _ => return Err(Error::Malformed),
        }
        let [_, seq, prev, operation, payload] = fields else { return Err(Error::Malformed) };
        sign::verify(&self.signer, &label("hl/v1/admin-sig", &[&self.entry]), &self.signature)?;
        Ok(AdminEntry {
            seq: seq.as_u64()?,
            prev: prev.as_fixed()?,
            operation: operation.as_str()?.to_owned(),
            payload: cbor::decode(payload.as_blob()?)?,
        })
    }

    pub fn to_value(&self) -> Value {
        cbor::array([cbor::bytes(&self.entry), cbor::bytes(self.signer), cbor::bytes(self.signature)])
    }
    pub fn from_value(value: &Value) -> Result<Self> {
        let [entry, signer, signature] = value.as_list()? else { return Err(Error::Malformed) };
        Ok(Self { entry: entry.as_blob()?.to_vec(), signer: signer.as_fixed()?, signature: signature.as_fixed()? })
    }
}
