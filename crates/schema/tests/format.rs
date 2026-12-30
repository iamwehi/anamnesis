//! `FORMAT.md` lists the types and fields that the code has. `HL_UPDATE=1` writes the list anew.
use hl_schema::{COLLECTIONS, Field, Kind, TYPES};
use std::{env, fmt::Write, fs, path::Path};

/// What an object with these fields is called in the text.
fn object(fields: &[Field]) -> String {
    let names: Vec<_> = fields.iter().map(|f| f.name).collect();
    match names[..] {
        ["system", "value"] => return "code".into(),
        ["name", "specialty", "place"] => return "clinician".into(),
        ["amount", "unit"] => return "dose".into(),
        ["rule", "times", "zone", "follow"] => return "schedule".into(),
        _ => {}
    }
    format!("`{{{}}}`", fields.iter().map(plain).collect::<Vec<_>>().join(", "))
}
fn plain(f: &Field) -> String {
    format!("{}{}: {}", f.name, if f.required { "" } else { "?" }, kind(&f.kind).replace('`', ""))
}
fn kind(k: &Kind) -> String {
    let words = |list: &[&str]| list.iter().map(|w| format!("`{w}`")).collect::<Vec<_>>().join(", ");
    match k {
        Kind::Text => "text".into(),
        Kind::Unit => "text, can be empty".into(),
        Kind::Enum(list) => format!("one of {}", words(list)),
        Kind::Open(list) => format!("text, such as {}", words(list)),
        Kind::Bool => "true or false".into(),
        Kind::Uint => "number".into(),
        Kind::Bytes16 => "16 bytes".into(),
        Kind::Bytes32 => "32 bytes".into(),
        Kind::Date => "date".into(),
        Kind::PartialDate => "partial date".into(),
        Kind::Decimal => "decimal".into(),
        Kind::Hhmm => "time".into(),
        Kind::Moment => "moment".into(),
        Kind::Slot => "slot".into(),
        Kind::Id([]) => "ID".into(),
        Kind::Id(types) => format!("ID of {}", words(types)),
        Kind::IdOrText => "ID or text".into(),
        Kind::DecimalOrText => "decimal or text".into(),
        Kind::List(item, 0) => format!("list of {}", kind(item)),
        Kind::List(item, least) => format!("list of {}, at least {least}", kind(item)),
        Kind::Object(fields) => object(fields),
        Kind::Rule => "rule".into(),
        Kind::AnyMap => "map".into(),
    }
}

fn list() -> String {
    let mut out = String::new();
    for collection in COLLECTIONS.iter().map(|c| Some(*c)).chain([None]) {
        let title = collection.map_or("Collection of the target".into(), |c| format!("Collection `{c}`"));
        write!(out, "\n**{title}**\n\n| Type | Data |\n| --- | --- |\n").unwrap();
        for t in TYPES.iter().filter(|t| t.collection == collection) {
            let one = |f: &Field| format!("`{}`{} {}", f.name, if f.required { "" } else { "?" }, kind(&f.kind));
            writeln!(out, "| `{}` | {} |", t.name, t.fields.iter().map(one).collect::<Vec<_>>().join("; ")).unwrap();
        }
    }
    out + "\n"
}

#[test]
fn the_document_lists_every_type_and_field() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../FORMAT.md");
    // Git on Windows may have changed the line ends.
    let text = fs::read_to_string(&path).unwrap().replace("\r\n", "\n");
    let (before, rest) = text.split_once("<!-- types:").unwrap();
    let (first, rest) = rest.split_once('\n').unwrap();
    let (old, after) = rest.split_once("<!-- end of types -->").unwrap();
    if env::var_os("HL_UPDATE").is_some() {
        let new = format!("{before}<!-- types:{first}\n{}<!-- end of types -->{after}", list());
        return fs::write(path, new).unwrap();
    }
    assert!(old == list(), "FORMAT.md is not up to date: run HL_UPDATE=1 cargo test -p hl-schema --test format");
}
