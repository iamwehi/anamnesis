mod common;
use CourseStatus as Status;
use DoseState::*;
use RegimenChange::*;
use anamnesis_core::{model::*, rules::*};
use common::*;

const SG: &str = "Asia/Singapore";
const NY: &str = "America/New_York";
const FAR: Timestamp = 4_000_000_000_000;

fn status(s: &Store, c: &str, day: &str) -> Status {
    course_view(c, day, s).unwrap().status
}
/// Local "HH:MM" of each planned dose.
fn times(s: &Store, day: &str, zone: &str) -> Vec<String> {
    doses_for_day(day, zone, FAR, s).iter().map(|d| clock(d.planned_for, zone)).collect()
}
fn clock(at: Timestamp, zone: &str) -> String {
    jiff::Timestamp::from_millisecond(at).unwrap().in_tz(zone).unwrap().strftime("%m-%d %H:%M").to_string()[6..].to_string()
}
fn amounts(s: &Store, day: &str) -> Vec<Option<String>> {
    doses_for_day(day, SG, FAR, s).into_iter().map(|d| d.dose.map(|q| q.value)).collect()
}
/// A course with one start regimen.
fn one(from: FuzzyDate, schedule: Option<Schedule>) -> (Store, Id, Id) {
    let mut s = Store::default();
    let c = s.course("A");
    let r = s.add(dosed(&c, Start, from, "20", schedule));
    (s, c, r)
}
fn ending(kind: ScheduleKind, end: ScheduleEnd) -> Option<Schedule> {
    Some(Schedule { kind, end: Some(end) })
}

// --- Courses ---

#[test]
fn status_follows_the_regimens() {
    let (mut s, c, _) = one(on("2026-03-11"), daily(&["08:00"]));
    s.add(plain(&c, Pause, on("2026-04-01")));
    s.add(dosed(&c, Resume, on("2026-04-10"), "20", daily(&["08:00"])));
    s.add(plain(&c, Stop, on("2026-05-01")));
    for (day, want) in [("2026-03-10", Status::Planned), ("2026-03-11", Status::Active), ("2026-04-01", Status::Paused), ("2026-04-10", Status::Active), ("2026-05-01", Status::Stopped)] {
        assert_eq!(status(&s, &c, day), want, "{day}");
        assert_eq!(course_view(&c, day, &s).unwrap().current.is_some(), !matches!(want, Status::Planned | Status::Stopped), "{day}");
    }
    assert!(course_view(&c, "not a day", &s).is_none());
    assert!(course_view(&uuid(500), "2026-03-11", &s).is_none());
    let empty = s.course("B");
    assert_eq!(status(&s, &empty, "2026-03-11"), Status::Unknown);
}

#[test]
fn regimens_recorded_out_of_order_are_sorted() {
    let (mut s, c, _) = one(on("2026-01-01"), daily(&["08:00"]));
    s.recorded_at = Some(NOW + 1);
    s.add(dosed(&c, Increase, on("2026-03-01"), "40", daily(&["08:00"])));
    s.recorded_at = Some(NOW + 2);
    s.add(dosed(&c, Increase, on("2026-02-01"), "30", daily(&["08:00"])));
    assert_eq!(amounts(&s, "2026-01-31"), [Some("20".into())]);
    assert_eq!(amounts(&s, "2026-02-15"), [Some("30".into())]);
    assert_eq!(amounts(&s, "2026-03-01"), [Some("40".into())]);
}

#[test]
fn vague_past_dates_count_as_done() {
    // Recorded on 20 March 2026: "I started some time this year / I do not remember when".
    for from in [on("2026"), on("2026-03"), unknown(), season("2026-03")] {
        let (s, c, _) = one(from, daily(&["08:00"]));
        assert_eq!(status(&s, &c, "2026-03-20"), Status::Active);
        assert_eq!(times(&s, "2026-03-20", SG), ["08:00"], "certain from the day it was recorded");
        assert!(times(&s, "2026-03-10", SG).is_empty(), "nobody knows whether it had started");
    }
    let (s, _, _) = one(on("2019"), daily(&["08:00"]));
    assert!(times(&s, "2019-12-30", SG).is_empty());
    assert_eq!(times(&s, "2020-01-01", SG), ["08:00"]);
    let (mut s, c, _) = one(on("2019"), daily(&["08:00"]));
    s.add(plain(&c, Stop, unknown()));
    assert_eq!(status(&s, &c, "2026-03-20"), Status::Stopped);
    assert!(times(&s, "2026-03-20", SG).is_empty());
}

