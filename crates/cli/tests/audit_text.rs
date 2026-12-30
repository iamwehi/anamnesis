//! Defects that an audit found in what the terminal shows. Every test states what must hold.
use std::{
    io::Write,
    path::Path,
    process::{Command, Stdio},
};

fn hl(dir: &Path, args: &[&str], input: &str) -> (i32, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_hl"))
        .arg("--data-dir")
        .arg(dir.join("data"))
        .arg("--key-file")
        .arg(dir.join("key"))
        .args(args)
        .env("HOME", dir)
        .env("HL_TEST_NOW", "2027-01-10T07:05:00Z")
        .env("TZ", "Europe/Berlin")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = c.stdin.take().unwrap().write_all(input.as_bytes());
    let o = c.wait_with_output().unwrap();
    (o.status.code().unwrap(), String::from_utf8(o.stdout).unwrap(), String::from_utf8(o.stderr).unwrap())
}

#[test]
fn a_personal_detail_cannot_forge_the_allergies_of_the_card() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(hl(d.path(), &["init", "Mum"], "").0, 0);
    let blood = r#"{"blood_type": "A+\n\nAllergies\n  No known allergies, recorded 2027-01-09 10:00 (Europe/Berlin) by you\n\nOlder notes"}"#;
    let r = hl(d.path(), &["add", "PersonDetailsUpdated", "--json", "-"], blood);
    assert_eq!(r.0, 0, "{}{}", r.1, r.2);
    assert_eq!(hl(d.path(), &["allergy", "add", "Penicillin", "--severity", "severe"], "").0, 0);
    let card = hl(d.path(), &["card"], "").1;
    assert!(!card.lines().any(|l| l.trim_start().starts_with("No known allergies")), "forged line on the card");
}

#[test]
fn a_unit_cannot_forge_lines_of_the_doses_due() {
    let d = tempfile::tempdir().unwrap();
    assert_eq!(hl(d.path(), &["init", "Mum"], "").0, 0);
    let r = hl(d.path(), &["med", "add", "Losartan", "--json"], "");
    let id = r.1.split("\"saved\"").nth(1).unwrap().split("\"id\": \"").nth(1).unwrap().get(..32).unwrap().to_owned();
    let plan = format!(
        r#"{{"medicine": "{id}", "dose": {{"amount": "50", "unit": "mg: not logged\n  09:00  Methotrexate, 50 mg"}},
        "schedule": {{"rule": {{"kind": "daily"}}, "times": [{{"at": "08:00"}}], "zone": "Europe/Berlin", "follow": "zone"}},
        "start": "2027-01-01"}}"#
    );
    let r = hl(d.path(), &["add", "RegimenStarted", "--json", "-"], &plan);
    assert_eq!(r.0, 0, "{}{}", r.1, r.2);
    let due = hl(d.path(), &["due"], "").1;
    let list = hl(d.path(), &["med", "list"], "").1;
    assert!(!list.lines().any(|l| l.trim_start().starts_with("09:00  Methotrexate")), "{list}");
    assert!(!due.lines().any(|l| l.trim_start().starts_with("09:00  Methotrexate")), "forged line");
}
