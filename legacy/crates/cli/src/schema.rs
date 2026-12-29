//! The record schema, read from the core crate's own source so that the two cannot drift apart.
//! Prints it as JSON Schema, and checks proposals against it with errors that name the field.
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::sync::LazyLock;

const SOURCE: &str = include_str!("../../core/src/model.rs");

#[derive(Debug, Clone, PartialEq)]
enum Kind {
    Text,
    Integer { min: i64, max: i64 },
    Number,
    Bool,
    Named(String),
    List(Box<Kind>),
    Maybe(Box<Kind>),
}
#[derive(Debug, Clone)]
struct Field {
    name: String,
    kind: Kind,
    doc: String,
}
#[derive(Debug, Clone)]
enum Definition {
    /// A plain value with a meaning, such as an id.
    Alias(Kind, &'static str),
    Choice(Vec<String>),
    Record(Vec<Field>),
    /// Objects told apart by "kind".
    Tagged(Vec<(String, Vec<Field>)>),
}
struct Model {
    types: BTreeMap<String, Definition>,
    /// Record kinds and their types, in the order of the core crate.
    kinds: Vec<(String, String)>,
}

static MODEL: LazyLock<Model> = LazyLock::new(|| read(SOURCE));

/// Rules that a field list cannot show, for the kinds where they matter.
fn advice(kind: &str) -> &'static str {
    match kind {
        "regimen" => {
            "Leave dose empty if it is missing or unreadable; never guess. The first regimen of a course is \"start\". A change is a new regimen, not an edit. \
             \"pause\" and \"stop\" have no product, dose or schedule; \"resume\" and \"reschedule\" repeat the dose and schedule. effective_from has no end. \
             A daily schedule uses times or meals, not both. Every step of a taper needs a readable dose; otherwise leave schedule empty and keep the words in instructions. \
             \"once\", cycles, tapers, every-N-days and courses of limited length need an exact start day: ask the user, never invent one."
        }
        "course" => "Propose a course together with its product and its first regimen (change \"start\").",
        "intake" => "An intake that names a regimen must also name its course. A skipped intake has no amount.",
        "symptom_entry" => "Severity 0 means the symptom was checked and absent. Do not add entries for days that were not logged.",
        "allergy" => "certainty is \"unknown\" unless the user or a document says that it is confirmed or suspected.",
        "section_status" => "Use none_known only when the user said so.",
        "recommendation" => "Copy the clinician's words exactly.",
        "lab_result" => "Copy the value, unit, range and flag as the lab printed them. Do not add a flag yourself. A number with no printed unit, such as INR, has the unit \"1\".",
        _ => "",
    }
}

fn snake(name: &str) -> String {
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_uppercase() && i > 0 {
            out.push('_');
        }
        out.extend(c.to_lowercase());
    }
    out
}

/// Text up to the brace that closes the one already open.
fn inside(text: &str) -> &str {
    let mut depth = 1;
    for (i, c) in text.char_indices() {
        match c {
            '{' => depth += 1,
            '}' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return &text[..i];
        }
    }
    text
}
fn block<'a>(source: &'a str, start: &str) -> &'a str {
    source.find(start).map_or("", |at| inside(&source[at + start.len()..]))
}