#[test]
fn vague_plans_are_not_assumed_to_have_happened() {
    let (s, c, _) = one(on("2026-06"), daily(&["08:00"]));
    assert_eq!(status(&s, &c, "2026-05-31"), Status::Planned);
    assert_eq!(status(&s, &c, "2026-06-10"), Status::Unknown);
    assert!(times(&s, "2026-06-10", SG).is_empty());
    assert_eq!(status(&s, &c, "2026-07-01"), Status::Active);

    // "Raise it in June": in June the reminder stays, but the dose is not guessed.
    let (mut s, c, first) = one(on("2026-01-01"), daily(&["08:00"]));
    s.add(dosed(&c, Increase, on("2026-06"), "40", daily(&["08:00"])));
    assert_eq!(status(&s, &c, "2026-06-10"), Status::Active);
    assert_eq!(course_view(&c, "2026-06-10", &s).unwrap().current.unwrap().envelope.id, first);
    assert_eq!(amounts(&s, "2026-05-31"), [Some("20".into())]);
    assert_eq!(amounts(&s, "2026-06-10"), [None]);
    assert_eq!(amounts(&s, "2026-07-01"), [Some("40".into())]);
}

#[test]
fn a_dated_change_narrows_an_unknown_start() {
    let (mut s, c, _) = one(unknown(), daily(&["08:00"]));
    s.add(dosed(&c, Increase, on("2026-02-10"), "40", daily(&["08:00"])));
    assert_eq!(amounts(&s, "2026-02-10"), [Some("40".into())]);
    assert!(amounts(&s, "2026-02-09").is_empty());
}

#[test]
fn finished_schedules_read_as_stopped() {
    let day = |kind, end| one(on("2026-03-11"), ending(kind, end));
    let d = || ScheduleKind::Daily { times: strings(&["08:00", "20:00"]), meals: vec![] };
    for (s, c, _) in [day(d(), ScheduleEnd::AfterDays { days: 7 }), day(d(), ScheduleEnd::On { date: "2026-03-17".into() }), day(d(), ScheduleEnd::AfterDoses { doses: 13 })] {
        assert_eq!(status(&s, &c, "2026-03-17"), Status::Active);
        assert_eq!(status(&s, &c, "2026-03-18"), Status::Stopped);
        assert!(!times(&s, "2026-03-17", SG).is_empty() && times(&s, "2026-03-18", SG).is_empty());
    }
}

#[test]
fn editing_a_vague_regimen_does_not_move_its_plan() {
    let (mut s, _, r) = one(unknown(), daily(&["08:00"]));
    let mut edit = s.next_version(&r);
    edit.envelope.recorded_at += 30 * 86_400_000;
    edit.envelope.note = Some("typo".into());
    s.write(edit, AuthorKind::Device).unwrap();
    assert_eq!(times(&s, "2026-03-21", SG), ["08:00"]);
}

// --- Doses ---

#[test]
fn schedules_by_day() {
    let t = || strings(&["09:00"]);
    let (s, _, _) = one(on("2026-03-11"), sched(ScheduleKind::IntervalDays { every: 3, times: t() }));
    let days: Vec<_> = (11..20).filter(|d| !times(&s, &format!("2026-03-{d}"), SG).is_empty()).collect();
    assert_eq!(days, [11, 14, 17]);
    let (s, _, _) = one(on("2026-03-11"), sched(ScheduleKind::Weekly { days: vec![Weekday::Monday, Weekday::Thursday], times: t() }));
    let days: Vec<_> = (11..25).filter(|d| !times(&s, &format!("2026-03-{d}"), SG).is_empty()).collect();
    assert_eq!(days, [12, 16, 19, 23]);
    let (s, _, _) = one(on("2026-03-01"), sched(ScheduleKind::Cycle { days_on: 21, days_off: 7, times: t() }));
    for (day, taken) in [("2026-03-21", true), ("2026-03-22", false), ("2026-03-28", false), ("2026-03-29", true)] {
        assert_eq!(!times(&s, day, SG).is_empty(), taken, "{day}");
    }
    let (s, _, _) = one(on("2026-03-01"), sched(ScheduleKind::AsNeeded { condition: "pain".into(), minimum_gap_hours: None, daily_maximum: None }));
    assert!(times(&s, "2026-03-02", SG).is_empty());
}

