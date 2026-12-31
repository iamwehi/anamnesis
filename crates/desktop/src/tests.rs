//! Walks through the app the way a person would: the real pages and the real core, without a window.
use crate::{
    app::{App, Effect, Message, Phase, Setup},
    json::s,
    kit::{self, DARK, LIGHT},
    pages::Route,
    talk::Talk,
    view,
};
use hl_mobile::{KeeperError, SecretKeeper};
use iced::{
    Settings, Size, Theme, keyboard,
    widget::selector::{Candidate, Target},
};
use iced_test::Simulator;
use serde_json::{Value as Json, json};
use std::{
    path::PathBuf,
    sync::{Arc, LazyLock, Mutex},
};

#[derive(Default)]
struct Keeper(Mutex<Option<Vec<u8>>>);
impl SecretKeeper for Keeper {
    fn load(&self) -> Result<Option<Vec<u8>>, KeeperError> {
        Ok(self.0.lock().unwrap().clone())
    }
    fn save(&self, secret: Vec<u8>) -> Result<(), KeeperError> {
        *self.0.lock().unwrap() = Some(secret);
        Ok(())
    }
    fn delete(&self) -> Result<(), KeeperError> {
        *self.0.lock().unwrap() = None;
        Ok(())
    }
}

/// The fonts stay loaded, so they are loaded once and not for every look at a page.
fn settings() -> Settings {
    static LOADED: LazyLock<()> = LazyLock::new(|| {
        drop(Simulator::<Message>::with_size(kit::settings(), Size::new(1.0, 1.0), iced::widget::Space::new()));
    });
    LazyLock::force(&LOADED);
    Settings { fonts: vec![], ..kit::settings() }
}

struct Run {
    app: App,
    home: tempfile::TempDir,
    notes: Vec<String>,
    copied: Vec<String>,
    /// What the user picks in the next file dialogs.
    files: Vec<PathBuf>,
}

impl Run {
    fn new() -> Self {
        let home = tempfile::tempdir().unwrap();
        let mut setup = Setup::new(home.path().join("data"), "https://demo.invalid".into(), home.path().into());
        setup.keeper = Arc::new(Keeper::default());
        let mut run = Self { app: App::new(setup), home, notes: vec![], copied: vec![], files: vec![] };
        run.settle();
        run
    }
    /// With two people, and medicines for one of them.
    fn filled() -> Self {
        let mut run = Self::new();
        run.click("Start a new record here");
        run.click("Start a new record");
        run.add("Ann Example");
        run.add("Tom Example");
        let ann = run.id("Ann Example");
        let h = run.app.health.clone().unwrap();
        let add = |kind: &str, data: Json| -> String {
            let made: Json =
                serde_json::from_str(&h.add(ann.clone(), kind.into(), data.to_string(), None, vec![]).unwrap())
                    .unwrap();
            s(&made["record"], "id").into()
        };
        let losartan = add("MedicineDefined", json!({"name": "Losartan"}));
        add(
            "RegimenStarted",
            json!({"medicine": losartan, "dose": {"amount": "50", "unit": "mg"}, "start": "2026-01-01",
            "schedule": {"rule": {"kind": "daily"}, "times": [{"at": "00:05"}, {"at": "23:55"}], "zone": run.app.setup.zone().unwrap(), "follow": "zone"}}),
        );
        add("AllergyRecorded", json!({"substance": "Penicillin", "kind": "allergy", "reaction": "Rash"}));
        run.app.refresh();
        run.settle();
        run
    }
    fn add(&mut self, name: &str) {
        self.click("People");
        self.click("Add a person");
        self.type_in("answer", name);
        self.click("Add");
    }
    fn id(&self, name: &str) -> String {
        self.app.list().iter().find(|p| s(p, "name") == name).map(|p| s(p, "id").to_owned()).unwrap()
    }

    fn settle(&mut self) {
        loop {
            let effects = self.app.take_effects();
            if effects.is_empty() {
                return;
            }
            for e in effects {
                match e {
                    Effect::Work(job) => self.app.update(job()),
                    Effect::Notify(_, text) => self.notes.push(text),
                    Effect::Copy(text) => self.copied.push(text),
                    Effect::OpenFile(_, _, then) | Effect::SaveFile(_, _, then) => {
                        let file = self.files.remove(0);
                        then(&mut self.app, file);
                    }
                    Effect::Focus(_) | Effect::Top | Effect::End => {}
                }
            }
        }
    }
    /// So high that everything on a page is in sight.
    fn ui(&self) -> Simulator<'_, Message> {
        Simulator::with_size(settings(), Size::new(1100.0, 5000.0), view::view(&self.app))
    }
    fn act(&mut self, act: impl FnOnce(&mut Simulator<'_, Message>)) {
        let mut ui = self.ui();
        act(&mut ui);
        let messages: Vec<Message> = ui.into_messages().collect();
        for m in messages {
            self.app.update(m);
            self.settle();
        }
    }
    /// The last one with these words is in front.
    fn click(&mut self, words: &str) {
        let place = self.texts().into_iter().rev().find(|(t, _)| t == words);
        let Some((_, at)) = place else { panic!("“{words}” is not on the page:\n{}", self.page()) };
        self.act(|ui| {
            ui.point_at(at);
            ui.simulate(iced_test::simulator::click());
        });
    }
    fn type_in(&mut self, field: &str, words: &str) {
        for c in words.chars() {
            let field = iced::widget::Id::from(field.to_owned());
            self.act(|ui| {
                ui.click(field).unwrap();
                ui.tap_key(keyboard::Key::Named(keyboard::key::Named::End));
                ui.typewrite(&c.to_string());
            });
        }
    }
    fn texts(&self) -> Vec<(String, iced::Point)> {
        let mut ui = self.ui();
        let found = Mutex::new(vec![]);
        // Finds nothing, so it looks at everything.
        let _ = ui.find(|c: Candidate<'_>| -> Option<Target> {
            if let Candidate::Text { content, visible_bounds: Some(b), .. } = c {
                found.lock().unwrap().push((content.to_owned(), b.center()));
            }
            None
        });
        found.into_inner().unwrap()
    }
    fn page(&self) -> String {
        self.texts().into_iter().map(|(t, _)| t).collect::<Vec<_>>().join("\n")
    }
    #[track_caller]
    fn sees(&self, words: &str) {
        let page = self.page();
        assert!(page.contains(words), "“{words}” is not on the page:\n{page}");
        assert!(!page.to_lowercase().contains("missed"), "{page}");
    }
    #[track_caller]
    fn sees_no(&self, words: &str) {
        assert!(!self.page().contains(words), "“{words}” is on the page:\n{}", self.page());
    }
    fn key(&mut self, key: keyboard::key::Named, shift: bool) {
        let with = if shift { keyboard::Modifiers::SHIFT } else { keyboard::Modifiers::empty() };
        self.app.update(Message::Key(keyboard::Key::Named(key), with, true));
        self.settle();
    }
    /// A picture of the page, if somebody wants to look at it: `HL_PICTURES=FOLDER`.
    fn snap(&mut self, name: &str) {
        let Some(folder) = std::env::var_os("HL_PICTURES") else { return };
        let part = 100.0 / f32::from(self.app.settings.percent);
        let size = Size::new(1040.0 * part, 780.0 * part);
        for dark in [false, true] {
            self.app.dark = dark;
            let mut ui = Simulator::with_size(settings(), size, view::view(&self.app));
            let picture = ui.snapshot(if dark { &Theme::Dark } else { &Theme::Light }).unwrap();
            let look = if dark { "dark" } else { "light" };
            picture.matches_image(PathBuf::from(&folder).join(format!("{name}-{look}.png"))).unwrap();
        }
        self.app.dark = false;
    }
}

