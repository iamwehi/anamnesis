//! The real client against a relay that lies: nothing may be sent.
use hl_chat::*;
use hl_core::{Core, Env};
use std::{
    io::{Read, Write},
    net::TcpListener,
    sync::{Arc, Mutex},
};

fn relay(status: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(vec![]));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buffer = [0; 8192];
            let n = stream.read(&mut buffer).unwrap_or(0);
            let line = String::from_utf8_lossy(&buffer[..n]).lines().next().unwrap_or("").to_owned();
            log.lock().unwrap().push(line);
            let body = r#"{"format":"https://tinfoil.sh/predicate/attestation/v3","body":"lies"}"#;
            let head = "tinfoil-router-host: router-1.tinfoil.sh\r\ncontent-type: application/json";
            let length = body.len();
            let answer =
                format!("HTTP/1.1 {status}\r\n{head}\r\ncontent-length: {length}\r\nconnection: close\r\n\r\n{body}");
            let _ = stream.write_all(answer.as_bytes());
        }
    });
    (url, seen)
}

fn ask(url: &str) -> Result<Said> {
    let mut core = Core::in_memory(Env::system(Some("Europe/Berlin".into())).unwrap()).unwrap();
    let person = hl_core::parse_id(&core.add_person("Mum", "cli").unwrap().id).unwrap();
    let chat = Mutex::new(Chat::new(&core, person, Config::default()).unwrap());
    answer(&chat, &Mutex::new(core), &Enclave::new(url).unwrap(), "Hello")
}

#[test]
fn false_proof_stops_the_chat() {
    let (url, seen) = relay("200 OK");
    assert!(matches!(ask(&url), Err(Error::Attestation)));
    let seen = seen.lock().unwrap();
    assert!(seen.iter().any(|l| l.starts_with("GET /v1/ai/router-attestation?nonce=")), "{seen:?}");
    assert!(seen.iter().any(|l| l.starts_with("GET /v1/ai/.well-known/tinfoil-attestation?")), "{seen:?}");
    assert!(seen.iter().all(|l| l.starts_with("GET ")), "{seen:?}");
}

#[test]
fn without_a_proof_nothing_is_sent() {
    let (url, seen) = relay("503 Service Unavailable");
    assert!(ask(&url).is_err());
    assert!(seen.lock().unwrap().iter().all(|l| l.starts_with("GET ")));
    assert!(Enclave::new("http://records.example").is_err());
}