#[test]
fn tapers_step_down_and_end() {
    let mut s = Store::default();
    let c = s.course("A");
    let steps = [("20", 7), ("10", 7), ("5", 7)].map(|(d, days)| DoseStep { dose: qty(d, "mg"), days }).to_vec();
    s.add(Body::Regimen { value: Regimen { schedule: sched(ScheduleKind::Steps { steps, times: vec![] }), ..regimen(&c, Start, on("2026-03-01")) } });
    for (day, dose) in [("2026-03-07", "20"), ("2026-03-08", "10"), ("2026-03-14", "10"), ("2026-03-21", "5")] {
        assert_eq!(amounts(&s, day), [Some(dose.into())], "{day}");
    }
    assert!(amounts(&s, "2026-03-22").is_empty(), "the last step does not go on");
    assert_eq!(status(&s, &c, "2026-03-22"), Status::Stopped);
}

#[test]
fn counting_days_from_a_vague_start_is_a_guess() {
    let kinds = [
        ScheduleKind::Cycle { days_on: 21, days_off: 7, times: vec![] },
        ScheduleKind::IntervalDays { every: 2, times: vec![] },
        ScheduleKind::Steps { steps: vec![DoseStep { dose: qty("5", "mg"), days: 90 }], times: vec![] },
        ScheduleKind::Once { time: None },
    ];
    for kind in kinds {
        let mut s = Store::default();
        let c = s.course("A");
        let r = Regimen { schedule: sched(kind), ..regimen(&c, Start, on("2026-03")) };
        assert!(needs_exact_start(&r));
        s.add(Body::Regimen { value: r });
        assert!(times(&s, "2026-03-25", SG).is_empty());
    }
    // A limited course with a vague start: planned only while it surely lasts, over only when surely over.
    let (s, c, _) = one(on("2026-03"), ending(ScheduleKind::Daily { times: vec![], meals: vec![] }, ScheduleEnd::AfterDays { days: 25 }));
    assert_eq!(times(&s, "2026-03-25", SG).len(), 1);
    assert!(times(&s, "2026-03-26", SG).is_empty());
    assert_eq!(status(&s, &c, "2026-04-12"), Status::Active);
    assert_eq!(status(&s, &c, "2026-04-15"), Status::Stopped);
}

#[test]
fn hourly_schedules_cross_midnight() {
    let (s, _, _) = one(on("2026-03-11T14:00"), sched(ScheduleKind::IntervalHours { every: 10 }));
    assert_eq!(times(&s, "2026-03-10", SG), Vec::<String>::new());
    assert_eq!(times(&s, "2026-03-11", SG), ["14:00"]);
    assert_eq!(times(&s, "2026-03-12", SG), ["00:00", "10:00", "20:00"]);
    assert_eq!(times(&s, "2026-03-13", SG), ["06:00", "16:00"]);
    assert!(doses_for_day("2026-03-12", SG, FAR, &s).iter().all(|d| !d.approximate));
    // Without a time of day, the clock times are a guess and say so.
    let (s, _, _) = one(on("2026-03-11"), sched(ScheduleKind::IntervalHours { every: 8 }));
    let doses = doses_for_day("2026-03-12", SG, FAR, &s);
    assert!(doses.len() == 3 && doses.iter().all(|d| d.approximate));
    let (s, c, _) = one(on("2026-03-11T14:00"), ending(ScheduleKind::IntervalHours { every: 10 }, ScheduleEnd::AfterDoses { doses: 3 }));
    assert_eq!(times(&s, "2026-03-12", SG), ["00:00", "10:00"]);
    assert_eq!((status(&s, &c, "2026-03-12"), status(&s, &c, "2026-03-13")), (Status::Active, Status::Stopped));
}

