//! Runs the real client and the real server logic with several devices on a bad network and with a hostile server.
//! One seed gives one run, always the same. Everything happens on one thread; while a device waits for an answer,
//! other devices, or the same one, may act.
mod apps;
mod authenticator;
mod check;
mod evil;
mod net;
mod noise;
mod steps;

pub use authenticator::Authenticator;
pub use evil::Evil;
pub use net::carry;
pub use noise::Noise;

use hl_core::{Core, Env, Id, Random, parse_id};
use hl_server::{Config, Server, memory::Memory, push::LocalSink};
use std::{
    collections::BTreeSet,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
};

/// SplitMix64. Only for simulations: predictable on purpose.
#[derive(Clone)]
pub struct Rng(u64);
impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed)
    }
    pub fn number(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ self.0 >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ z >> 31
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.number() % n.max(1) as u64) as usize
    }
    pub fn chance(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }
    pub fn pick<'a, T>(&mut self, list: &'a [T]) -> Option<&'a T> {
        list.get(self.below(list.len()))
    }
}
impl Random for Rng {
    fn fill(&mut self, out: &mut [u8]) -> hl_crypto::Result<()> {
        for chunk in out.chunks_mut(8) {
            chunk.copy_from_slice(&self.number().to_le_bytes()[..chunk.len()]);
        }
        Ok(())
    }
}

#[derive(Clone)]
struct Written {
    person: Id,
    id: String,
    /// What was there when it was written.
    knew: Arc<BTreeSet<Id>>,
    /// Keys of devices that were shut out, as far as the author knew.
    shut_out: Arc<BTreeSet<[u8; 32]>>,
    /// The last entry of the vault log that the author knew.
    vault_seq: u64,
}

pub struct Device {
    pub core: Mutex<Core>,
    /// What this device saved.
    written: Mutex<Vec<Written>>,
    /// Removed from its account.
    gone: AtomicBool,
    skew: i64,
}

pub struct World {
    rng: Mutex<Rng>,
    /// Milliseconds.
    clock: Arc<AtomicU64>,
    runtime: tokio::runtime::Runtime,
    storage: Memory,
    server: Server<Memory>,
    devices: Mutex<Vec<Arc<Device>>>,
    app: Arc<Device>,
    /// Notes of the app, and in which record.
    app_wrote: Mutex<Vec<(Id, Id)>>,
    /// Requests that arrive after the device stopped waiting.
    late: Mutex<Vec<hl_sync::Request>>,
    /// How often something goes wrong on the network, in percent.
    trouble: AtomicUsize,
    /// How deep other devices act inside a request.
    depth: AtomicUsize,
    evil: Mutex<Option<Evil>>,
    /// Events that waited until a role allowed them. Later ones of the same device were sent before them.
    held: Mutex<BTreeSet<Id>>,
    /// There was a hostile action, so warnings are right.
    was_evil: AtomicBool,
    /// Two servers accepted different admin entries for one record. Nobody can put that together again.
    torn: AtomicBool,
    trace: Mutex<Vec<String>>,
    /// Entries that the server just refused because of the clock, by device. They are sent once more.
    refused_clock: Mutex<BTreeSet<(usize, Vec<u8>)>>,
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}
/// Never waits: a device that is locked while it talks to the server is a mistake.
pub(crate) fn free(m: &Mutex<Core>) -> MutexGuard<'_, Core> {
    match m.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(std::sync::TryLockError::WouldBlock) => panic!("a core is locked during a request"),
    }
}

fn server(storage: Memory, clock: &Arc<AtomicU64>) -> Server<Memory> {
    let clock = clock.clone();
    let config = Config {
        clock: Box::new(move || clock.load(Relaxed) / 1000),
        requests_per_minute: u32::MAX,
        anonymous_per_minute: u32::MAX,
        ..Config::default()
    };
    Server::new(storage, Arc::new(object_store::memory::InMemory::new()), Arc::new(LocalSink::default()), config)
}

