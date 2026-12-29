//! The program itself: settings, database, health check, shutdown, and what it logs.
#[path = "../../sim/tests/kit/database.rs"]
mod database;

use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    process::{Command, Stdio},
};

#[test]
fn starts_answers_and_stops() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let cluster = runtime.block_on(database::Cluster::start());
    let blobs = tempfile::tempdir().unwrap();
    let start = |url: &str| {
        Command::new(env!("CARGO_BIN_EXE_hl-server"))
            .env("HL_DATABASE_URL", url)
            .env("HL_BLOBS", blobs.path().join("blobs"))
            .env("HL_RP_ID", "health.example")
            .env("HL_APPLE_APPS", "TEAM.app")
            .env("HL_LISTEN", "127.0.0.1:0")
            .env("NO_COLOR", "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    };
    let mut server = start(&cluster.url());
    let mut out = BufReader::new(server.stdout.take().unwrap());
    let mut line = String::new();
    out.read_line(&mut line).unwrap();
    let address = line.trim().rsplit_once("address=").unwrap_or_else(|| panic!("{line}")).1.to_owned();

    let get = |path: &str| {
        let mut s = TcpStream::connect(&address).unwrap();
        write!(s, "GET {path} HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n").unwrap();
        let mut answer = Vec::new();
        s.read_to_end(&mut answer).unwrap();
        String::from_utf8_lossy(&answer).into_owned()
    };
    assert!(get("/health").starts_with("HTTP/1.1 200"));
    assert!(get("/.well-known/apple-app-site-association").contains("TEAM.app"));
    assert!(get("/.well-known/assetlinks.json").starts_with("HTTP/1.1 404"));
    let secret = "ab".repeat(32);
    let refused = get(&format!("/v1/accounts/{secret}/log"));
    assert!(refused.starts_with("HTTP/1.1 401"), "{refused:?}");
    assert!(blobs.path().join("blobs").exists());

    #[cfg(unix)]
    {
        Command::new("kill").arg(server.id().to_string()).status().unwrap();
        assert!(server.wait().unwrap().success(), "SIGTERM ends it cleanly");
    }
    #[cfg(not(unix))]
    server.kill().unwrap();
    let mut log = String::new();
    out.read_to_string(&mut log).unwrap();
    assert!(!log.contains("ab".repeat(8).as_str()) && !log.contains("127.0.0.1"), "{log}");

    // A wrong address of the database is not repeated: it holds a password.
    let failed = start("postgres://user:hunter2@127.0.0.1:1/hl").wait_with_output().unwrap();
    assert!(!failed.status.success());
    assert!(!String::from_utf8_lossy(&[failed.stdout, failed.stderr].concat()).contains("hunter2"));
}