#[test]
fn everything_is_easy_to_read() {
    let light = |c: iced::Color| {
        let one = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
        0.2126 * one(c.r) + 0.7152 * one(c.g) + 0.0722 * one(c.b)
    };
    let contrast = |a, b| (light(a).max(light(b)) + 0.05) / (light(a).min(light(b)) + 0.05);
    for l in [LIGHT, DARK] {
        for back in [l.back, l.side, l.card] {
            for words in [l.text, l.soft, l.serious, l.main] {
                assert!(contrast(words, back) > 4.5, "{words:?} on {back:?}");
            }
        }
        assert!(contrast(l.on_main, l.main) > 4.5);
        assert!(contrast(l.on_tint, l.tint) > 4.5);
        for shape in [l.edge, l.lines[0], l.lines[1]] {
            assert!(contrast(shape, l.card) > 3.0);
        }
    }
}

#[test]
fn a_dose_is_logged_once() {
    let mut run = Run::filled();
    run.click("Today");
    run.sees("Losartan");
    run.sees("Not backed up");
    run.snap("today");
    run.click("00:05");
    run.sees("For Ann Example");
    run.sees("50 mg");
    run.snap("dose");
    run.click("Taken");
    run.sees("Today");
    run.sees("Taken");
    // Who opens it again sees the first entry before another one.
    run.click("00:05");
    run.sees("Logged already");
    run.sees("Taken: 50 mg");
    run.sees("Log one more dose");
    // Another program logged one meanwhile. The page has to show it first.
    let h = run.app.health.clone().unwrap();
    let Some(Route::SlotOf { person, slot, .. }) = run.app.page().map(|p| p.route.clone()) else { panic!() };
    let c = run.app.page().unwrap().content.clone().unwrap();
    let known = vec![s(&c["slot"]["entries"][0], "id").to_owned()];
    h.take(person, s(&c["slot"], "medicine").into(), Some(slot), Some("25 mg".into()), None, None, None, known)
        .unwrap();
    run.click("Log one more dose");
    assert!(run.app.problem.is_some());
    run.click("OK");
    run.sees("Taken: 25 mg");
}

#[test]
fn another_amount_and_a_reason() {
    let mut run = Run::filled();
    run.click("Today");
    run.click("23:55");
    run.click("Another amount than planned");
    run.click("Taken");
    run.sees("Write the amount");
    run.click("OK");
    run.type_in("amount", "25 mg");
    run.click("Taken");
    run.click("23:55");
    run.sees("Taken: 25 mg");
    run.click("Back");
    run.click("00:05");
    run.click("Not taken");
    run.type_in("reason", "Sick");
    run.click("Save as skipped");
    run.sees("Skipped");
}

#[test]
fn logging_asks_for_the_person_every_time() {
    let mut run = Run::filled();
    run.click("Today");
    run.click("Log");
    run.sees("For whom?");
    run.click("Tom Example");
    run.sees("For Tom Example");
    run.click("Symptom");
    run.snap("form");
    run.type_in("data/name", "Cough");
    // What was typed is not thrown away without a question.
    run.click("People");
    run.sees("Leave without saving?");
    run.click("Cancel");
    run.click("Save for Tom Example");
    run.sees("Saved for Tom Example");
    run.sees("Cough");
    run.click("Done");
    run.click("Log");
    run.sees("For whom?");
}

#[test]
fn a_form_for_every_type_can_be_drawn_and_a_plan_saved() {
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    let book = run.app.book.clone();
    let groups = book["groups"].as_array().unwrap().iter().flat_map(|g| g["forms"].as_array().unwrap());
    for f in groups.chain(book["actions"].as_array().unwrap()) {
        let kind = s(f, "type").to_owned();
        run.app.go(Route::Form { person: ann.clone(), kind, link: None, refs: vec![], correcting: None });
        run.settle();
        run.sees("Save for Ann Example");
        assert!(run.app.problem.is_none());
        run.app.finish();
        run.settle();
    }
    run.app.reset(Route::Medicines(ann.clone()));
    run.settle();
    run.click("Start a plan");
    // There is one medicine, so there is nothing to choose.
    run.sees("Losartan");
    run.type_in("data/dose/amount", "12,5");
    run.type_in("data/dose/unit", "mg");
    run.click("How often");
    run.snap("choose");
    run.click("On some weekdays");
    run.click("Monday");
    run.click("Friday");
    run.click("Add a time");
    run.snap("plan-form");
    run.click("Save for Ann Example");
    run.sees("Saved for Ann Example");
    run.click("Done");
    run.sees("12.5 mg");
}

