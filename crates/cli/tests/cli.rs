use serde_json::Value as Json;
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

struct Hl {
    dir: tempfile::TempDir,
    now: String,
    transcript: String,
}
struct Ran {
    code: i32,
    out: String,
    err: String,
}
impl Ran {
    fn json(&self) -> Json {
        serde_json::from_str(&self.out).unwrap_or_else(|e| panic!("{e}: {}", self.out))
    }
}

impl Hl {
    fn new() -> Self {
        Self { dir: tempfile::tempdir().unwrap(), now: "2027-01-10T07:05:00Z".into(), transcript: String::new() }
    }
    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }
    fn run_in(&self, data: &str, args: &[&str], input: Option<&str>) -> Ran {
        let mut child = Command::new(env!("CARGO_BIN_EXE_hl"))
            .args(["--data-dir".as_ref(), self.path(data).as_os_str()])
            .args(["--key-file".as_ref(), self.path(&format!("{data}.key")).as_os_str()])
            .args(args)
            .env("HL_TEST_NOW", &self.now)
            .env("TZ", "Europe/Berlin")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // A command that does not read its input closes the pipe early.
        let _ = child.stdin.take().unwrap().write_all(input.unwrap_or_default().as_bytes());
        let out = child.wait_with_output().unwrap();
        let text = |b| String::from_utf8(b).unwrap();
        let ran = Ran { code: out.status.code().unwrap(), out: text(out.stdout), err: text(out.stderr) };
        let all = format!("{}{}", ran.out, ran.err).to_lowercase();
        for word in ["missed", "you should take", "too much", "overdose", "recommended dose"] {
            // An AI is told what to do when a person speaks of an overdose.
            let for_ai = args.first() == Some(&"mcp") && word == "overdose";
            assert!(for_ai || !all.contains(word), "{args:?} says {word}");
        }
        ran
    }
    /// Runs a command that must succeed, and notes it for the snapshot.
    fn ok(&mut self, args: &[&str]) -> String {
        let r = self.run_in("data", args, None);
        assert_eq!(r.code, 0, "{args:?}: {}{}", r.out, r.err);
        self.note(args, &r);
        r.out
    }
    fn note(&mut self, args: &[&str], r: &Ran) {
        let shown: Vec<_> =
            args.iter().map(|a| if a.contains(' ') { format!("\"{a}\"") } else { (*a).into() }).collect();
        self.transcript += &format!("$ hl {}\n{}{}", shown.join(" "), r.out, r.err);
        if r.code != 0 {
            self.transcript += &format!("(exit {})\n", r.code);
        }
        self.transcript += "\n";
    }
    fn fails(&mut self, args: &[&str], code: i32) -> Ran {
        let r = self.run_in("data", args, None);
        assert_eq!(r.code, code, "{args:?}: {}{}", r.out, r.err);
        self.note(args, &r);
        r
    }
    /// ID of what a command saved.
    fn id(&mut self, args: &[&str]) -> String {
        let r = self.run_in("data", &[args, &["--json"]].concat(), None);
        assert_eq!(r.code, 0, "{args:?}: {}{}", r.out, r.err);
        r.json()["saved"]["id"].as_str().unwrap().into()
    }
    /// Compares with the stored file. Set HL_UPDATE=1 to write it anew, then read the difference.
    fn snapshot(&self, name: &str) {
        let mut text = self.transcript.replace(&self.dir.path().display().to_string(), "DIR").replace("DIR\\", "DIR/");
        text = mask(&text);
        // The colour comes from the random ID of the person.
        for line in text.clone().lines().filter(|l| l.trim_start().starts_with("\"color\": ")) {
            let start = line.find(':').unwrap();
            text = text.replace(line, &format!("{}: \"COLOR\",", &line[..start]));
        }
        let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots").join(name);
        if std::env::var_os("HL_UPDATE").is_some() {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, &text).unwrap();
        }
        let expected = std::fs::read_to_string(&file).unwrap_or_default();
        for (n, (a, b)) in text.lines().zip(expected.lines()).enumerate() {
            assert_eq!(a, b, "{name}, line {}", n + 1);
        }
        assert_eq!(text.lines().count(), expected.lines().count(), "{name}");
    }
}

