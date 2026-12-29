//! Several computers and a real server, over HTTP.
use hl_server::{Config, Server, http, memory::Memory, push::LocalSink};
use serde_json::Value as Json;
use std::{
    io::{BufRead, BufReader, Read, Write},
    process::{Child, Command, Stdio},
    sync::Arc,
};

struct World {
    dir: tempfile::TempDir,
    runtime: tokio::runtime::Runtime,
    url: String,
}
struct Ran {
    code: i32,
    out: String,
    err: String,
}

impl World {
    fn new() -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let blobs = Arc::new(object_store::memory::InMemory::new());
        let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), Config::default());
        let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        runtime.spawn(http::serve(http::Http::new(Arc::new(server), 0), listener, std::future::pending()));
        Self { dir: tempfile::tempdir().unwrap(), runtime, url }
    }
    fn start(&self, computer: &str, args: &[&str]) -> Child {
        Command::new(env!("CARGO_BIN_EXE_hl"))
            .args(["--data-dir".as_ref(), self.dir.path().join(computer).as_os_str()])
            .args(["--key-file".as_ref(), self.dir.path().join(format!("{computer}.key")).as_os_str()])
            .args(args)
            .env("TZ", "Europe/Berlin")
            .env_remove("HL_SERVER")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }
    fn run(&self, computer: &str, args: &[&str], input: &str) -> Ran {
        let mut child = self.start(computer, args);
        let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
        let out = child.wait_with_output().unwrap();
        let text = |b| String::from_utf8(b).unwrap();
        Ran { code: out.status.code().unwrap(), out: text(out.stdout), err: text(out.stderr) }
    }
    fn ok(&self, computer: &str, args: &[&str]) -> String {
        let r = self.run(computer, args, "");
        assert_eq!(r.code, 0, "{args:?}: {}{}", r.out, r.err);
        r.out
    }
    fn json(&self, computer: &str, args: &[&str]) -> Json {
        serde_json::from_str(&self.ok(computer, &[args, &["--json"]].concat())).unwrap()
    }
    fn fails(&self, computer: &str, args: &[&str], code: i32) -> String {
        let r = self.run(computer, args, "");
        assert_eq!(r.code, code, "{args:?}: {}{}", r.out, r.err);
        r.out + &r.err
    }
    fn account(&self, computer: &str) -> String {
        self.json(computer, &["status"])["account"].as_str().unwrap().into()
    }
    /// `new` joins the account of `old`.
    fn pair(&self, old: &str, new: &str) {
        let mut child = self.start(new, &["device", "pair", "--server", &self.url]);
        let mut err = BufReader::new(child.stderr.take().unwrap());
        let code = loop {
            let mut line = String::new();
            assert!(err.read_line(&mut line).unwrap() > 0, "no code was shown");
            if line.trim().len() > 200 && line.trim().bytes().all(|b| b.is_ascii_hexdigit()) {
                break line;
            }
        };
        let r = self.run(old, &["device", "approve"], &code);
        assert_eq!(r.code, 2, "it needs a confirmation: {}", r.out);
        let r = self.run(old, &["device", "approve", "--yes"], &code);
        assert_eq!(r.code, 0, "{}{}", r.out, r.err);
        let mut out = String::new();
        child.stdout.take().unwrap().read_to_string(&mut out).unwrap();
        assert!(child.wait().unwrap().success(), "{out}");
        assert!(out.contains("paired"), "{out}");
        // Again, as after a lost connection: it is the same device, and nothing is added.
        let count = || self.json(old, &["device", "list"])["devices"].as_array().unwrap().len();
        let before = count();
        assert_eq!(self.run(old, &["device", "approve", "--yes"], &code).code, 0);
        assert_eq!(count(), before);
    }
}

