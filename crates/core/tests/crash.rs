//! Several processes, and processes that are killed. The test program starts itself again as the writer.
mod kit;
use hl_core::Core;
use kit::*;
use std::{
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

fn writer(dir: &Path, name: &str, count: u32) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args(["child_writer", "--exact", "--ignored", "--nocapture"])
        .env("HL_DIR", dir)
        .env("HL_NAME", name)
        .env("HL_COUNT", count.to_string())
        .stdout(Stdio::null())
        .spawn()
        .unwrap()
}

#[test]
#[ignore = "started by the other tests"]
fn child_writer() {
    let Some(dir) = std::env::var_os("HL_DIR") else { return };
    let (name, count) = (std::env::var("HL_NAME").unwrap(), std::env::var("HL_COUNT").unwrap().parse().unwrap());
    let mut core = open(Path::new(&dir));
    let p = core.choose_person(None).unwrap();
    for i in 0..count {
        note(&mut core, &p, &format!("{name}-{i}-{}", "x".repeat((i as usize * 37) % 1500))).unwrap();
    }
}

fn check(core: &mut Core) -> usize {
    let v = core.verify().unwrap().remove(0);
    assert!(v.damaged.is_empty() && v.ignored.is_empty(), "{:?}", v.damaged);
    v.events
}

/// Together at least 1,000 writes and 40 kills, in four parts that run at the same time.
#[test]
fn killing_the_process_never_damages_the_log_1() {
    kill_writers(7);
}
#[test]
fn killing_the_process_never_damages_the_log_2() {
    kill_writers(101);
}
#[test]
fn killing_the_process_never_damages_the_log_3() {
    kill_writers(211);
}
#[test]
fn killing_the_process_never_damages_the_log_4() {
    kill_writers(307);
}

fn kill_writers(mut delay: u64) {
    let dir = tempfile::tempdir().unwrap();
    drop(create(dir.path()));
    let (mut events, mut kills) = (1, 0u32);
    while events <= 250 || kills < 10 {
        let mut child = writer(dir.path(), &format!("k{kills}"), 100_000);
        delay = delay * 1103 % 397;
        std::thread::sleep(Duration::from_millis(25 + delay / 2));
        child.kill().unwrap();
        child.wait().unwrap();
        kills += 1;
        let now = check(&mut open(dir.path()));
        assert!(now >= events, "a saved entry disappeared");
        events = now;
        assert!(kills < 2000, "the writers make no progress");
    }
    // Every writer's notes are a run without gaps.
    let core = open(dir.path());
    let p = core.choose_person(None).unwrap();
    let mut next = std::collections::HashMap::new();
    for r in core.state(&p).unwrap().list("NoteAdded") {
        let text = r.data["text"].as_str().unwrap().to_owned();
        let mut parts = text.split('-');
        let (name, n) = (parts.next().unwrap().to_owned(), parts.next().unwrap().parse::<u32>().unwrap());
        next.entry(name).or_insert_with(Vec::new).push(n);
    }
    for (name, mut list) in next {
        list.sort_unstable();
        assert!(list.iter().enumerate().all(|(i, n)| i as u32 == *n), "{name}");
    }
}

#[test]
fn processes_writing_at_once_make_one_valid_chain() {
    let dir = tempfile::tempdir().unwrap();
    let (mut core, p) = create(dir.path());
    let mut children: Vec<_> = (0..3).map(|i| writer(dir.path(), &format!("w{i}"), 60)).collect();
    // This process writes too, with a view that gets old all the time.
    for i in 0..60 {
        note(&mut core, &p, &format!("w9-{i}-")).unwrap();
    }
    for c in &mut children {
        assert!(c.wait().unwrap().success());
    }
    assert_eq!(check(&mut core), 1 + 4 * 60);
    assert_eq!(core.verify().unwrap()[0].logs, 1);
}