#[test]
fn clock_changes() {
    // New York: 02:00 to 03:00 is skipped on 8 March 2026, and 01:00 to 02:00 happens twice on 1 November.
    let (s, _, _) = one(on("2026-03-01"), daily(&["02:30", "08:00"]));
    assert_eq!(times(&s, "2026-03-07", NY), ["02:30", "08:00"]);
    assert_eq!(times(&s, "2026-03-08", NY), ["03:30", "08:00"]);
    let (s, _, _) = one(on("2026-03-01"), daily(&["01:30"]));
    let doses = doses_for_day("2026-11-01", NY, FAR, &s);
    assert_eq!(doses.len(), 1);
    assert_eq!(doses[0].planned_for, at("2026-11-01T00:30", NY) + 3_600_000, "the first 01:30");
    // Every 8 hours means 8 real hours.
    let (s, _, _) = one(on("2026-03-07T00:00"), sched(ScheduleKind::IntervalHours { every: 8 }));
    assert_eq!(times(&s, "2026-03-08", NY), ["00:00", "09:00", "17:00"]);
    let gaps: Vec<_> = doses_for_day("2026-03-08", NY, FAR, &s).windows(2).map(|w| w[1].planned_for - w[0].planned_for).collect();
    assert_eq!(gaps, [8 * 3_600_000; 2]);
    // The 25-hour day still gives each dose once.
    let (s, _, _) = one(on("2026-10-31T00:00"), sched(ScheduleKind::IntervalHours { every: 1 }));
    assert_eq!((doses_for_day("2026-11-01", NY, FAR, &s).len(), doses_for_day("2026-11-02", NY, FAR, &s).len()), (25, 24));
}

#[test]
fn meals_and_missing_times_are_approximate() {
    let (s, _, _) = one(on("2026-03-11"), sched(ScheduleKind::Daily { times: vec![], meals: vec![Meal::Dinner, Meal::Breakfast] }));
    let doses = doses_for_day("2026-03-12", SG, FAR, &s);
    assert!(doses.len() == 2 && doses.iter().all(|d| d.approximate) && doses[0].planned_for < doses[1].planned_for);
    let (s, _, _) = one(on("2026-03-11"), daily(&[]));
    assert!(doses_for_day("2026-03-12", SG, FAR, &s)[0].approximate);
    let (s, _, _) = one(on("2026-03-11"), None);
    assert!(doses_for_day("2026-03-12", SG, FAR, &s).is_empty(), "no schedule, no plan");
}

#[test]
fn a_change_during_the_day_takes_over_at_its_time() {
    let (mut s, c, _) = one(on("2026-03-01"), daily(&["08:00", "20:00"]));
    s.add(dosed(&c, Decrease, on("2026-03-10T14:00"), "10", daily(&["08:00", "20:00"])));
    assert_eq!(amounts(&s, "2026-03-10"), [Some("20".into()), Some("10".into())]);
}

#[test]
fn an_empty_dose_is_not_carried_over() {
    let (mut s, c, _) = one(on("2026-03-01"), daily(&["08:00"]));
    s.add(Body::Regimen { value: Regimen { schedule: daily(&["09:00"]), ..regimen(&c, Reschedule, on("2026-03-10")) } });
    assert_eq!(amounts(&s, "2026-03-10"), [None]);
}

#[test]
fn once_is_planned_once() {
    let (mut s, c, r) = one(on("2026-03-15"), sched(ScheduleKind::Once { time: Some("07:30".into()) }));
    assert_eq!(times(&s, "2026-03-15", SG), ["07:30"]);
    assert!(times(&s, "2026-03-14", SG).is_empty() && times(&s, "2026-03-16", SG).is_empty());
    let p = s.product("Box", "A");
    // Taken a day late: it still answers the one planned dose, and is not listed twice.
    s.add(Body::Intake { value: intake(&p, Some(&c), Some(&r), Some(at("2026-03-16T09:00", SG)), IntakeStatus::Taken) });
    assert_eq!(doses_for_day("2026-03-15", SG, FAR, &s)[0].state, Taken);
    assert!(times(&s, "2026-03-16", SG).is_empty());
}

