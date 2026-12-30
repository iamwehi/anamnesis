//! One client and one server, whose answers are damaged or made up.
use crate::{Rng, carry};
use hl_core::{Core, Draft, Env, parse_id};
use hl_server::{Config, Server, memory::Memory, push::LocalSink};
use hl_sync::{Request, Response, Result, Transport};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering::Relaxed},
};

pub struct Noise {
    server: Server<Memory>,
    runtime: tokio::runtime::Runtime,
    /// An old copy of a device, so that there is something to download.
    old: Mutex<Core>,
}

struct Link<'a> {
    noise: Option<&'a [u8]>,
    server: &'a Server<Memory>,
    runtime: &'a tokio::runtime::Runtime,
    count: AtomicU64,
}
impl Transport for Link<'_> {
    fn send(&self, r: &Request) -> Result<Response> {
        let mut answer = self.runtime.block_on(carry(self.server, r, None));
        let n = self.count.fetch_add(1, Relaxed);
        // Which answer, what to do with it, and where.
        let Some([which, how, a, b, rest @ ..]) = self.noise else { return Ok(answer) };
        if u64::from(which % 8) == n {
            let at = usize::from(u16::from_be_bytes([*a, *b])) % answer.body.len().max(1);
            match how % 4 {
                0 => answer.body = rest.to_vec(),
                1 => answer.body.truncate(at),
                2 => {
                    let end = (at + rest.len()).min(answer.body.len());
                    answer.body[at..end].copy_from_slice(&rest[..end - at]);
                }
                _ => drop(answer.body.splice(at..at, rest.iter().copied())),
            }
        }
        Ok(answer)
    }
}

fn env(seed: u64) -> Env {
    let now = || jiff::Timestamp::from_second(1_800_000_000).expect("a time in this century");
    Env { clock: Box::new(now), random: Box::new(Rng::new(seed)), zone: "UTC".into() }
}

impl Default for Noise {
    fn default() -> Self {
        let config = Config {
            clock: Box::new(|| 1_800_000_000),
            requests_per_minute: u32::MAX,
            anonymous_per_minute: u32::MAX,
            ..Config::default()
        };
        let blobs = Arc::new(object_store::memory::InMemory::new());
        let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), config);
        let runtime = tokio::runtime::Builder::new_current_thread().build().expect("a runtime");
        let mut core = Core::in_memory(env(1)).expect("a new record");
        let person = core.add_person("Mum", "cli").expect("a new person").id;
        let person = parse_id(&person).expect("an ID");
        let core = Mutex::new(core);
        let link = Link { noise: None, server: &server, runtime: &runtime, count: AtomicU64::new(0) };
        hl_core::connect(&core, &link, "memory", None).expect("connects");
        hl_core::sync(&core, &link).expect("syncs");
        let old = crate::free(&core).duplicate(env(2)).expect("a copy");
        for text in ["one", "two"] {
            let draft = Draft::from_json("NoteAdded", &serde_json::json!({ "text": text }), "cli").expect("a note");
            crate::free(&core).add(&person, draft).expect("can write");
        }
        hl_core::sync(&core, &link).expect("syncs");
        Self { server, runtime, old: Mutex::new(old) }
    }
}

impl Noise {
    /// One sync with a damaged answer, then one with an honest server. The client must not crash, must not keep
    /// anything damaged, and must recover.
    pub fn run(&self, seed: u64, noise: &[u8]) {
        let core = Mutex::new(crate::lock(&self.old).duplicate(env(seed)).expect("a copy"));
        let link = |noise| Link { noise, server: &self.server, runtime: &self.runtime, count: AtomicU64::new(0) };
        let _ = hl_core::sync(&core, &link(Some(noise)));
        let r = hl_core::sync(&core, &link(None)).expect("syncs again");
        assert!(r.failed.is_empty(), "{:?}", r.failed);
        let r = hl_core::sync(&core, &link(None)).expect("syncs again");
        assert!(r.problems.is_empty() && r.failed.is_empty(), "does not recover: {r:?}");
        let mut core = crate::free(&core);
        let v = core.verify().expect("verifies");
        assert!(v.len() == 1 && v[0].damaged.is_empty() && v[0].events == 3, "{v:?}");
    }

    pub fn seed(&self, seed: u64) {
        let mut rng = Rng::new(seed);
        let mut noise = vec![0; 4 + rng.below(40)];
        hl_core::Random::fill(&mut rng, &mut noise).expect("numbers");
        self.run(seed + 10, &noise);
    }
}