/// IDs are random. A run of 8 or more hex digits becomes `ID`.
fn mask(text: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    for c in text.chars().chain(['\n']) {
        if c.is_ascii_hexdigit() && !c.is_ascii_uppercase() {
            run.push(c);
        } else {
            out += if run.len() >= 8 { "ID" } else { &run };
            run.clear();
            out.push(c);
        }
    }
    out.pop();
    out
}

#[test]
fn text_output_of_every_command() {
    let mut h = Hl::new();
    h.fails(&["med", "list"], 1);
    h.fails(&["init"], 2);
    h.ok(&["init", "Mum"]);
    h.fails(&["init", "Mum"], 1);
    h.ok(&["card"]);
    h.ok(&["person", "list"]);
    h.ok(&["med", "add", "Losartan", "--form", "tablet", "--strength", "50 mg"]);
    h.fails(&["med", "add", "losartan"], 1);
    h.ok(&[
        "med",
        "start",
        "Losartan",
        "--dose",
        "50 mg",
        "--daily",
        "--at",
        "08:00,20:00",
        "--from",
        "2027-01-01",
        "--by",
        "Dr. Ada",
        "--reason",
        "blood pressure",
    ]);
    h.ok(&["med", "add", "Ibuprofen"]);
    h.ok(&[
        "med",
        "start",
        "Ibuprofen",
        "--dose",
        "400 mg",
        "--as-needed",
        "--max-per-day",
        "3",
        "--from",
        "2027-01-01",
    ]);
    h.ok(&["med", "add", "Vitamin D"]);
    h.ok(&[
        "med",
        "start",
        "Vitamin D",
        "--dose",
        "1 drop",
        "--days",
        "mon,thu",
        "--at",
        "09:00",
        "--until",
        "2027-03-01",
        "--follow-traveller",
    ]);
    h.ok(&["med", "list"]);
    h.ok(&["due"]);
    h.fails(&["take", "Losartan"], 2);
    h.ok(&["take", "Losartan", "--slot", "08:00"]);
    h.fails(&["take", "Losartan", "--slot", "08:00"], 1);
    h.fails(&["take", "Losartan", "--slot", "07:00"], 1);
    h.ok(&["take", "Losartan", "--one-time", "--amount", "25 mg", "--time", "07:30", "--note", "half a tablet"]);
    h.ok(&["take", "Ibuprofen"]);
    h.ok(&["skip", "Losartan", "--slot", "20:00", "--reason", "told to"]);
    h.ok(&["due"]);
    h.ok(&["due", "--date", "2027-01-11"]);
    h.ok(&["med", "change", "Losartan", "--from", "2027-02-01", "--dose", "75 mg", "--by", "Dr. Ada"]);
    h.ok(&["med", "history", "Losartan"]);
    h.ok(&["med", "stop", "Ibuprofen", "--from", "2027-01-10", "--reason", "no pain"]);
    h.ok(&["med", "list"]);
    h.ok(&["med", "list", "--all"]);
    let s = h.id(&["symptom", "add", "Dizziness"]);
    h.ok(&["symptom", "add", "Headache", "--severity", "6/10", "--time", "06:30", "--note", "left side"]);
    h.ok(&["symptom", "end", &s]);
    h.ok(&["measure", "blood pressure", "systolic=120", "mmHg", "diastolic=80", "mmHg"]);
    let a = h.id(&["appt", "add", "--at", "2027-02-01 14:30", "--with", "Dr. Ada", "--for", "check"]);
    h.ok(&["appt", "move", &a, "--at", "2027-02-02 09:00", "--reason", "holiday"]);
    h.ok(&["appt", "list"]);
    h.ok(&["appt", "done", &a]);
    h.ok(&["visit", "add", "--appt", &a, "--summary", "All fine", "--findings", "none", "--follow-up", "2027-06-01"]);
    let b = h.id(&["appt", "add", "--at", "2027-03-01 10:00"]);
    h.ok(&["appt", "cancel", &b]);
    let d = h.id(&["diagnosis", "add", "Anaemia", "--suspected"]);
    h.ok(&["diagnosis", "add", "Hypertension", "--confirmed", "--since", "2019"]);
    h.ok(&["diagnosis", "close", &d, "--outcome", "ruled_out"]);
    h.ok(&[
        "test",
        "add",
        "Blood count",
        "--taken",
        "2027-01-08",
        "--result",
        "Hb=13.9 g/dL [12.0-16.0]",
        "--result",
        "Culture=negative",
    ]);
    h.ok(&["allergy", "none", "--confirmed-by", "Dr. Ada"]);
    h.ok(&["card"]);
    let y = h.id(&["allergy", "add", "Penicillin", "--reaction", "rash", "--severity", "severe"]);
    h.fails(&["allergy", "none"], 1);
    h.ok(&["card"]);
    h.ok(&["allergy", "end", &y]);
    h.ok(&["card"]);
    h.ok(&["timeline"]);
    h.ok(&["timeline", "--type", "SymptomObserved", "--since", "1d"]);
    h.ok(&["show", &a]);
    h.ok(&["history", &a]);
    h.ok(&["retract", &y, "--reason", "wrong person"]);
    h.ok(&["history", &y]);
    h.ok(&["conflicts"]);
    h.fails(&["show", "ffffff"], 1);
    h.fails(&["show", "abc"], 2);
    h.fails(&["diagnosis", "add", "X"], 2);
    h.fails(&["timeline", "--type", "Nothing"], 2);
    let recovery = h.path("recovery").display().to_string();
    let backup = h.path("backup").display().to_string();
    h.ok(&["recovery", "export", &recovery]);
    h.ok(&["backup", &backup]);
    h.ok(&["verify"]);
    h.snapshot("text.txt");
}