#[test]
fn an_entry_is_corrected_and_taken_back() {
    let mut run = Run::filled();
    run.click("People");
    run.click("Ann Example");
    run.snap("person");
    run.click("Allergies");
    run.sees("Penicillin");
    run.app.back();
    run.settle();
    run.click("Timeline");
    run.snap("timeline");
    let allergy = run.texts().into_iter().find(|(t, _)| t.contains("Penicillin")).unwrap().0;
    run.click(&allergy);
    run.click("Correct");
    run.type_in("data/substance", " V");
    run.click("Save for Ann Example");
    run.sees("Penicillin V");
    run.sees("History");
    run.click("Entered by mistake");
    run.click("Mark as a mistake");
    run.sees("It no longer counts");
    run.app.back();
    run.app.back();
    run.settle();
    run.click("Allergies");
    // Never an empty list, which would look like "none".
    run.sees("That does not mean that there are none.");
    run.snap("allergies");
}

/// Everything with Tab, Enter and Escape only.
#[test]
fn values_and_doses_are_drawn() {
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    run.click("People");
    run.click("Tom Example");
    run.click("Charts");
    run.sees("There is nothing to draw yet");
    run.snap("charts-empty");
    let h = run.app.health.clone().unwrap();
    let now = jiff::Timestamp::now();
    let add = |kind: &str, back: i64, data: Json| {
        let at = (now - jiff::SignedDuration::from_hours(back * 24)).strftime("%Y-%m-%dT%H:%M:%SZ").to_string();
        h.add(ann.clone(), kind.into(), data.to_string(), Some(at), vec![]).unwrap();
    };
    for (i, (high, low)) in
        [(134, 86), (131, 84), (137, 88), (128, 83), (126, 79), (129, 82), (124, 80)].iter().enumerate()
    {
        let values = json!([{"name": "systolic", "value": high.to_string(), "unit": "mmHg"},
            {"name": "diastolic", "value": low.to_string(), "unit": "mmHg"}]);
        add("MeasurementRecorded", 60 - 9 * i as i64, json!({"kind": "blood pressure", "values": values}));
    }
    for (back, value) in [(200, "71.5"), (150, "71.0"), (90, "70.2"), (20, "70.6")] {
        let values = json!([{"name": "weight", "value": value, "unit": "kg"}]);
        add("MeasurementRecorded", back, json!({"kind": "weight", "values": values}));
    }
    for (back, value) in [(12, "6"), (8, "4"), (3, "2")] {
        add("SymptomObserved", back, json!({"name": "Headache", "severity": value, "scale_max": "10"}));
    }
    add(
        "TestResultRecorded",
        0,
        json!({"name": "Blood", "taken": "2026-03", "results": [{"name": "CRP", "value": "4"}]}),
    );
    run.app.reset(Route::Today);
    run.settle();
    run.click("00:05");
    run.click("Taken");
    run.app.reset(Route::Person(ann));
    run.settle();
    run.click("Charts");
    for words in
        ["Blood pressure", "124 mmHg", "80 mmHg", "70.6 kg", "2 of 10", "Planned doses, last 4 weeks", "Losartan"]
    {
        run.sees(words);
    }
    run.sees("1 value is not drawn");
    run.snap("charts");
    let part = run.app.dark;
    if let Some(folder) = std::env::var_os("HL_PICTURES") {
        for dark in [false, true] {
            run.app.dark = dark;
            let mut ui = Simulator::with_size(settings(), Size::new(1040.0, 1700.0), view::view(&run.app));
            ui.point_at(iced::Point::new(620.0, 420.0));
            let picture = ui.snapshot(if dark { &Theme::Dark } else { &Theme::Light }).unwrap();
            let name = if dark { "charts-all-dark.png" } else { "charts-all-light.png" };
            picture.matches_image(PathBuf::from(&folder).join(name)).unwrap();
        }
        run.app.dark = part;
    }
    // Everything that is drawn can be read, too, and leads to its entry.
    run.click("Show as numbers");
    run.sees("systolic 124 mmHg, diastolic 80 mmHg");
    run.sees("Taken (1): ");
    run.snap("charts-numbers");
    run.click("Everything");
    run.click("Last 30 days");
    run.sees("70.6 kg");
    run.sees_no("71.5 kg");
    run.click("70.6 kg");
    run.sees("Written by");
}

#[test]
fn the_keyboard_is_enough() {
    use keyboard::key::Named::{Enter, Escape, Tab};
    let mut run = Run::filled();
    run.click("Today");
    let reach = |run: &mut Run, wanted: &str| {
        for _ in 0..60 {
            run.key(Tab, false);
            let framed = run.ui().find(iced::widget::selector::id("focus")).ok().map(|t| t.bounds());
            if let Some(b) = framed
                && run.texts().iter().any(|(t, at)| t == wanted && b.contains(*at))
            {
                return;
            }
        }
        panic!("the keyboard does not reach “{wanted}”:\n{}", run.page());
    };
    reach(&mut run, "00:05");
    run.snap("focus");
    run.key(Enter, false);
    run.sees("For Ann Example");
    reach(&mut run, "Not taken");
    run.key(Enter, false);
    run.sees("Save as skipped");
    run.key(Escape, false);
    run.sees("Losartan");
    // Behind a question, nothing can be reached.
    run.click("People");
    run.click("Add a person");
    assert!(view::targets(&run.app).len() <= 3);
    for _ in 0..10 {
        run.key(Tab, false);
        assert!(run.app.focus.is_some());
    }
    run.key(Escape, false);
    assert!(run.app.dialog.is_none());
    run.key(Tab, true);
    run.key(Tab, false);
    let first = view::targets(&run.app).into_iter().next().map(|(spot, _)| spot);
    assert!(first.is_some() && run.app.focus == first);
}