#[test]
fn two_computers_and_a_conflict() {
    let w = World::new();
    w.ok("laptop", &["init", "Mum"]);
    assert!(w.fails("laptop", &["sync"], 2).contains("--server"));
    assert!(w.fails("laptop", &["sync", "--server", "http://example.org"], 1).contains("https"));
    assert!(w.ok("laptop", &["sync", "--server", &w.url]).contains("Connected"));
    assert!(w.ok("laptop", &["status"]).contains("Not backed up"));
    w.ok("laptop", &["med", "add", "Losartan"]);
    w.ok(
        "laptop",
        &["med", "start", "Losartan", "--dose", "50 mg", "--daily", "--at", "08:00", "--from", "2027-01-01"],
    );
    w.ok("laptop", &["sync"]);

    w.pair("laptop", "desktop");
    assert!(w.ok("desktop", &["med", "list"]).contains("50 mg"));
    assert_eq!(w.json("desktop", &["device", "list"])["devices"].as_array().unwrap().len(), 2);
    // Two computers may be lost in one fire. A recovery file, or a passkey and a second device, are enough.
    assert_eq!(w.json("desktop", &["status"])["backed_up"], false);

    // Both change the plan without knowing of each other.
    let plan = w.json("laptop", &["med", "list"])["medicines"][0]["regimens"][0]["id"].as_str().map(str::to_owned);
    let plan = plan.unwrap_or_else(|| w.json("laptop", &["med", "list"]).to_string());
    w.ok("laptop", &["med", "change", &plan, "--from", "2027-02-01", "--dose", "75 mg"]);
    w.ok("desktop", &["med", "change", &plan, "--from", "2027-02-01", "--dose", "100 mg"]);
    for c in ["laptop", "desktop", "laptop"] {
        w.ok(c, &["sync"]);
    }
    let list = w.ok("laptop", &["conflicts"]);
    assert!(list.contains("75 mg") && list.contains("100 mg"), "{list}");
    let said = w.fails("laptop", &["med", "change", &plan, "--from", "2027-03-01", "--dose", "50 mg"], 4);
    assert!(said.contains("hl conflicts"), "{said}");
    let found = w.json("laptop", &["conflicts"]);
    let ids: Vec<&str> =
        found["conflicts"][0]["events"].as_array().unwrap().iter().map(|e| e.as_str().unwrap()).collect();
    w.ok("laptop", &["resolve", ids[0], ids[1], "--keep", ids[1]]);
    w.ok("laptop", &["sync"]);
    w.ok("desktop", &["sync"]);
    assert_eq!(w.json("desktop", &["conflicts"])["conflicts"].as_array().unwrap().len(), 0);

    // A removed computer hears nothing new.
    assert!(w.fails("laptop", &["device", "remove", "device-1", "--yes"], 1).contains("itself"));
    w.ok("laptop", &["device", "remove", "device-2", "--yes"]);
    let r = w.run("laptop", &["add", "NoteAdded", "--json", "-"], r#"{"text": "after the removal"}"#);
    assert_eq!(r.code, 0, "{}", r.out);
    w.ok("laptop", &["sync"]);
    w.fails("desktop", &["sync"], 1);
    assert!(!w.ok("desktop", &["timeline"]).contains("after the removal"));
}

#[test]
fn sharing_with_another_account() {
    let w = World::new();
    w.ok("ann", &["init", "Mum"]);
    w.ok("ben", &["init", "Ben"]);
    w.ok("ann", &["sync", "--server", &w.url]);
    w.ok("ben", &["sync", "--server", &w.url]);
    let (ann, ben) = (w.account("ann"), w.account("ben"));
    w.fails("ann", &["share", "add", &ben, "--role", "logger"], 2);
    w.fails("ann", &["share", "add", &ben, "--role", "boss", "--yes"], 2);
    w.ok("ann", &["share", "add", &ben, "--role", "logger", "--yes"]);
    assert!(w.ok("ben", &["sync"]).contains("Mum is shared with you as logger"));
    let early = w.run("ben", &["--person", "Mum", "symptom", "add", "cough"], "");
    assert_ne!(early.code, 0);
    w.ok("ben", &["--person", "Mum", "share", "accept"]);
    w.ok("ben", &["--person", "Mum", "symptom", "add", "cough"]);
    w.fails("ben", &["--person", "Mum", "med", "add", "Aspirin"], 1);
    w.ok("ben", &["sync"]);
    w.ok("ann", &["sync"]);
    assert!(w.ok("ann", &["timeline"]).contains("cough"));
    w.fails("ann", &["share", "leave", "--yes"], 1);

    w.ok("ann", &["share", "remove", &ben[..12], "--yes"]);
    assert!(w.ok("ben", &["sync"]).contains("no longer shared"));
    w.fails("ben", &["--person", "Mum", "symptom", "add", "fever"], 1);
    assert!(w.ok("ben", &["--person", "Mum", "timeline"]).contains("cough"), "what was received stays");
    w.fails("ann", &["share", "role", &ann[..12], "viewer"], 1);

    // Without the server everything still works and waits.
    let World { dir, runtime, url } = w;
    runtime.shutdown_background();
    let w = World { dir, url, runtime: tokio::runtime::Runtime::new().unwrap() };
    w.ok("ann", &["symptom", "add", "headache"]);
    assert!(w.fails("ann", &["sync"], 1).contains("saved on this device"));
    assert!(w.ok("ann", &["status"]).contains("1 not sent yet"));
}

/// Whoever shares a record chooses its name.
#[test]
fn a_name_in_the_suggested_command() {
    let w = World::new();
    let mark = w.dir.path().join("owned");
    w.ok("evil", &["init", &format!("Mum\"; touch {}; \"", mark.display())]);
    w.ok("evil", &["sync", "--server", &w.url]);
    w.ok("victim", &["init", "Me"]);
    w.ok("victim", &["sync", "--server", &w.url]);
    let id = w.account("victim");
    w.ok("evil", &["share", "add", &id, "--role", "viewer", "--yes"]);
    let out = w.ok("victim", &["sync"]);
    let cmd = out.lines().find_map(|l| l.split_once("To join: ")).unwrap().1.replacen("hl ", "true ", 1);
    Command::new("sh").arg("-c").arg(&cmd).status().unwrap();
    assert!(!mark.exists(), "pasting the suggested command ran the inviter's command");
}

#[test]
fn files_and_readable_copies() {
    let w = World::new();
    let path = |name: &str| w.dir.path().join(name).display().to_string();
    let content: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(path("scan.pdf"), &content).unwrap();
    w.ok("laptop", &["init", "Mum"]);
    let visit = w.json("laptop", &["visit", "add", "--summary", "Blood pressure is fine"]);
    let visit = visit["saved"]["id"].as_str().unwrap().to_owned();
    let saved = w.json("laptop", &["attach", &path("scan.pdf"), "--to", &visit]);
    assert_eq!(saved["saved"]["refs"][0], visit.as_str());
    let id = saved["saved"]["id"].as_str().unwrap().to_owned();
    assert!(w.run("laptop", &["backup", &path("early")], "").err.contains("a backup does not hold files"));
    w.ok("laptop", &["sync", "--server", &w.url]);
    assert!(!w.run("laptop", &["backup", &path("late")], "").err.contains("does not hold files"));
    w.pair("laptop", "desktop");
    w.ok("desktop", &["save", &id, &path("copy.pdf")]);
    assert_eq!(std::fs::read(path("copy.pdf")).unwrap(), content);
    w.fails("desktop", &["save", &id, &path("copy.pdf")], 1);
    // From now on it needs no connection.
    let desktop = w.dir.path().join("desktop");
    let bytes: Vec<u8> =
        std::fs::read_dir(&desktop).unwrap().flat_map(|f| std::fs::read(f.unwrap().path()).unwrap()).collect();
    assert!(!bytes.windows(64).any(|x| x == &content[1000..1064]), "only encrypted on the disk");
    w.fails("laptop", &["save", &visit, &path("x")], 2);

    w.fails("laptop", &["export", "--format", "json", &path("all.json")], 2);
    let said = w.ok("laptop", &["export", "--format", "json", &path("all.json"), "--yes"]);
    assert!(said.contains("NOT encrypted"));
    let all: Json = serde_json::from_slice(&std::fs::read(path("all.json")).unwrap()).unwrap();
    assert!(all["events"].as_array().unwrap().iter().any(|e| e["type"] == "VisitResultRecorded"));
    w.ok("laptop", &["export", "--format", "fhir", &path("all.fhir.json"), "--yes"]);
    let all: Json = serde_json::from_slice(&std::fs::read(path("all.fhir.json")).unwrap()).unwrap();
    assert_eq!(all["resourceType"], "Bundle");
    assert!(w.ok("laptop", &["app", "list"]).contains("No program"));
}

#[test]
fn another_program_is_connected_and_disconnected() {
    let w = World::new();
    w.ok("ann", &["init", "Mum"]);
    w.ok("ann", &["sync", "--server", &w.url]);
    w.ok("ann", &["symptom", "add", "Cough"]);
    let folder = w.dir.path().join("app").display().to_string();
    let app = hl_sdk::App::open_with_key_file(folder, w.url.clone(), "Europe/Berlin".into()).unwrap();
    let link = app.link("Pain diary".into(), vec!["symptoms".into(), "private".into()], true).unwrap();
    // Nothing without a yes, an end, and what the app asked for.
    let connect = |more: &[&'static str]| [&["app", "connect", &link][..], more].concat();
    w.fails("ann", &connect(&["--until", "tomorrow"]), 2);
    w.fails("ann", &connect(&["--yes"]), 2);
    w.fails("ann", &connect(&["--yes", "--until", "yesterday"]), 2);
    w.fails("ann", &connect(&["--yes", "--until", "tomorrow", "--collections", "care"]), 2);
    let text = w.ok("ann", &connect(&["--yes", "--until", "tomorrow", "--history"]));
    assert!(text.contains("Pain diary"), "{text}");
    app.sync().unwrap();
    let mum = app.people().unwrap().remove(0);
    // Private entries only if the user names them.
    assert_eq!((mum.write, &mum.collections[..]), (false, &["symptoms".to_owned()][..]));
    assert_eq!(app.entries(mum.id, vec![]).unwrap().len(), 1);
    let list = w.ok("ann", &["app", "list"]);
    assert!(list.contains("Pain diary") && list.contains("until"), "{list}");
    let id = w.json("ann", &["app", "list"])["apps"][0]["id"].as_str().unwrap().to_owned();
    assert!(w.ok("ann", &["app", "revoke", &id[..12], "--yes"]).contains("Pain diary"));
    let _ = app.sync();
    assert!(app.people().unwrap().is_empty());
}

#[test]
fn records_and_the_account_are_deleted() {
    let w = World::new();
    w.ok("ann", &["init", "Mum"]);
    w.ok("ann", &["person", "add", "Dad"]);
    w.ok("ann", &["sync", "--server", &w.url]);
    w.fails("ann", &["person", "delete", "Mum"], 2);
    w.ok("ann", &["person", "delete", "Mum", "--yes"]);
    let list = w.ok("ann", &["person", "list"]);
    assert!(list.contains("Dad") && !list.contains("Mum"), "{list}");
    w.ok("ann", &["sync"]);
    // Something else that somebody keeps in the same folder stays.
    let folder = w.dir.path().join("ann");
    std::fs::write(folder.join("other.txt"), "mine").unwrap();
    w.fails("ann", &["delete-account"], 2);
    w.ok("ann", &["delete-account", "--yes"]);
    let left: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|f| f.unwrap().file_name()).collect();
    assert_eq!(left, ["other.txt"]);
    assert!(!w.dir.path().join("ann.key").exists());
    w.ok("ann", &["init", "Mum"]);
}
