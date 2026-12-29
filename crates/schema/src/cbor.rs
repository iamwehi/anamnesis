//! RFC 8949 core deterministic encoding on top of `ciborium`, which neither sorts keys nor checks a decoder's input.
use crate::{Error, Result};
pub use ciborium::Value;

/// Deeper data is refused, so hostile input cannot exhaust the stack.
const MAX_DEPTH: usize = 64;

pub fn encode(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write(value, &mut out);
    out
}

fn write(value: &Value, out: &mut Vec<u8>) {
    match value {
        Value::Array(items) => {
            head(4, items.len() as u64, out);
            items.iter().for_each(|v| write(v, out));
        }
        Value::Map(pairs) => {
            head(5, pairs.len() as u64, out);
            let mut encoded: Vec<_> = pairs.iter().map(|(k, v)| (encode(k), v)).collect();
            encoded.sort_by(|a, b| a.0.cmp(&b.0));
            for (key, v) in encoded {
                out.extend(key);
                write(v, out);
            }
        }
        Value::Tag(tag, inner) => {
            head(6, *tag, out);
            write(inner, out);
        }
        // Writing a scalar to memory cannot fail.
        scalar => drop(ciborium::into_writer(scalar, out)),
    }
}

fn head(major: u8, n: u64, out: &mut Vec<u8>) {
    let m = major << 5;
    match n {
        0..=23 => out.push(m | n as u8),
        24..=0xff => out.extend([m | 24, n as u8]),
        0x100..=0xffff => {
            out.push(m | 25);
            out.extend((n as u16).to_be_bytes());
        }
        0x1_0000..=0xffff_ffff => {
            out.push(m | 26);
            out.extend((n as u32).to_be_bytes());
        }
        _ => {
            out.push(m | 27);
            out.extend(n.to_be_bytes());
        }
    }
}

/// Accepts only the deterministic form: no duplicate keys, no trailing bytes, nothing longer than needed.
pub fn decode(bytes: &[u8]) -> Result<Value> {
    let mut rest = bytes;
    let value: Value =
        ciborium::de::from_reader_with_recursion_limit(&mut rest, MAX_DEPTH).map_err(|_| Error::Cbor("unreadable"))?;
    if !rest.is_empty() {
        return Err(Error::Cbor("trailing bytes"));
    }
    if has_duplicates(&value) {
        return Err(Error::Cbor("duplicate map key"));
    }
    if encode(&value) != bytes {
        return Err(Error::Cbor("not in deterministic form"));
    }
    Ok(value)
}

fn has_duplicates(value: &Value) -> bool {
    match value {
        Value::Array(items) => items.iter().any(has_duplicates),
        Value::Tag(_, inner) => has_duplicates(inner),
        Value::Map(pairs) => {
            let mut keys: Vec<_> = pairs.iter().map(|(k, _)| encode(k)).collect();
            keys.sort();
            keys.windows(2).any(|w| w[0] == w[1]) || pairs.iter().any(|(k, v)| has_duplicates(k) || has_duplicates(v))
        }
        _ => false,
    }
}

// Short constructors and typed readers, used by every format in the workspace.

pub fn text(s: impl Into<String>) -> Value {
    Value::Text(s.into())
}
pub fn bytes(b: impl AsRef<[u8]>) -> Value {
    Value::Bytes(b.as_ref().to_vec())
}
pub fn uint(n: u64) -> Value {
    Value::Integer(n.into())
}
pub fn array(items: impl IntoIterator<Item = Value>) -> Value {
    Value::Array(items.into_iter().collect())
}
pub fn map<K: Into<String>>(pairs: impl IntoIterator<Item = (K, Value)>) -> Value {
    Value::Map(pairs.into_iter().map(|(k, v)| (text(k), v)).collect())
}

/// Typed access that reports a missing or wrong field instead of panicking.
pub trait Read {
    fn get(&self, key: &str) -> Option<&Value>;
    fn need(&self, key: &'static str) -> Result<&Value> {
        self.get(key).ok_or(Error::Missing(key))
    }
    fn as_u64(&self) -> Result<u64>;
    fn as_i64(&self) -> Result<i64>;
    fn as_str(&self) -> Result<&str>;
    fn as_blob(&self) -> Result<&[u8]>;
    fn as_list(&self) -> Result<&[Value]>;
    fn as_pairs(&self) -> Result<&[(Value, Value)]>;
    fn as_fixed<const N: usize>(&self) -> Result<[u8; N]> {
        self.as_blob()?.try_into().map_err(|_| Error::Cbor("wrong length"))
    }
}

impl Read for Value {
    fn get(&self, key: &str) -> Option<&Value> {
        self.as_map()?.iter().find(|(k, _)| k.as_text() == Some(key)).map(|(_, v)| v)
    }
    fn as_u64(&self) -> Result<u64> {
        self.as_integer().and_then(|i| i.try_into().ok()).ok_or(Error::Cbor("expected a whole number"))
    }
    fn as_i64(&self) -> Result<i64> {
        self.as_integer().and_then(|i| i.try_into().ok()).ok_or(Error::Cbor("expected a whole number"))
    }
    fn as_str(&self) -> Result<&str> {
        self.as_text().ok_or(Error::Cbor("expected text"))
    }
    fn as_blob(&self) -> Result<&[u8]> {
        self.as_bytes().map(Vec::as_slice).ok_or(Error::Cbor("expected bytes"))
    }
    fn as_list(&self) -> Result<&[Value]> {
        self.as_array().map(Vec::as_slice).ok_or(Error::Cbor("expected a list"))
    }
    fn as_pairs(&self) -> Result<&[(Value, Value)]> {
        self.as_map().map(Vec::as_slice).ok_or(Error::Cbor("expected a map"))
    }
}