/// Jobs that have begun and not ended.
type Held = Vec<Box<dyn FnOnce() -> Message + Send>>;
impl Run {
    fn hold(&mut self) -> Held {
        let all = self.app.take_effects().into_iter();
        all.filter_map(|e| if let Effect::Work(job) = e { Some(job) } else { None }).collect()
    }
    fn end(&mut self, jobs: Held) {
        for job in jobs {
            self.app.update(job());
        }
        self.settle();
    }
    /// Clicks without waiting for what it starts.
    fn begin(&mut self, words: &str) -> Held {
        let at = self.texts().into_iter().rev().find(|(t, _)| t == words).unwrap().1;
        let mut ui = self.ui();
        ui.point_at(at);
        ui.simulate(iced_test::simulator::click());
        let messages: Vec<Message> = ui.into_messages().collect();
        for m in messages {
            self.app.update(m);
        }
        self.hold()
    }
    fn count(&self, person: &str, kind: &str) -> usize {
        let h = self.app.health.as_ref().unwrap();
        let all: Json = serde_json::from_str(&h.records(person.into(), vec![kind.into()], true, 50).unwrap()).unwrap();
        all["records"].as_array().unwrap().len()
    }
    fn ai_asks(&mut self, person: &str, name: &str) {
        let id = hl_core::parse_id(person).unwrap();
        let h = self.app.health.clone().unwrap();
        h.with(|c| c.allow_ai("Claude", &id, true, None)).unwrap();
        h.with(|c| c.ask_app(&id, "Claude", "log_symptom", &json!({"person": person, "name": name}))).unwrap();
        self.app.update(Message::Tick);
        self.settle();
    }
    fn note(&self, person: &str) -> Route {
        Route::Form { person: person.into(), kind: "NoteAdded".into(), link: None, refs: vec![], correcting: None }
    }
    /// What can be seen of these words in a window of this size.
    fn is_in_sight(&self, words: &str, size: Size) -> bool {
        let mut ui = Simulator::with_size(settings(), size, view::view(&self.app));
        let found = Mutex::new(false);
        let _ = ui.find(|c: Candidate<'_>| -> Option<Target> {
            if let Candidate::Text { content, bounds, visible_bounds: Some(seen), .. } = c
                && content == words
                && seen.width >= bounds.width - 1.0
                && seen.height >= bounds.height - 1.0
            {
                *found.lock().unwrap() = true;
            }
            None
        });
        found.into_inner().unwrap()
    }
}

#[test]
fn enter_never_presses_another_button() {
    use keyboard::key::Named::{Enter, Tab};
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    run.click("Today");
    run.click("00:05");
    for _ in 0..60 {
        run.key(Tab, false);
        let at = run.ui().find(iced::widget::selector::id("focus")).ok().map(|t| t.bounds());
        if at.is_some_and(|b| run.texts().iter().any(|(t, at)| t == "Not taken" && b.contains(*at))) {
            break;
        }
    }
    // Meanwhile there is one more button at the side.
    run.ai_asks(&ann, "Cough");
    run.sees("Please confirm (1)");
    run.key(Enter, false);
    run.sees("Save as skipped");
    assert_eq!(run.count(&ann, "DoseTaken"), 0);
    // After a message was closed, the next Enter does nothing.
    run.app.problem = Some(crate::app::Problem::new("P", "Q"));
    run.key(Tab, false);
    run.key(Enter, false);
    assert!(run.app.problem.is_none() && run.app.focus.is_none());
}

#[test]
fn a_save_that_ends_late_closes_only_its_own_page() {
    let mut run = Run::filled();
    let (ann, tom) = (run.id("Ann Example"), run.id("Tom Example"));
    run.app.go(run.note(&ann));
    run.settle();
    run.app.set(&vec!["data".into(), "text".into()], json!("first"));
    let late = run.begin("Save for Ann Example");
    assert_eq!(late.len(), 1);
    // While it is being saved, "Back" does not ask whether to throw it away.
    run.app.back();
    assert!(run.app.dialog.is_none() && matches!(run.app.page().unwrap().route, Route::Form { .. }));
    run.app.go(run.note(&tom));
    run.settle();
    run.app.set(&vec!["data".into(), "text".into()], json!("second"));
    run.end(late);
    let page = run.app.page().unwrap();
    assert_eq!((page.route.clone(), &page.inputs["data"]["text"]), (run.note(&tom), &json!("second")));
    assert!(run.app.dialog.is_none() && !run.app.stack.iter().any(|p| p.route == run.note(&ann)));
    assert_eq!(run.count(&ann, "NoteAdded"), 1);
    run.click("Save for Tom Example");
    assert_eq!(run.count(&tom, "NoteAdded"), 1);
}

#[test]
fn nothing_waits_for_a_record_that_was_cleared() {
    let mut run = Run::filled();
    run.app.write(|h| Ok(h.status()?), |_, _| {});
    run.app.syncing_for_test();
    let late = run.hold();
    run.app.erase();
    run.settle();
    run.end(late);
    assert!(!run.app.busy);
    run.click("Start a new record here");
    run.click("Start a new record");
    assert!(matches!(run.app.phase, Phase::Ready));
    run.app.status["server"] = json!("http://127.0.0.1:9");
    run.app.sync();
    assert!(!run.hold().is_empty());
    // A mistake in the program shows, and the app can be used after it.
    run.app.write(|_| -> Result<(), _> { panic!("on purpose") }, |_, ()| {});
    run.settle();
    assert!(!run.app.busy && run.app.problem.is_some());
}

#[test]
fn an_older_answer_does_not_replace_a_newer_one() {
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    let h = run.app.health.clone().unwrap();
    let data = json!({"title": "Diary", "text": "hidden"}).to_string();
    h.add(ann.clone(), "PrivateRecordAdded".into(), data, None, vec![]).unwrap();
    run.app.go(Route::Timeline(ann));
    run.settle();
    run.app.set(&vec!["private".into()], json!(true));
    run.app.reload();
    let old = run.hold();
    run.app.set(&vec!["private".into()], json!(false));
    run.app.reload();
    let new = run.hold();
    run.end(new);
    run.end(old);
    run.sees_no("Diary");
}

#[test]
fn what_is_not_saved_is_not_lost_silently() {
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    run.ai_asks(&ann, "Cough");
    run.click("Please confirm (1)");
    run.click("Change");
    run.type_in("data/name", "x");
    run.key(keyboard::key::Named::Escape, false);
    run.sees("Leave without saving?");
    run.click("Leave");
    run.sees("Please confirm (1)");
    assert!(matches!(run.app.page().unwrap().route, Route::Asks));
}

