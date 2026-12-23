//! Reads and checks proposals before anything is stored.
use crate::output::Failure;
use crate::schema;
use anamnesis_client::Draft;
use anamnesis_core::model::{Body, Collection, Id, Source, SourceKind};
use serde::Deserialize;
use serde_json::{Value, json};

/// Most that one push takes.
const MOST: usize = 100;
const FIELDS: [&str; 7] = ["type", "data", "collection", "source", "documents", "note", "replaces"];

#[derive(Deserialize)]
struct Item {
    #[serde(rename = "type")]
    kind: String,
    data: Value,
    collection: Option<Collection>,
    source: SourceKind,
    #[serde(default)]
    documents: Vec<Id>,
    note: Option<String>,
    replaces: Option<Replaces>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Replaces {
    pub id: Id,
    pub version_id: Id,
}

pub enum Proposals {
    New(Vec<Draft>),
    /// `collection` is None when the file does not name one.
    Edit { replaces: Replaces, draft: Box<Draft>, collection: Option<Collection> },
}

pub fn read(text: &str) -> Result<Proposals, Failure> {
    let value: Value = serde_json::from_str(text).map_err(|e| Failure::usage(format!("the file is not valid JSON (line {}, column {})", e.line(), e.column())))?;
    let values = match value {
        Value::Array(a) => a,
        v => vec![v],
    };
    let count = values.len();
    if !(1..=MOST).contains(&count) {
        return Err(Failure::usage(format!("give between 1 and {MOST} proposals")));
    }
    let (mut found, mut problems) = (vec![], vec![]);
    for (i, value) in values.into_iter().enumerate() {
        match item(value) {
            Ok(d) => found.push(d),
            Err(e) => problems.extend(e.into_iter().map(|e| if count > 1 { format!("[{i}] {e}") } else { e })),
        }
    }
    if !problems.is_empty() {
        return Err(Failure::new(4, "invalid_proposal", "the proposal is not valid, and nothing was saved")
            .details(problems)
            .hint("run `anamnesis schema KIND` for the exact fields, correct the file and propose again"));
    }
    if found.iter().any(|f| f.1.is_some()) && count > 1 {
        return Err(Failure::usage("propose a change to an existing record on its own, not in a list"));
    }
    let mut drafts = vec![];
    for (draft, replaces, collection) in found {
        match replaces {
            Some(replaces) => return Ok(Proposals::Edit { replaces, draft: Box::new(draft), collection }),
            None => drafts.push(draft),
        }
    }
    Ok(Proposals::New(drafts))
}

type Found = (Draft, Option<Replaces>, Option<Collection>);

/// Problems name fields and never repeat values: they may hold health information.
fn item(value: Value) -> Result<Found, Vec<String>> {
    let Some(object) = value.as_object() else { return Err(vec!["must be an object".into()]) };
    let one_of = |name: &str, known: &[&str]| {
        let v = object.get(name).filter(|v| !v.is_null())?;
        (!v.as_str().is_some_and(|s| known.contains(&s))).then(|| format!("{name}: must be one of: {}", known.join(", ")))
    };
    let problems: Vec<String> = [
        one_of("source", &["clinician", "self", "document", "ai_scan", "import", "device"]),
        one_of("collection", &["general", "sensitive", "wearable_raw"]),
        object.keys().any(|k| !FIELDS.contains(&k.as_str())).then(|| format!("has a field that is not known; the fields are: {}", FIELDS.join(", "))),
    ]
    .into_iter()
    .flatten()
    .chain(["type", "data", "source"].iter().filter(|k| object.get(**k).is_none_or(Value::is_null)).map(|k| format!("{k}: is missing")))
    .collect();
    if !problems.is_empty() {
        return Err(problems);
    }
    let mut item: Item = serde_json::from_value(value).map_err(|_| vec!["type and note must be text, documents a list of ids, and replaces {id, version_id}".to_string()])?;
    schema::conform(&item.kind, &mut item.data)?;
    let body: Body = serde_json::from_value(json!({ "type": item.kind, "data": { "value": item.data } })).map_err(|_| vec!["data: does not fit the schema".to_string()])?;
    if matches!(item.source, SourceKind::Document | SourceKind::AiScan) && item.documents.is_empty() {
        return Err(vec!["documents: name the document record that this came from, or use another source".into()]);
    }
    let draft = Draft {
        collection: item.collection.unwrap_or(Collection::General),
        source: Source { kind: item.source, person: None, confidence: None },
        documents: item.documents,
        note: item.note,
        body,
    };
    Ok((draft, item.replaces, item.collection))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allergy() -> Value {
        json!({ "type": "allergy", "source": "self", "data": { "substance": { "text": "Penicillin" }, "kind": "allergy", "severity": "unknown", "certainty": "suspected", "status": "active" } })
    }
    fn with(name: &str, value: Value) -> Value {
        let mut v = allergy();
        v[name] = value;
        v
    }
    fn failure(v: Value) -> Failure {
        read(&v.to_string()).err().expect("must be refused")
    }

    #[test]
    fn one_or_several() {
        assert!(matches!(read(&allergy().to_string()), Ok(Proposals::New(d)) if d.len() == 1 && d[0].collection == Collection::General));
        assert!(matches!(read(&json!([allergy(), allergy()]).to_string()), Ok(Proposals::New(d)) if d.len() == 2));
        let edit = with("replaces", json!({ "id": "a", "version_id": "b" }));
        assert!(matches!(read(&edit.to_string()), Ok(Proposals::Edit { collection: None, .. })));
        assert_eq!(failure(json!([edit, allergy()])).code, 2);
        assert_eq!(failure(json!([])).code, 2);
        assert_eq!(read("{oops").err().unwrap().code, 2);
    }

    #[test]
    fn mistakes_are_named_without_repeating_content() {
        let f = failure(json!([allergy(), with("source", json!("my secret"))]));
        assert_eq!(f.code, 4);
        assert_eq!(f.details, ["[1] source: must be one of: clinician, self, document, ai_scan, import, device"]);
        assert!(failure(with("state", json!("confirmed"))).details[0].contains("not known"));
        assert!(failure(with("source", json!("document"))).details[0].starts_with("documents:"));
        assert_eq!(failure(json!({ "type": "allergy", "data": {} })).details, ["source: is missing"]);
        assert!(failure(with("type", json!("nonsense"))).details[0].contains("not a kind"));
    }
}
