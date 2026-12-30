#![no_main]
//! What an AI program sends to `hl mcp`. Without permission it gets no word of the record, and it never saves anything.
use hl_core::{Core, Draft, Env, Id, id_hex, parse_id};
use hl_mcp::Server;
use std::cell::RefCell;

fn world(allowed: bool) -> (Server, Id) {
    let mut core = Core::in_memory(Env::system(Some("Europe/Berlin".into())).unwrap()).unwrap();
    let mum = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
    let data = serde_json::json!({"name": "Marmalade"});
    core.add(&mum, Draft::from_json("SymptomObserved", &data, "cli").unwrap()).unwrap();
    if allowed {
        core.allow_ai("Claude", &mum, false, None).unwrap();
    }
    (Server::new(core, "/nowhere".into(), mum, Some("Claude".into())), mum)
}
thread_local!(static WORLDS: RefCell<[(Server, Id); 2]> = RefCell::new([world(false), world(true)]));

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((first, rest)) = data.split_first() else { return };
    WORLDS.with(|w| {
        let allowed = first % 2 == 1;
        let (server, mum) = &mut w.borrow_mut()[usize::from(allowed)];
        // As it is, and as the arguments of a call for the right person.
        let mut lines = vec![rest.to_vec()];
        let tools = hl_tools::definitions(true);
        let name = tools[usize::from(first / 2) % tools.len()].name;
        let text = String::from_utf8_lossy(rest).replacen("PERSON", &id_hex(mum), 1);
        if let Ok(arguments) = serde_json::from_str::<serde_json::Value>(&text) {
            let call = serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": name, "arguments": arguments}});
            lines.push(call.to_string().into_bytes());
        }
        for line in lines {
            let answer = server.message(&line).map(|a| a.to_string()).unwrap_or_default();
            let echo = String::from_utf8_lossy(&line).contains("Marmalade");
            assert!(allowed || echo || !answer.contains("Marmalade"));
            assert!(!answer.contains("\"saved\":true"));
        }
    });
});
