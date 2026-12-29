//! Section 12.3: an AI program on this computer reads what it was allowed to, and saves nothing by itself.
use hl_core::{Core, Draft, Env, Id, KeyFile, id_hex, parse_id};
use hl_mcp::{Desk, Server, is_running};
use serde_json::{Value as Json, json};
use std::{
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicI64, Ordering::SeqCst},
    },
    time::Duration,
};

struct Kit {
    directory: tempfile::TempDir,
    clock: Arc<AtomicI64>,
    core: Core,
    mum: Id,
}
fn open(directory: &Path, clock: &Arc<AtomicI64>, new: bool) -> Core {
    let mut env = Env::system(Some("Europe/Berlin".into())).unwrap();
    let clock = clock.clone();
    env.clock = Box::new(move || jiff::Timestamp::from_second(clock.load(SeqCst)).unwrap());
    let key = KeyFile(directory.join("key"));
    if new { Core::create(directory, &key, env) } else { Core::open(directory, &key, env) }.unwrap()
}
impl Kit {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let now: jiff::Timestamp = "2027-01-15T11:00:00Z".parse().unwrap();
        let clock = Arc::new(AtomicI64::new(now.as_second()));
        let mut core = open(directory.path(), &clock, true);
        let mum = parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
        Self { directory, clock, core, mum }
    }
    fn add(&mut self, kind: &str, data: Json) -> String {
        self.core.add(&self.mum, Draft::from_json(kind, &data, "cli").unwrap()).unwrap().id
    }
    /// `hl mcp`, with its own connection to the database.
    fn server(&self) -> Server {
        let core = open(self.directory.path(), &self.clock, false);
        let mut s = Server::new(core, self.directory.path().into(), self.mum, Some("Claude".into()));
        s.wait = Duration::from_secs(20);
        s
    }
    fn seen(&mut self) -> Vec<Json> {
        self.core.refresh().unwrap();
        let all = self.core.export_events(&self.mum).unwrap();
        all.into_iter().filter(|e| e["type"] == "AccessLogged").map(|e| e["data"].clone()).collect()
    }
    fn count(&mut self, kind: &str) -> usize {
        self.core.refresh().unwrap();
        self.core.export_events(&self.mum).unwrap().iter().filter(|e| e["type"] == kind).count()
    }
}
fn ask(s: &mut Server, method: &str, params: Json) -> Json {
    let line = json!({"jsonrpc": "2.0", "id": 7, "method": method, "params": params}).to_string();
    let answer = s.message(line.as_bytes()).unwrap();
    assert_eq!((&answer["id"], &answer["jsonrpc"]), (&json!(7), &json!("2.0")));
    answer
}
/// What the model sees, and whether it is an error.
fn call(s: &mut Server, person: &Id, tool: &str, mut arguments: Json) -> (Json, bool) {
    arguments["person"] = json!(id_hex(person));
    let r = ask(s, "tools/call", json!({"name": tool, "arguments": arguments}));
    let text = r["result"]["content"][0]["text"].as_str().unwrap_or_else(|| panic!("{r}"));
    (serde_json::from_str(text).unwrap(), r["result"]["isError"] == true)
}
fn tools(s: &mut Server) -> Vec<(String, bool)> {
    let r = ask(s, "tools/list", json!({}));
    let one = |t: &Json| (t["name"].as_str().unwrap().into(), t["annotations"]["readOnlyHint"].as_bool().unwrap());
    r["result"]["tools"].as_array().unwrap().iter().map(one).collect()
}

