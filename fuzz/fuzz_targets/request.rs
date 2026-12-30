#![no_main]
//! Any request to the server, signed by a real device: otherwise nothing would get past the signature.
//! Byte 0 chooses the route; a path the fuzzer writes itself is one of them. The rest is the body.
use hl_account::{Account, UnlockerKind, build};
use hl_crypto::{Random, Secret, keys};
use hl_server::{Config, Server, memory::Memory, push::LocalSink};
use hl_sync::{Api, Request};
use std::{
    cell::Cell,
    sync::{Arc, LazyLock},
};

struct Zero(u8);
impl Random for Zero {
    fn fill(&mut self, out: &mut [u8]) -> hl_crypto::Result<()> {
        self.0 = self.0.wrapping_add(1);
        out.fill(self.0);
        Ok(())
    }
}
struct World {
    server: Server<Memory>,
    runtime: tokio::runtime::Runtime,
    account: Account,
}
fn device() -> keys::Unlocker {
    keys::unlocker(&Secret::new([1; 32]))
}
thread_local!(static NONCE: Cell<u64> = const { Cell::new(0) });
fn stamp() -> hl_sync::Result<(u64, [u8; 16])> {
    let mut nonce = [0; 16];
    nonce[..8].copy_from_slice(&NONCE.replace(NONCE.get() + 1).to_be_bytes());
    Ok((1_800_000_000, nonce))
}
impl hl_sync::Transport for World {
    fn send(&self, r: &Request) -> hl_sync::Result<hl_sync::Response> {
        Ok(self.runtime.block_on(hl_sim::carry(&self.server, r, None)))
    }
}
static WORLD: LazyLock<World> = LazyLock::new(|| {
    let (device, r) = (device(), &mut Zero(0));
    let first = vec![build::NewUnlocker::of(UnlockerKind::Device, &device)];
    let (account_genesis, _) = build::create_account(first, &device.sign, r).unwrap();
    let account = Account::replay(std::slice::from_ref(&account_genesis)).unwrap();
    let (genesis, _) = build::create_vault([1; 16], [2; 16], &account, &device.sign, r).unwrap();
    // A fixed clock would keep every nonce, so the server's clock moves on and forgets them.
    let config = Config { clock: Box::new(|| 1_800_000_000), requests_per_minute: u32::MAX, anonymous_per_minute: u32::MAX,
            ..Config::default()
        };
    let blobs = Arc::new(object_store::memory::InMemory::new());
    let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), config);
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let w = World { server, runtime, account };
    let api = Api::new(&w, w.account.id, device.sign, &stamp);
    api.create_account(&[account_genesis]).unwrap();
    api.create_vault(&[genesis]).unwrap();
    drop(api);
    w
});

const V: &str = "01010101010101010101010101010101";
const L: &str = "02020202020202020202020202020202";

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let Some((route, rest)) = data.split_first() else { return };
    let w = &*WORLD;
    let (method, path): (&str, String) = match route % 16 {
        0 => ("POST", "/v1/accounts".into()),
        1 => ("POST", "/v1/account/log".into()),
        2 => ("POST", "/v1/vaults".into()),
        3 => ("POST", format!("/v1/vaults/{V}/log")),
        4 => ("POST", format!("/v1/vaults/{V}/entries")),
        5 => ("PUT", "/v1/devices/push".into()),
        6 => ("POST", "/v1/pairings".into()),
        7 => ("PUT", format!("/v1/pairings/{L}")),
        8 => ("POST", "/v1/timers".into()),
        9 => ("DELETE", format!("/v1/timers/{L}")),
        10 => ("PUT", format!("/v1/vaults/{V}/blobs/{L}")),
        11 => ("DELETE", format!("/v1/vaults/{V}/entries/{L}/0/body")),
        n => {
            let method = if n % 2 == 0 { "GET" } else { "DELETE" };
            (method, format!("/v1/{}", String::from_utf8_lossy(rest)))
        }
    };
    // The vault itself must stay for the next input.
    if method == "DELETE" && (path == "/v1/account" || path.trim_end_matches('/') == format!("/v1/vaults/{V}")) {
        return;
    }
    let api = Api::new(w, w.account.id, device().sign, &stamp);
    let r = api.sign(method, path, rest.to_vec()).unwrap();
    assert_ne!(hl_sync::Transport::send(w, &r).unwrap().status, 500);
});