#[test]
fn json_output_of_every_command() {
    let mut h = Hl::new();
    h.ok(&["--json", "init", "Mum"]);
    h.ok(&["person", "list", "--json"]);
    h.ok(&["med", "add", "Losartan", "--json"]);
    h.ok(&[
        "med",
        "start",
        "Losartan",
        "--dose",
        "2.50 mg",
        "--every",
        "2",
        "--at",
        "08:00",
        "--from",
        "2027-01-10",
        "--json",
    ]);
    h.ok(&["med", "list", "--json"]);
    h.ok(&["due", "--json"]);
    h.ok(&["take", "Losartan", "--slot", "08:00", "--json"]);
    h.ok(&["skip", "Losartan", "--slot", "08:00", "--date", "2027-01-12", "--json"]);
    h.ok(&["med", "history", "Losartan", "--json"]);
    let id = h.id(&["allergy", "add", "Nuts"]);
    h.ok(&["show", &id, "--json"]);
    h.ok(&["history", &id, "--json"]);
    h.ok(&["retract", &id, "--json"]);
    h.ok(&["appt", "list", "--json"]);
    h.ok(&["card", "--json"]);
    h.ok(&["timeline", "--json", "--type", "DoseTaken"]);
    h.ok(&["conflicts", "--json"]);
    h.ok(&["verify", "--json"]);
    h.fails(&["show", "ffffff", "--json"], 1);
    h.snapshot("json.txt");
}

