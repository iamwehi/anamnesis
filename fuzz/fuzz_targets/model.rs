#![no_main]
//! What a model sends: the answer itself, and the arguments of its calls. Nothing may be saved.
use hl_chat::{Chat, Config};
use hl_core::{Core, Env, Id, id_hex, parse_id};
use std::cell::RefCell;

thread_local!(static WORLD: RefCell<(Core, Id)> = RefCell::new({
    let mut core = Core::in_memory(Env::system(Some("Europe/Berlin".into())).unwrap()).unwrap();
    let mum = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
    (core, mum)
}));

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((first, rest)) = data.split_first() else { return };
    hl_chat::read_reply(rest);
    WORLD.with(|w| {
        let (core, mum) = &mut *w.borrow_mut();
        let before = core.state(mum).unwrap().timeline().len();
        let mut chat = Chat::new(core, *mum, Config::default()).unwrap();
        chat.say("Hello").unwrap();
        let tools = hl_tools::definitions(true);
        let name = tools[usize::from(*first) % tools.len()].name;
        // The person is right, so that the rest is read too.
        let text = String::from_utf8_lossy(rest).replacen("PERSON", &id_hex(mum), 1);
        let call = serde_json::json!({"id": "1", "function": {"name": name, "arguments": text}});
        let answer = serde_json::json!({"choices": [{"finish_reason": "tool_calls", "message": {"content": null, "tool_calls": [call]}}]});
        let _ = chat.take(core, answer.to_string().as_bytes());
        for card in chat.cards() {
            card.shown(core).unwrap();
        }
        assert_eq!(core.state(mum).unwrap().timeline().len(), before);
    });
});
