//! Section 11 across time zones, clock changes and travel, and never more than the platform takes.
use hl_core::*;
use serde_json::{Value as Json, json};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering::Relaxed},
};

struct Phone {
    core: Core,
    clock: Arc<AtomicI64>,
}
fn seconds(text: &str) -> i64 {
    text.parse::<jiff::Timestamp>().unwrap().as_second()
}
impl Phone {
    fn new(zone: &str, now: &str) -> Self {
        let clock = Arc::new(AtomicI64::new(seconds(now)));
        let c = clock.clone();
        let mut env = Env::system(Some(zone.into())).unwrap();
        env.clock = Box::new(move || jiff::Timestamp::from_second(c.load(Relaxed)).unwrap());
        Self { core: Core::in_memory(env).unwrap(), clock }
    }
    fn person(&mut self, name: &str) -> Id {
        parse_id(&self.core.add_person(name, "cli").unwrap().id).unwrap()
    }
    fn add(&mut self, p: &Id, kind: &str, data: Json) -> String {
        self.core.add(p, Draft::from_json(kind, &data, "cli").unwrap()).unwrap().id
    }
    #[allow(clippy::too_many_arguments)]
    fn plan(
        &mut self,
        p: &Id,
        name: &str,
        rule: Json,
        times: &[&str],
        zone: &str,
        follow: &str,
        start: &str,
    ) -> String {
        let medicine = self.add(p, "MedicineDefined", json!({ "name": name }));
        let times: Vec<Json> = times.iter().map(|t| json!({ "at": t })).collect();
        let schedule = json!({"rule": rule, "times": times, "zone": zone, "follow": follow});
        let dose = json!({"amount": "50", "unit": "mg"});
        let data = json!({"medicine": medicine, "dose": dose, "schedule": schedule, "start": start});
        self.add(p, "RegimenStarted", data)
    }
    fn at(&self, now: &str) {
        self.clock.store(seconds(now), Relaxed);
    }
    fn queue(&mut self, limit: usize) -> Queue {
        self.core.reminders(limit).unwrap()
    }
    /// Moment and local time of the next ones.
    fn next(&mut self, n: usize) -> Vec<(String, String)> {
        let list = self.queue(IOS_LIMIT).reminders;
        list.into_iter().take(n).map(|r| (r.instant, r.local)).collect()
    }
}
fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
}
fn daily() -> Json {
    json!({"kind": "daily"})
}

#[test]
fn clocks_go_forward_and_back() {
    // In Berlin, 02:30 does not exist on 28 March 2027 and comes twice on 31 October 2027.
    let mut x = Phone::new("Europe/Berlin", "2027-03-26T12:00:00Z");
    let p = x.person("Mum");
    x.plan(&p, "Levothyroxine", daily(), &["02:30"], "Europe/Berlin", "zone", "2027-01-01");
    let spring = x.next(3);
    assert_eq!(spring[0].0, "2027-03-27T01:30:00Z");
    assert_eq!(spring[1], ("2027-03-28T01:30:00Z".into(), "2027-03-28T03:30".into()), "moved, not dropped");
    assert_eq!(spring[2].0, "2027-03-29T00:30:00Z");
    x.at("2027-10-30T12:00:00Z");
    let autumn = x.next(2);
    assert_eq!(autumn[0].0, "2027-10-31T00:30:00Z", "the first of the two, and only once");
    assert_eq!(autumn[1].0, "2027-11-01T01:30:00Z");
}

#[test]
fn travel_moves_only_plans_that_follow() {
    let mut x = Phone::new("Europe/Berlin", "2027-01-10T12:00:00Z");
    let p = x.person("Mum");
    x.plan(&p, "Home time", daily(), &["08:00"], "Europe/Berlin", "zone", "2027-01-01");
    assert_eq!(x.next(1), pairs(&[("2027-01-11T07:00:00Z", "2027-01-11T08:00")]));
    x.core.set_zone("Asia/Tokyo").unwrap();
    assert_eq!(x.next(1), pairs(&[("2027-01-11T07:00:00Z", "2027-01-11T16:00")]), "the same moment");

    let mut y = Phone::new("Europe/Berlin", "2027-01-10T12:00:00Z");
    let p = y.person("Mum");
    y.plan(&p, "Local time", daily(), &["08:00"], "Europe/Berlin", "traveller", "2027-01-01");
    assert_eq!(y.next(1), pairs(&[("2027-01-11T07:00:00Z", "2027-01-11T08:00")]));
    y.core.set_zone("Asia/Tokyo").unwrap();
    assert_eq!(y.next(1), pairs(&[("2027-01-10T23:00:00Z", "2027-01-11T08:00")]), "the same clock time");
    // Across the date line, the day before begins again.
    y.at("2027-01-11T00:00:00Z");
    y.core.set_zone("Pacific/Honolulu").unwrap();
    assert_eq!(y.next(1), pairs(&[("2027-01-11T18:00:00Z", "2027-01-11T08:00")]));
}