/// `(comment, code)` of each item that ends in a comma outside brackets.
fn items(body: &str) -> Vec<(String, String)> {
    let (mut out, mut doc, mut code, mut depth) = (vec![], String::new(), String::new(), 0);
    let mut rest = body;
    while let Some(c) = rest.chars().next() {
        let comment = if let Some(inner) = rest.strip_prefix("/**") {
            let end = inner.find("*/").unwrap_or(inner.len());
            Some((&inner[..end], (end + 5).min(rest.len())))
        } else if rest.starts_with("//") {
            let end = rest.find('\n').unwrap_or(rest.len());
            Some((rest[..end].trim_start_matches('/'), end))
        } else {
            None
        };
        if let Some((text, used)) = comment {
            doc = format!("{doc} {}", text.trim()).trim().to_string();
            rest = &rest[used..];
            continue;
        }
        match c {
            '<' | '(' | '[' | '{' => depth += 1,
            '>' | ')' | ']' | '}' => depth -= 1,
            _ => {}
        }
        if c == ',' && depth == 0 {
            out.push((std::mem::take(&mut doc), std::mem::take(&mut code).trim().to_string()));
        } else {
            code.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    if !code.trim().is_empty() {
        out.push((doc, code.trim().to_string()));
    }
    out
}

/// `(name, body)` of each `Name { body }`.
fn definitions(text: &str) -> Vec<(String, &str)> {
    let mut out = vec![];
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        let name = rest[..open].split_whitespace().last().unwrap_or("").to_string();
        let body = inside(&rest[open + 1..]);
        out.push((name, body));
        rest = &rest[(open + body.len() + 2).min(rest.len())..];
    }
    out
}

fn kind(text: &str) -> Kind {
    let text = text.trim();
    let within = |start: &str| text.strip_prefix(start).and_then(|t| t.strip_suffix('>'));
    if let Some(t) = within("Option<") {
        return Kind::Maybe(Box::new(kind(t)));
    }
    if let Some(t) = within("Vec<") {
        return Kind::List(Box::new(kind(t)));
    }
    match text {
        "String" => Kind::Text,
        "u8" => Kind::Integer { min: 0, max: u8::MAX.into() },
        "u32" => Kind::Integer { min: 0, max: u32::MAX.into() },
        "i32" => Kind::Integer { min: i32::MIN.into(), max: i32::MAX.into() },
        "u64" => Kind::Integer { min: 0, max: i64::MAX },
        "f64" => Kind::Number,
        "bool" => Kind::Bool,
        name => Kind::Named(name.to_string()),
    }
}
fn fields(body: &str) -> Vec<Field> {
    let field = |(doc, code): (String, String)| code.split_once(':').map(|(n, t)| Field { name: n.trim().to_string(), kind: kind(t), doc });
    items(body).into_iter().filter_map(field).collect()
}

fn read(source: &str) -> Model {
    let mut types = BTreeMap::new();
    for (name, body) in definitions(block(source, "\nchoices! {")) {
        let value = |(_, code): (String, String)| match code.split_once("rename = \"") {
            Some((_, renamed)) => renamed.split('"').next().unwrap_or("").to_string(),
            None => snake(&code),
        };
        types.insert(name, Definition::Choice(items(body).into_iter().map(value).collect()));
    }
    for (name, body) in definitions(block(source, "\nrecords! {")) {
        types.insert(name, Definition::Record(fields(body)));
    }
    // `pub enum Name { Variant { field: Type }, Other }`
    for part in source.split("\npub enum ").skip(1) {
        let Some((name, rest)) = part.split_once('{') else { continue };
        let variant = |(_, code): (String, String)| {
            let (name, body) = code.split_once('{').map_or((code.as_str(), ""), |(n, b)| (n, b.trim_end().trim_end_matches('}')));
            (snake(name.trim()), fields(body))
        };
        types.insert(name.trim().to_string(), Definition::Tagged(items(inside(rest)).into_iter().map(variant).collect()));
    }
    let kinds: Vec<(String, String)> = block(source, "\nbodies! {")
        .split(',')
        .filter_map(|v| v.trim().strip_suffix(')')?.split_once('('))
        .map(|(variant, name)| (snake(variant), name.to_string()))
        .collect();
    types.insert("RecordKind".into(), Definition::Choice(kinds.iter().map(|k| k.0.clone()).collect()));
    let any = Kind::Integer { min: i64::MIN, max: i64::MAX };
    for (name, kind, doc) in [
        ("Id", Kind::Text, "Lowercase UUID v4 of a record. In a list of proposals, \"@0\", \"@1\"... mean the first, second... of them."),
        ("Decimal", Kind::Text, "A decimal number as text with a point, digits as written, such as \"0.50\"."),
        ("Timestamp", any, "UTC, in milliseconds since 1970."),
        ("LocalDate", Kind::Text, "YYYY-MM-DD"),
    ] {
        types.insert(name.into(), Definition::Alias(kind, doc));
    }
    Model { types, kinds }
}

pub fn kinds() -> impl Iterator<Item = &'static str> {
    MODEL.kinds.iter().map(|k| k.0.as_str())
}

