//! JSON for people and programs: IDs and bytes are lowercase hex. The stored form is always CBOR.
use crate::{
    Event, Map, Result, bad,
    cbor::{self, Value},
    types::{Field, Kind, TypeDef},
};
use serde_json::{Value as Json, json};

pub fn to_json(value: &Value) -> Json {
    match value {
        Value::Bytes(b) => Json::String(hex::encode(b)),
        Value::Text(s) => Json::String(s.clone()),
        Value::Bool(b) => Json::Bool(*b),
        Value::Integer(i) => {
            let n = i128::from(*i);
            u64::try_from(n)
                .map(Json::from)
                .or_else(|_| i64::try_from(n).map(Json::from))
                .unwrap_or_else(|_| json!(n.to_string()))
        }
        Value::Float(f) => json!(f),
        Value::Array(a) => a.iter().map(to_json).collect(),
        Value::Map(m) => m
            .iter()
            .map(|(k, v)| {
                let key = match to_json(k) {
                    Json::String(s) => s,
                    other => other.to_string(),
                };
                (key, to_json(v))
            })
            .collect(),
        Value::Tag(_, inner) => to_json(inner),
        _ => Json::Null,
    }
}

pub fn map_to_json(map: &Map) -> Json {
    map.iter().map(|(k, v)| (k.clone(), to_json(v))).collect()
}

/// The whole event, as in the readable export. Unknown fields are included.
pub fn event_to_json(event: &Event) -> Json {
    to_json(&event.to_value())
}

/// Reads the `data` of a type. A field the type does not have is refused unless `known` (the entry being
/// corrected) has it: a typing mistake must not hide a value.
pub fn data_from_json(def: &TypeDef, json: &Json, known: Option<&Map>) -> Result<Map> {
    let Some(object) = json.as_object() else { return bad("data", "expected a JSON object") };
    // Unchanged fields, exactly as they were stored.
    let same = |(name, old): &(&String, &Value)| object.get(*name).is_some_and(|v| to_json(old) == *v);
    let mut out: Map =
        known.into_iter().flatten().filter(same).map(|(name, old)| (name.clone(), old.clone())).collect();
    for (name, v) in object {
        let value = match def.fields.iter().find(|f| f.name == name) {
            // What stays as it was may hold more than this version knows.
            Some(_) if known.and_then(|m| m.get(name)).is_some_and(|old| to_json(old) == *v) => continue,
            Some(f) => typed(&f.kind, v, name)?,
            None => match known.and_then(|m| m.get(name)) {
                Some(old) if to_json(old) == *v => continue,
                Some(_) => return bad(name, "was written by a newer version and cannot be changed here"),
                None => return bad(name, "this type has no such field"),
            },
        };
        out.insert(name.clone(), value);
    }
    Ok(out)
}

fn object(defs: &[Field], json: &Json, path: &str) -> Result<Value> {
    let Some(object) = json.as_object() else { return bad(path, "expected fields") };
    let mut out = Map::new();
    for (name, v) in object {
        let path = format!("{path}.{name}");
        let Some(f) = defs.iter().find(|f| f.name == name) else { return bad(path, "there is no such field") };
        out.insert(name.clone(), typed(&f.kind, v, &path)?);
    }
    Ok(cbor::map(out))
}

fn typed(kind: &Kind, json: &Json, path: &str) -> Result<Value> {
    let hex_bytes = |n: usize| match json.as_str().and_then(|s| hex::decode(s).ok()) {
        Some(b) if b.len() == n => Ok(cbor::bytes(b)),
        _ => bad(path, "expected hex"),
    };
    match kind {
        Kind::Bytes16 | Kind::Id(_) => hex_bytes(16),
        Kind::Bytes32 => hex_bytes(32),
        Kind::IdOrText => hex_bytes(16).or_else(|_| plain(json, path)),
        Kind::List(item, _) => match json.as_array() {
            Some(items) => items
                .iter()
                .enumerate()
                .map(|(i, v)| typed(item, v, &format!("{path}[{i}]")))
                .collect::<Result<_>>()
                .map(Value::Array),
            None => bad(path, "expected a list"),
        },
        Kind::Object(defs) => object(defs, json, path),
        // Nothing but these: what no client shows, nobody has agreed to.
        Kind::Moment => object(
            &[
                Field { name: "instant", required: true, kind: Kind::Text },
                Field { name: "zone", required: true, kind: Kind::Text },
                Field { name: "local", required: true, kind: Kind::Text },
            ],
            json,
            path,
        ),
        Kind::Rule => {
            let fields: &[&str] = match json["kind"].as_str() {
                Some("daily") => &["kind"],
                Some("weekdays") => &["kind", "days"],
                Some("every_n_days") => &["kind", "n", "anchor"],
                Some("as_needed") => &["kind", "max_per_day"],
                _ => return bad(path, "unknown kind of schedule"),
            };
            if let Some(other) = json.as_object().and_then(|o| o.keys().find(|k| !fields.contains(&k.as_str()))) {
                return bad(format!("{path}.{other}"), "does not belong to this kind of schedule");
            }
            object(
                &[
                    Field { name: "kind", required: true, kind: Kind::Text },
                    Field { name: "days", required: false, kind: Kind::List(&Kind::Uint, 1) },
                    Field { name: "n", required: false, kind: Kind::Uint },
                    Field { name: "anchor", required: false, kind: Kind::Date },
                    Field { name: "max_per_day", required: false, kind: Kind::Decimal },
                ],
                json,
                path,
            )
        }
        // A JSON number would lose how it was written: 2.50 is not 2.5 on a prescription.
        Kind::Decimal | Kind::DecimalOrText if json.is_number() => {
            bad(path, "write the number as text, such as \"2.5\"")
        }
        _ => plain(json, path),
    }
}

/// JSON without a schema. Whole numbers only: no field of the schema is a floating-point number.
fn plain(json: &Json, path: &str) -> Result<Value> {
    Ok(match json {
        Json::String(s) => cbor::text(s),
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => match n.as_u64() {
            Some(n) => cbor::uint(n),
            None => return bad(path, "expected a whole number"),
        },
        Json::Array(a) => Value::Array(a.iter().map(|v| plain(v, path)).collect::<Result<_>>()?),
        Json::Object(o) => {
            cbor::map(o.iter().map(|(k, v)| Ok((k.clone(), plain(v, path)?))).collect::<Result<Vec<_>>>()?)
        }
        Json::Null => return bad(path, "is empty"),
    })
}