impl World {
    /// One to three accounts with one device each; the first one has a person.
    pub fn new(seed: u64) -> Self {
        let mut rng = Rng::new(seed);
        // 10 January 2027, 07:00 in UTC.
        let clock = Arc::new(AtomicU64::new(1_799_564_400_000));
        let storage = Memory::default();
        let accounts = 1 + rng.below(3);
        let (env, skew) = env(&mut rng, &clock);
        let app = Core::app_in_memory(env, "memory").expect("a new app");
        let world = Self {
            app: Arc::new(Device::new(app, skew)),
            app_wrote: Mutex::default(),
            rng: Mutex::new(rng),
            runtime: tokio::runtime::Builder::new_current_thread().build().expect("a runtime"),
            server: server(storage.clone(), &clock),
            clock,
            storage,
            devices: Mutex::default(),
            late: Mutex::default(),
            trouble: AtomicUsize::new(0),
            depth: AtomicUsize::new(0),
            evil: Mutex::default(),
            held: Mutex::default(),
            was_evil: AtomicBool::new(false),
            torn: AtomicBool::new(false),
            trace: Mutex::default(),
            refused_clock: Mutex::default(),
        };
        for i in 0..accounts {
            let (env, skew) = world.env();
            let mut core = Core::in_memory(env).expect("a new record");
            if i == 0 {
                core.add_person("Mum", "cli").expect("a new person");
            }
            let d = world.join(core, skew);
            hl_core::connect(&world.device(d).core, &world.link(), "memory", None).expect("connects");
        }
        // Without this, most runs would have nobody else in the record.
        for i in 1..accounts {
            if world.chance(60) {
                world.let_in(i);
            }
        }
        world
    }

    /// Time and randomness of a new device. Some clocks are wrong, up to an hour.
    fn env(&self) -> (Env, i64) {
        env(&mut lock(&self.rng), &self.clock)
    }
    fn join(&self, core: Core, skew: i64) -> usize {
        let mut devices = lock(&self.devices);
        devices.push(Arc::new(Device::new(core, skew)));
        devices.len() - 1
    }
    pub fn device(&self, i: usize) -> Arc<Device> {
        lock(&self.devices)[i].clone()
    }
    pub fn count(&self) -> usize {
        lock(&self.devices).len()
    }
    // Each takes the lock and gives it back, so that several can stand in one expression.
    fn below(&self, n: usize) -> usize {
        lock(&self.rng).below(n)
    }
    fn chance(&self, percent: usize) -> bool {
        lock(&self.rng).chance(percent)
    }
    fn pick<T: Clone>(&self, list: &[T]) -> Option<T> {
        lock(&self.rng).pick(list).cloned()
    }
    fn link(&self) -> net::Link<'_> {
        net::Link { world: self, device: usize::MAX }
    }
    fn note(&self, text: impl FnOnce() -> String) {
        lock(&self.trace).push(text());
    }
    /// What happened, for a seed that failed.
    pub fn trace(&self) -> String {
        lock(&self.trace).join("\n")
    }

    /// Everybody acts at random while the network drops, repeats and delays messages.
    pub fn play(&self, steps: usize) {
        for _ in 0..steps {
            let trouble = if self.chance(30) { 0 } else { 25 };
            self.trouble.store(trouble, Relaxed);
            self.act();
        }
        self.trouble.store(0, Relaxed);
    }
}

fn env(rng: &mut Rng, clock: &Arc<AtomicU64>) -> (Env, i64) {
    let skew = if rng.chance(30) { rng.below(7_200_000) as i64 - 3_600_000 } else { 0 };
    let clock = clock.clone();
    let now = move || {
        let ms = clock.load(Relaxed) as i64 + skew;
        jiff::Timestamp::from_millisecond(ms).expect("a time in this century")
    };
    (Env { clock: Box::new(now), random: Box::new(Rng::new(rng.number())), zone: "Europe/Berlin".into() }, skew)
}

impl Device {
    fn new(core: Core, skew: i64) -> Self {
        Self { core: Mutex::new(core), written: Mutex::default(), gone: AtomicBool::new(false), skew }
    }
    pub fn is_gone(&self) -> bool {
        self.gone.load(Relaxed)
    }
    /// Records this device has access to.
    pub fn people(&self) -> Vec<Id> {
        free(&self.core).people().iter().filter(|p| !p.pending).filter_map(|p| parse_id(&p.id)).collect()
    }
}

/// One whole run. Panics if an entry is lost or doubled, or a hostile action is not reported. Returns what the hostile
/// server did, if there were two devices for it.
pub fn run(seed: u64) -> Option<&'static str> {
    let world = World::new(seed);
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        world.play(30);
        world.settle();
        let evil = world.be_evil(seed);
        if world.torn.load(Relaxed) {
            return evil;
        }
        world.play(12);
        world.settle();
        evil
    }));
    result.unwrap_or_else(|e| {
        let text = e.downcast_ref::<String>().cloned().or(e.downcast_ref::<&str>().map(|s| (*s).to_owned()));
        panic!("seed {seed}: {}\n{}", text.unwrap_or_default(), world.trace());
    })
}
