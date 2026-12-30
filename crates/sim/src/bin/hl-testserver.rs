//! `hl-testserver [PORT]`: the real server with an empty store in memory, to try the apps on this computer.
//! Passkeys belong to `localhost`. A push is printed instead of sent: `push TOKEN TIMER`.
use hl_server::{
    Config, RelyingParty, Server, http,
    memory::Memory,
    push::{Outcome, Push, Sink},
    storage::PushRow,
};
use std::{error::Error, future::Future, pin::Pin, sync::Arc};

struct Printer;
impl Sink for Printer {
    fn send<'a>(&'a self, to: &'a PushRow, push: Push) -> Pin<Box<dyn Future<Output = Outcome> + Send + 'a>> {
        if let Push::Timer(id) = push {
            println!("push {} {}", to.token, hex::encode(id));
        }
        Box::pin(async { Outcome::Sent })
    }
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let port: u16 = std::env::args().nth(1).map(|p| p.parse()).transpose()?.unwrap_or(0);
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let url = format!("http://localhost:{}", listener.local_addr()?.port());
    let relying_party =
        RelyingParty { id: "localhost".into(), origins: vec![url.clone()], apple_apps: vec![], android_app: None };
    let blobs = Arc::new(object_store::memory::InMemory::new());
    let config = Config { relying_party, ..Config::default() };
    let server = Server::new(Memory::default(), blobs, Arc::new(Printer), config);
    println!("ready {url}");
    http::serve(http::Http::new(Arc::new(server), 0), listener, std::future::pending()).await?;
    Ok(())
}