#[test]
fn json_input() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    let r = h.run_in(
        "data",
        &["add", "ContactRecorded", "--json", "-"],
        Some(r#"{"name": "Ada", "role": "emergency", "phone": "112"}"#),
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let id = r.json()["saved"]["id"].as_str().unwrap().to_owned();
    let r = h.run_in(
        "data",
        &["correct", &id, "--reason", "typo", "--json", "-"],
        Some(r#"{"name": "Ada L.", "role": "emergency"}"#),
    );
    assert_eq!(r.json()["entry"]["data"]["name"], "Ada L.");
    for (kind, bad) in [
        ("ContactRecorded", "{"),
        ("ContactRecorded", "{}"),
        ("ContactRecorded", r#"{"name":"A","role":"x","fone":"1"}"#),
        ("Nothing", "{}"),
    ] {
        assert_eq!(h.run_in("data", &["add", kind, "--json", "-"], Some(bad)).code, 2, "{kind} {bad}");
    }
    assert_eq!(h.run_in("data", &["add", "NoteAdded"], None).code, 2);
}

#[test]
fn private_entries_stay_hidden() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    let r = h.run_in(
        "data",
        &["add", "PrivateRecordAdded", "--json", "-"],
        Some(r#"{"title": "SECRET", "text": "SECRET"}"#),
    );
    let id = r.json()["saved"]["id"].as_str().unwrap().to_owned();
    assert!(!h.ok(&["timeline"]).contains("SECRET"));
    assert!(h.ok(&["timeline", "--include-private"]).contains("SECRET"));
    assert!(!h.ok(&["card", "--include-private"]).contains("SECRET"));
    h.fails(&["show", &id], 1);
    h.fails(&["history", &id], 1);
    h.ok(&["show", &id, "--include-private"]);
}

#[test]
fn with_two_people_every_command_needs_a_name() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    h.ok(&["person", "add", "Dad"]);
    h.ok(&["med", "add", "Losartan", "--person", "Dad"]);
    let id = h.id(&["med", "start", "Losartan", "--dose", "1 mg", "--daily", "--at", "08:00", "--person", "Dad"]);
    let count = |h: &Hl| -> Vec<u64> {
        let v = h.run_in("data", &["verify", "--json"], None).json();
        v["people"].as_array().unwrap().iter().map(|p| p["entries"].as_u64().unwrap()).collect()
    };
    let before = count(&h);
    let commands: Vec<Vec<&str>> = vec![
        vec!["med", "add", "X"],
        vec!["med", "start", "Losartan", "--dose", "1 mg", "--daily", "--at", "08:00"],
        vec!["med", "change", &id, "--from", "2027-02-01", "--dose", "2 mg"],
        vec!["med", "stop", &id, "--from", "2027-02-01"],
        vec!["med", "list"],
        vec!["med", "history", "Losartan"],
        vec!["due"],
        vec!["take", "Losartan", "--slot", "08:00"],
        vec!["skip", "Losartan", "--slot", "08:00"],
        vec!["symptom", "add", "X"],
        vec!["symptom", "end", &id],
        vec!["measure", "w", "w=1", "kg"],
        vec!["appt", "add", "--at", "2027-02-01 10:00"],
        vec!["appt", "move", &id, "--at", "2027-02-01 10:00"],
        vec!["appt", "cancel", &id],
        vec!["appt", "done", &id],
        vec!["appt", "list"],
        vec!["visit", "add", "--summary", "x"],
        vec!["diagnosis", "add", "x", "--confirmed"],
        vec!["diagnosis", "close", &id],
        vec!["test", "add", "x", "--taken", "2027", "--result", "a=1"],
        vec!["allergy", "add", "x"],
        vec!["allergy", "end", &id],
        vec!["allergy", "none"],
        vec!["card"],
        vec!["add", "NoteAdded", "--json", "-"],
        vec!["timeline"],
        vec!["show", &id],
        vec!["history", &id],
        vec!["correct", &id, "--json", "-"],
        vec!["retract", &id],
        vec!["conflicts"],
        vec!["resolve", &id, &id],
    ];
    std::thread::scope(|s| {
        for part in commands.chunks(8) {
            let h = &h;
            s.spawn(move || {
                for c in part {
                    let r = h.run_in("data", c, Some("{\"text\": \"x\"}"));
                    assert_eq!(r.code, 2, "{c:?}: {}{}", r.out, r.err);
                    assert!(format!("{}{}", r.out, r.err).contains("--person"), "{c:?}: {}{}", r.out, r.err);
                }
            });
        }
    });
    assert_eq!(count(&h), before);
}

/// One week of a family, then a new computer.
#[test]
fn a_full_week() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    h.ok(&["person", "add", "Ben"]);
    for (who, med, dose, times) in [
        ("Mum", "Losartan", "50 mg", "08:00"),
        ("Mum", "Metformin", "500 mg", "08:00,18:00"),
        ("Ben", "Cetirizine", "5 mg", "20:00"),
    ] {
        h.ok(&["--person", who, "med", "add", med]);
        h.ok(&["--person", who, "med", "start", med, "--dose", dose, "--daily", "--at", times, "--from", "2027-01-04"]);
    }
    for day in 4..=10 {
        h.now = format!("2027-01-{day:02}T07:10:00Z");
        h.ok(&["--person", "Mum", "take", "Losartan", "--slot", "08:00"]);
        h.ok(&["--person", "Mum", "take", "Metformin", "--slot", "08:00"]);
        h.now = format!("2027-01-{day:02}T19:10:00Z");
        if day != 6 {
            h.ok(&["--person", "Ben", "take", "Cetirizine", "--slot", "20:00"]);
        }
        if day == 5 {
            h.ok(&["--person", "Mum", "med", "change", "Losartan", "--from", "2027-01-07", "--dose", "75 mg"]);
        }
        if day == 7 {
            // The same dose again, with full knowledge of the first: only through the general command.
            let slot = h.run_in("data", &["--person", "Mum", "due", "--json"], None).json()["slots"][0].clone();
            let data =
                serde_json::json!({"medicine": slot["medicine"], "amount": "75", "unit": "mg", "slot": slot["id"]});
            let r = h.run_in("data", &["--person", "Mum", "add", "DoseTaken", "--json", "-"], Some(&data.to_string()));
            assert_eq!(r.code, 0, "{}", r.out);
            assert!(h.ok(&["--person", "Mum", "due"]).contains("logged twice"));
        }
    }
    let appt = h.id(&["--person", "Mum", "appt", "add", "--at", "2027-01-09 10:00", "--with", "Dr. Ada"]);
    h.ok(&["--person", "Mum", "visit", "add", "--appt", &appt, "--summary", "Pressure is lower"]);
    h.ok(&["--person", "Mum", "test", "add", "Kidney", "--taken", "2027-01-09", "--result", "eGFR=80 ml/min [>60]"]);
    let day3 = h.ok(&["--person", "Ben", "due", "--date", "2027-01-06"]);
    assert!(day3.contains("not logged"), "{day3}");
    let losartan = h.ok(&["--person", "Mum", "timeline", "--type", "DoseTaken"]);
    assert!(losartan.contains("Losartan (50 mg,") && losartan.contains("Losartan (75 mg,"), "{losartan}");

    let (recovery, backup) = (h.path("r").display().to_string(), h.path("b").display().to_string());
    h.ok(&["recovery", "export", &recovery]);
    h.ok(&["backup", &backup]);
    let views = |h: &Hl, data: &str| -> Vec<String> {
        let mut out = vec![];
        for who in ["Mum", "Ben"] {
            for c in [vec!["timeline"], vec!["card"], vec!["due"], vec!["med", "list", "--all"], vec!["conflicts"]] {
                out.push(h.run_in(data, &[&["--person", who], &c[..]].concat(), None).out);
            }
        }
        out
    };
    let r = h.run_in("new", &["restore", &backup, "--recovery", &recovery], None);
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(views(&h, "new"), views(&h, "data"));
    assert_eq!(h.run_in("new", &["--person", "Ben", "symptom", "add", "Cough"], None).code, 0);
    assert_eq!(h.run_in("new", &["verify"], None).code, 0);
    assert_eq!(h.run_in("new", &["restore", &backup, "--recovery", &recovery], None).code, 1);
}

/// ID of what general input saved.
fn added(h: &Hl, kind: &str, data: &Json) -> String {
    let r = h.run_in("data", &["add", kind, "--json", "-"], Some(&data.to_string()));
    assert_eq!(r.code, 0, "{kind}: {}{}", r.out, r.err);
    r.json()["saved"]["id"].as_str().unwrap().to_owned()
}
fn plan(h: &mut Hl, name: &str, more: &[&str]) -> String {
    h.ok(&["med", "add", name]);
    h.id(&[&["med", "start", name, "--dose", "50 mg", "--daily", "--from", "2027-01-01"], more].concat())
}

#[test]
fn a_dose_after_midnight_goes_to_the_evening_before() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    plan(&mut h, "Losartan", &["--at", "23:00"]);
    h.now = "2027-01-10T23:30:00Z".into(); // 00:30 on the 11th
    // Without a terminal nobody can confirm the other day, so it has to be named.
    let r = h.fails(&["take", "Losartan", "--slot", "23:00"], 2);
    assert!(r.err.contains("--date 2027-01-10"), "{}", r.err);
    assert!(h.ok(&["take", "Losartan", "--slot", "23:00", "--date", "2027-01-10"]).contains("2027-01-10 23:00"));
    assert!(h.ok(&["due", "--date", "2027-01-10"]).contains("taken"));
    assert!(!h.ok(&["due", "--date", "2027-01-11"]).contains("taken"));
}