#[test]
fn nothing_without_the_users_permission() {
    let mut k = Kit::new();
    k.add("NoteAdded", json!({"text": "secret garden"}));
    let mut s = k.server();
    let mum = k.mum;
    let hello = ask(&mut s, "initialize", json!({"protocolVersion": "2025-03-26", "clientInfo": {"name": "Other"}}));
    assert_eq!(hello["result"]["protocolVersion"], "2025-03-26");
    let (r, failed) = call(&mut s, &mum, "timeline", json!({}));
    assert!(failed && !r.to_string().contains("garden"), "{r}");
    assert!(k.seen().is_empty());

    // Another AI's permission is not this one's.
    k.core.allow_ai("Grok", &mum, true, None).unwrap();
    assert!(call(&mut s, &mum, "timeline", json!({})).1);
    // For 30 days, and only to read.
    k.core.allow_ai("Claude", &mum, false, None).unwrap();
    let (r, failed) = call(&mut s, &mum, "timeline", json!({}));
    assert!(!failed && r.to_string().contains("garden"), "{r}");
    assert!(tools(&mut s).iter().all(|(_, read)| *read) && tools(&mut s).len() == 6);
    let _desk = Desk::open(k.directory.path()).unwrap().unwrap();
    assert!(call(&mut s, &mum, "log_symptom", json!({"name": "Cough"})).1);
    k.clock.fetch_add(30 * 24 * 3600 - 1, SeqCst);
    assert!(!call(&mut s, &mum, "timeline", json!({})).1);
    k.clock.fetch_add(1, SeqCst);
    assert!(call(&mut s, &mum, "timeline", json!({})).1, "it ends after 30 days");
    // It ends at once if the user says so.
    k.core.allow_ai("Claude", &mum, false, None).unwrap();
    assert!(!call(&mut s, &mum, "timeline", json!({})).1);
    k.core.stop_ai("Claude", &mum).unwrap();
    assert!(call(&mut s, &mum, "timeline", json!({})).1);
}

#[test]
fn every_call_is_written_down() {
    let mut k = Kit::new();
    k.add("SymptomObserved", json!({"name": "Cough"}));
    k.add("PrivateRecordAdded", json!({"title": "Diary", "text": "hidden thing"}));
    let mum = k.mum;
    k.core.allow_ai("Claude", &mum, false, None).unwrap();
    let mut s = k.server();
    let (r, _) = call(&mut s, &mum, "timeline", json!({}));
    assert!(r.to_string().contains("Cough") && !r.to_string().contains("hidden thing"), "{r}");
    call(&mut s, &mum, "list_medicines", json!({}));
    assert!(call(&mut s, &mum, "medicine_history", json!({"medicine": "nothing"})).1);
    let tool = |t: &str| k_tool(t);
    let seen = k.seen();
    assert_eq!(
        seen.iter().map(|a| a["tool"].clone()).collect::<Vec<_>>(),
        ["timeline", "list_medicines", "medicine_history"].map(tool)
    );
    assert!(seen.iter().all(|a| a["accessor"] == "Claude"));
    assert!(seen[0]["collections"].as_array().unwrap().contains(&json!("symptoms")), "{}", seen[0]);
    // Another person: nothing is read, also if the AI knows the ID.
    let dad = parse_id(&k.core.add_person("Dad", "cli").unwrap().id).unwrap();
    k.core.allow_ai("Claude", &dad, false, None).unwrap();
    assert!(call(&mut s, &dad, "timeline", json!({})).1, "the session is Mum's");
}
fn k_tool(t: &str) -> Json {
    json!(t)
}

