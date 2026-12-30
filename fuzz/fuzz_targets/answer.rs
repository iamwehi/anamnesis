#![no_main]
//! A server whose answers are damaged or made up. The cryptography makes this slow; `hl-sim noise` runs the same check
//! with random damage much more often.
use hl_sim::Noise;
use std::{
    cell::RefCell,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

thread_local!(static WORLD: RefCell<Noise> = RefCell::default());

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    static SEED: AtomicU64 = AtomicU64::new(10);
    let seed = SEED.fetch_add(1, Relaxed);
    WORLD.with_borrow_mut(|w| {
        // Every device may add a log, and a record holds 200.
        if seed % 100 == 0 {
            *w = Noise::default();
        }
        w.run(seed, data);
    });
});
