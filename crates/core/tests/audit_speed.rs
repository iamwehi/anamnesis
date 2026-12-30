//! A record of some years whose plans have ended must not make a phone slow.
#[path = "../../log/tests/kit/mod.rs"]
mod kit;
use hl_reminders::{Patient, plan};
use jiff::ToSpan;
use kit::*;

#[test]
fn ended_plans_cost_nothing() {
    let mut w = World::new(1);
    let m = w.medicine(0);
    let r = w.regimen(0, &m, daily(&["08:00", "20:00"]));
    for n in 0..500i64 {
        let d = day("2027-01-01").checked_add(n.days()).unwrap();
        for t in ["08:00", "20:00"] {
            w.take(0, &m, &format!("{r}/{d}T{t}"));
        }
    }
    w.stop(0, &r, "2027-01-02");
    let s = w.state();
    let p = Patient { id: [1; 16], name: "x".into(), color: "red", state: &s };
    let start = std::time::Instant::now();
    plan(&[p], at("2032-01-10T14:00:00Z"), &berlin(), 60);
    assert!(start.elapsed().as_secs() < 4, "{:?}", start.elapsed());
}
