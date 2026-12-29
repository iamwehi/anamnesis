use crate::{
    Error, Result, bad,
    cbor::{self, Read, Value},
    time, types,
    validate::{self, Mode},
};
use std::collections::BTreeMap;

pub type Id = [u8; 16];
/// Fields by name. The encoder puts them in the deterministic order.
pub type Map = BTreeMap<String, Value>;

pub fn id_hex(id: &Id) -> String {
    hex::encode(id)
}
pub fn parse_id(s: &str) -> Option<Id> {
    let mut id = [0; 16];
    hex::decode_to_slice(s, &mut id).ok()?;
    Some(id)
}
/// A UUIDv7 from a given time and randomness.
pub fn new_id(unix_ms: u64, random: [u8; 10]) -> Id {
    let mut id = [0; 16];
    id[..6].copy_from_slice(&unix_ms.to_be_bytes()[2..]);
    id[6..].copy_from_slice(&random);
    id[6] = (id[6] & 0x0f) | 0x70;
    id[8] = (id[8] & 0x3f) | 0x80;
    id
}

#[derive(Clone, PartialEq)]
pub struct Moment {
    pub instant: String,
    pub zone: String,
    pub local: String,
    pub extra: Map,
}

/// Hybrid logical clock.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub struct Clock {
    pub ms: u64,
    pub counter: u64,
}

impl Clock {
    /// `self` is the largest clock seen so far.
    pub fn next(self, now_ms: u64) -> Self {
        if now_ms > self.ms {
            Self { ms: now_ms, counter: 0 }
        } else {
            Self { ms: self.ms, counter: self.counter.saturating_add(1) }
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct Event {
    pub id: Id,
    pub schema: u64,
    pub person: Id,
    pub at: Moment,
    pub recorded: String,
    pub author: [u8; 32],
    pub source: String,
    pub clock: Clock,
    pub seen: BTreeMap<Id, u64>,
    pub refs: Option<Vec<Id>>,
    pub vault_head: Option<(u64, [u8; 32])>,
    pub kind: String,
    pub data: Map,
    /// Fields a newer version wrote. Kept and written back unchanged.
    pub extra: Map,
}

/// Health data does not belong in debug output.
impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Event({}…)", hex::encode(&self.id[..4]))
    }
}

fn entries(value: &Value) -> Result<Map> {
    value.as_pairs()?.iter().map(|(k, v)| Ok((k.as_str()?.to_owned(), v.clone()))).collect()
}

impl Moment {
    pub fn to_value(&self) -> Value {
        let mut m = self.extra.clone();
        m.insert("instant".into(), cbor::text(&self.instant));
        m.insert("zone".into(), cbor::text(&self.zone));
        m.insert("local".into(), cbor::text(&self.local));
        cbor::map(m)
    }
    pub fn from_value(value: &Value) -> Result<Self> {
        let mut m = entries(value)?;
        let mut take =
            |k: &'static str| -> Result<String> { Ok(m.remove(k).ok_or(Error::Missing(k))?.as_str()?.to_owned()) };
        let (instant, zone, local) = (take("instant")?, take("zone")?, take("local")?);
        if time::utc(&instant).is_none() {
            return bad("instant", "expected a UTC time");
        }
        if time::local(&local).is_none() {
            return bad("local", "expected a local time");
        }
        Ok(Self { instant, zone, local, extra: m })
    }
}

impl Event {
    pub fn to_value(&self) -> Value {
        let mut m = self.extra.clone();
        let mut put = |k: &str, v| drop(m.insert(k.into(), v));
        put("id", cbor::bytes(self.id));
        put("schema", cbor::uint(self.schema));
        put("person", cbor::bytes(self.person));
        put("at", self.at.to_value());
        put("recorded", cbor::text(&self.recorded));
        put("author", cbor::bytes(self.author));
        put("source", cbor::text(&self.source));
        put("clock", cbor::array([cbor::uint(self.clock.ms), cbor::uint(self.clock.counter)]));
        put("seen", Value::Map(self.seen.iter().map(|(k, v)| (cbor::bytes(k), cbor::uint(*v))).collect()));
        put("type", cbor::text(&self.kind));
        put("data", cbor::map(self.data.clone()));
        if let Some(refs) = &self.refs {
            put("refs", cbor::array(refs.iter().map(cbor::bytes)));
        }
        if let Some((seq, hash)) = &self.vault_head {
            put("vault_head", cbor::array([cbor::uint(*seq), cbor::bytes(hash)]));
        }
        cbor::map(m)
    }

    pub fn encode(&self) -> Vec<u8> {
        cbor::encode(&self.to_value())
    }

    /// Reads any version's event: unknown types and fields are kept, a known field of a wrong type is an error.
    pub fn decode(bytes: &[u8]) -> Result<Self> {
        let mut m = entries(&cbor::decode(bytes)?)?;
        let mut take = |k: &'static str| m.remove(k).ok_or(Error::Missing(k));
        let clock = take("clock")?;
        let [ms, counter] = clock.as_list()? else { return bad("clock", "expected two numbers") };
        let event = Self {
            id: take("id")?.as_fixed()?,
            schema: take("schema")?.as_u64()?,
            person: take("person")?.as_fixed()?,
            at: Moment::from_value(&take("at")?)?,
            recorded: take("recorded")?.as_str()?.to_owned(),
            author: take("author")?.as_fixed()?,
            source: take("source")?.as_str()?.to_owned(),
            clock: Clock { ms: ms.as_u64()?, counter: counter.as_u64()? },
            seen: take("seen")?
                .as_pairs()?
                .iter()
                .map(|(k, v)| Ok((k.as_fixed()?, v.as_u64()?)))
                .collect::<Result<_>>()?,
            kind: take("type")?.as_str()?.to_owned(),
            data: entries(&take("data")?)?,
            refs: m
                .remove("refs")
                .map(|v| v.as_list()?.iter().map(Read::as_fixed).collect::<Result<_>>())
                .transpose()?,
            vault_head: m
                .remove("vault_head")
                .map(|v| match v.as_list()? {
                    [seq, hash] => Ok((seq.as_u64()?, hash.as_fixed()?)),
                    _ => bad("vault_head", "expected a number and a hash"),
                })
                .transpose()?,
            extra: m,
        };
        if time::utc(&event.recorded).is_none() {
            return bad("recorded", "expected a UTC time");
        }
        if let Some(def) = types::type_def(&event.kind) {
            validate::validate_data(def, &event.data, Mode::Read)?;
        }
        Ok(event)
    }

    /// What this version may write. References to other events are checked by the caller, who knows them.
    pub fn validate_for_writing(&self) -> Result<()> {
        let def = types::type_def(&self.kind).ok_or(Error::UnknownType)?;
        if self.schema != 1 {
            return bad("schema", "this version writes schema 1");
        }
        if !types::SOURCES.contains(&self.source.as_str()) {
            return bad("source", "unknown source");
        }
        if !self.at.is_consistent() {
            return bad("at", "the local time does not match the instant and zone");
        }
        if time::utc(&self.recorded).is_none() {
            return bad("recorded", "expected a UTC time");
        }
        validate::validate_data(def, &self.data, Mode::Write)
    }

    /// The collection this event belongs to, if its type alone decides it.
    pub fn collection(&self) -> Option<&'static str> {
        types::type_def(&self.kind)?.collection
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        self.data.get(key)?.as_text()
    }
}

/// Collection of an event that a correction, retraction or resolution points to.
pub fn collection_of_target(kind: &str) -> Option<&'static str> {
    types::type_def(kind)?.collection
}