// --- JSON Schema ---

fn describe(kind: &Kind, used: &mut Vec<String>) -> Value {
    match kind {
        Kind::Text => json!({ "type": "string" }),
        Kind::Integer { min, max } => {
            let mut v = json!({ "type": "integer" });
            if *min > i64::MIN {
                v["minimum"] = json!(min);
            }
            if *max < i64::MAX {
                v["maximum"] = json!(max);
            }
            v
        }
        Kind::Number => json!({ "type": "number" }),
        Kind::Bool => json!({ "type": "boolean" }),
        Kind::List(k) => json!({ "type": "array", "items": describe(k, used) }),
        Kind::Maybe(k) => json!({ "anyOf": [describe(k, used), { "type": "null" }] }),
        Kind::Named(name) => {
            if !used.contains(name) {
                used.push(name.clone());
            }
            json!({ "$ref": format!("#/$defs/{name}") })
        }
    }
}
fn object(fields: &[Field], tag: Option<&str>, used: &mut Vec<String>) -> Value {
    let (mut properties, mut required) = (Map::new(), vec![]);
    if let Some(tag) = tag {
        properties.insert("kind".into(), json!({ "const": tag }));
        required.push("kind".to_string());
    }
    for f in fields {
        let mut v = describe(&f.kind, used);
        if !f.doc.is_empty() {
            v["description"] = json!(f.doc);
        }
        properties.insert(f.name.clone(), v);
        if !matches!(f.kind, Kind::Maybe(_) | Kind::List(_)) {
            required.push(f.name.clone());
        }
    }
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false })
}
fn define(name: &str, used: &mut Vec<String>) -> Value {
    match MODEL.types.get(name) {
        None => json!({}),
        Some(Definition::Alias(kind, doc)) => {
            let mut v = describe(kind, used);
            v["description"] = json!(doc);
            v
        }
        Some(Definition::Choice(values)) => json!({ "enum": values }),
        Some(Definition::Record(fields)) => object(fields, None, used),
        Some(Definition::Tagged(variants)) => json!({ "oneOf": variants.iter().map(|(tag, f)| object(f, Some(tag), used)).collect::<Vec<_>>() }),
    }
}

/// JSON Schema of one proposal of this kind, as `propose` takes it.
pub fn json_schema(kind: &str) -> Option<Value> {
    let (_, name) = MODEL.kinds.iter().find(|k| k.0 == kind)?;
    let mut used = vec![name.clone(), "Collection".into(), "SourceKind".into(), "Id".into()];
    let (mut defs, mut done) = (Map::new(), 0);
    while done < used.len() {
        let name = used[done].clone();
        let v = define(&name, &mut used);
        defs.insert(name, v);
        done += 1;
    }
    Some(json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "title": format!("Proposal of kind {kind}"),
        "description": format!("Lists and fields that may be null can be left out. {}", advice(kind)).trim(),
        "type": "object",
        "properties": {
            "type": { "const": kind },
            "data": { "$ref": format!("#/$defs/{name}") },
            "collection": { "$ref": "#/$defs/Collection", "description": "Defaults to \"general\"; a change stays where the record is" },
            "source": { "$ref": "#/$defs/SourceKind", "description": "Where the information came from: \"self\" for what the user told you, \"clinician\" for what a clinician said. \"document\" and \"ai_scan\" need documents" },
            "documents": { "type": "array", "items": { "$ref": "#/$defs/Id" }, "description": "Document records that back this up" },
            "note": { "type": ["string", "null"], "description": "Say what you are unsure of" },
            "replaces": {
                "type": "object", "description": "Only to propose a change to an existing record. Then data is the full new data, not only what changed",
                "properties": { "id": { "$ref": "#/$defs/Id" }, "version_id": { "$ref": "#/$defs/Id", "description": "version_id of the record as you read it" } },
                "required": ["id", "version_id"], "additionalProperties": false,
            },
        },
        "required": ["type", "data", "source"],
        "additionalProperties": false,
        "$defs": defs,
    }))
}