#[test]
fn a_window_takes_over_when_the_other_one_closes() {
    let mut run = Run::filled();
    *run.app.desk.lock().unwrap() = None;
    let other = hl_mcp::Desk::open(&run.app.setup.directory).unwrap().unwrap();
    run.app.begin(run.app.health.clone().unwrap());
    run.settle();
    assert!(run.app.second);
    drop(other);
    for _ in 0..6 {
        run.app.update(Message::Tick);
        run.settle();
    }
    assert!(!run.app.second && hl_mcp::is_running(&run.app.setup.directory));
}

#[test]
fn large_text_hides_no_button() {
    let mut run = Run::filled();
    for percent in [100_u16, 150, 200, 250] {
        run.app.settings.percent = percent;
        let size = Size::new(1040.0 * 100.0 / f32::from(percent), 780.0 * 100.0 / f32::from(percent));
        run.click("Today");
        for words in ["Log", "Day before", "Day after", "Ask", "Add a document", "People", "Chats", "Settings"] {
            assert!(run.is_in_sight(words, size), "{words} at {percent} %");
        }
        run.snap(&format!("today-{percent}"));
        run.click("Settings");
        run.click("Account and server");
        run.click("Clear this computer");
        run.snap(&format!("question-{percent}"));
        // The question itself scrolls, so its buttons can be reached.
        let mut ui = Simulator::with_size(settings(), size, view::view(&run.app));
        assert!(ui.find(iced::widget::selector::id("front")).is_ok());
        drop(ui);
        run.click("Cancel");
    }
}

#[test]
fn reads_of_programs_do_not_hide_what_people_wrote() {
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    let id = hl_core::parse_id(&ann).unwrap();
    let h = run.app.health.clone().unwrap();
    for _ in 0..6 {
        h.with(|c| c.log_ai_access(&id, "Claude", "timeline", &["care".into()])).unwrap();
    }
    run.click("People");
    run.click("Ann Example");
    run.sees("Penicillin");
    run.sees_no("Claude");
    run.click("Timeline");
    run.sees_no("Claude");
    run.app.set(&vec!["type".into()], json!("AccessLogged"));
    run.app.reload();
    run.settle();
    run.sees("Claude");
}

#[test]
fn a_locked_keyring_is_no_reason_to_clear_anything() {
    struct Locked;
    impl SecretKeeper for Locked {
        fn load(&self) -> Result<Option<Vec<u8>>, KeeperError> {
            Err(KeeperError::Unavailable)
        }
        fn save(&self, _: Vec<u8>) -> Result<(), KeeperError> {
            Err(KeeperError::Unavailable)
        }
        fn delete(&self) -> Result<(), KeeperError> {
            Err(KeeperError::Unavailable)
        }
    }
    let mut run = Run::filled();
    run.app.setup.keeper = Arc::new(Locked);
    run.app.health = None;
    *run.app.desk.lock().unwrap() = None;
    run.app.start();
    run.settle();
    run.sees("The keyring of this computer does not answer");
    run.sees("Try again");
    run.sees_no("Clear this computer");
}

#[test]
fn it_says_in_sync_only_when_it_is() {
    let mut run = Run::filled();
    run.sees("Only on this computer");
    run.app.status = json!({"server": "https://demo.invalid", "unsent": 0, "problems": []});
    run.sees("Not in sync yet");
    run.app.synced = true;
    run.sees("In sync");
    run.app.status["unsent"] = json!(2);
    run.sees("Not in sync yet");
    run.app.status["unsent"] = json!(0);
    run.app.status["problems"] = json!([{"person": null, "text": "x"}]);
    run.sees_no("In sync");
    // Reminders that do not work are not silent.
    run.app.silent = true;
    run.click("Today");
    run.sees("shows no notifications");
}

#[test]
fn an_ai_writes_only_what_the_user_confirms() {
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    let person = hl_core::parse_id(&ann).unwrap();
    let h = run.app.health.clone().unwrap();
    let ask = |name: &str| {
        h.with(|core| core.ask_app(&person, "Claude", "log_symptom", &json!({"person": ann, "name": name}))).unwrap()
    };
    // Without permission it does not even get here.
    let refused = ask("Nausea");
    run.app.update(Message::Tick);
    run.settle();
    assert!(run.notes.is_empty());
    assert!(matches!(h.with(|c| c.told(&refused)).unwrap(), hl_core::Told::Answer(a) if a["error"].is_string()));

    h.with(|core| core.allow_ai("Claude", &person, true, None)).unwrap();
    let waiting = ask("Dizziness");
    run.app.update(Message::Tick);
    run.settle();
    assert_eq!(run.notes.len(), 1);
    assert!(
        !run.notes[0].contains("Dizziness") && !run.notes[0].contains("Ann"),
        "a notification can be seen by anyone"
    );
    run.click("Please confirm (1)");
    run.sees("Dizziness");
    run.sees("Symptom for Ann Example");
    run.snap("confirm");
    let count = |run: &Run| {
        run.app
            .health
            .as_ref()
            .unwrap()
            .records(ann.clone(), vec!["SymptomObserved".into()], false, 50)
            .unwrap()
            .matches("\"title\"")
            .count()
    };
    assert_eq!(count(&run), 0);
    run.click("Change");
    run.type_in("data/name", " at night");
    run.click("Done");
    run.sees("Dizziness at night");
    run.click("Save for Ann Example");
    assert_eq!(count(&run), 1);
    run.sees("Nothing is waiting.");
    assert!(
        matches!(h.with(|c| c.told(&waiting)).unwrap(), hl_core::Told::Answer(a) if a["result"]["entries"][0]["saved"] == true)
    );

    let no = ask("Fever");
    run.app.update(Message::Tick);
    run.settle();
    run.click("Do not save");
    assert_eq!(count(&run), 1);
    assert!(
        matches!(h.with(|c| c.told(&no)).unwrap(), hl_core::Told::Answer(a) if a["result"]["entries"][0]["saved"] == false)
    );
}

