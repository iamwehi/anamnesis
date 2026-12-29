#![no_main]
//! A server whose answers are damaged or made up. The cryptography makes this slow; `hl-sim noise` runs the same check
//! with random damage much more often.
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

thread_local!(static WORLD: hl_sim::Noise = hl_sim::Noise::default());

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    static SEED: AtomicU64 = AtomicU64::new(10);
    WORLD.with(|w| w.run(SEED.fetch_add(1, Relaxed), data));
});