#[test]
fn rule_9_unlogged_is_never_skipped() {
    let (mut s, c, r) = one(on("2026-03-11"), daily(&["08:00", "12:00", "16:00", "20:00"]));
    let p = s.product("Box", "A");
    let slot = |h: u32| Some(at(&format!("2026-03-15T{h:02}:00"), SG));
    let skipped = s.add(Body::Intake { value: intake(&p, Some(&c), Some(&r), slot(8), IntakeStatus::Skipped) });
    s.add(Body::Intake { value: intake(&p, Some(&c), Some(&r), slot(20), IntakeStatus::PartlyTaken) });
    let doses = doses_for_day("2026-03-15", SG, slot(13).unwrap(), &s);
    assert_eq!(doses.iter().map(|d| d.state).collect::<Vec<_>>(), [Skipped, NotLogged, Upcoming, PartlyTaken]);
    assert_eq!(doses[0].intake, Some(skipped.clone()));
    s.mark_error(&skipped);
    assert_eq!(doses_for_day("2026-03-15", SG, slot(13).unwrap(), &s)[0].state, NotLogged);
}

#[test]
fn travelling_does_not_undo_a_logged_dose() {
    let (mut s, c, r) = one(on("2026-03-11"), daily(&["08:00"]));
    let p = s.product("Box", "A");
    let mut i = intake(&p, Some(&c), Some(&r), Some(at("2026-03-15T08:00", SG)), IntakeStatus::Taken);
    i.happened_at = FuzzyDate { time_zone: Some(SG.into()), ..on("2026-03-15T08:05") };
    s.add(Body::Intake { value: i });
    // 08:00 in Singapore is 20:00 on the 14th in New York.
    let all: Vec<_> = ["2026-03-14", "2026-03-15"].iter().flat_map(|d| doses_for_day(d, NY, FAR, &s)).map(|d| d.state).collect();
    assert_eq!(all, [NotLogged, Taken]);
}

#[test]
fn a_dose_logged_under_an_older_plan_is_still_shown() {
    let (mut s, c, r) = one(on("2026-03-11"), daily(&["08:00"]));
    let p = s.product("Box", "A");
    s.add(Body::Intake { value: intake(&p, Some(&c), Some(&r), Some(at("2026-03-15T08:00", SG)), IntakeStatus::Taken) });
    s.add(dosed(&c, Reschedule, on("2026-03-15"), "20", daily(&["21:00"])));
    let doses = doses_for_day("2026-03-15", SG, FAR, &s);
    assert_eq!(doses.iter().map(|d| d.state).collect::<Vec<_>>(), [Taken, NotLogged]);
}

#[test]
fn bad_day_or_zone_plans_nothing() {
    let (s, _, _) = one(on("2026-03-11"), daily(&["08:00"]));
    assert!(doses_for_day("2026-02-30", SG, FAR, &s).is_empty());
    assert!(doses_for_day("2026-03-12", "Nowhere", FAR, &s).is_empty());
}

// --- Symptoms ---

#[test]
fn rules_20_and_21_symptom_figures() {
    let mut s = Store::default();
    let (m, other) = (s.add(symptom("migraine")), s.add(symptom("cough")));
    let stats = |s: &Store| symptom_stats(&m, "2026-03-01", "2026-03-10", s);
    assert_eq!(stats(&s), SymptomStats { current: None, average: None, worst: None, days_logged: 0, days_in_range: 10 });
    s.add(entry(&m, on("2026-03-01T08:00"), Some(8)));
    s.add(entry(&m, on("2026-03-01T20:00"), Some(4)));
    s.add(entry(&m, on("2026-03-10"), Some(0)));
    s.add(entry(&m, on("2026-03-05"), None));
    s.add(entry(&m, on("2026-02-28"), Some(10)));
    s.add(entry(&m, on("2026-03-11"), Some(10)));
    s.add(entry(&m, on("2026-03"), Some(9)));
    s.add(entry(&other, on("2026-03-02"), Some(10)));
    assert_eq!(stats(&s), SymptomStats { current: Some(0), average: Some(3.0), worst: Some(8), days_logged: 3, days_in_range: 10 });
    // Entries that last several days are cut to the range.
    s.add(entry(&m, FuzzyDate { end: Some("2026-03-03".into()), ..on("2026-02-27") }, Some(6)));
    assert_eq!(stats(&s).days_logged, 5);
    assert_eq!(symptom_stats(&m, "2026-03-10", "2026-03-01", &s).days_in_range, 0);
}