// --- Checking ---

/// Checks the data of a record and fills in lists that were left out. Errors name places, never values.
pub fn conform(kind: &str, data: &mut Value) -> Result<(), Vec<String>> {
    let Some((_, name)) = MODEL.kinds.iter().find(|k| k.0 == kind) else {
        return Err(vec!["type: is not a kind of record; run `anamnesis schema` for the list".into()]);
    };
    let mut problems = vec![];
    check(&Kind::Named(name.clone()), data, "data", &mut problems);
    if problems.is_empty() { Ok(()) } else { Err(problems) }
}

fn check(kind: &Kind, value: &mut Value, at: &str, problems: &mut Vec<String>) {
    let mut expect = |ok: bool, what: &str| {
        if !ok {
            problems.push(format!("{at}: must be {what}"));
        }
    };
    match kind {
        Kind::Text => expect(value.is_string(), "text"),
        Kind::Number => expect(value.is_number(), "a number"),
        Kind::Bool => expect(value.is_boolean(), "true or false"),
        Kind::Integer { min, max } => {
            let what = if *min == 0 { format!("a whole number from 0 to {max}") } else { "a whole number".into() };
            expect(value.as_i64().is_some_and(|n| (*min..=*max).contains(&n)), &what);
        }
        Kind::Maybe(_) if value.is_null() => {}
        Kind::Maybe(k) => check(k, value, at, problems),
        Kind::List(k) => match value.as_array_mut() {
            Some(items) => items.iter_mut().enumerate().for_each(|(i, v)| check(k, v, &format!("{at}[{i}]"), problems)),
            None => expect(false, "a list"),
        },
        Kind::Named(name) => match MODEL.types.get(name) {
            None => problems.push(format!("{at}: cannot be checked")),
            Some(Definition::Alias(k, _)) => check(k, value, at, problems),
            Some(Definition::Choice(values)) => expect(value.as_str().is_some_and(|s| values.iter().any(|v| v == s)), &format!("one of: {}", values.join(", "))),
            Some(Definition::Record(fields)) => check_object(fields, value, at, false, problems),
            Some(Definition::Tagged(variants)) => {
                let tag = value.get("kind").and_then(Value::as_str).unwrap_or("").to_string();
                match variants.iter().find(|v| v.0 == tag) {
                    Some((_, fields)) => check_object(fields, value, at, true, problems),
                    None => problems.push(format!("{at}.kind: must be one of: {}", variants.iter().map(|v| v.0.as_str()).collect::<Vec<_>>().join(", "))),
                }
            }
        },
    }
}
fn check_object(fields: &[Field], value: &mut Value, at: &str, tagged: bool, problems: &mut Vec<String>) {
    let Some(object) = value.as_object_mut() else {
        problems.push(format!("{at}: must be an object"));
        return;
    };
    for key in object.keys() {
        if !(fields.iter().any(|f| f.name == *key) || tagged && key == "kind") {
            let known = fields.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ");
            let key: String = key.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').take(40).collect();
            problems.push(format!("{at}.{key}: is not a field here; the fields are: {known}"));
        }
    }
    for f in fields {
        let at = format!("{at}.{}", f.name);
        match object.get_mut(&f.name) {
            Some(v) => check(&f.kind, v, &at, problems),
            None if matches!(f.kind, Kind::List(_)) => {
                object.insert(f.name.clone(), json!([]));
            }
            None if matches!(f.kind, Kind::Maybe(_)) => {}
            None => problems.push(format!("{at}: is missing")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anamnesis_core::model::{self, Body, RecordKind};

    #[test]
    fn every_type_in_the_core_model_is_understood() {
        assert_eq!(kinds().count(), 26);
        for kind in kinds() {
            serde_json::from_value::<RecordKind>(json!(kind)).unwrap();
            let schema = json_schema(kind).unwrap();
            for (name, d) in schema["$defs"].as_object().unwrap() {
                assert_ne!(*d, json!({}), "{name} was not read");
            }
        }
    }

    /// The fewest fields that the schema allows, or all of them.
    fn sample(kind: &Kind, full: bool) -> Value {
        match kind {
            Kind::Text => json!("x"),
            Kind::Integer { .. } => json!(1),
            Kind::Number => json!(0.5),
            Kind::Bool => json!(true),
            Kind::Maybe(k) | Kind::List(k) if !full => if matches!(kind, Kind::List(_)) { json!([]) } else { let _ = k; Value::Null },
            Kind::Maybe(k) => sample(k, full),
            Kind::List(k) => json!([sample(k, full)]),
            Kind::Named(n) => match &MODEL.types[n] {
                Definition::Alias(k, _) => sample(k, full),
                Definition::Choice(v) => json!(v.last().unwrap()),
                Definition::Record(f) => sample_object(f, full, None),
                Definition::Tagged(v) => sample_object(&v[0].1, full, Some(&v[0].0)),
            },
        }
    }
    fn sample_object(fields: &[Field], full: bool, tag: Option<&str>) -> Value {
        let kept = fields.iter().filter(|f| full || !matches!(f.kind, Kind::Maybe(_) | Kind::List(_)));
        let mut o: Map<String, Value> = kept.map(|f| (f.name.clone(), sample(&f.kind, full))).collect();
        o.extend(tag.map(|t| ("kind".to_string(), json!(t))));
        Value::Object(o)
    }

    /// The parsed schema and the real types agree in both directions.
    #[test]
    fn what_passes_the_check_is_what_serde_accepts() {
        for (kind, name) in &MODEL.kinds {
            for full in [false, true] {
                let mut data = sample(&Kind::Named(name.clone()), full);
                conform(kind, &mut data).unwrap_or_else(|e| panic!("{kind}: {e:?}"));
                let body: Body = serde_json::from_value(json!({ "type": kind, "data": { "value": data } })).unwrap_or_else(|e| panic!("{kind}: {e}"));
                if full {
                    assert_eq!(serde_json::to_value(&body).unwrap()["data"]["value"], data, "a field of {kind} was lost");
                }
            }
        }
        fn round<T: serde::de::DeserializeOwned + serde::Serialize>(v: &Value) -> Option<Value> {
            serde_json::to_value(serde_json::from_value::<T>(v.clone()).ok()?).ok()
        }
        let mut tagged = 0;
        for (name, d) in &MODEL.types {
            let Definition::Tagged(variants) = d else { continue };
            for (tag, fields) in variants {
                let v = sample_object(fields, true, Some(tag));
                let back = match name.as_str() {
                    "ScheduleKind" => round::<model::ScheduleKind>(&v),
                    "ScheduleEnd" => round::<model::ScheduleEnd>(&v),
                    "Decider" => round::<model::Decider>(&v),
                    "IntakeReason" => round::<model::IntakeReason>(&v),
                    "ResultValue" => round::<model::ResultValue>(&v),
                    _ => None,
                };
                assert_eq!(back, Some(v), "{name}.{tag}");
            }
            tagged += 1;
        }
        assert_eq!(tagged, 5);
    }

    #[test]
    fn errors_name_the_place_and_not_the_value() {
        let mut data = json!({ "substance": { "text": "Secretin", "codes": [{ "system": 1 }] }, "kind": "allergic", "severity": "mild", "certainty": "confirmed", "status": "active", "dosage": "5" });
        let e = conform("allergy", &mut data).unwrap_err().join("\n");
        for part in ["data.substance.codes[0].system: must be text", "data.substance.codes[0].label: is missing", "data.kind: must be one of: allergy, intolerance, side_effect", "data.dosage: is not a field"] {
            assert!(e.contains(part), "{part} not in\n{e}");
        }
        assert!(!e.contains("Secretin") && !e.contains("allergic"));
    }
}
