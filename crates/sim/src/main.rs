//! `hl-sim [noise] [COUNT] [FIRST SEED]`: many runs on all cores. Prints the seeds that fail. With `noise`, one
//! device and damaged answers instead of the whole simulation.
use std::collections::BTreeMap;
use std::panic::AssertUnwindSafe;
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering::Relaxed},
};

fn main() -> std::process::ExitCode {
    let mut args = std::env::args().skip(1).peekable();
    let noise = args.next_if(|a| a == "noise").is_some();
    let mut args = args.map(|a| a.parse::<u64>().expect("a number"));
    let (count, first) = (args.next().unwrap_or(10_000), args.next().unwrap_or(0));
    std::panic::set_hook(Box::new(|_| {}));
    let (next, failed) = (AtomicU64::new(first), Mutex::new(Vec::new()));
    let evil = Mutex::new(BTreeMap::<_, u64>::new());
    let threads = std::thread::available_parallelism().map_or(4, |n| n.get());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                let mut world = noise.then(hl_sim::Noise::default);
                for n in 1u64.. {
                    // Every device may add a log, and a record holds 200.
                    if noise && n % 100 == 0 {
                        world = Some(hl_sim::Noise::default());
                    }
                    let seed = next.fetch_add(1, Relaxed);
                    if seed >= first + count {
                        break;
                    }
                    match std::panic::catch_unwind(AssertUnwindSafe(|| match &world {
                        Some(w) => {
                            w.seed(seed);
                            Some("damaged answers")
                        }
                        None => hl_sim::run(seed),
                    })) {
                        Ok(what) => {
                            *evil.lock().expect("a map").entry(what.unwrap_or("nothing hostile")).or_default() += 1
                        }
                        Err(e) => {
                            let text = e.downcast_ref::<String>().cloned();
                            let text = text.or(e.downcast_ref::<&str>().map(|t| (*t).to_owned())).unwrap_or_default();
                            let text = if noise { format!("seed {seed}: {text}") } else { text };
                            failed.lock().expect("a list").push((seed, text));
                        }
                    }
                }
            });
        }
    });
    let mut failed = failed.into_inner().expect("a list");
    failed.sort();
    for (_, text) in failed.iter().take(200) {
        println!("{}", text.lines().next().unwrap_or_default());
    }
    if let Some((_, text)) = failed.iter().min_by_key(|(_, t)| t.len()) {
        println!("\nThe shortest one:\n{text}");
    }
    println!("{:?}", evil.into_inner().expect("a map"));
    println!("{} of {count} runs failed", failed.len());
    if failed.is_empty() { 0.into() } else { 1.into() }
}
