#![allow(dead_code)]
use hl_core::*;
use serde_json::{Value as Json, json};
use std::path::Path;

pub fn env() -> Env {
    Env::system(Some("Europe/Berlin".into())).unwrap()
}
pub fn open(dir: &Path) -> Core {
    Core::open(&dir.join("data"), &KeyFile(dir.join("key")), env()).unwrap()
}
pub fn create(dir: &Path) -> (Core, Id) {
    let mut core = Core::create(&dir.join("data"), &KeyFile(dir.join("key")), env()).unwrap();
    let p = core.add_person("Mum", "cli").unwrap();
    (core, parse_id(&p.id).unwrap())
}
pub fn add(core: &mut Core, p: &Id, kind: &str, data: Json) -> String {
    core.add(p, Draft::from_json(kind, &data, "cli").unwrap()).unwrap_or_else(|e| panic!("{kind}: {e}")).id
}
pub fn note(core: &mut Core, p: &Id, text: &str) -> Result<Record> {
    core.add(p, Draft::from_json("NoteAdded", &json!({ "text": text }), "cli").unwrap())
}
pub fn snapshot(core: &Core, p: &Id) -> Json {
    let now = "2027-01-10T12:00:00Z".parse().unwrap();
    core.state(p).unwrap().snapshot("2027-01-10".parse().unwrap(), &time::zone("Europe/Berlin").unwrap(), now)
}
