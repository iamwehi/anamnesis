//! A part of the 10,000 runs, on every change. CI runs all of them in release mode.
fn range(part: u64) {
    let hostile = (part * 25..(part + 1) * 25).filter_map(hl_sim::run).count();
    assert!(hostile > 10, "only {hostile} runs had a hostile server");
}
#[test]
fn seeds_0() {
    range(0);
}
#[test]
fn seeds_1() {
    range(1);
}
#[test]
fn seeds_2() {
    range(2);
}
#[test]
fn seeds_3() {
    range(3);
}

/// Runs that failed once: a copied device whose log was closed, by another device, by itself or with a new key; and an
/// app whose time ran out in another record while the server kept two histories.
#[test]
fn seeds_that_failed() {
    for seed in [1244, 2367, 4787, 7415, 53_769, 61_870, 71_912, 89_054, 89_133, 901_256] {
        hl_sim::run(seed);
    }
}

#[test]
fn damaged_answers() {
    let w = hl_sim::Noise::default();
    (0..100).for_each(|seed| w.seed(seed));
}

/// Whoever wants to look at one failure: HL_SEED=17 cargo test -p hl-sim one_seed
#[test]
fn one_seed() {
    if let Some(seed) = std::env::var("HL_SEED").ok().and_then(|s| s.parse().ok()) {
        hl_sim::run(seed);
    }
}