/// Every zone, every hour around its clock changes: in order, in the future, once each, and nothing left out.
#[test]
fn nothing_is_lost_in_any_zone() {
    let zones = ["Europe/Berlin", "America/New_York", "Australia/Lord_Howe", "Asia/Kathmandu", "Pacific/Apia", "UTC"];
    for home in zones {
        let mut x = Phone::new(home, "2027-03-01T00:00:00Z");
        let p = x.person("Mum");
        x.plan(&p, "A", daily(), &["00:15", "02:30", "23:45"], home, "zone", "2027-01-01");
        for (device, start) in zones.iter().flat_map(|z| ["2027-03-12", "2027-03-26", "2027-10-30"].map(|s| (z, s))) {
            x.core.set_zone(device).unwrap();
            for hour in (0..72).step_by(7) {
                let now = seconds(&format!("{start}T00:00:00Z")) + hour * 3600;
                x.clock.store(now, Relaxed);
                let list = x.queue(ANDROID_LIMIT).reminders;
                let at: Vec<i64> = list.iter().map(|r| seconds(&r.instant)).collect();
                assert!(at[0] > now && at.windows(2).all(|w| w[0] < w[1]), "{home} {device} {start} {hour}");
                // Three a day. On no day is the longest wait more than 21:15 and one hour of a clock change.
                assert!(at[0] - now <= 23 * 3600 && at.windows(2).all(|w| w[1] - w[0] <= 23 * 3600));
                let mut slots: Vec<&str> = list.iter().flat_map(|r| r.slots.iter().map(|s| s.id.as_str())).collect();
                let all = slots.len();
                slots.sort();
                slots.dedup();
                assert_eq!(slots.len(), all, "a slot twice");
                assert!((87..=93).contains(&all), "{all} in 30 days");
            }
        }
    }
}

#[test]
fn the_queue_fits_the_platform() {
    let mut x = Phone::new("Europe/Berlin", "2027-01-10T12:00:00Z");
    let (a, b) = (x.person("Mum"), x.person("Leo"));
    let hours: Vec<String> = (0..24).map(|h| format!("{h:02}:00")).collect();
    let hours: Vec<&str> = hours.iter().map(String::as_str).collect();
    for p in [a, b] {
        for name in ["One", "Two", "Three"] {
            x.plan(&p, name, daily(), &hours, "Europe/Berlin", "zone", "2027-01-01");
        }
    }
    for limit in [0, 1, IOS_LIMIT, ANDROID_LIMIT] {
        let q = x.queue(limit);
        assert_eq!(q.reminders.len(), limit);
        let end = q.end.unwrap();
        assert_eq!(end.text, KEEP_ON);
        // Nothing falls between the last reminder and the notice.
        assert!(q.reminders.last().is_none_or(|r| r.instant <= end.instant));
    }
    const { assert!(IOS_LIMIT < 64 && ANDROID_LIMIT < 500) };
    let q = x.queue(IOS_LIMIT);
    // Three medicines of one person at one minute are one notification; the other person has another.
    assert!(q.reminders.iter().all(|r| r.slots.len() == 3));
    assert_ne!(q.reminders[0].person, q.reminders[1].person);
    assert_eq!(q.reminders[0].instant, q.reminders[1].instant);
    assert!(q.reminders[0].short_text.ends_with(": 14:00, 3 doses"), "{}", q.reminders[0].short_text);
    assert!(!q.reminders[0].short_text.contains("One"));
}

#[test]
fn rare_doses_end_with_a_notice() {
    let mut x = Phone::new("Europe/Berlin", "2027-01-10T12:00:00Z");
    let p = x.person("Mum");
    let rule = json!({"kind": "every_n_days", "n": 180, "anchor": "2027-01-01"});
    x.plan(&p, "Injection", rule, &["09:00"], "Europe/Berlin", "zone", "2027-01-01");
    let start = std::time::Instant::now();
    let q = x.queue(IOS_LIMIT);
    assert!(start.elapsed().as_secs() < 2);
    assert!(q.reminders.is_empty());
    assert_eq!(q.end.unwrap().local, "2027-06-30T09:00");
}

#[test]
fn what_is_logged_or_quiet_or_over_needs_no_reminder() {
    let mut x = Phone::new("Europe/Berlin", "2027-01-10T12:00:00Z");
    let p = x.person("Mum");
    let r = x.plan(&p, "A", daily(), &["20:00"], "Europe/Berlin", "zone", "2027-01-01");
    let first = x.queue(IOS_LIMIT).reminders[0].clone();
    assert_eq!(first.local, "2027-01-10T20:00");
    x.add(&p, "DoseSkipped", json!({"slot": first.slots[0].id}));
    assert_eq!(x.next(1)[0].1, "2027-01-11T20:00");
    x.core.set_reminders(&p, false).unwrap();
    assert_eq!(x.queue(IOS_LIMIT), Queue::default());
    x.core.set_reminders(&p, true).unwrap();
    x.add(&p, "RegimenStopped", json!({"regimen": r, "effective": "2027-01-13"}));
    let q = x.queue(IOS_LIMIT);
    assert_eq!((q.reminders.len(), q.end), (2, None));
}

#[test]
fn doses_of_the_last_day_that_are_still_open_are_known() {
    let mut x = Phone::new("Europe/Berlin", "2027-01-10T07:30:00Z");
    let p = x.person("Mum");
    let plan = x.plan(&p, "A", daily(), &["08:00", "20:00"], "Europe/Berlin", "zone", "2027-01-01");
    let due = |x: &mut Phone| x.queue(IOS_LIMIT).due.into_iter().map(|r| r.local).collect::<Vec<_>>();
    assert_eq!(due(&mut x), ["2027-01-09T20:00", "2027-01-10T08:00"]);
    // It has the ID that the reminder had, so a phone knows whether it showed it.
    let shown = x.queue(IOS_LIMIT).due.remove(1).id;
    x.at("2027-01-10T06:59:00Z");
    assert_eq!(x.queue(IOS_LIMIT).reminders[0].id, shown);
    x.at("2027-01-10T07:30:00Z");
    x.core.skip(&p, &format!("{plan}/2027-01-10T08:00"), None, None, &[], "ui").unwrap();
    assert_eq!(due(&mut x), ["2027-01-09T20:00"]);
}