#[test]
fn a_plan_keeps_its_zone_and_screens_show_the_local_clock() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    let id = plan(&mut h, "Losartan", &["--at", "08:00"]);
    let zone = |h: &Hl| h.run_in("data", &["show", &id, "--json"], None).json();
    let before = zone(&h);
    let due = h.ok(&["--zone", "Asia/Tokyo", "due"]);
    assert!(due.contains("16:00") && due.contains("08:00 Europe/Berlin"), "{due}");
    h.ok(&["--zone", "Asia/Tokyo", "med", "change", "Losartan", "--from", "2027-01-12", "--daily", "--at", "09:00"]);
    assert_eq!(zone(&h), before);
    let due = h.ok(&["due", "--date", "2027-01-12"]);
    assert!(due.contains("09:00") && !due.contains("Tokyo"), "{due}");
    let list = h.ok(&["--zone", "Asia/Tokyo", "med", "list"]);
    assert!(list.contains("in Europe/Berlin") && list.contains("then"), "{list}");
    // The night the clocks go forward.
    plan(&mut h, "Metformin", &["--at", "02:30"]);
    let due = h.ok(&["due", "--date", "2027-03-28"]);
    assert!(due.contains("03:30") && due.contains("02:30"), "{due}");
    h.fails(&["--zone", "Nowhere", "due"], 2);
}