#[test]
fn a_program_is_allowed_for_one_person() {
    let mut run = Run::filled();
    run.click("Settings");
    run.click("AI programs");
    run.click("Allow a program");
    run.sees("Anthropic, the company behind Claude, will see everything that the program reads.");
    run.snap("program");
    run.click("Allow");
    run.sees("Choose whose record");
    run.click("OK");
    run.click("Program");
    run.click("Another program");
    run.type_in("name", "My helper");
    run.click("Whose record");
    run.click("Tom Example");
    run.click("Allow");
    run.sees("will see what “My helper” reads");
    run.click("Allow");
    let tom = hl_core::parse_id(&run.id("Tom Example")).unwrap();
    let access = run.app.health.clone().unwrap().with(|c| c.ai_accesses()).unwrap();
    if access.is_empty() {
        // `hl` is not next to the tests. Then nothing is allowed that could not work.
        run.sees("The program `hl` is missing");
        return;
    }
    assert_eq!((access.len(), &access[0].person, access[0].write), (1, &hl_core::id_hex(&tom), false));
    assert!(run.copied[0].contains("My helper") && !run.copied[0].contains("Tom"));
    run.click("OK");
    run.click("Stop this access");
    assert!(run.app.health.clone().unwrap().with(|c| c.ai_accesses()).unwrap().is_empty());
}

fn says(text: &str) -> String {
    json!({"choices": [{"finish_reason": "stop", "message": {"content": text}}]}).to_string()
}

#[test]
fn the_chat_proposes_and_the_user_saves() {
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    let entry = json!({"person": ann, "name": "Headache", "severity": "6", "scale_max": "10"}).to_string();
    let call = json!({"choices": [{"finish_reason": "tool_calls", "message": {"content": null, "tool_calls": [
        {"id": "1", "function": {"name": "log_symptom", "arguments": entry}}]}}]});
    let answers = vec![call.to_string(), says("Please check the card."), says("Second.")];
    let h = run.app.health.clone().unwrap();
    run.app.reset(Route::Chat(ann.clone()));
    run.settle();
    run.sees("verified enclave run by Tinfoil");
    run.click("Turn on the chat");
    run.sees("In an emergency, call your local emergency number.");
    let chat = h.rehearse_chat(ann.clone(), answers).unwrap();
    run.app.page_mut().unwrap().talk = Some(Talk::rehearsed(&ann, chat));
    run.type_in("message", "She has a headache");
    // Stopped before it went out: no answer is used up, and the words come back.
    run.app.say();
    run.sees("Waiting for the answer");
    run.app.stop();
    // The worst order: "Stop" overtakes the message.
    let mut late = run.app.take_effects();
    late.reverse();
    for e in late {
        if let Effect::Work(job) = e {
            run.app.update(job());
        }
    }
    run.settle();
    assert_eq!(run.app.text("message"), "She has a headache");
    run.sees_no("Please check the card.");
    run.click("Send");
    run.sees("Please check the card.");
    run.sees("Symptom for Ann Example");
    run.snap("chat");
    run.click("Save for Ann Example");
    run.sees("Saved");
    // Another tab ends the chat, and does not only hide it.
    run.click("Today");
    run.click("People");
    run.click("Ann Example");
    run.click("Chat");
    run.sees_no("headache");
}

#[test]
fn a_document_is_seen_before_it_is_sent() {
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    let h = run.app.health.clone().unwrap();
    let pdf = include_bytes!("../../../tests-data/lab-report.pdf").to_vec();
    let saved = h.attach(ann.clone(), "lab.pdf".into(), "application/pdf".into(), pdf, None).unwrap();
    let record = s(&serde_json::from_str::<Json>(&saved).unwrap()["record"], "id").to_owned();
    run.app.settings.chat = true;
    run.app.reset(Route::Entry { person: ann.clone(), record });
    run.settle();
    run.click("Suggest entries from it");
    run.sees("Only the text below is sent");
    run.sees("Text of “lab.pdf”");
    run.snap("document");
    let results = json!([{"name": "Potassium", "value": "4.4", "unit": "mmol/L"}]);
    let data = json!({"name": "Blood", "taken": "2026-11-03", "results": results});
    let entry = json!({"person": ann, "type": "TestResultRecorded", "data": data}).to_string();
    let call = json!({"choices": [{"finish_reason": "tool_calls", "message": {"content": null, "tool_calls": [
        {"id": "1", "function": {"name": "log_record", "arguments": entry}}]}}]});
    let chat = h.rehearse_chat(ann.clone(), vec![call.to_string(), says("Please compare the card.")]).unwrap();
    let paper = run.app.page_mut().unwrap().talk.as_mut().unwrap().paper.take().unwrap();
    assert!(paper.name == "lab.pdf" && paper.content.text.contains("Potassium   4.4   mmol/L"));
    let mut talk = Talk::rehearsed(&ann, chat);
    talk.paper = Some(paper);
    run.app.page_mut().unwrap().talk = Some(talk);
    // Stopped: the text is still there, to be sent again, and not in the field for messages.
    run.app.suggest();
    run.sees_no("Text of “lab.pdf”");
    run.app.stop();
    let mut late = run.app.take_effects();
    late.reverse();
    for e in late {
        if let Effect::Work(job) = e {
            run.app.update(job());
        }
    }
    run.settle();
    assert_eq!(run.app.text("message"), "");
    let before = run.count(&ann, "TestResultRecorded");
    run.click("Suggest entries for Ann Example");
    run.sees("Read from “lab.pdf”");
    run.snap("document-card");
    assert_eq!(run.count(&ann, "TestResultRecorded"), before);
    run.click("Save for Ann Example");
    assert_eq!(run.count(&ann, "TestResultRecorded"), before + 1);
}

#[test]
fn today_leads_to_a_chat_and_a_document() {
    let mut run = Run::filled();
    let (ann, tom) = (run.id("Ann Example"), run.id("Tom Example"));
    run.click("Today");
    run.snap("today");
    // Nobody is chosen in advance.
    run.click("Ask");
    run.sees("For whom?");
    run.click("Tom Example");
    assert!(run.app.page().unwrap().route == Route::Chat(tom.clone()));
    run.click("Back");
    assert!(run.app.page().unwrap().route == Route::Today);

    run.click("Add a document");
    run.sees("For whom?");
    run.click("Tom Example");
    run.sees("For Tom Example");
    let picture = run.home.path().join("letter.png");
    image::RgbImage::from_pixel(40, 30, image::Rgb([200, 10, 10])).save(&picture).unwrap();
    run.files.push(picture);
    run.click("Choose a file for Tom Example");
    assert!(run.app.problem.is_none());
    // It is an entry of its own, of nobody else, and it is shown.
    assert!(matches!(&run.app.page().unwrap().route, Route::Entry { person, .. } if *person == tom));
    run.sees("letter.jpg");
    assert_eq!((run.count(&tom, "AttachmentAdded"), run.count(&ann, "AttachmentAdded")), (1, 0));
    run.click("Back");
    assert!(run.app.page().unwrap().route == Route::Today);
}