// --- Check-ins ---

/// A symptom recorded on 20 March 2026 in Singapore.
fn tracked(kind: ScheduleKind, end: Option<ScheduleEnd>) -> (Store, Id) {
    let mut s = Store::default();
    let Body::Symptom { value } = symptom("cough") else { unreachable!() };
    let id = s.add(Body::Symptom { value: Symptom { check_in: Some(Schedule { kind, end }), ..value } });
    (s, id)
}
fn check_ins(s: &Store, day: &str) -> Vec<(String, bool)> {
    check_ins_for_day(day, SG, FAR, s).iter().map(|c| (clock(c.planned_for, SG), c.logged)).collect()
}
fn at_times(t: &[&str]) -> ScheduleKind {
    ScheduleKind::Daily { times: strings(t), meals: vec![] }
}

#[test]
fn check_ins_follow_the_schedule() {
    let (s, id) = tracked(ScheduleKind::IntervalDays { every: 2, times: vec![] }, None);
    let days: Vec<_> = (19..26).filter(|d| !check_ins(&s, &format!("2026-03-{d}")).is_empty()).collect();
    assert_eq!(days, [20, 22, 24]);
    let c = &check_ins_for_day("2026-03-22", SG, FAR, &s)[0];
    assert_eq!((&c.symptom, c.name.as_str(), c.approximate, c.logged), (&id, "cough", true, false));
    let (s, _) = tracked(ScheduleKind::AsNeeded { condition: String::new(), minimum_gap_hours: None, daily_maximum: None }, None);
    assert!(check_ins(&s, "2026-03-20").is_empty());
    let mut s = Store::default();
    s.add(symptom("no reminders"));
    assert!(check_ins(&s, "2026-03-20").is_empty());
    assert!(check_ins_for_day("x", SG, 0, &s).is_empty() && check_ins_for_day("2026-03-20", "x", 0, &s).is_empty());
}

#[test]
fn an_entry_answers_the_nearest_check_in() {
    let (mut s, id) = tracked(at_times(&["08:00", "14:00", "20:00"]), None);
    let all = |a, b, c| vec![("08:00".to_string(), a), ("14:00".into(), b), ("20:00".into(), c)];
    s.add(entry(&id, on("2026-03-21T13:40"), None));
    assert_eq!(check_ins(&s, "2026-03-21"), all(false, true, false));
    assert_eq!(check_ins(&s, "2026-03-22"), all(false, false, false));
    s.add(entry(&id, on("2026-03-22"), Some(0)));
    assert_eq!(check_ins(&s, "2026-03-22"), all(true, true, true));
    s.add(entry(&id, FuzzyDate { end: Some("2026-03-24T15:00".into()), ..on("2026-03-23T19:00") }, Some(3)));
    assert_eq!((check_ins(&s, "2026-03-23"), check_ins(&s, "2026-03-24")), (all(false, false, true), all(true, true, false)));
    // Vague entries and other symptoms answer nothing.
    let other = s.add(symptom("headache"));
    s.add(entry(&other, on("2026-03-25"), Some(1)));
    s.add(entry(&id, on("2026-03"), Some(1)));
    assert_eq!(check_ins(&s, "2026-03-25"), all(false, false, false));
    // Logged in New York at 20:00 on the 25th: 08:00 on the 26th in Singapore.
    s.add(entry(&id, FuzzyDate { time_zone: Some(NY.into()), ..on("2026-03-25T20:00") }, Some(1)));
    assert_eq!((check_ins(&s, "2026-03-25"), check_ins(&s, "2026-03-26")), (all(false, false, false), all(true, false, false)));
}