#[test]
fn a_change_cannot_silently_restart_an_ended_plan() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    plan(&mut h, "Losartan", &["--at", "08:00", "--until", "2027-01-12"]);
    h.fails(&["med", "change", "Losartan", "--from", "2027-01-15", "--dose", "100 mg"], 2);
    h.ok(&["med", "change", "Losartan", "--from", "2027-01-15", "--dose", "100 mg", "--until", "2027-01-20"]);
}

#[test]
fn resolving_needs_a_conflict_and_a_choice() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    plan(&mut h, "A", &["--at", "08:00"]);
    plan(&mut h, "B", &["--at", "08:00"]);
    let (a, b) = (h.id(&["take", "A", "--slot", "08:00"]), h.id(&["take", "B", "--slot", "08:00"]));
    h.fails(&["resolve", &a, &b, "--keep", &a], 2);
    let due = h.run_in("data", &["due", "--json"], None).json();
    let slot = due["slots"].as_array().unwrap().iter().find(|s| s["entries"][0]["id"] == a.as_str()).unwrap();
    let skipped = added(&h, "DoseSkipped", &serde_json::json!({"slot": slot["id"]}));
    let r = h.fails(&["resolve", &a, &skipped], 2);
    assert!(r.err.contains("--keep-none"), "{}", r.err);
    h.ok(&["resolve", &a, &skipped, "--keep", &skipped]);
    let timeline = h.ok(&["timeline"]);
    assert_eq!(timeline.matches("does not count").count(), 1, "{timeline}");
}

#[test]
fn stored_text_cannot_imitate_or_control_the_screen() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    added(&h, "NoteAdded", &serde_json::json!({"text": "a\u{1b}[2Jb\nFAKE LINE"}));
    added(&h, "AllergyRecorded", &serde_json::json!({"substance": "Nuts\nFAKE LINE\u{7}", "kind": "allergy"}));
    for c in ["timeline", "card"] {
        let out = h.ok(&[c]);
        assert!(!out.contains('\u{1b}') && !out.contains('\u{7}'), "{out:?}");
        assert!(!out.lines().any(|l| l.trim_start().starts_with("FAKE")), "{out}");
    }
}