#[test]
fn with_one_person_nobody_is_asked_for() {
    let mut run = Run::new();
    run.app.enter(|place| Ok(place.create()?));
    run.settle();
    run.click("Today");
    run.sees_no("Add a document");
    run.add("Ann Example");
    let ann = run.id("Ann Example");
    run.click("Today");
    run.click("Ask");
    assert!(run.app.page().unwrap().route == Route::Chat(ann.clone()));
    run.click("Back");
    run.click("Add a document");
    assert!(run.app.page().unwrap().route == Route::Attach { person: ann, record: None });
    run.sees("For Ann Example");
}

#[test]
fn chats_have_a_section_of_their_own() {
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    let h = run.app.health.clone().unwrap();
    h.keep_chats(ann.clone(), true).unwrap();
    h.clone().rehearse_chat(ann.clone(), vec![says("Hello.")]).unwrap().say(1, "What does she take?".into()).unwrap();
    run.click("Chats");
    run.sees("Ann Example");
    run.sees("Tom Example");
    run.sees("What does she take?");
    run.sees("No chats are kept.");
    run.snap("chats");
    run.click("What does she take?");
    assert!(run.app.page().unwrap().route == Route::OldChats(ann));
    run.click("Back");
    // The last one is Tom's.
    run.click("New chat");
    assert!(run.app.page().unwrap().route == Route::Chat(run.id("Tom Example")));
}

#[test]
fn files_backup_and_clearing() {
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    let at = |run: &Run, name: &str| run.home.path().join(name);
    // A picture loses everything but its dots.
    let picture = at(&run, "scan.png");
    image::RgbImage::from_pixel(40, 30, image::Rgb([200, 10, 10])).save(&picture).unwrap();
    let allergy = {
        let h = run.app.health.clone().unwrap();
        let all: Json = serde_json::from_str(&h.allergies(ann.clone()).unwrap()).unwrap();
        s(&all["records"][0]["record"], "id").to_owned()
    };
    run.app.go(Route::Attach { person: ann.clone(), record: Some(allergy) });
    run.settle();
    run.files.push(picture);
    run.click("Choose a file for Ann Example");
    assert!(run.app.problem.is_none());
    let h = run.app.health.clone().unwrap();
    let files: Json =
        serde_json::from_str(&h.records(ann.clone(), vec!["AttachmentAdded".into()], false, 5).unwrap()).unwrap();
    let record = s(&files["records"][0]["record"], "id").to_owned();
    assert!(h.file(ann.clone(), record.clone()).unwrap().starts_with(&[0xFF, 0xD8]));
    run.app.go(Route::File { person: ann.clone(), record });
    run.settle();
    assert!(run.app.page().unwrap().picture.is_some());

    run.click("Settings");
    run.snap("settings");
    run.click("Backup and recovery");
    run.snap("backup");
    run.click("Save a recovery file");
    let recovery = at(&run, "recovery.json");
    run.files.push(recovery.clone());
    run.click("Save the recovery file");
    let backup = at(&run, "record.hlbackup");
    run.files.push(backup.clone());
    run.click("Save a backup");
    assert!(run.app.problem.is_none());
    // No file is ever replaced.
    run.files.push(backup.clone());
    run.click("Save a backup");
    assert!(run.app.problem.is_some());
    run.click("OK");

    let other = at(&run, "data/notes.txt");
    std::fs::write(&other, "not ours").unwrap();
    run.click("Settings");
    run.click("Account and server");
    run.snap("account");
    run.click("Clear this computer");
    run.click("Clear this computer");
    assert!(matches!(run.app.phase, Phase::Welcome));
    run.sees("Restore from a backup");
    run.snap("welcome");
    assert!(!at(&run, "data/health.db").exists() && other.exists());
    // A job that began before has the record still.
    let late = h.add(ann.clone(), "NoteAdded".into(), json!({"text": "late"}).to_string(), None, vec![]);
    assert!(late.is_err(), "saved, and lost");
    assert!(run.app.setup.keeper.load().unwrap().is_none());

    run.click("Restore from a backup");
    run.files.extend([backup, recovery]);
    run.click("Backup");
    run.click("Recovery file");
    run.click("It was connected to our server");
    run.click("Restore");
    run.sees("Losartan");
}

#[test]
fn reminders_come_while_the_app_runs() {
    let mut run = Run::filled();
    // What was open when the app began is on the first page, and is not said again.
    run.app.update(Message::Tick);
    run.settle();
    assert!(run.notes.is_empty());
    let ann = run.id("Ann Example");
    let soon = jiff::ZonedDateTime::now();
    let (day, at) = (soon.strftime("%Y-%m-%d").to_string(), soon.strftime("%H:%M").to_string());
    let h = run.app.health.clone().unwrap();
    let all: Json = serde_json::from_str(&h.medicines(ann.clone()).unwrap()).unwrap();
    let medicine = s(&all["medicines"][0]["record"], "id").to_owned();
    let plan = json!({"medicine": medicine, "dose": {"amount": "1", "unit": "g"}, "start": day,
        "schedule": {"rule": {"kind": "daily"}, "times": [{"at": at}], "zone": run.app.setup.zone().unwrap(), "follow": "zone"}});
    h.add(ann, "RegimenStarted".into(), plan.to_string(), None, vec![]).unwrap();
    // As if the plan had been known before its time came.
    run.app.plan_for_test(json!({"reminders": [{"instant": "2020-01-01T00:00:00Z"}]}));
    run.app.update(Message::Tick);
    run.settle();
    assert_eq!(run.notes.len(), 1, "{:?}", run.notes);
    assert!(run.notes[0].contains("Ann") && !run.notes[0].contains("Losartan"));
    run.app.update(Message::Tick);
    run.settle();
    assert_eq!(run.notes.len(), 1);
}