/// The app in another thread, with its own connection. `act` gets the cards of the first question.
fn app(k: &Kit, act: impl FnOnce(&mut Desk, &mut Core, Vec<String>) + Send + 'static) -> std::thread::JoinHandle<()> {
    let (directory, clock) = (k.directory.path().to_owned(), k.clock.clone());
    let (ready, wait) = std::sync::mpsc::channel();
    let app = std::thread::spawn(move || {
        let mut core = open(&directory, &clock, false);
        let mut desk = Desk::open(&directory).unwrap().unwrap();
        ready.send(()).unwrap();
        for _ in 0..400 {
            if desk.look(&mut core).unwrap() {
                let cards = desk.list()[0].cards().iter().map(|c| c.proposal.id.clone()).collect();
                return act(&mut desk, &mut core, cards);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("nobody asked");
    });
    wait.recv().unwrap();
    app
}

#[test]
fn an_entry_needs_a_yes_in_the_app() {
    let mut k = Kit::new();
    let mum = k.mum;
    k.core.allow_ai("Claude", &mum, true, None).unwrap();
    let mut s = k.server();
    assert_eq!(tools(&mut s).len(), 11);
    // Without the app nothing waits and nothing is saved later.
    let (r, failed) = call(&mut s, &mum, "log_symptom", json!({"name": "Cough"}));
    assert!(failed && r["error"].as_str().unwrap().contains("not open"), "{r}");
    assert!(k.core.asked().unwrap().is_empty());

    let a = app(&k, |desk, core, cards| drop(desk.save(core, &cards[0]).unwrap()));
    let (r, failed) = call(&mut s, &mum, "log_symptom", json!({"name": "Cough"}));
    a.join().unwrap();
    assert!(!failed && r["entries"][0]["saved"] == true, "{r}");
    assert_eq!(k.count("SymptomObserved"), 1);

    let a = app(&k, |desk, core, cards| desk.put_away(core, &cards[0]).unwrap());
    let (r, failed) = call(&mut s, &mum, "log_symptom", json!({"name": "Fever"}));
    a.join().unwrap();
    assert!(!failed && r["entries"][0]["saved"] == false, "{r}");
    assert_eq!(k.count("SymptomObserved"), 1);
    assert_eq!(k.seen().len(), 3, "also the one that was refused");

    // The app was closed in the middle.
    let a = app(&k, |_, _, _| ());
    let (r, failed) = call(&mut s, &mum, "log_symptom", json!({"name": "Rash"}));
    a.join().unwrap();
    assert!(failed && r["error"].as_str().unwrap().contains("closed"), "{r}");
    assert_eq!(k.count("SymptomObserved"), 1);
    assert!(!is_running(k.directory.path()));
}

#[test]
fn the_app_checks_for_itself() {
    let mut k = Kit::new();
    let mum = k.mum;
    let mut desk = Desk::open(k.directory.path()).unwrap().unwrap();
    assert!(Desk::open(k.directory.path()).unwrap().is_none(), "only one app");
    k.core.allow_ai("Claude", &mum, false, None).unwrap();
    let arguments = json!({"person": id_hex(&mum), "name": "Cough"});
    let id = k.core.ask_app(&mum, "Claude", "log_symptom", &arguments).unwrap();
    assert!(!desk.look(&mut k.core).unwrap(), "this AI only reads");
    assert!(matches!(k.core.told(&id).unwrap(), hl_core::Told::Answer(a) if a["error"].is_string()));

    k.core.allow_ai("Claude", &mum, true, None).unwrap();
    // A question about one person with arguments about another.
    let dad = parse_id(&k.core.add_person("Dad", "cli").unwrap().id).unwrap();
    let other = json!({"person": id_hex(&dad), "name": "Cough"});
    k.core.ask_app(&mum, "Claude", "log_symptom", &other).unwrap();
    assert!(!desk.look(&mut k.core).unwrap());
    // A question that nobody waits for any more is not shown.
    k.core.ask_app(&mum, "Claude", "log_symptom", &arguments).unwrap();
    k.clock.fetch_add(3600, SeqCst);
    assert!(!desk.look(&mut k.core).unwrap() && desk.list().is_empty());
}

/// Nothing readable, not even with the key of the database.
#[test]
fn a_waiting_question_is_sealed() {
    let mut k = Kit::new();
    let mum = k.mum;
    k.core.ask_app(&mum, "Claude", "log_symptom", &json!({"person": id_hex(&mum), "name": "Cough"})).unwrap();
    let secret = hl_core::SecretStore::load(&KeyFile(k.directory.path().join("key"))).unwrap();
    let mut db = hl_store::Database::open(k.directory.path(), &secret.database).unwrap();
    let all = db.read(|tx| tx.metas("ai-asked/")).unwrap();
    assert_eq!(all.len(), 1);
    let text = String::from_utf8_lossy(&all[0].1).into_owned();
    assert!(!text.contains("Cough") && !text.contains("log_symptom") && !text.contains("Claude"), "{text}");
}

#[test]
fn messages_that_are_not_right() {
    let k = Kit::new();
    let mut s = k.server();
    let code = |s: &mut Server, line: &str| s.message(line.as_bytes()).map(|a| a["error"]["code"].clone());
    assert_eq!(code(&mut s, "{"), Some(json!(-32700)));
    assert_eq!(code(&mut s, "[]"), Some(json!(-32600)));
    assert_eq!(code(&mut s, r#"{"jsonrpc":"2.0","id":{},"method":"ping"}"#), Some(json!(-32600)));
    assert_eq!(code(&mut s, r#"{"jsonrpc":"2.0","id":1,"method":"resources/list"}"#), Some(json!(-32601)));
    assert_eq!(
        code(&mut s, r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"rm"}}"#),
        Some(json!(-32602))
    );
    assert_eq!(code(&mut s, r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#), None);
    assert_eq!(code(&mut s, r#"{"jsonrpc":"2.0","id":1,"result":{}}"#), None);

    // One long line does not end the conversation, and does not become two messages.
    let ping = r#"{"jsonrpc":"2.0","id":"a","method":"ping"}"#;
    let input = format!("{}{ping}\n{ping}\n", " ".repeat(1 << 20));
    let mut out = Vec::new();
    s.serve(&mut input.as_bytes(), &mut out).unwrap();
    let out = String::from_utf8(out).unwrap();
    let lines: Vec<Json> = out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(lines.len(), 2, "{out}");
    assert_eq!((&lines[0]["error"]["code"], &lines[1]["id"]), (&json!(-32600), &json!("a")));
}

#[test]
fn a_program_without_access_does_not_learn_the_name() {
    let mut k = Kit::new();
    let mum = k.mum;
    let mut s = k.server();
    let hello = ask(&mut s, "initialize", json!({}));
    assert!(!hello.to_string().contains("Mum"), "{hello}");
    k.core.allow_ai("Claude", &mum, true, None).unwrap();
    assert!(ask(&mut s, "initialize", json!({})).to_string().contains("Mum"));
    assert!(k.seen().is_empty());
}

#[test]
fn refused_calls_are_written_down_too() {
    let mut k = Kit::new();
    let mum = k.mum;
    let dad = parse_id(&k.core.add_person("Dad", "cli").unwrap().id).unwrap();
    let mut s = k.server();
    k.core.allow_ai("Claude", &mum, true, None).unwrap();
    // The app is closed, then the person is wrong, then the app is there but does not look.
    assert!(call(&mut s, &mum, "log_symptom", json!({"name": "Cough"})).1);
    assert_eq!(k.seen().len(), 1);
    assert!(call(&mut s, &dad, "log_symptom", json!({"name": "Cough"})).1);
    assert_eq!(k.seen().len(), 2);
    let _desk = Desk::open(k.directory.path()).unwrap().unwrap();
    s.wait = Duration::from_millis(300);
    assert!(call(&mut s, &mum, "log_symptom", json!({"name": "Cough"})).1);
    assert_eq!(k.seen().len(), 3);
}

#[test]
fn the_same_call_asks_for_the_answer() {
    let mut k = Kit::new();
    let mum = k.mum;
    k.core.allow_ai("Claude", &mum, true, None).unwrap();
    let mut s = k.server();
    s.wait = Duration::from_millis(1500);
    let cough = json!({"name": "Cough"});
    let (go, next) = std::sync::mpsc::channel::<()>();
    let app = app(&k, move |desk, core, cards| {
        next.recv().unwrap();
        // The call came twice, and there is still one card.
        assert!(!desk.look(core).unwrap() && desk.list().len() == 1);
        desk.save(core, &cards[0]).unwrap();
        next.recv().unwrap();
    });
    let (r, failed) = call(&mut s, &mum, "log_symptom", cough.clone());
    assert!(!failed && r.to_string().contains("not decided yet"), "{r}");
    let (r, _) = call(&mut s, &mum, "log_symptom", cough.clone());
    assert!(r.to_string().contains("not decided yet"), "{r}");
    go.send(()).unwrap();
    let (r, _) = call(&mut s, &mum, "log_symptom", cough.clone());
    assert!(r.to_string().contains("\"saved\":true"), "{r}");
    assert_eq!((k.count("SymptomObserved"), k.seen().len()), (1, 1));
    // The answer was given. The same words are a new entry now.
    let (r, _) = call(&mut s, &mum, "log_symptom", cough);
    assert!(r.to_string().contains("did not take"), "{r}");
    go.send(()).unwrap();
    app.join().unwrap();
}