#[test]
fn private_titles_do_not_leak_through_references() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    let p = added(&h, "PrivateRecordAdded", &serde_json::json!({"title": "SECRET", "text": "SECRET"}));
    added(&h, "SymptomObserved", &serde_json::json!({"name": "Rash", "suspected": [p]}));
    let out = h.ok(&["timeline"]);
    assert!(!out.contains("SECRET") && out.contains("private entry"), "{out}");
    assert!(out.contains("1 private entries are hidden"), "{out}");
    assert!(h.ok(&["timeline", "--include-private"]).contains("SECRET"));
}

#[test]
fn corrections_through_the_general_command() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    let m = h.id(&["med", "add", "Losartan"]);
    let correct = |h: &Hl, data: &str| h.run_in("data", &["add", "EventCorrected", "--json", "-"], Some(data));
    assert_eq!(correct(&h, &format!(r#"{{"target": "{m}", "data": {{"nme": "X"}}}}"#)).code, 2);
    let r = correct(&h, &format!(r#"{{"target": "{m}", "data": {{"name": "Losartan K"}}}}"#));
    assert_eq!(r.code, 0, "{}", r.out);
    assert!(h.ok(&["med", "list", "--all"]).contains("Losartan K"));
}

#[test]
fn errors_are_json_when_asked_for() {
    let h = Hl::new();
    let r = h.run_in("data", &["nonsense", "--json"], None);
    assert_eq!((r.code, r.json()["code"].as_i64()), (2, Some(2)));
    let r = h.run_in("data", &["due", "--json"], None);
    assert_eq!((r.code, r.json()["code"].as_i64()), (1, Some(1)));
}

#[test]
fn backups_say_what_opens_them() {
    let mut h = Hl::new();
    h.ok(&["init", "Mum"]);
    let path = |n: &str| h.path(n).display().to_string();
    let (early, late, recovery, bad) = (path("early"), path("late"), path("recovery"), path("bad"));
    let r = h.run_in("data", &["backup", &early], None);
    assert!(r.code == 0 && r.err.contains("NOTHING can open"), "{}", r.err);
    assert!(h.ok(&["recovery", "export", &recovery]).contains("does not open backups"));
    let r = h.run_in("data", &["backup", &late], None);
    assert!(r.code == 0 && r.err.is_empty(), "{}", r.err);
    assert_eq!(h.run_in("data", &["backup", &late], None).code, 1, "never over an existing backup");
    let r = h.run_in("new", &["restore", &early, "--recovery", &recovery], None);
    assert!(r.code == 1 && r.err.contains("newer than the backup"), "{}", r.err);

    let mut bytes = std::fs::read(&late).unwrap();
    bytes[300] ^= 1; // the entries come first in the file
    std::fs::write(&bad, bytes).unwrap();
    let r = h.run_in("new", &["restore", &bad, "--recovery", &recovery], None);
    assert_eq!(r.code, 3, "{}{}", r.out, r.err);
}

/// An AI that can run commands must not be able to let itself in.
#[test]
fn an_ai_cannot_let_itself_in() {
    let mut hl = Hl::new();
    hl.ok(&["init", "Ann"]);
    hl.ok(&["symptom", "add", "Headache"]);
    for more in [&[][..], &["--write"][..]] {
        let r = hl.fails(&[&["mcp", "grant", "Claude"], more].concat(), 2);
        assert!(r.err.contains("only a person can allow this"), "{}", r.err);
    }
    assert!(hl.ok(&["mcp", "list"]).contains("No AI on this computer may see this record."));
    let person = hl.run_in("data", &["person", "list", "--json"], None).json()["people"][0]["id"].clone();
    let lines = [
        serde_json::json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-06-18",
            "capabilities": {}, "clientInfo": {"name": "claude", "version": "1"}}}),
        serde_json::json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        serde_json::json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": {"name": "timeline", "arguments": {"person": person}}}),
    ];
    let input: String = lines.iter().map(|l| format!("{l}\n")).collect();
    let r = hl.run_in("data", &["mcp", "--ai", "Claude"], Some(&input));
    assert_eq!(r.code, 0, "{}", r.err);
    // Only answers on the standard output, one in each line.
    let answers: Vec<Json> = r.out.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert_eq!(answers.len(), 2);
    assert_eq!(answers[0]["result"]["serverInfo"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(!r.out.contains("Headache"), "{}", r.out);
}