/// A server on this computer, and its address.
fn a_server() -> (tokio::runtime::Runtime, String) {
    use hl_server::{Config, RelyingParty, Server, http, memory::Memory, push::LocalSink};
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let listener = runtime.block_on(tokio::net::TcpListener::bind("127.0.0.1:0")).unwrap();
    let url = format!("http://localhost:{}", listener.local_addr().unwrap().port());
    let relying_party =
        RelyingParty { id: "localhost".into(), origins: vec![url.clone()], apple_apps: vec![], android_app: None };
    let blobs = Arc::new(object_store::memory::InMemory::new());
    let config = Config { relying_party, ..Config::default() };
    let server = Server::new(Memory::default(), blobs, Arc::new(LocalSink::default()), config);
    runtime.spawn(http::serve(http::Http::new(Arc::new(server), 0), listener, std::future::pending()));
    (runtime, url)
}

/// The way that most people begin: the phone has the record, and lets this computer in.
#[test]
fn it_joins_by_pairing() {
    let (_runtime, url) = a_server();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("phone").display().to_string();
    let keeper = Arc::new(Keeper::default());
    let place = hl_mobile::Place::new(path, url.clone(), "Europe/Berlin".into(), keeper).unwrap();
    let phone = place.create().unwrap();
    let mum = phone.add_person("Mum".into()).unwrap();
    phone.add(mum.clone(), "SymptomObserved".into(), json!({"name": "Cough"}).to_string(), None, vec![]).unwrap();
    phone.connect(url.clone()).unwrap();
    phone.sync().unwrap();

    let mut run = Run::new();
    run.app.setup.server = url;
    run.app.go(Route::Pair);
    for e in run.app.take_effects() {
        if let Effect::Work(job) = e {
            run.app.update(job());
        }
    }
    run.sees("so show it to nobody else");
    let code = s(&run.app.page().unwrap().inputs, "code").to_owned();
    phone.approve_device(code).unwrap();
    run.settle();
    run.sees("Mum");
    run.sees("In sync");
    run.click("Mum");
    run.sees("Cough");
    // And the other way round.
    run.app.reset(Route::Form {
        person: mum.clone(),
        kind: "NoteAdded".into(),
        link: None,
        refs: vec![],
        correcting: None,
    });
    run.settle();
    run.type_in("data/text", "From the computer");
    run.click("Save for Mum");
    phone.sync().unwrap();
    assert!(phone.records(mum, vec!["NoteAdded".into()], false, 5).unwrap().contains("From the computer"));
}

#[test]
fn an_app_gets_what_the_user_chooses_and_no_more() {
    let (_runtime, url) = a_server();
    let mut run = Run::filled();
    let ann = run.id("Ann Example");
    run.app.setup.server = url.clone();
    // `filled` opened the record with another address.
    run.app.start();
    run.settle();
    run.app.connect();
    run.settle();
    let folder = run.home.path().join("app").display().to_string();
    let app = hl_sdk::App::open_with_key_file(folder, url, "Europe/Berlin".into()).unwrap();
    let wants = ["medicines", "notes", "private"].map(str::to_owned).to_vec();
    let link = app.link("Pill box".into(), wants, true).unwrap();

    run.app.go(Route::Sharing(ann));
    run.settle();
    run.click("Connect an app");
    run.app.set(&vec!["link".into()], json!("https://example.com"));
    run.click("Go on");
    assert!(run.app.problem.take().is_some());
    run.app.set(&vec!["link".into()], json!(link));
    run.click("Go on");
    run.sees("It calls itself “Pill box”");
    run.sees("Nobody has checked this name");
    run.snap("connect-app");
    run.click("Notes, and the names of files");
    run.click("Also what was written before");
    run.click("Connect to Ann Example");
    run.sees("Pill box");
    run.sees("Reads: Medicines and doses\nUntil");
    app.sync().unwrap();
    let person = app.people().unwrap().remove(0);
    assert_eq!((person.write, &person.collections[..]), (false, &["medicines".to_owned()][..]));
    assert!(!app.entries(person.id, vec![]).unwrap().is_empty());
    run.click("Disconnect");
    run.sees_no("Pill box");
    let _ = app.sync();
    assert!(app.people().unwrap().is_empty());
}

#[test]
fn a_record_and_the_account_are_deleted() {
    let (_runtime, url) = a_server();
    let mut run = Run::new();
    run.app.setup.server = url.clone();
    run.click("Start a new record here");
    run.click("Start a new record");
    run.add("Ann Example");
    run.add("Tom Example");
    let h = run.app.health.clone().unwrap();
    h.connect(url).unwrap();
    h.sync().unwrap();
    run.app.refresh();
    run.settle();
    let ann = run.id("Ann Example");
    run.app.go(Route::Sharing(ann.clone()));
    run.settle();
    run.click("Delete this record");
    run.sees("Nobody can bring it back");
    run.snap("delete-record");
    run.click("Cancel");
    assert_eq!(run.app.list().len(), 2);
    run.click("Delete this record");
    run.click("Delete this record");
    assert!(run.app.problem.is_none());
    run.sees("Tom Example");
    run.sees_no("Ann Example");
    h.sync().unwrap();
    assert!(!h.people().unwrap().contains(&ann));

    // This one stays open when the computer is cleared.
    let copy = h.with(|core| core.duplicate(hl_core::Env::system(Some("Europe/Berlin".into()))?)).unwrap();
    let (copy, http) = (Mutex::new(copy), hl_core::Http::new(&run.app.setup.server).unwrap());
    hl_core::sync(&copy, &http).unwrap();
    run.click("Settings");
    run.click("Account and server");
    run.click("Delete my account");
    run.click("Delete everything");
    assert!(matches!(run.app.phase, Phase::Welcome));
    assert!(!run.home.path().join("data/health.db").exists());
    let gone = hl_core::sync(&copy, &http);
    assert!(matches!(gone, Err(hl_core::Error::UnknownDevice)), "the server still knows the account: {gone:?}");
}