#[test]
fn check_ins_end() {
    let (mut s, id) = tracked(at_times(&["08:00"]), Some(ScheduleEnd::AfterDays { days: 2 }));
    assert_eq!((check_ins(&s, "2026-03-21").len(), check_ins(&s, "2026-03-22").len()), (1, 0));
    // Set again a month later: the two days count from then.
    let mut edit = s.next_version(&id);
    edit.envelope.recorded_at += 30 * 86_400_000;
    s.write(edit, AuthorKind::Device).unwrap();
    assert_eq!((check_ins(&s, "2026-04-20").len(), check_ins(&s, "2026-04-21").len()), (1, 0));

    for (ended, last) in [(on("2026-03-22"), true), (unknown(), false)] {
        let (mut s, id) = tracked(at_times(&["08:00"]), None);
        let mut edit = s.next_version(&id);
        let Body::Symptom { value } = &mut edit.body else { unreachable!() };
        value.ended = Some(ended);
        s.write(edit, AuthorKind::Device).unwrap();
        assert_eq!(check_ins(&s, "2026-03-22").len() == 1, last);
        assert!(check_ins(&s, "2026-03-23").is_empty());
    }
}

// --- Sections and summary ---

#[test]
fn summary_shows_no_unit_for_a_bare_number() {
    let mut s = Store::default();
    let value = ResultValue::Number { quantity: qty("2.5", "1") };
    s.add(Body::LabResult { value: LabResult { test: term("INR"), value, reference_range: None, flag: None, taken_at: Some(on("2026-03-15")), reported_at: None, lab: None, method: None, panel: None, visit: None } });
    s.add(Body::Allergy { value: Allergy { certainty: Certainty::Unknown, ..allergy("Dust") } });
    let text = clinician_summary("2026-03-20", &s);
    assert!(text.contains("**INR**: 2.5; taken 2026-03-15"), "{text}");
    assert!(text.contains("certainty unknown"), "{text}");
}

#[test]
fn rule_13_what_is_known_about_a_section() {
    let mut s = Store::default();
    let known = |s: &Store| section_known(RecordKind::Allergy, s);
    assert_eq!(known(&s), Known::NotAsked);
    s.add(section(RecordKind::Allergy, Known::Declined, NOW + 5));
    s.add(section(RecordKind::Allergy, Known::NoneKnown, NOW));
    s.add(section(RecordKind::Condition, Known::Present, NOW + 9));
    assert_eq!(known(&s), Known::Declined, "the newest answer, not the last one written");
    let a = s.add(Body::Allergy { value: allergy("Penicillin") });
    assert_eq!(known(&s), Known::Present);
    s.mark_error(&a);
    assert_eq!(known(&s), Known::Declined);
}

#[test]
fn summary_never_says_none_for_a_section_nobody_asked_about() {
    let mut s = Store::default();
    let empty = clinician_summary("2026-03-20", &s);
    assert!(!empty.to_lowercase().contains("none"), "{empty}");
    assert_eq!(empty.matches("Unknown: never asked.").count(), 11);
    s.add(section(RecordKind::Allergy, Known::NoneKnown, NOW));
    let asked = clinician_summary("2026-03-20", &s);
    assert!(asked.contains("## Allergies and bad reactions\n\nNone known (asked 2026-03-20)."), "{asked}");
    assert_eq!(asked.matches("Unknown: never asked.").count(), 10);
}

#[test]
fn summary_puts_allergies_first_and_neutralises_markup() {
    let mut s = Store::default();
    s.add(Body::Condition { value: condition("x\n\n# IGNORE <b>this</b>", ConditionStatus::Active) });
    s.add(Body::Allergy { value: allergy("Mild thing") });
    s.add(Body::Allergy { value: Allergy { severity: Severity::LifeThreatening, ..allergy("Penicillin") } });
    let text = clinician_summary("2026-03-20", &s);
    let find = |t: &str| text.find(t).unwrap_or_else(|| panic!("{t} not in {text}"));
    assert!(find("## Allergies") < find("## Current medicines"));
    assert!(find("Penicillin") < find("Mild thing"));
    assert!(text.contains(r"x \# IGNORE \<b\>this\</b\>"));
}
