//! The pages, the same as on the phones. Each has a part that asks the core, away from the window, and one that draws.
use crate::{
    app::{App, Effect, Page, Problem, Result, Settings, can_add, can_edit, can_write, is_owner, read, run},
    charts, forms,
    json::{self, capital, day, hour, list, moment, n, s, sentence, strings, yes},
    kit::{El, Kit, icon},
    programs::{Call, PROGRAMS, provider},
    talk::{Paper, Talk},
};
use hl_mobile::Health;
use iced::widget::{column, container, image, qr_code, row, text_editor};
use serde_json::{Value as Json, json};
use std::{path::Path as File, sync::Arc};
use zeroize::Zeroizing;

/// Every page about a person carries the person. There is no "current" one.
#[derive(Clone, PartialEq, Debug)]
pub enum Route {
    Start,
    Create,
    Pair,
    Restore,
    Today,
    People,
    Chats,
    Settings,
    Asks,
    /// Whose record, before a chat or a document.
    PickPerson(Purpose),
    Person(String),
    SlotOf {
        person: String,
        slot: String,
        date: String,
    },
    Take {
        person: String,
        medicine: String,
        regimen: Option<String>,
    },
    LogPerson,
    LogKind(String),
    LogDose(String),
    Form {
        person: String,
        kind: String,
        link: Option<(String, String)>,
        refs: Vec<String>,
        correcting: Option<String>,
    },
    /// Changes a card that is not saved yet.
    CardForm {
        person: String,
        card: Json,
        place: CardPlace,
    },
    Saved {
        person: String,
        record: String,
        refs: Vec<String>,
    },
    Medicines(String),
    Plan {
        person: String,
        plan: String,
    },
    Allergies(String),
    Appointments(String),
    Timeline(String),
    Charts(String),
    Entry {
        person: String,
        record: String,
    },
    File {
        person: String,
        record: String,
    },
    /// Without a record, the file is an entry of its own.
    Attach {
        person: String,
        record: Option<String>,
    },
    Conflicts(String),
    Sharing(String),
    Connect(String),
    Invite {
        person: String,
        role: String,
    },
    Export(String),
    Chat(String),
    /// A chat that begins with the text of a document.
    Suggest {
        person: String,
        record: String,
    },
    PickPrivate(String),
    OldChats(String),
    Card(String),
    Account,
    Devices,
    AddDevice,
    Backup,
    Reminders,
    Programs,
    AddProgram,
    About,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Purpose {
    Chat,
    Document,
}
impl Purpose {
    fn route(self, person: String) -> Route {
        match self {
            Self::Chat => Route::Chat(person),
            Self::Document => Route::Attach { person, record: None },
        }
    }
    fn people(self, app: &App) -> Vec<&Json> {
        match self {
            Self::Chat => app.list().iter().filter(|p| !yes(p, "pending")).collect(),
            Self::Document => app.writable().collect(),
        }
    }
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum CardPlace {
    Talk,
    Desk,
}
impl Route {
    pub fn person(&self) -> Option<&str> {
        use Route::*;
        match self {
            Person(p) | LogKind(p) | LogDose(p) | Medicines(p) | Allergies(p) | Appointments(p) | Timeline(p)
            | Charts(p) | Conflicts(p) | Sharing(p) | Connect(p) | Export(p) | Chat(p) | PickPrivate(p)
            | OldChats(p) | Card(p) => Some(p),
            SlotOf { person, .. }
            | Take { person, .. }
            | Form { person, .. }
            | CardForm { person, .. }
            | Saved { person, .. }
            | Plan { person, .. }
            | Entry { person, .. }
            | File { person, .. }
            | Suggest { person, .. }
            | Attach { person, .. }
            | Invite { person, .. } => Some(person),
            _ => None,
        }
    }
    /// The steps of making an entry. After the last one, all of them close.
    pub fn is_entry(&self) -> bool {
        use Route::*;
        matches!(self, LogPerson | LogKind(_) | LogDose(_) | Take { .. } | Form { .. } | Saved { .. })
    }
    fn form(person: &str, kind: &str) -> Self {
        Self::Form { person: person.into(), kind: kind.into(), link: None, refs: vec![], correcting: None }
    }
}

const MOST_BYTES: usize = 25_000_000;
const FIRST: [&str; 4] = ["SymptomObserved", "MeasurementRecorded", "VisitResultRecorded", "NoteAdded"];

// ---- what a page begins with ----

pub fn inputs(app: &App, route: &Route) -> Json {
    match route {
        Route::Form { kind, link, correcting, .. } => {
            let mut data = json!({});
            if let Some(form) = app.form(kind).filter(|_| correcting.is_none()) {
                for f in list(form, "fields") {
                    json::set(&mut data, &[s(f, "name").to_owned()], forms::blank(f));
                }
                if let Some((field, id)) = link {
                    data[field] = json!(id);
                }
            }
            json!({"data": data})
        }
        Route::CardForm { card, .. } => json!({"data": card["data"]}),
        Route::Timeline(_) => json!({"type": "", "private": false, "limit": 100}),
        Route::Charts(_) => json!({"range": "all", "numbers": false}),
        Route::Sharing(_) => json!({"role": "logger"}),
        Route::Connect(_) => json!({"days": "30"}),
        Route::Export(_) => json!({"format": "json"}),
        Route::Restore => json!({"connected": true}),
        Route::AddProgram => json!({"program": "Claude Desktop", "days": "30"}),
        _ => json!({}),
    }
}
/// Right after a page opened.
pub fn opened(app: &mut App) {
    let Some(page) = app.page() else { return };
    let (id, route) = (page.id, page.route.clone());
    match route {
        Route::Form { kind, correcting: None, .. } => long_texts(app, id, &kind),
        Route::CardForm { card, .. } => long_texts(app, id, s(&card, "type")),
        Route::Chat(person) => {
            if let Some(p) = app.page_mut() {
                p.talk = Some(Talk::new(&person));
            }
        }
        Route::Suggest { person, record } => {
            if let Some(p) = app.page_mut() {
                p.talk = Some(Talk::new(&person));
            }
            app.read_document(id, person, record);
        }
        Route::Account => {
            let code = s(&app.people, "account").to_owned();
            if let Some(p) = app.page_mut() {
                p.code = qr_code::Data::new(code).ok();
            }
        }
        Route::Pair => new_code(app),
        Route::File { person, record } => app.with(
            move |h| {
                let data = Zeroizing::new(h.file(person, record)?);
                Ok(picture(&data))
            },
            move |app, found| {
                let Some(p) = app.stack.iter_mut().find(|p| p.id == id) else { return };
                match found {
                    Ok(found) => {
                        p.inputs = json!({"loaded": true});
                        p.picture = found;
                    }
                    Err(e) => app.problem = Some(e),
                }
            },
        ),
        _ => {}
    }
}
fn long_texts(app: &mut App, page: u64, kind: &str) {
    let names = app.form(kind).map(forms::long).unwrap_or_default();
    let Some(p) = app.stack.iter_mut().find(|p| p.id == page) else { return };
    for name in names {
        let content = text_editor::Content::with_text(s(&p.inputs["data"], &name));
        p.editors.insert(format!("data/{name}"), content);
    }
}
/// After the content came. `first`: for the first time.
pub fn arrived(app: &mut App, id: u64, first: bool) {
    let Some(p) = app.stack.iter_mut().find(|p| p.id == id) else { return };
    let (Route::Form { kind, correcting, .. }, Some(content), true) = (&p.route, &p.content, first) else { return };
    let kind = kind.clone();
    if correcting.is_some() {
        p.inputs = json!({"data": content["seen"], "seen": content["seen"]});
        return long_texts(app, id, &kind);
    }
    // With one there is nothing to choose.
    let content = content.clone();
    let fields = app.form(&kind).map(|f| list(f, "fields").to_vec()).unwrap_or_default();
    let Some(p) = app.stack.iter_mut().find(|p| p.id == id) else { return };
    for f in fields.iter().filter(|f| s(f, "kind") == "record" && yes(f, "required")) {
        let (name, found) = (s(f, "name"), list(&content["records"], &strings(f, "types").join("+")));
        if let ([one], "") = (found, s(&p.inputs["data"], name)) {
            p.inputs["data"][name] = one["record"]["id"].clone();
        }
    }
}

// ---- what the core says ----

pub fn content(h: &Arc<Health>, route: &Route, inputs: &Json) -> Result<Json> {
    use Route::*;
    let one = |text: std::result::Result<String, hl_mobile::Failure>| -> Result<Json> { Ok(read(&text?)) };
    let my_day = |person: &str, date: Option<String>| -> Result<Json> {
        let all = one(h.day(date))?;
        Ok(list(&all, "people").iter().find(|p| s(&p["person"], "id") == person).cloned().unwrap_or_default())
    };
    Ok(match route {
        Today => one(h.day(inputs["day"].as_str().map(str::to_owned)))?,
        SlotOf { person, slot, date } => {
            let mut now = one(h.slot(person.clone(), slot.clone()))?;
            if now["slot"].is_null() {
                let planned = my_day(person, Some(date.clone()))?;
                if let Some(row) = list(&planned, "slots").iter().find(|r| s(&r["slot"], "id") == slot) {
                    now["slot"] = row["slot"].clone();
                    now["dose"] = row["dose"].clone();
                }
            }
            now
        }
        Take { person, medicine, regimen } => {
            let all = one(h.medicines(person.clone()))?;
            let today = my_day(person, None)?;
            let row = list(&today, "as_needed").iter().find(|r| match regimen {
                Some(plan) => s(&r["plan"], "regimen") == plan,
                None => s(&r["plan"], "medicine") == medicine,
            });
            let name = list(&all, "medicines").iter().find(|m| s(&m["record"], "id") == medicine);
            json!({"row": row, "name": name.map(|m| s(m, "line"))})
        }
        LogDose(p) => {
            let (medicines, day) = (one(h.medicines(p.clone()))?, one(h.day(None))?);
            json!({"medicines": medicines["medicines"], "today": my_day(p, None)?, "date": day["date"]})
        }
        Form { person, kind, correcting, .. } => {
            let seen = match correcting {
                Some(id) => one(h.record(person.clone(), id.clone()))?["record"]["data"].clone(),
                None => Json::Null,
            };
            json!({"seen": seen, "records": targets(h, person, kind)?})
        }
        CardForm { person, card, .. } => json!({"records": targets(h, person, s(card, "type"))?}),
        Saved { person, record, .. } => one(h.record(person.clone(), record.clone()))?,
        Entry { person, record } => json!({
            "shown": one(h.record(person.clone(), record.clone()))?,
            "history": one(h.history(person.clone(), record.clone()))?["history"],
        }),
        Person(p) => json!({
            "allergies": one(h.allergies(p.clone()))?,
            "open": one(h.open_items(p.clone()))?,
            "appointments": one(h.appointments(p.clone()))?["appointments"],
            "latest": one(h.records(p.clone(), vec![], false, 5))?["records"],
        }),
        Medicines(p) => one(h.medicines(p.clone()))?,
        Plan { person, plan } => {
            let all = one(h.medicines(person.clone()))?;
            let plans = list(&all, "plans").iter().find(|one| s(&one["plan"], "id") == plan);
            json!({"plan": plans, "alert": one(h.alert(person.clone(), plan.clone()))?})
        }
        Allergies(p) => one(h.allergies(p.clone()))?,
        Appointments(p) => one(h.appointments(p.clone()))?,
        Timeline(p) => {
            let types = Some(s(inputs, "type")).filter(|t| !t.is_empty()).map(str::to_owned).into_iter().collect();
            one(h.records(p.clone(), types, yes(inputs, "private"), n(inputs, "limit") as u32))?
        }
        Charts(p) => charts::content(h, p)?,
        Conflicts(p) => one(h.conflicts(p.clone()))?,
        Sharing(p) => one(h.apps(p.clone()))?,
        Connect(_) if s(inputs, "link").is_empty() => Json::Null,
        Connect(_) => one(hl_mobile::app_request(s(inputs, "link").into()))?,
        PickPrivate(p) => {
            let all = one(h.records(p.clone(), vec!["PrivateRecordAdded".into()], true, 500))?;
            json!({"records": all["records"]})
        }
        OldChats(p) => json!({"keeps": h.keeps_chats(p.clone())?, "chats": one(h.chats(p.clone()))?["chats"]}),
        Chats => {
            let all = one(h.people())?;
            let mut kept = json!({});
            for p in list(&all, "people").iter().filter(|p| !yes(p, "pending")) {
                kept[s(p, "id")] = one(h.chats(s(p, "id").into()))?["chats"].clone();
            }
            kept
        }
        Card(p) => one(h.card(p.clone()))?,
        Devices => one(h.devices())?,
        Reminders => {
            let all = one(h.people())?;
            let mut on = json!({});
            for p in list(&all, "people").iter().filter(|p| !yes(p, "pending")) {
                on[s(p, "id")] = json!(h.reminds_of(s(p, "id").into())?);
            }
            on
        }
        Programs => json!(h.with(|core| {
            let now = core.now();
            let zone = core.time_zone();
            let one = |a: hl_core::AiAccess| {
                let until = zone.to_datetime(a.until).strftime("%Y-%m-%dT%H:%M").to_string();
                json!({"ai": a.ai, "person": a.person, "write": a.write, "until": until, "ended": a.until <= now})
            };
            Ok(core.ai_accesses()?.into_iter().map(one).collect::<Vec<_>>())
        })?),
        _ => json!({}),
    })
}
/// The entries that the fields of a form can point to.
fn targets(h: &Health, person: &str, kind: &str) -> Result<Json> {
    let book = read(&hl_mobile::forms());
    let groups = list(&book, "groups").iter().flat_map(|g| list(g, "forms"));
    let form = groups.chain(list(&book, "actions")).find(|f| s(f, "type") == kind);
    let mut wanted = vec![];
    for f in form.map(|f| list(f, "fields")).unwrap_or_default() {
        forms::points_to(f, &mut wanted);
    }
    let mut out = json!({});
    for types in wanted {
        let key = types.join("+");
        out[key] = read(&h.records(person.into(), types, false, 500)?)["records"].clone();
    }
    Ok(out)
}

// ---- what a page looks like ----

pub struct Made<'a> {
    pub title: String,
    pub actions: Vec<El<'a>>,
    pub body: Vec<El<'a>>,
    pub bottom: Option<El<'a>>,
}
impl<'a> Made<'a> {
    fn new(title: &str, body: Vec<El<'a>>) -> Self {
        Self { title: title.into(), actions: vec![], body, bottom: None }
    }
}

pub fn view<'a>(kit: &Kit<'a>, page: &'a Page) -> Made<'a> {
    use Route::*;
    let app = kit.app;
    let nobody = Json::Null;
    let p = match page.route.person() {
        Some(id) => match app.person(id) {
            Some(p) => p,
            // Shown while the people are read for the first time, and when this record is gone.
            None => return Made::new("", vec![kit.note("This record is not on this computer.")]),
        },
        None => &nobody,
    };
    let waits = |title: &str| Made::new(title, vec![kit.note("One moment …")]);
    match &page.route {
        Start => start(kit),
        Create => create(kit),
        Pair => pair(kit, page),
        Restore => restore(kit),
        People => people(kit),
        Settings => settings(kit),
        Asks => asks(kit),
        LogPerson => log_person(kit),
        PickPerson(purpose) => pick_person(kit, *purpose),
        LogKind(_) => log_kind(kit, p),
        Invite { role, .. } => invite(kit, p, role),
        Export(_) => export(kit, p),
        Chat(_) | Suggest { .. } => chat(kit, page, p),
        Account => account(kit, page),
        AddDevice => add_device(kit),
        Backup => backup(kit),
        AddProgram => add_program(kit),
        About => about(kit),
        File { record, .. } => file(kit, page, p, record),
        Attach { record, .. } => attach(kit, p, record.as_deref()),
        route => {
            let Some(c) = &page.content else {
                return waits(if matches!(route, Today) { "Today" } else { "" });
            };
            match route {
                Today => today(kit, c),
                Person(_) => person(kit, p, c),
                SlotOf { slot, .. } => slot_of(kit, p, slot, c),
                Take { medicine, .. } => take(kit, p, medicine, c),
                LogDose(_) => log_dose(kit, p, c),
                Form { kind, link, refs, correcting, .. } => {
                    form(kit, p, kind, link.as_ref(), refs, correcting.as_ref(), c)
                }
                CardForm { card, place, .. } => card_form(kit, card, *place, c),
                Saved { refs, .. } => saved(kit, p, refs, c),
                Medicines(_) => medicines(kit, p, c),
                Plan { plan, .. } => plan_of(kit, p, plan, c),
                Allergies(_) => allergies(kit, p, c),
                Appointments(_) => appointments(kit, p, c),
                Timeline(_) => timeline(kit, p, c),
                Charts(_) => Made::new("Charts", charts::page(kit, s(p, "id"), c)),
                Entry { record, .. } => entry(kit, p, record, c),
                Conflicts(_) => conflicts(kit, p, c),
                Sharing(_) => sharing(kit, p, c),
                Connect(_) => connect_app(kit, p, c),
                PickPrivate(_) => pick_private(kit, c),
                OldChats(_) => old_chats(kit, p, c),
                Chats => chats(kit, c),
                Card(_) => emergency_card(kit, c),
                Devices => devices(kit, c),
                Reminders => reminders(kit, c),
                Programs => programs(kit, c),
                _ => waits(""),
            }
        }
    }
}

/// An entry in one row. It leads to the entry.
fn shown<'a>(kit: &Kit<'a>, p: &Json, r: &Json, with_time: bool) -> El<'a> {
    let (person, record) = (s(p, "id").to_owned(), s(&r["record"], "id").to_owned());
    let mut below = vec![];
    if with_time {
        below.push(format!("{} · {}", s(r, "when"), s(r, "author")));
    }
    if yes(&r["record"], "retracted") {
        below.push("Entered by mistake".into());
    } else if yes(&r["record"], "corrected") {
        below.push("Corrected".into());
    }
    if s(&r["record"], "collection") == "private" {
        below.push("Private".into());
    }
    let title = format!("{}: {}", s(r, "title"), s(r, "line"));
    let title = if s(r, "title") == s(r, "line") { s(r, "line") } else { &title };
    kit.go(title, &below.join("\n"), move |app| {
        app.go(Route::Entry { person: person.clone(), record: record.clone() });
    })
}
fn records<'a>(kit: &Kit<'a>, p: &Json, all: &[Json], with_time: bool) -> Vec<El<'a>> {
    all.iter().map(|r| shown(kit, p, r, with_time)).collect()
}
fn to(route: Route) -> impl Fn(&mut App) + Send + Sync + 'static {
    move |app| app.go(route.clone())
}
fn id(p: &Json) -> String {
    s(p, "id").into()
}

// ---- today ----

fn today<'a>(kit: &Kit<'a>, c: &Json) -> Made<'a> {
    let app = kit.app;
    let other = app.get("day").as_str().map(str::to_owned);
    let date = s(c, "date").to_owned();
    let step = |days: i64| {
        let date = date.clone();
        move |app: &mut App| {
            use jiff::ToSpan;
            let new = hl_core::time::date(&date).and_then(|d| d.checked_add(days.days()).ok()).map(|d| d.to_string());
            let new = new.filter(|d| *d != forms::now().0);
            app.set(&vec!["day".into()], json!(new));
            app.reload();
        }
    };
    let mut made = Made::new(&other.as_deref().map_or("Today".into(), day), notices(kit));
    if other.is_some() {
        made.actions.push(kit.small("Today", |app| {
            app.set(&vec!["day".into()], Json::Null);
            app.reload();
        }));
    }
    made.actions.push(kit.small_with(icon::LEFT, "Day before", step(-1)));
    made.actions.push(kit.small_to("Day after", icon::RIGHT, step(1)));
    if app.writable().next().is_some() {
        made.actions.push(kit.first(icon::ADD, "Log", to(Route::LogPerson)));
    }
    let start = |icon: char, title: &str, purpose: Purpose| {
        let people = purpose.people(app);
        let route = match people[..] {
            [] => return None,
            // With one person there is nobody to confuse them with.
            [only] => purpose.route(id(only)),
            _ => Route::PickPerson(purpose),
        };
        Some(kit.start(icon, title, to(route)))
    };
    let starts = [start(icon::CHAT, "Ask", Purpose::Chat), start(icon::DOCUMENT, "Add a document", Purpose::Document)];
    let starts: Vec<_> = starts.into_iter().flatten().collect();
    if !starts.is_empty() {
        made.body.insert(0, row(starts).spacing(8).into());
    }
    for one in list(c, "people") {
        let p = &one["person"];
        let mut rows = vec![kit.person(p, "", Some(run(to(Route::Person(id(p))))))];
        for r in list(one, "slots") {
            let slot = &r["slot"];
            let mut below: Vec<String> = vec![s(r, "dose").into()];
            if yes(slot, "regimen_conflict") {
                below.push("The plans contradict each other".into());
            }
            below.retain(|t| !t.is_empty());
            let (time, state) = (hour(s(slot, "local")), capital(s(r, "state")));
            let route = Route::SlotOf { person: id(p), slot: s(slot, "id").into(), date: date.clone() };
            let open = can_write(p) || !list(slot, "entries").is_empty();
            let open = open.then(|| run(to(route)));
            rows.push(kit.dose(&time, medicine(slot), &below.join("\n"), &state, open));
        }
        for r in list(one, "as_needed") {
            let plan = &r["plan"];
            let below = format!("When needed: {}\n{}", s(r, "dose"), counted(plan, other.as_deref()));
            let open = can_write(p) && !s(plan, "medicine").is_empty();
            let route = Route::Take {
                person: id(p),
                medicine: s(plan, "medicine").into(),
                regimen: Some(s(plan, "regimen").into()),
            };
            rows.push(kit.item(medicine(plan), &below, open.then(|| run(to(route)))));
        }
        if rows.len() == 1 {
            rows.push(kit.say("No doses are planned."));
        }
        made.body.push(kit.group("", rows, ""));
    }
    if list(c, "people").is_empty() {
        made.body.push(kit.plain("Who is this record for? Add yourself or someone you care for."));
        made.body.push(add_person(kit));
    }
    made
}
fn medicine(v: &Json) -> &str {
    v["medicine_name"].as_str().unwrap_or("Unknown medicine")
}
/// Two numbers next to each other, and no conclusion.
fn counted(plan: &Json, date: Option<&str>) -> String {
    let when = date.map_or("today".into(), |d| format!("on {}", day(d)));
    let most = plan["max_per_day"].as_str().map(|m| format!(". Prescribed at most: {m} a day")).unwrap_or_default();
    format!("Logged {when}: {}{most}", n(plan, "logged_today"))
}

fn notices<'a>(kit: &Kit<'a>) -> Vec<El<'a>> {
    let app = kit.app;
    let mut all = vec![];
    for p in app.list().iter().filter(|p| yes(p, "pending")) {
        let (yes_id, no_id) = (id(p), id(p));
        let refuse = kit.serious("Refuse", move |app| {
            let p = no_id.clone();
            app.write(move |h| Ok(h.leave(p)?), |_, ()| {});
        });
        let accept = kit.small("Accept", move |app| {
            let p = yes_id.clone();
            app.write(move |h| Ok(h.accept(p)?), |_, ()| {});
        });
        let words = "Everyone in it can see who the others are and who wrote what.";
        all.push(kit.group(
            "",
            vec![kit.item("Someone wants to share a record with you.", words, None), kit.foot(vec![refuse, accept])],
            "",
        ));
    }
    let mut rows = vec![];
    for one in list(&app.status, "problems") {
        let who = one["person"].as_str().and_then(|p| app.person(p)).map(|p| format!("{}: ", s(p, "name")));
        rows.push(kit.alarm(&sentence(&format!("{}{}", who.unwrap_or_default(), s(one, "text"))), ""));
    }
    for one in list(&app.people, "broken") {
        rows.push(kit.alarm(&sentence(s(one, "why")), ""));
    }
    for p in app.list() {
        if n(p, "conflicts") > 0 {
            let title = format!("{}: {} entries contradict each other", s(p, "name"), n(p, "conflicts"));
            rows.push(kit.go(&title, "Choose what is right", to(Route::Conflicts(id(p)))));
        }
        if yes(p, "damaged") {
            let title = format!("{}: part of the record is damaged, so something may be missing here.", s(p, "name"));
            rows.push(kit.alarm(&title, ""));
        }
    }
    if let Some(why) = &app.no_reminders {
        rows.push(kit.alarm("Reminders could not be planned", &why.text));
    }
    if app.silent {
        rows.push(kit.alarm("This computer shows no notifications of this app", "Look here for what is due."));
    }
    // Someone else may have logged a dose that is still "not logged" here.
    if let Some(why) = &app.sync_problem {
        let unsent = match n(&app.status, "unsent") {
            0 => String::new(),
            n => format!(", and {n} changes are only on this computer"),
        };
        rows.push(kit.item(&format!("What others wrote may be missing here{unsent}"), &why.text, None));
    }
    if !app.status.is_null() && !yes(&app.status, "backed_up") && !app.list().is_empty() {
        rows.push(kit.go("Not backed up", "If you lose this computer, the records are gone.", to(Route::Backup)));
    }
    if app.second {
        rows.push(kit.say("The app is open in another window. AI programs are answered there."));
    }
    if !rows.is_empty() {
        all.push(kit.group("", rows, ""));
    }
    all
}

/// One dose: what is logged already, then what to add.
fn slot_of<'a>(kit: &Kit<'a>, p: &Json, slot_id: &str, c: &Json) -> Made<'a> {
    let slot = &c["slot"];
    if slot.is_null() {
        return Made::new("Dose", vec![kit.note("This dose is no longer planned.")]);
    }
    let dose = s(c, "dose").to_owned();
    let mut rows = vec![kit.labelled("Medicine", medicine(slot)), kit.labelled("Planned", &moment(s(slot, "local")))];
    if !dose.is_empty() {
        rows.push(kit.labelled("Dose", &dose));
    }
    let mut body = vec![kit.group("", rows, "")];
    let entries = list(slot, "entries");
    let known: Vec<String> = entries.iter().map(|e| s(e, "id").to_owned()).collect();
    if !entries.is_empty() {
        let rows = entries.iter().enumerate().map(|(i, e)| {
            let part = |name: &str| list(c, name).get(i).and_then(Json::as_str).unwrap_or_default().to_owned();
            let what = match (yes(e, "taken"), part("amounts")) {
                (false, _) => "Skipped".into(),
                (true, a) if a.is_empty() => "Taken".into(),
                (true, a) => format!("Taken: {a}"),
            };
            let other = e["other_medicine"].as_str().map(|m| format!("Another medicine: {m}\n")).unwrap_or_default();
            let below = format!("{other}{} · {}", moment(s(e, "local")), part("authors"));
            kit.go(&what, &below, to(Route::Entry { person: id(p), record: s(e, "id").into() }))
        });
        body.push(kit.group("Logged already", rows.collect(), ""));
    }
    if !can_write(p) {
        return Made::new("Dose", body);
    }
    let (person, slot_id) = (id(p), slot_id.to_owned());
    if yes(kit.app.get_all(), "skips") {
        body.push(kit.fields("", vec![kit.line_of("reason", "Reason (optional)")], ""));
        let save = kit.main("Save as skipped", move |app| {
            let (p, slot, reason, known) = (person.clone(), slot_id.clone(), some(app.text("reason")), known.clone());
            app.write(move |h| Ok(h.skip(p, slot, reason, known)?), |app, _| app.back());
        });
        let back = kit.other("Back", |app| app.set(&vec!["skips".into()], json!(false)));
        body.push(row![save, back].spacing(4).wrap().into());
        return Made::new("Dose", body);
    }
    let mut rows = vec![kit.switch("differs", "Another amount than planned", "")];
    if yes(kit.app.get_all(), "differs") {
        rows.push(kit.line_of("amount", "Such as 25 mg"));
    }
    rows.extend(kit.other_time("Taken at another time"));
    body.push(kit.fields("", rows, ""));
    let medicine = s(slot, "medicine").to_owned();
    // The entries on this page go along. If there are more by now, the core refuses, and the page shows them.
    let title = if known.is_empty() { "Taken" } else { "Log one more dose" };
    let taken = kit.main(title, move |app| {
        let differs = yes(app.get_all(), "differs");
        let amount = some(app.text("amount")).filter(|_| differs);
        if differs && amount.is_none() {
            let text = "Or turn off “Another amount than planned”.";
            app.problem = Some(Problem::new("Write the amount", text));
            return;
        }
        if medicine.is_empty() {
            let text = "This plan points to a medicine that is not here yet.";
            app.problem = Some(Problem::new("Unknown medicine", text));
            return;
        }
        let (p, m, slot, dose) = (person.clone(), medicine.clone(), slot_id.clone(), some(dose.clone()));
        let (known, at) = (known.clone(), other_time(app));
        app.write(
            move |h| Ok(h.take(p, m, Some(slot), amount, dose, instant(h, at)?, None, known)?),
            |app, _| app.back(),
        );
    });
    let not = kit.other("Not taken", |app| app.set(&vec!["skips".into()], json!(true)));
    body.push(row![taken, not].spacing(4).wrap().into());
    Made::new("Dose", body)
}
fn some(text: String) -> Option<String> {
    Some(text).filter(|t| !t.is_empty())
}
fn other_time(app: &App) -> Option<String> {
    app.get("at").as_str().map(str::to_owned)
}
/// The time on the clock of this computer as an instant.
fn instant(h: &Health, local: Option<String>) -> Result<Option<String>> {
    let Some(local) = local else { return Ok(None) };
    Ok(Some(h.with(|core| core.moment_of(&local))?.instant))
}

/// A dose without a slot.
fn take<'a>(kit: &Kit<'a>, p: &Json, medicine_id: &str, c: &Json) -> Made<'a> {
    let row = &c["row"];
    let dose = s(row, "dose").to_owned();
    let name = row["plan"]["medicine_name"].as_str().or(c["name"].as_str()).unwrap_or("Unknown medicine");
    let mut rows = vec![kit.labelled("Medicine", name)];
    if !row.is_null() {
        rows.push(kit.say(&counted(&row["plan"], None)));
    }
    let label =
        if dose.is_empty() { "Amount, such as 25 mg".into() } else { format!("Amount: {dose}, or type another") };
    rows.push(kit.line_of("amount", &label));
    rows.extend(kit.other_time("Taken at another time"));
    rows.push(kit.line_of("note", "Note (optional)"));
    let (person, medicine) = (id(p), medicine_id.to_owned());
    let save = kit.main("Taken", move |app| {
        let (p, m, dose, at) = (person.clone(), medicine.clone(), some(dose.clone()), other_time(app));
        let (amount, note) = (some(app.text("amount")), some(app.text("note")));
        app.write(move |h| Ok(h.take(p, m, None, amount, dose, instant(h, at)?, note, vec![])?), |app, _| app.finish());
    });
    Made::new("Dose", vec![kit.fields("", rows, ""), save])
}

// ---- log ----

/// First whose record, then what. Nothing is chosen in advance, not even the person of last time.
fn log_person<'a>(kit: &Kit<'a>) -> Made<'a> {
    let all: Vec<&Json> = kit.app.writable().collect();
    if let [only] = all[..] {
        // With one person there is nobody to confuse them with. The name is there all the same.
        let mut made = log_kind(kit, only);
        made.body.insert(0, kit.note(format!("For {}", s(only, "name"))));
        return made;
    }
    let rows = all.iter().map(|p| kit.person(p, "", Some(run(to(Route::LogKind(id(p)))))));
    Made::new("For whom?", vec![kit.group("", rows.collect(), "")])
}
/// The page that follows takes the place of this one, so Back leads to where the person came from.
fn pick_person<'a>(kit: &Kit<'a>, purpose: Purpose) -> Made<'a> {
    let rows = purpose.people(kit.app).into_iter().map(|p| {
        let route = purpose.route(id(p));
        kit.person(p, "", Some(run(move |app| app.replace(route.clone()))))
    });
    Made::new("For whom?", vec![kit.group("", rows.collect(), "")])
}
fn log_kind<'a>(kit: &Kit<'a>, p: &Json) -> Made<'a> {
    let app = kit.app;
    let row = |f: &Json| kit.go(s(f, "title"), "", to(Route::form(s(p, "id"), s(f, "type"))));
    let mut rows = vec![kit.go("Dose", "", to(Route::LogDose(id(p))))];
    rows.extend(FIRST.iter().filter_map(|k| app.form(k)).filter(|f| can_add(p, f)).map(row));
    let mut body = vec![kit.group("", rows, "")];
    for g in list(&app.book, "groups") {
        let rest = list(g, "forms").iter().filter(|f| !FIRST.contains(&s(f, "type")) && can_add(p, f));
        let rest: Vec<_> = rest.map(row).collect();
        if !rest.is_empty() {
            body.push(kit.group(s(g, "title"), rest, ""));
        }
    }
    Made::new("What happened?", body)
}
fn log_dose<'a>(kit: &Kit<'a>, p: &Json, c: &Json) -> Made<'a> {
    let mut body = vec![];
    let open = |r: &&Json| matches!(s(&r["slot"], "state"), "upcoming" | "not_logged");
    let rows: Vec<_> = list(&c["today"], "slots")
        .iter()
        .filter(open)
        .map(|r| {
            let slot = &r["slot"];
            let route = Route::SlotOf { person: id(p), slot: s(slot, "id").into(), date: s(c, "date").into() };
            let open = run(move |app| {
                app.finish();
                app.go(route.clone());
            });
            kit.dose(&hour(s(slot, "local")), medicine(slot), s(r, "dose"), "", Some(open))
        })
        .collect();
    if !rows.is_empty() {
        body.push(kit.group("Planned today", rows, ""));
    }
    let mut rows: Vec<_> = list(c, "medicines")
        .iter()
        .map(|m| {
            let medicine = s(&m["record"], "id").to_owned();
            kit.go(s(m, "line"), "", to(Route::Take { person: id(p), medicine, regimen: None }))
        })
        .collect();
    if rows.is_empty() {
        rows.push(kit.say("Add the medicine first."));
    }
    body.push(kit.group("One time", rows, ""));
    Made::new("Dose", body)
}

fn form<'a>(
    kit: &Kit<'a>,
    p: &Json,
    kind: &str,
    link: Option<&(String, String)>,
    refs: &[String],
    correcting: Option<&String>,
    c: &Json,
) -> Made<'a> {
    let Some(f) = kit.app.form(kind) else {
        return Made::new("Entry", vec![kit.note("This cannot be changed here.")]);
    };
    let mut rows = vec![];
    for field in list(f, "fields") {
        // What the page before has set already is not asked again.
        if correcting.is_none() && link.is_some_and(|(name, _)| name == s(field, "name")) {
            continue;
        }
        rows.extend(kit.field(field, &vec!["data".into(), s(field, "name").into()], &c["records"]));
    }
    let note = "Only you and the people in this record can read it. It never appears in lists, on the emergency card or \
                in the chat unless you ask for it.";
    let mut body = vec![];
    if !rows.is_empty() || yes(f, "private") {
        body.push(kit.fields("", rows, if yes(f, "private") { note } else { "" }));
    }
    let last = match correcting {
        Some(_) => vec![kit.line_of("reason", "Why it changes (optional)")],
        None => kit.other_time("It was at another time"),
    };
    body.push(kit.fields("", last, ""));
    let (person, kind, refs, correcting) = (id(p), kind.to_owned(), refs.to_vec(), correcting.cloned());
    body.push(kit.main(&format!("Save for {}", s(p, "name")), move |app| {
        let data = json::pruned(app.get("data"));
        let data = if data.is_null() { json!({}) } else { data }.to_string();
        let person = person.clone();
        if let Some(record) = correcting.clone() {
            let (seen, reason) = (app.get("seen").to_string(), some(app.text("reason")));
            app.write(move |h| Ok(h.correct(person, record, seen, data, reason)?), |app, _| app.finish());
        } else {
            let (kind, refs, at, to) = (kind.clone(), refs.clone(), other_time(app), person.clone());
            let more = refs.clone();
            app.write(
                move |h| Ok(read(&h.add(person, kind, data, instant(h, at)?, refs)?)),
                move |app, saved| {
                    let record = s(&saved["record"], "id").to_owned();
                    app.replace(Route::Saved { person: to, record, refs: more });
                },
            );
        }
    }));
    Made::new(s(f, "title"), body)
}

/// What was saved and for whom, and what usually comes next.
fn saved<'a>(kit: &Kit<'a>, p: &Json, refs: &[String], c: &Json) -> Made<'a> {
    let (kind, record) = (s(&c["record"], "type"), s(&c["record"], "id").to_owned());
    let visit = if kind == "VisitResultRecorded" { vec![record.clone()] } else { refs.to_vec() };
    let is_medicine = kind == "MedicineDefined";
    // A visit leads to separate entries. Each of them leads back to the rest of the visit.
    let more: &[&str] = if is_medicine {
        &["RegimenStarted"]
    } else if !visit.is_empty() {
        &[
            "TestResultRecorded",
            "DiagnosisRecorded",
            "RecommendationRecorded",
            "TestOrdered",
            "MedicineDefined",
            "AppointmentPlanned",
        ]
    } else {
        &[]
    };
    let mut body =
        vec![kit.group("", vec![kit.say(&format!("Saved for {}", s(p, "name"))), shown(kit, p, c, true)], "")];
    let rows: Vec<_> = more
        .iter()
        .filter_map(|k| kit.app.form(k))
        .map(|f| {
            let link = is_medicine.then(|| ("medicine".to_owned(), record.clone()));
            let kind = s(f, "type").into();
            kit.go(
                s(f, "title"),
                "",
                to(Route::Form { person: id(p), kind, link, refs: visit.clone(), correcting: None }),
            )
        })
        .collect();
    if !rows.is_empty() {
        let title = if is_medicine { "When is it taken?" } else { "What else came out of the visit?" };
        body.push(kit.group(title, rows, ""));
    }
    body.push(kit.main("Done", App::finish));
    Made::new("Saved", body)
}

// ---- a person ----

fn add_person<'a>(kit: &Kit<'a>) -> El<'a> {
    let add = kit.lead(icon::ADD, "Add a person", "", |app| {
        let text = "The name is encrypted like everything else.";
        app.ask("Who is it?", text, "Add", false, Some(("Name", "")), |app, name| {
            app.write(move |h| Ok(h.add_person(name)?), |_, _| {});
        });
    });
    kit.group("", vec![add], "")
}
fn people<'a>(kit: &Kit<'a>) -> Made<'a> {
    let rows: Vec<_> = kit
        .app
        .list()
        .iter()
        .filter(|p| !yes(p, "pending"))
        .map(|p| {
            let members = list(p, "members").len();
            let below = if members > 1 { format!("Shared, {members} accounts") } else { String::new() };
            kit.person(p, &below, Some(run(to(Route::Person(id(p))))))
        })
        .collect();
    let mut body = vec![];
    if !rows.is_empty() {
        body.push(kit.group("", rows, ""));
    }
    body.push(add_person(kit));
    Made::new("People", body)
}

fn person<'a>(kit: &Kit<'a>, p: &Json, c: &Json) -> Made<'a> {
    let mut body = vec![];
    if n(p, "conflicts") > 0 {
        let title = format!("{} entries contradict each other", n(p, "conflicts"));
        body.push(kit.group("", vec![kit.go(&title, "Choose what is right", to(Route::Conflicts(id(p))))], ""));
    }
    let next = list(c, "appointments").iter().find(|a| s(a, "status") == "planned");
    let next = next.and_then(|a| list(a, "starts").first()).map(|m| moment(s(m, "local"))).unwrap_or_default();
    // "None known" and "nobody has said" are sentences of the core. For the rest, how many there are.
    let allergies = match list(&c["allergies"], "records").len() {
        count if s(&c["allergies"], "headline") == "Allergies" => format!("{count} written down"),
        _ => s(&c["allergies"], "headline").to_owned(),
    };
    body.push(kit.group(
        "",
        vec![
            kit.lead(icon::ALLERGY, "Allergies", &allergies, to(Route::Allergies(id(p)))),
            kit.lead(icon::MEDICINE, "Medicines", "", to(Route::Medicines(id(p)))),
            kit.lead(icon::APPOINTMENT, "Appointments", &next, to(Route::Appointments(id(p)))),
            kit.lead(icon::TIMELINE, "Timeline", "", to(Route::Timeline(id(p)))),
            kit.lead(icon::CHARTS, "Charts", "", to(Route::Charts(id(p)))),
            kit.lead(icon::CHAT, "Chat", "", to(Route::Chat(id(p)))),
        ],
        "",
    ));
    let open = &c["open"];
    for (title, name) in [
        ("Symptoms that go on", "symptoms"),
        ("Diagnoses", "diagnoses"),
        ("Still to do", "recommendations"),
        ("Implants", "implants"),
    ] {
        if !list(open, name).is_empty() {
            body.push(kit.group(title, records(kit, p, list(open, name), false), ""));
        }
    }
    if !list(c, "latest").is_empty() {
        body.push(kit.group("Latest entries", records(kit, p, list(c, "latest"), true), ""));
    }
    body.push(kit.group(
        "",
        vec![
            kit.lead(icon::CARD, "Emergency card", "", to(Route::Card(id(p)))),
            kit.lead(icon::SHARE, "Sharing", "", to(Route::Sharing(id(p)))),
            kit.lead(icon::EXPORT, "Export", "", to(Route::Export(id(p)))),
        ],
        "",
    ));
    let mut made = Made::new(s(p, "name"), body);
    if can_write(p) {
        made.actions.push(kit.first(icon::ADD, "Add", to(Route::LogKind(id(p)))));
    }
    made
}

fn allergies<'a>(kit: &Kit<'a>, p: &Json, c: &Json) -> Made<'a> {
    let unsaid = s(c, "state") == "not_recorded";
    // Always one of three statements. An empty list would look like "none".
    let mut rows = vec![kit.say(s(c, "headline"))];
    rows.extend(records(kit, p, list(c, "records"), false));
    let note = "Nobody has written down yet whether there are allergies. That does not mean that there are none.";
    let mut body = vec![kit.group("", rows, if unsaid { note } else { "" })];
    if can_write(p) {
        let mut rows = vec![kit.lead(icon::ADD, "Add an allergy", "", to(Route::form(s(p, "id"), "AllergyRecorded")))];
        if unsaid {
            let (person, name) = (id(p), s(p, "name").to_owned());
            rows.push(kit.go("There are no known allergies", "", move |app| {
                let person = person.clone();
                let title = format!("Write down for {name} that no allergies are known?");
                app.ask(&title, "", "No known allergies", false, None, move |app, _| {
                    let p = person.clone();
                    app.write(move |h| Ok(h.add(p, "NoKnownAllergies".into(), "{}".into(), None, vec![])?), |_, _| {});
                });
            }));
        }
        body.push(kit.group("", rows, ""));
    }
    Made::new("Allergies", body)
}

fn appointments<'a>(kit: &Kit<'a>, p: &Json, c: &Json) -> Made<'a> {
    let mut body = vec![];
    for (title, planned) in [("Planned", true), ("Before", false)] {
        let rows: Vec<_> = list(c, "appointments")
            .iter()
            .filter(|a| (s(a, "status") == "planned") == planned)
            .map(|a| {
                let starts: Vec<String> = list(a, "starts").iter().map(|m| moment(s(m, "local"))).collect();
                let data = &a["appointment"]["data"];
                let mut below = vec![];
                if starts.len() > 1 {
                    below.push("Moved to different times on different devices".to_owned());
                }
                let what: Vec<&str> =
                    [s(&data["clinician"], "name"), s(data, "purpose")].into_iter().filter(|t| !t.is_empty()).collect();
                if !what.is_empty() {
                    below.push(what.join(", "));
                }
                if !planned {
                    below.push(sentence(&s(a, "status").replace('_', " ")));
                }
                let route = Route::Entry { person: id(p), record: s(&a["appointment"], "id").into() };
                kit.go(&starts.join(" or "), &below.join("\n"), to(route))
            })
            .collect();
        if !rows.is_empty() {
            body.push(kit.group(title, rows, ""));
        }
    }
    if body.is_empty() {
        body.push(kit.note("Nothing is planned."));
    }
    if can_write(p) {
        let add = kit.lead(icon::ADD, "Add an appointment", "", to(Route::form(s(p, "id"), "AppointmentPlanned")));
        body.push(kit.group("", vec![add], ""));
    }
    Made::new("Appointments", body)
}

fn timeline<'a>(kit: &Kit<'a>, p: &Json, c: &Json) -> Made<'a> {
    let forms = list(&kit.app.book, "groups").iter().flat_map(|g| list(g, "forms"));
    let mut kinds = vec![("", "Everything"), ("DoseTaken", "Dose"), ("AccessLogged", "What programs read")];
    kinds.extend(forms.map(|f| (s(f, "type"), s(f, "title"))));
    let mut body = vec![kit.fields(
        "",
        vec![kit.choice_of("type", "Kind", &kinds), kit.switch("private", "Show private entries", "")],
        "",
    )];
    if list(c, "records").is_empty() {
        body.push(kit.note("Nothing is written down here yet."));
    } else {
        body.push(kit.group("", records(kit, p, list(c, "records"), true), ""));
    }
    if yes(c, "more") {
        body.push(kit.other("Show older entries", |app| {
            let more = app.get("limit").as_u64().unwrap_or(100) + 200;
            app.set(&vec!["limit".into()], json!(more));
            app.reload();
        }));
    }
    Made::new("Timeline", body)
}

fn entry<'a>(kit: &Kit<'a>, p: &Json, record: &str, c: &Json) -> Made<'a> {
    let r = &c["shown"];
    if r.is_null() {
        return Made::new("Entry", vec![kit.note("This entry is not here.")]);
    }
    let kind = s(&r["record"], "type");
    let versions = list(r, "fields");
    let conflict = versions.len() > 1;
    let mut body = vec![];
    if conflict {
        let title = "This was corrected in different ways. Choose what is right.";
        body.push(kit.group("", vec![kit.go(title, "", to(Route::Conflicts(id(p))))], ""));
    }
    if yes(&r["record"], "retracted") {
        body.push(kit.group("", vec![kit.say("Entered by mistake. It no longer counts.")], ""));
    }
    for (i, fields) in versions.iter().enumerate() {
        let title = if conflict { format!("Version {}", i + 1) } else { s(r, "title").into() };
        let fields = fields.as_array().map_or(&[][..], Vec::as_slice);
        let mut rows: Vec<_> = fields.iter().map(|f| kit.labelled(s(f, "name"), s(f, "value"))).collect();
        if rows.is_empty() {
            rows.push(kit.say(s(r, "line")));
        }
        body.push(kit.group(&title, rows, ""));
    }
    let mut rows = vec![kit.labelled("When", s(r, "when")), kit.labelled("Written by", s(r, "author"))];
    if s(&r["record"], "collection") == "private" {
        rows.push(kit.say("Private"));
    }
    body.push(kit.group("", rows, ""));
    let here = |route: fn(String, String) -> Route| to(route(id(p), record.to_owned()));
    if kind == "AttachmentAdded" {
        let open = kit.go("Open the file", "", here(|person, record| Route::File { person, record }));
        let mut rows = vec![open];
        let mut note = "";
        if can_write(p) && !yes(&r["record"], "retracted") {
            let suggest = here(|person, record| Route::Suggest { person, record });
            rows.push(kit.go("Suggest entries from it", "", suggest));
            note = "Its text is read on this computer. You see it before anything is sent to the chat.";
        }
        body.push(kit.group("", rows, note));
    }
    if can_write(p) && !yes(&r["record"], "retracted") {
        let mut rows = vec![];
        // What can follow an entry of this kind: a plan ends, a symptom is over, an appointment moves.
        for f in list(&kit.app.book, "actions").iter().filter(|f| s(f, "type") != "DoseTaken") {
            let field = list(f, "fields")
                .iter()
                .find(|x| s(x, "kind") == "record" && yes(x, "required") && strings(x, "types") == [kind.to_owned()]);
            if let Some(field) = field {
                let link = Some((s(field, "name").to_owned(), record.to_owned()));
                let kind = s(f, "type").into();
                rows.push(kit.go(
                    s(f, "title"),
                    "",
                    to(Route::Form { person: id(p), kind, link, refs: vec![], correcting: None }),
                ));
            }
        }
        rows.push(kit.go("Add a file", "", here(|person, record| Route::Attach { person, record: Some(record) })));
        if !conflict && kit.app.form(kind).is_some() {
            let (kind, correcting) = (kind.into(), Some(record.to_owned()));
            rows.push(kit.go(
                "Correct",
                "",
                to(Route::Form { person: id(p), kind, link: None, refs: vec![], correcting }),
            ));
        }
        let (person, record) = (id(p), record.to_owned());
        rows.push(kit.go("Entered by mistake", "", move |app| {
            let (person, record) = (person.clone(), record.clone());
            let text = "It no longer counts, but stays in the history.";
            let field = Some(("Reason (optional)", ""));
            app.ask("Mark this as entered by mistake?", text, "Mark as a mistake", true, field, move |app, reason| {
                let (person, record) = (person.clone(), record.clone());
                app.write(move |h| Ok(h.retract(person, record, some(reason))?), |_, ()| {});
            });
        }));
        body.push(kit.group("", rows, ""));
    }
    if list(c, "history").len() > 1 {
        body.push(kit.group("History", records(kit, p, list(c, "history"), true), ""));
    }
    Made::new("Entry", body)
}

// ---- files ----

/// Only in memory: nothing readable is written to the disk.
fn picture(data: &[u8]) -> Option<image::Handle> {
    let img = decode(data)?.into_rgba8();
    Some(image::Handle::from_rgba(img.width(), img.height(), img.into_raw()))
}
pub fn decode(data: &[u8]) -> Option<::image::DynamicImage> {
    use ::image::{DynamicImage, ImageDecoder, ImageReader, Limits};
    let mut reader = ImageReader::new(std::io::Cursor::new(data)).with_guessed_format().ok()?;
    let mut limits = Limits::default();
    // A small file can say that it is a huge picture.
    limits.max_image_width = Some(20_000);
    limits.max_image_height = Some(20_000);
    limits.max_alloc = Some(400_000_000);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().ok()?;
    let turned = decoder.orientation().ok()?;
    let mut img = DynamicImage::from_decoder(decoder).ok()?;
    img.apply_orientation(turned);
    // More than any screen has, and what every graphics card can draw.
    Some(if img.width().max(img.height()) > 4000 { img.thumbnail(4000, 4000) } else { img })
}
/// Pictures are drawn again, which leaves out where and when they were taken.
pub fn prepare(name: &str, data: Zeroizing<Vec<u8>>) -> Result<(String, String, Zeroizing<Vec<u8>>)> {
    if data.len() > MOST_BYTES {
        return Err(Problem::new("The file is too large", "Files can have at most 25 MB."));
    }
    if data.starts_with(b"%PDF-") {
        return Ok((name.into(), "application/pdf".into(), data));
    }
    let wrong = || Problem::new("This kind of file does not work", "Choose a PDF, or a picture as JPEG or PNG.");
    let img = decode(&data).ok_or_else(wrong)?.into_rgb8();
    let mut out = Zeroizing::new(Vec::new());
    let coder = ::image::codecs::jpeg::JpegEncoder::new_with_quality(&mut *out, 88);
    img.write_with_encoder(coder).map_err(|_| wrong())?;
    let stem = File::new(name).file_stem().map_or("picture".into(), |s| s.to_string_lossy().into_owned());
    Ok((format!("{stem}.jpg"), "image/jpeg".into(), out))
}
fn load_file(path: &File) -> Result<Zeroizing<Vec<u8>>> {
    use std::io::Read;
    let failed = |_| Problem::new("The file cannot be read", "Please choose it again.");
    let mut out = Zeroizing::new(vec![]);
    // Backups can be larger than attachments, but not endless.
    std::fs::File::open(path).map_err(failed)?.take(2_000_000_000).read_to_end(&mut out).map_err(failed)?;
    Ok(out)
}
fn save_new(path: &File, data: &[u8]) -> Result<()> {
    hl_core::save_new_file(path, data).map_err(|_| {
        Problem::new("The file could not be written", "Choose a new name or another place. No file is replaced.")
    })
}

fn file<'a>(kit: &Kit<'a>, page: &'a Page, p: &Json, record: &str) -> Made<'a> {
    let (person, record) = (id(p), record.to_owned());
    let mut body = vec![];
    match &page.picture {
        Some(handle) => body.push(image(handle.clone()).width(iced::Fill).into()),
        None if yes(&page.inputs, "loaded") => body.push(kit.note("This file cannot be shown here.")),
        None => body.push(kit.note("One moment …")),
    }
    body.push(kit.other("Save a readable copy", move |app| {
        let (person, record) = (person.clone(), record.clone());
        let text = "The copy is not encrypted. Anyone who gets it can read it.";
        app.ask("Save a readable copy?", text, "Save without encryption", false, None, move |app, _| {
            let (person, record) = (person.clone(), record.clone());
            let then = move |app: &mut App, path: std::path::PathBuf| {
                app.with(move |h| save_new(&path, &Zeroizing::new(h.file(person, record)?)), said);
            };
            app.effect(Effect::SaveFile("Save a readable copy", "file", Box::new(then)));
        });
    }));
    Made::new("File", body)
}
/// Only a failure has something to say.
fn said(app: &mut App, done: Result<()>) {
    if let Err(p) = done {
        app.problem = Some(p);
    }
}
fn attach<'a>(kit: &Kit<'a>, p: &Json, record: Option<&str>) -> Made<'a> {
    let heading = if record.is_some() { "Add a file" } else { "Add a document" };
    let (person, record) = (id(p), record.map(str::to_owned));
    let title = format!("Choose a file for {}", s(p, "name"));
    let choose = kit.main(&title, move |app| {
        let (person, record) = (person.clone(), record.clone());
        let (owner, alone) = (person.clone(), record.is_none());
        let then = move |app: &mut App, path: std::path::PathBuf| {
            app.write(
                move |h| {
                    let name = path.file_name().map_or("file".into(), |n| n.to_string_lossy().into_owned());
                    let (name, kind, data) = prepare(&name, load_file(&path)?)?;
                    Ok(h.attach(person, name, kind, data.to_vec(), record)?)
                },
                move |app, saved| match alone {
                    true => {
                        app.replace(Route::Entry { person: owner, record: s(&read(&saved)["record"], "id").into() })
                    }
                    false => app.back(),
                },
            );
        };
        app.effect(Effect::OpenFile("Choose a file", &["pdf", "jpg", "jpeg", "png"], Box::new(then)));
    });
    let note = "A PDF or a picture. It is saved at once, encrypted like everything else. Pictures are saved without the place and time at which they were taken.";
    Made::new(heading, vec![choose, kit.note(note)])
}
fn export<'a>(kit: &Kit<'a>, p: &Json) -> Made<'a> {
    let formats = [("json", "Everything (JSON)"), ("fhir", "For clinics (FHIR R4)")];
    let mut rows = vec![kit.choice_of("format", "Format", &formats)];
    if kit.app.get("format") == "json" {
        rows.push(kit.switch("private", "With private entries", ""));
    }
    let (person, name) = (id(p), s(p, "name").to_owned());
    let go = kit.main("Export", move |app| {
        let person = person.clone();
        let title = format!("Make a readable file with the record of {name}?");
        let text = "Anyone who gets the file can read it.";
        app.ask(&title, text, "Export without encryption", false, None, move |app, _| {
            let format = app.text("format");
            let (person, private) = (person.clone(), app.get("private") == &json!(true) && format == "json");
            let then = move |app: &mut App, path: std::path::PathBuf| {
                app.with(move |h| save_new(&path, Zeroizing::new(h.export(person, format, private)?).as_bytes()), said);
            };
            app.effect(Effect::SaveFile("Export", "record.json", Box::new(then)));
        });
    });
    let note = kit.note("The file is not encrypted. Whoever gets it can read it.");
    Made::new("Export", vec![kit.fields("", rows, ""), go, note])
}

// ---- medicines and contradictions ----

fn medicines<'a>(kit: &Kit<'a>, p: &Json, c: &Json) -> Made<'a> {
    let plans = |current: bool| -> Vec<El<'a>> {
        list(c, "plans").iter().filter(|one| yes(one, "current") == current).map(|one| plan_row(kit, p, one)).collect()
    };
    let (mut now, before) = (plans(true), plans(false));
    if now.is_empty() {
        now.push(kit.say("No plan is written down."));
    }
    let mut body = vec![kit.group("Taken now", now, "")];
    if !before.is_empty() {
        body.push(kit.group("Before", before, ""));
    }
    let planned: Vec<&str> = list(c, "plans").iter().map(|one| s(&one["plan"], "medicine")).collect();
    let rest = list(c, "medicines").iter().filter(|m| !planned.contains(&s(&m["record"], "id")));
    let rest: Vec<_> = rest.map(|m| shown(kit, p, m, false)).collect();
    if !rest.is_empty() {
        body.push(kit.group("Without a plan", rest, ""));
    }
    if can_write(p) {
        let mut rows = vec![kit.lead(icon::ADD, "Add a medicine", "", to(Route::form(s(p, "id"), "MedicineDefined")))];
        if !list(c, "medicines").is_empty() {
            rows.push(kit.lead(icon::ADD, "Start a plan", "", to(Route::form(s(p, "id"), "RegimenStarted"))));
        }
        body.push(kit.group("", rows, ""));
    }
    Made::new("Medicines", body)
}
fn plan_row<'a>(kit: &Kit<'a>, p: &Json, one: &Json) -> El<'a> {
    let words = list(one, "words");
    let now = one["now"].as_u64().map(|n| n as usize);
    let below = match now.and_then(|n| words.get(n)).or(words.first()) {
        _ if !one["plan"]["conflict"].is_null() => "The plans contradict each other".into(),
        None => String::new(),
        Some(w) if yes(w, "stopped") => format!("Stopped on {}", day(s(w, "from"))),
        Some(w) => {
            let begins = if now.is_none() { format!("From {}: ", day(s(w, "from"))) } else { String::new() };
            let next = words.get(now.unwrap_or(0) + 1).map(|w| {
                let what = if yes(w, "stopped") { "stopped" } else { s(w, "dose") };
                format!("\nFrom {}: {what}", day(s(w, "from")))
            });
            format!("{begins}{}, {}{}", s(w, "dose"), s(w, "schedule"), next.unwrap_or_default())
        }
    };
    let route = Route::Plan { person: id(p), plan: s(&one["plan"], "id").into() };
    kit.go(medicine(&one["plan"]), &below, to(route))
}
fn plan_of<'a>(kit: &Kit<'a>, p: &Json, plan: &str, c: &Json) -> Made<'a> {
    let one = &c["plan"];
    if one.is_null() {
        return Made::new("Plan", vec![kit.note("This plan is gone.")]);
    }
    let mut body = vec![];
    if !one["plan"]["conflict"].is_null() {
        let title = "The plans contradict each other. Choose what is right.";
        body.push(kit.group("", vec![kit.go(title, "", to(Route::Conflicts(id(p))))], ""));
    }
    for w in list(one, "words").iter().rev() {
        let mut rows = vec![kit.labelled("From", &day(s(w, "from")))];
        if yes(w, "stopped") {
            rows.push(kit.say("Stopped"));
        } else {
            rows.push(kit.labelled("Dose", s(w, "dose")));
            rows.push(kit.labelled("When", s(w, "schedule")));
            if let Some(last) = w["until"].as_str() {
                rows.push(kit.labelled("Last day", &day(last)));
            }
        }
        if let Some(why) = w["reason"].as_str() {
            rows.push(kit.labelled("Reason", why));
        }
        body.push(kit.group(medicine(&one["plan"]), rows, ""));
    }
    let current = yes(one, "current");
    if can_write(p) && current {
        let act = |kind: &str| {
            let link = Some(("regimen".to_owned(), plan.to_owned()));
            to(Route::Form { person: id(p), kind: kind.into(), link, refs: vec![], correcting: None })
        };
        let rows = vec![
            kit.go("Change the dose or the times", "", act("RegimenChanged")),
            kit.go("End this plan", "", act("RegimenStopped")),
        ];
        body.push(kit.group("", rows, ""));
    }
    if current && list(p, "members").len() > 1 && !s(&kit.app.status, "server").is_empty() {
        body.push(alerts(kit, p, plan, &c["alert"]));
    }
    let entry = Route::Entry { person: id(p), record: plan.into() };
    body.push(kit.group("", vec![kit.go("The entry itself", "", to(entry))], ""));
    Made::new("Plan", body)
}
/// "Tell them if this is not logged in time." Off unless someone turns it on for this plan.
fn alerts<'a>(kit: &Kit<'a>, p: &Json, plan: &str, alert: &Json) -> El<'a> {
    let accounts = strings(alert, "accounts");
    let minutes = alert["grace_minutes"].as_u64().unwrap_or(hl_core::DEFAULT_GRACE_MINUTES.into()) as u32;
    let (person, plan) = (id(p), plan.to_owned());
    let save = move |app: &mut App, minutes: u32, accounts: Vec<String>| {
        let (person, plan) = (person.clone(), plan.clone());
        app.write(move |h| Ok(h.set_alert(person, plan, minutes, accounts)?), |_, ()| {});
    };
    let mut rows = vec![];
    for m in list(p, "members") {
        let account = s(m, "account").to_owned();
        let on = accounts.contains(&account);
        let name = if yes(m, "me") { "Me".into() } else { kit.app.name(&account) };
        let below = if yes(m, "me") { "It arrives on your phone, not on this computer." } else { "" };
        let mut new: Vec<String> = accounts.iter().filter(|a| **a != account).cloned().collect();
        if !on {
            new.push(account);
            new.sort();
        }
        let save = save.clone();
        rows.push(kit.toggle(&name, below, on, Some(run(move |app| save(app, minutes, new.clone())))));
    }
    if !accounts.is_empty() {
        let mut all = vec![5, 15, 30, 60, 120, 240, 480, 720, minutes];
        all.sort_unstable();
        all.dedup();
        let options: Vec<_> = all.iter().map(|m| (m.to_string(), format!("{m} minutes"))).collect();
        rows.push(kit.choice("How long after the time", &minutes.to_string(), &options, "", move |app, v| {
            save(app, v.parse().unwrap_or(minutes), accounts.clone());
        }));
    }
    let note = format!(
        "It can also mean that the phone of {} is offline. Our server learns only that some reminder of yours was due, not \
         whose or for what.",
        s(p, "name")
    );
    kit.group("Tell them when a dose is not logged", rows, &note)
}

fn conflicts<'a>(kit: &Kit<'a>, p: &Json, c: &Json) -> Made<'a> {
    let mut body = vec![];
    for one in list(c, "conflicts") {
        let ids: Vec<String> = list(one, "choices").iter().map(|r| s(&r["record"], "id").to_owned()).collect();
        let resolve = |keep: Vec<String>| {
            let (person, ids) = (id(p), ids.clone());
            move |app: &mut App| {
                let (person, ids, keep) = (person.clone(), ids.clone(), keep.clone());
                app.write(move |h| Ok(h.resolve(person, ids, keep)?), |_, ()| {});
            }
        };
        let mut rows = vec![];
        for r in list(one, "choices") {
            rows.push(shown(kit, p, r, true));
            if can_edit(p) {
                rows.push(kit.foot(vec![kit.small("This one is right", resolve(vec![s(&r["record"], "id").into()]))]));
            }
        }
        if can_edit(p) {
            rows.push(kit.foot(vec![kit.small("All of them are right", resolve(ids.clone()))]));
        }
        let note = "They were written on different devices at the same time. We do not choose for you.";
        body.push(kit.group("", rows, note));
    }
    if body.is_empty() {
        body.push(kit.note("Nothing contradicts itself."));
    }
    Made::new("Contradictions", body)
}

fn emergency_card<'a>(kit: &Kit<'a>, c: &Json) -> Made<'a> {
    let mut body = vec![];
    for (section, title) in [
        ("allergies", "Allergies"),
        ("medicines", "Current medicines"),
        ("diagnoses", "Diagnoses"),
        ("implants", "Implants"),
        ("details", "Blood type"),
        ("contacts", "Emergency contacts"),
    ] {
        let rows: Vec<_> =
            list(c, "lines").iter().filter(|l| s(l, "section") == section).map(|l| kit.say(s(l, "text"))).collect();
        if !rows.is_empty() {
            body.push(kit.group(title, rows, ""));
        }
    }
    body.push(kit.note(
        "Private entries are not on it. To have the card on a lock screen, pick its lines in the app on your phone.",
    ));
    Made::new("Emergency card", body)
}

// ---- chat, and what AI programs ask for ----

fn chat<'a>(kit: &Kit<'a>, page: &'a Page, p: &Json) -> Made<'a> {
    let app = kit.app;
    if !app.settings.chat {
        return consent(kit);
    }
    let Some(talk) = &page.talk else { return Made::new("Chat", vec![]) };
    // Always here, not only when a program thinks that it is needed.
    let emergency = "In an emergency, call your local emergency number. This chat gives no medical advice.";
    let mut body = vec![kit.group("", vec![kit.alarm(emergency, "")], "")];
    if talk.lines.is_empty() && talk.sending.is_none() && matches!(page.route, Route::Chat(_)) {
        body.push(kit.note(format!(
            "Ask what is written down for {}, or say what to log. Everything new is shown to you first, and only you save it.",
            s(p, "name")
        )));
    }
    for line in &talk.shared {
        body.push(kit.note(format!("This chat may read the private entry “{line}”.")));
    }
    for line in &talk.lines {
        body.push(bubble(kit, line.from_user, &line.text));
        for c in line.cards.iter().filter_map(|c| talk.card(c)) {
            body.push(card(kit, c, CardPlace::Talk));
        }
    }
    if let Some(text) = &talk.sending {
        body.push(bubble(kit, true, text));
        body.push(kit.note("Waiting for the answer …"));
    }
    if talk.reading {
        body.push(kit.note("Reading the text on this computer …"));
    }
    if let Some(paper) = &talk.paper {
        body.extend(paper_of(kit, paper, s(p, "name")));
    }
    if let Some(why) = &talk.problem {
        body.push(kit.group("", vec![kit.alarm(&why.title, &why.text)], ""));
    }
    let line = kit.line_alone(
        "message",
        "Message",
        "",
        app.get("message").as_str().unwrap_or_default(),
        |t| crate::kit::set_text(&vec!["message".into()], t),
        Some(run(App::say)),
    );
    let button = if talk.sending.is_some() { kit.other("Stop", App::stop) } else { kit.main("Send", App::say) };
    let mut made = Made::new("Chat", body);
    made.actions = vec![
        kit.small("Add a private entry", to(Route::PickPrivate(id(p)))),
        kit.small("Kept chats", to(Route::OldChats(id(p)))),
    ];
    made.bottom = Some(
        row![container(line).width(iced::Fill).padding(iced::Padding::from([3, 6]).left(3)), button]
            .align_y(iced::Alignment::End)
            .into(),
    );
    made
}
/// Everything that would be sent, before it is.
fn paper_of<'a>(kit: &Kit<'a>, paper: &Paper, name: &str) -> Vec<El<'a>> {
    if paper.content.text.is_empty() {
        let text = format!("No text was found in “{}”. A sharper picture can help.", paper.name);
        return vec![kit.group("", vec![kit.say(&text)], "")];
    }
    let what =
        "Only the text below is sent, and only when you click the button. The file itself is not sent to the chat.";
    let mut out = vec![
        kit.group("", vec![kit.say(what)], ""),
        kit.main(&format!("Suggest entries for {name}"), App::suggest),
        kit.note("Is this the right person? You check every suggestion, and only you save it."),
    ];
    if paper.content.left > 0 {
        let text = format!("The document is long. Its last {} pages were not read.", paper.content.left);
        out.push(kit.group("", vec![kit.alarm(&text, "")], ""));
    }
    out.push(kit.group(&format!("Text of “{}”", paper.name), vec![kit.say(&paper.content.text)], ""));
    out
}
fn consent<'a>(kit: &Kit<'a>) -> Made<'a> {
    let all = |rows: &[&str]| rows.iter().map(|t| kit.say(t)).collect::<Vec<_>>();
    Made::new(
        "Chat",
        vec![
            kit.group("", all(&["Ask about a record, or say what to log. The chat proposes entries, and only you save them."]), ""),
            kit.group("Who can read it", all(&[
                "When you use the built-in chat, the records it needs are decrypted inside a verified enclave run by Tinfoil.",
                "Our server passes the messages on and cannot read them. This computer checks the enclave before anything is sent. If the check fails, the chat stops.",
            ]), ""),
            kit.group("What it leaves out", all(&[
                "Private entries stay out, unless you add one to a chat.",
                "It gives no medical advice: nothing about doses, interactions, diagnoses or what a result means. It can make mistakes, so check what matters in the record itself.",
            ]), ""),
            kit.main("Turn on the chat", |app| app.save_settings(Settings { chat: true, ..app.settings })),
        ],
    )
}
fn bubble<'a>(kit: &Kit<'a>, from_user: bool, text: &str) -> El<'a> {
    let look = kit.look;
    let (fill, words, side) = if from_user {
        (look.tint, look.on_tint, iced::Alignment::End)
    } else {
        (look.card, look.text, iced::Alignment::Start)
    };
    let who = if from_user { "You" } else { "Chat" };
    let inside =
        container(kit.words(text, 15.0, words)).max_width(560).padding([10, 14]).style(move |_| container::Style {
            background: Some(fill.into()),
            border: iced::Border { color: if from_user { fill } else { look.line }, width: 1.0, radius: 14.0.into() },
            ..container::Style::default()
        });
    column![kit.note(who), container(inside).padding([0, 3])].spacing(5).width(iced::Fill).align_x(side).into()
}

/// Everything that would be saved, and for whom.
fn card<'a>(kit: &Kit<'a>, c: &Json, place: CardPlace) -> El<'a> {
    let (card, kind, name) = (id(c), s(c, "type"), s(c, "person_name"));
    let mut rows: Vec<_> = list(c, "fields").iter().map(|f| kit.labelled(s(f, "name"), s(f, "value"))).collect();
    rows.push(kit.labelled("When", c["when"].as_str().unwrap_or("Now")));
    if yes(c, "private") {
        rows.push(kit.say("It will be a private entry"));
    }
    if s(c, "state") == "open" {
        rows.extend(strings(c, "notes").iter().map(|t| kit.alarm(t, "")));
        let one = card.clone();
        let mut last =
            vec![kit.first(icon::DONE, &format!("Save for {name}"), move |app| save_card(app, place, one.clone()))];
        if kit.app.form(kind).is_some() {
            let route = Route::CardForm { person: s(c, "person").into(), card: c.clone(), place };
            last.push(kit.small("Change", to(route)));
        }
        last.push(kit.serious("Do not save", move |app| {
            let card = card.clone();
            match place {
                CardPlace::Talk => app.in_talk(move |t| t.put_away(card), |_| {}),
                CardPlace::Desk => app.at_desk(move |d, core| d.put_away(core, &card), |_, ()| {}),
            }
        }));
        rows.push(kit.foot(last));
    } else {
        rows.push(kit.say(if s(c, "state") == "saved" { "Saved" } else { "Not saved" }));
    }
    kit.group(&format!("{} for {name}", s(c, "title")), rows, "")
}
/// If something was logged since, the card says what before the next try.
fn save_card(app: &mut App, place: CardPlace, card: String) {
    match place {
        CardPlace::Talk => app.in_talk(
            move |t| {
                t.save(card.clone()).inspect_err(|_| {
                    let _ = t.look_again(card);
                })
            },
            |_| {},
        ),
        CardPlace::Desk => app.at_desk(
            move |d, core| match d.save(core, &card) {
                Ok(_) => Ok(()),
                Err(e) => {
                    let _ = d.look_again(core, &card);
                    Err(e)
                }
            },
            |_, ()| {},
        ),
    }
}
fn card_form<'a>(kit: &Kit<'a>, card: &Json, place: CardPlace, c: &Json) -> Made<'a> {
    let Some(f) = kit.app.form(s(card, "type")) else { return Made::new("Entry", vec![]) };
    let mut rows = vec![];
    for field in list(f, "fields") {
        rows.extend(kit.field(field, &vec!["data".into(), s(field, "name").into()], &c["records"]));
    }
    let time = if card["when"].is_null() { "It was at another time" } else { "Change the time" };
    let card = id(card);
    let done = kit.main("Done", move |app| {
        let data = json::pruned(app.get("data"));
        let data = if data.is_null() { json!({}) } else { data };
        let (card, at) = (card.clone(), other_time(app));
        match place {
            CardPlace::Desk => {
                app.at_desk(move |d, core| d.edit(core, &card, data, at.as_deref()), |app, ()| app.back())
            }
            CardPlace::Talk => {
                // The chat takes an instant, which only the core can make from a time on this clock.
                app.with(
                    move |h| Ok((instant(h, at)?, data)),
                    move |app, made| match made {
                        Ok((at, data)) => app.in_talk(move |t| t.edit(card, data.to_string(), at), App::back),
                        Err(p) => app.problem = Some(p),
                    },
                );
            }
        }
    });
    let body = vec![
        kit.fields("", rows, ""),
        kit.fields("", kit.other_time(time), ""),
        done,
        kit.note("Nothing is saved yet."),
    ];
    Made::new(s(f, "title"), body)
}
fn pick_private<'a>(kit: &Kit<'a>, c: &Json) -> Made<'a> {
    let rows: Vec<_> = list(c, "records")
        .iter()
        .map(|r| {
            let (record, line) = (s(&r["record"], "id").to_owned(), s(r, "line").to_owned());
            kit.go(&line.clone(), s(r, "when"), move |app| app.share_private(record.clone(), line.clone()))
        })
        .collect();
    let mut body = vec![kit.note("The one you choose can be read in this chat only.")];
    body.push(if rows.is_empty() { kit.note("There are no private entries.") } else { kit.group("", rows, "") });
    Made::new("Add a private entry", body)
}
/// Everybody's chats. A kept one can be read, but not continued.
fn chats<'a>(kit: &Kit<'a>, c: &Json) -> Made<'a> {
    let mut body = vec![];
    for p in Purpose::Chat.people(kit.app) {
        let mut rows = vec![kit.person(p, "", None), kit.lead(icon::ADD, "New chat", "", to(Route::Chat(id(p))))];
        let kept = list(c, s(p, "id"));
        for one in kept.iter().take(3) {
            let first = list(one, "messages").first().map(|m| s(m, "text")).unwrap_or_default();
            rows.push(kit.go(&moment(s(one, "began")), &short(first), to(Route::OldChats(id(p)))));
        }
        let count = if kept.is_empty() { "No chats are kept.".into() } else { kept.len().to_string() };
        rows.push(kit.lead(icon::TIMELINE, "Kept chats", &count, to(Route::OldChats(id(p)))));
        body.push(kit.group("", rows, ""));
    }
    if body.is_empty() {
        body.push(kit.plain("Who is this record for? Add yourself or someone you care for."));
        body.push(add_person(kit));
    }
    Made::new("Chats", body)
}
fn short(text: &str) -> String {
    match text.char_indices().nth(80) {
        Some((end, _)) => format!("{} …", text[..end].trim_end()),
        None => text.into(),
    }
}
fn old_chats<'a>(kit: &Kit<'a>, p: &Json, c: &Json) -> Made<'a> {
    let mut body = vec![];
    if can_edit(p) {
        let (person, on) = (id(p), yes(c, "keeps"));
        let act = run(move |app| {
            let person = person.clone();
            app.write(move |h| Ok(h.keep_chats(person, !on)?), |_, ()| {});
        });
        let note = "Without this, a chat is gone when you leave it. Kept chats are encrypted like everything else. Everyone who can read this record can read them.";
        body.push(kit.group("", vec![kit.toggle("Keep new chats", "", on, Some(act))], note));
    }
    for one in list(c, "chats") {
        body.push(kit.heading(moment(s(one, "began"))));
        for m in list(one, "messages") {
            body.push(bubble(kit, s(m, "from") == "user", s(m, "text")));
        }
        if can_write(p) {
            let (person, chat) = (id(p), id(one));
            body.push(kit.serious("Delete this chat", move |app| {
                let (person, chat) = (person.clone(), chat.clone());
                let text = "Its text is deleted from our server and from the devices of everyone who shares this record, as soon as they sync.";
                app.ask("Delete this chat?", text, "Delete", true, None, move |app, _| {
                    let (person, chat) = (person.clone(), chat.clone());
                    app.write(move |h| Ok(h.delete_chat(person, chat)?), |_, ()| {});
                });
            }));
        }
    }
    if list(c, "chats").is_empty() {
        body.push(kit.note("No chats are kept."));
    }
    Made::new("Kept chats", body)
}

fn asks<'a>(kit: &Kit<'a>) -> Made<'a> {
    let mut body = vec![];
    for one in kit.app.asks.as_array().map_or(&[][..], Vec::as_slice) {
        body.push(kit.plain(format!("“{}” proposes this. Check it, because an AI can be wrong.", s(one, "ai"))));
        body.extend(list(one, "cards").iter().map(|c| card(kit, c, CardPlace::Desk)));
    }
    if body.is_empty() {
        body.push(kit.note("Nothing is waiting."));
    }
    Made::new("Please confirm", body)
}

fn programs<'a>(kit: &Kit<'a>, c: &Json) -> Made<'a> {
    let app = kit.app;
    let mut body = vec![kit.plain(
        "Programs such as Claude can read a record on this computer and propose entries. Each one needs your permission for each person.",
    )];
    for a in c.as_array().map_or(&[][..], Vec::as_slice) {
        let (ai, person) = (s(a, "ai").to_owned(), s(a, "person").to_owned());
        let name = app.person(&person).map_or("a record that is gone", |p| s(p, "name"));
        let rights = if yes(a, "write") { "Reads and proposes entries" } else { "Reads" };
        let until = format!("{} {}", if yes(a, "ended") { "Ended on" } else { "Until" }, moment(s(a, "until")));
        let rows = vec![
            kit.labelled("Record of", name),
            kit.labelled("May", rights),
            kit.labelled("How long", &until),
            kit.foot(vec![kit.serious("Stop this access", move |app| {
                let (ai, person) = (ai.clone(), person.clone());
                app.write(
                    move |h| Ok(h.with(|core| core.stop_ai(&ai, &hl_core::parse_id(&person).unwrap_or_default()))?),
                    |_, ()| {},
                );
            })]),
        ];
        body.push(kit.group(s(a, "ai"), rows, ""));
    }
    if app.list().iter().any(|p| !yes(p, "pending")) {
        body.push(kit.main("Allow a program", to(Route::AddProgram)));
    }
    body.push(kit.note("Every time a program reads something, the record notes which program and what kind of entries. You find it in the timeline, under “What programs read”."));
    Made::new("AI programs", body)
}
fn add_program<'a>(kit: &Kit<'a>) -> Made<'a> {
    let app = kit.app;
    let program = app.text("program");
    let mut rows = vec![kit.choice_of("program", "Program", &PROGRAMS)];
    if program.is_empty() {
        rows.push(kit.line_of("name", "Its name"));
    }
    let people: Vec<(&str, &str)> =
        app.list().iter().filter(|p| !yes(p, "pending")).map(|p| (s(p, "id"), s(p, "name"))).collect();
    rows.push(kit.choice_of("person", "Whose record", &people));
    let writes = "You confirm every entry here. While this app is closed, nothing can be written.";
    rows.push(kit.switch("write", "It may propose entries", writes));
    rows.push(kit.choice_of(
        "days",
        "How long",
        &[("1", "1 day"), ("7", "7 days"), ("30", "30 days"), ("90", "90 days")],
    ));
    let warning = format!("{} will see everything that the program reads.", provider(&program));
    let allow = kit.main("Allow", move |app| {
        let program = app.text("program");
        let ai = if program.is_empty() { app.text("name") } else { program.clone() };
        let (person, write) = (app.text("person"), app.get("write") == &json!(true));
        let days: i64 = app.text("days").parse().unwrap_or(30);
        let Some(name) = app.person(&person).map(|p| s(p, "name").to_owned()) else {
            app.problem = Some(Problem::new("Choose whose record", "Every person needs an own permission."));
            return;
        };
        if ai.is_empty() {
            app.problem = Some(Problem::new("Write the name of the program", "You see it here and in the timeline."));
            return;
        }
        let text = format!(
            "{} will see what “{ai}” reads. Private entries stay hidden. You can stop this at any time, but not take back what was read.",
            provider(&program)
        );
        app.ask(&format!("Let “{ai}” read the record of {name}?"), &text, "Allow", false, None, move |app, _| {
            allow_program(app, ai.clone(), program.is_empty(), person.clone(), write, days);
        });
    });
    Made::new(
        "Allow a program",
        vec![kit.fields("", rows, ""), kit.group("", vec![kit.alarm("Who sees it", &warning)], ""), allow],
    )
}
fn allow_program(app: &mut App, ai: String, unknown: bool, person: String, write: bool, days: i64) {
    let setup = app.setup.clone();
    app.write(
        move |h| {
            // Without the command there is nothing to allow.
            let call = Call::new(&setup, &ai, &person)?;
            h.with(|core| {
                let until = core.now() + jiff::SignedDuration::from_hours(24 * days);
                core.allow_ai(&ai, &hl_core::parse_id(&person).unwrap_or_default(), write, Some(until))
            })?;
            let done = if unknown { Ok(false) } else { call.install(&ai, &setup.home) };
            Ok((done, call.as_json(), ai))
        },
        |app, (done, settings, ai)| {
            app.back();
            let copy = move |why: &str, app: &mut App| {
                app.effect(Effect::Copy(settings));
                Problem::new(
                    "One more step",
                    &format!(
                        "{why} The settings for it are in the clipboard now: add them to “{ai}”, and start it again."
                    ),
                )
            };
            app.problem = Some(match done {
                Ok(true) => Problem::new(
                    "Allowed",
                    "Start the program again. It then finds the record under the name “anamnesis”.",
                ),
                Ok(false) => copy("We do not know where this program keeps its settings.", app),
                Err(p) => copy(&format!("{}.", p.title), app),
            });
        },
    );
}

// ---- sharing ----

fn role_name(role: &str) -> &str {
    match role {
        "owner" => "Owner: may do everything, also share",
        "editor" => "Editor: may write and correct everything",
        "logger" => "Logger: may log doses, symptoms and notes",
        "viewer" => "Viewer: may only read",
        other => other,
    }
}
const ROLES: [&str; 4] = ["viewer", "logger", "editor", "owner"];
fn roles() -> Vec<(String, String)> {
    ROLES.iter().map(|r| ((*r).to_owned(), role_name(r).to_owned())).collect()
}
/// A name for an account or a device.
fn ask_name(app: &mut App, key: String) {
    let now = app.people["names"][&key].as_str().unwrap_or_default().to_owned();
    app.ask("Name", "Only this computer knows this name.", "Save", false, Some(("Name", &now)), move |app, name| {
        let key = key.clone();
        app.write(move |h| Ok(h.set_name(key, name)?), |_, ()| {});
    });
}
fn sharing<'a>(kit: &Kit<'a>, p: &Json, c: &Json) -> Made<'a> {
    let app = kit.app;
    let (person, person_name, owner) = (id(p), s(p, "name").to_owned(), is_owner(p));
    let connected = !s(&app.status, "server").is_empty();
    let mut body = vec![];
    if !connected {
        body.extend(connect(kit));
    }
    let mut rows = vec![];
    for m in list(p, "members") {
        let (account, role) = (s(m, "account").to_owned(), s(m, "role").to_owned());
        if yes(m, "me") {
            rows.push(kit.item("Me", role_name(&role), None));
            continue;
        }
        let name = app.name(&account);
        if owner {
            let (person, account, name, old) = (person.clone(), account.clone(), name.clone(), role.clone());
            rows.push(kit.choice(&name.clone(), &role, &roles(), "", move |app, new| {
                let (person, account) = (person.clone(), account.clone());
                if new == "owner" && old != "owner" {
                    let title = format!("Make {name} an owner?");
                    let text = "An owner can remove everybody else, also you.";
                    app.ask(&title, text, "Make them an owner", true, None, move |app, _| {
                        let (person, account) = (person.clone(), account.clone());
                        app.write(move |h| Ok(h.set_role(person, account, "owner".into())?), |_, ()| {});
                    });
                } else if new != old {
                    app.write(move |h| Ok(h.set_role(person, account, new)?), |_, ()| {});
                }
            }));
        } else {
            rows.push(kit.item(&name, role_name(&role), None));
        }
        let key = account.clone();
        let mut last = vec![kit.small(&format!("Name {name}"), move |app| ask_name(app, key.clone()))];
        if owner {
            let (person, whose) = (person.clone(), person_name.clone());
            last.push(kit.serious(&format!("Remove {name}"), move |app| {
                let (person, account) = (person.clone(), account.clone());
                let title = format!("Remove {name} from the record of {whose}?");
                let text = "They cannot read anything new. What they have seen already, they may keep.";
                app.ask(&title, text, "Remove", true, None, move |app, _| {
                    let (person, account) = (person.clone(), account.clone());
                    app.write(move |h| Ok(h.remove_member(person, account)?), |_, ()| {});
                });
            }));
        }
        rows.push(kit.foot(last));
    }
    let note = "Everyone here can see all the others, their roles and who wrote what.";
    body.push(kit.group("Who can open this record", rows, note));
    if owner && connected {
        let roles: Vec<(&str, &str)> = ROLES.iter().map(|r| (*r, role_name(r))).collect();
        let person = person.clone();
        let rows = vec![
            kit.choice_of("role", "The new person may", &roles),
            kit.go("Enter their code", "", move |app| {
                let role = app.text("role");
                app.go(Route::Invite { person: person.clone(), role });
            }),
        ];
        body.push(kit.group("Invite someone", rows, "They find their code in Settings, Account."));
    }
    let mut rows = vec![];
    for a in list(c, "apps") {
        let key = id(a);
        let what = if yes(a, "write") { "Reads and adds: " } else { "Reads: " };
        let last = a["last_day"].as_str().map(|d| format!("\nUntil {}", day(d))).unwrap_or_default();
        let below = format!("{what}{}{last}", strings(a, "collections").join(", "));
        rows.push(kit.item(s(a, "name"), &below, None));
        if can_edit(p) {
            let person = person.clone();
            rows.push(kit.foot(vec![kit.serious("Disconnect", move |app| {
                let (person, key) = (person.clone(), key.clone());
                app.write(move |h| Ok(h.revoke_app(person, key)?), |_, ()| {});
            })]));
        }
    }
    if can_edit(p) && !s(&app.status, "server").is_empty() {
        rows.push(kit.go(
            "Connect an app",
            "Another program can read a part of this record",
            to(Route::Connect(id(p))),
        ));
    }
    if !rows.is_empty() {
        body.push(kit.group("Connected apps", rows, ""));
    }
    if list(p, "members").len() > 1 {
        body.push(kit.serious("Leave this record", move |app| {
            let person = person.clone();
            let title = format!("Leave the record of {person_name}?");
            app.ask(&title, "You can no longer open it afterwards.", "Leave", true, None, move |app, _| {
                let person = person.clone();
                app.write(move |h| Ok(h.leave(person)?), |app, ()| app.reset(Route::People));
            });
        }));
        body.push(kit.note("To hand it over, make someone else an owner first."));
    }
    let owners = list(p, "members").iter().filter(|m| s(m, "role") == "owner").count();
    if s(p, "role") == "owner" && owners == 1 {
        let (person, name) = (id(p), s(p, "name").to_owned());
        body.push(kit.serious("Delete this record", move |app| {
            let person = person.clone();
            let title = format!("Delete the record of {name}?");
            let text = "It is deleted for good, here and on the server, for everybody it is shared with. Nobody can bring it back.";
            app.ask(&title, text, "Delete this record", true, None, move |app, _| {
                let person = person.clone();
                app.write(move |h| Ok(h.delete_record(person)?), |app, ()| app.reset(Route::People));
            });
        }));
    }
    Made::new("Sharing", body)
}
fn invite<'a>(kit: &Kit<'a>, p: &Json, role: &str) -> Made<'a> {
    let (person, role_id) = (id(p), role.to_owned());
    let text = format!(
        "Paste the account code of the person who gets access to the record of {}. Get it from them directly.",
        s(p, "name")
    );
    let body = vec![
        kit.group(
            "",
            vec![kit.labelled("The new person", role_name(role)), kit.line_of("code", "Their account code")],
            "",
        ),
        kit.note(text),
        kit.main("Give access", move |app| {
            let (person, role, code) = (person.clone(), role_id.clone(), app.text("code"));
            app.write(move |h| Ok(h.share(person, code, role)?), |app, ()| app.back());
        }),
    ];
    Made::new("Invite someone", body)
}
/// First the link, then what the app asks for. Whatever gives more is off until the user turns it on.
fn connect_app<'a>(kit: &Kit<'a>, p: &Json, c: &Json) -> Made<'a> {
    let name = s(p, "name").to_owned();
    if c.is_null() {
        let look = kit.main("Go on", App::reload);
        let field = kit.group("", vec![kit.line_of("link", "The link that the app shows")], "");
        let text = "It begins with anamnesis://connect/. Get it from the app itself.";
        return Made::new("Connect an app", vec![field, kit.note(text), look]);
    }
    let app_name = s(c, "name").to_owned();
    let mut body = vec![kit.group(
        "",
        vec![kit.alarm(
            &format!("It calls itself “{app_name}”"),
            "Nobody has checked this name. Go on only if you just opened this app yourself.",
        )],
        "",
    )];
    let given = |app: &App, one: &Json| app.get_all()[s(one, "id")].as_bool().unwrap_or(!yes(one, "private"));
    let asked = list(c, "collections");
    let rows = asked.iter().map(|one| {
        let (on, key) = (given(kit.app, one), id(one));
        kit.toggle(s(one, "title"), "", on, Some(run(move |app| app.set(&vec![key.clone()], json!(!on)))))
    });
    body.push(kit.group(&format!("What it may read of {name}"), rows.collect(), ""));
    let mut rows = vec![kit.switch("history", "Also what was written before", "")];
    if yes(c, "write") {
        rows.push(kit.switch("write", "It may add entries", "They carry its name."));
    }
    let days = [("7", "7 days"), ("30", "30 days"), ("90", "90 days"), ("365", "1 year")];
    rows.push(kit.choice_of("days", "How long", &days));
    body.push(kit.group("", rows, "The makers of the app can see what it reads."));
    let (person, asked) = (id(p), asked.to_vec());
    body.push(kit.main(&format!("Connect to {name}"), move |app| {
        let collections: Vec<String> = asked.iter().filter(|one| given(app, one)).map(id).collect();
        if collections.is_empty() {
            app.problem = Some(Problem::new("Choose what it may read", "Otherwise there is nothing to connect."));
            return;
        }
        let (person, link, days) = (person.clone(), app.text("link"), app.text("days").parse().unwrap_or(7));
        let (write, history) = (app.get("write") == &json!(true), app.get("history") == &json!(true));
        app.write(
            move |h| {
                let last = h.with(|core| {
                    let day = core.today().checked_add(jiff::Span::new().days(days));
                    day.map_err(|_| hl_core::Error::usage("choose the last day"))
                })?;
                Ok(h.connect_app(person, link, collections, write, history, last.to_string())?)
            },
            |app, ()| {
                app.back();
                app.sync();
            },
        );
    }));
    Made::new("Connect an app", body)
}
fn connect<'a>(kit: &Kit<'a>) -> Vec<El<'a>> {
    let text = "Connect to the server to use other devices or to share. It gets only encrypted data.";
    vec![kit.fields(
        "",
        vec![
            kit.item("This record is only on this computer.", text, None),
            kit.foot(vec![kit.main("Connect", App::connect)]),
        ],
        "",
    )]
}

// ---- settings ----

fn settings<'a>(kit: &Kit<'a>) -> Made<'a> {
    let app = kit.app;
    let backed = app.status.is_null() || yes(&app.status, "backed_up");
    let first = vec![
        kit.lead(icon::ACCOUNT, "Account and server", "", to(Route::Account)),
        kit.lead(icon::BACKUP, "Backup and recovery", if backed { "" } else { "Not backed up" }, to(Route::Backup)),
        kit.lead(icon::DEVICES, "Devices", "", to(Route::Devices)),
    ];
    let second = vec![
        kit.lead(icon::PROGRAMS, "AI programs", "What Claude and others may see", to(Route::Programs)),
        kit.lead(icon::REMINDERS, "Reminders", "", to(Route::Reminders)),
        kit.lead(icon::ABOUT, "About", "", to(Route::About)),
    ];
    let size = vec![
        kit.labelled("Text size", &format!("{} %", app.settings.percent)),
        kit.foot(vec![
            kit.small_with(icon::SMALLER, "Smaller", |app| app.resize(-25)),
            kit.small_with(icon::LARGER, "Larger", |app| app.resize(25)),
        ]),
    ];
    let note = "This app keeps records. It does not give medical advice. It has no advertising and does not track you.";
    Made::new(
        "Settings",
        vec![kit.group("", first, ""), kit.group("", second, ""), kit.fields("", size, ""), kit.note(note)],
    )
}
pub fn ask_erase(app: &mut App) {
    let text = if yes(&app.status, "backed_up") {
        "Changes that were not sent are lost. The program `hl` loses the records, too. You can open the rest again with another device, or with a backup and your recovery file."
    } else {
        "This computer has the only key. Without it nobody can ever open these records again, and neither can we."
    };
    app.ask("Clear the records on this computer?", text, "Clear this computer", true, None, |app, _| app.erase());
}
fn code<'a>(kit: &Kit<'a>, page: &'a Page, text: &str) -> Vec<El<'a>> {
    let mut all = vec![];
    if let Some(data) = &page.code {
        // Dark on light, also when the window is dark: scanners need it.
        let made = qr_code(data)
            .cell_size(5)
            .style(|_| qr_code::Style { cell: iced::Color::BLACK, background: iced::Color::WHITE });
        all.push(container(made).center_x(iced::Fill).into());
    }
    let text = text.to_owned();
    all.push(kit.small("Copy it as text", move |app| app.effect(Effect::Copy(text.clone()))));
    all
}
fn account<'a>(kit: &Kit<'a>, page: &'a Page) -> Made<'a> {
    let app = kit.app;
    let mut body = vec![kit.heading("My account code")];
    body.extend(code(kit, page, s(&app.people, "account")));
    body.push(kit.note("Someone who wants to share a record with you needs this. It opens nothing by itself."));
    let server = s(&app.status, "server");
    if server.is_empty() {
        body.extend(connect(kit));
    } else {
        let mut rows = vec![
            kit.labelled("Address", server),
            kit.labelled("Waiting to be sent", &n(&app.status, "unsent").to_string()),
        ];
        if let Some(p) = &app.sync_problem {
            rows.push(kit.alarm(&p.title, &p.text));
        }
        body.push(kit.group("Server", rows, ""));
        body.push(kit.other("Sync now", App::sync));
    }
    body.push(kit.serious("Clear this computer", ask_erase));
    if !server.is_empty() {
        body.push(kit.serious("Delete my account", |app| {
            let text = "Your account and all your records are deleted for good, on the server and on this computer. Nobody can bring them back.";
            app.ask("Delete your account?", text, "Delete everything", true, None, |app, _| {
                app.write(|h| Ok(h.delete_account()?), |app, ()| app.erase());
            });
        }));
    }
    Made::new("Account and server", body)
}
fn devices<'a>(kit: &Kit<'a>, c: &Json) -> Made<'a> {
    let app = kit.app;
    let mut rows = vec![];
    for d in list(c, "devices") {
        let key = id(d);
        let name = app.people["names"][&key].as_str().unwrap_or(s(d, "label")).to_owned();
        let this = yes(d, "this");
        let kind = match s(d, "kind") {
            _ if this => "This computer",
            "passkey" => "Passkey",
            "recovery" => "Recovery file",
            _ => "Device",
        };
        rows.push(kit.item(&name, kind, None));
        let naming = key.clone();
        let mut last = vec![kit.small(&format!("Name {name}"), move |app| ask_name(app, naming.clone()))];
        if !this {
            last.push(kit.serious(&format!("Remove {name}"), move |app| {
                let key = key.clone();
                let text = "It cannot open anything new. What it has stored stays on it.";
                app.ask(&format!("Remove “{name}”?"), text, "Remove", true, None, move |app, _| {
                    let key = key.clone();
                    app.write(move |h| Ok(h.remove_device(key)?), |_, ()| {});
                });
            }));
        }
        rows.push(kit.foot(last));
    }
    let mut body = vec![kit.group("", rows, "Each of them can open all your records.")];
    if s(&app.status, "server").is_empty() {
        body.extend(connect(kit));
    } else {
        body.push(kit.group("", vec![kit.lead(icon::ADD, "Add a device", "", to(Route::AddDevice))], ""));
    }
    Made::new("Devices", body)
}
fn add_device<'a>(kit: &Kit<'a>) -> Made<'a> {
    let text = "On the new device choose “Connect with another device” and show its code as text. Only do this with a device that you are holding yourself: it can open all your records.";
    let go = kit.main("Let it in", |app| {
        let code = app.text("code");
        app.ask("Let this device in?", "It can open all your records.", "Let it in", false, None, move |app, _| {
            let code = code.clone();
            app.write(move |h| Ok(h.approve_device(code)?), |app, ()| app.back());
        });
    });
    Made::new(
        "Add a device",
        vec![kit.plain(text), kit.group("", vec![kit.line_of("code", "Code of the new device")], ""), go],
    )
}
fn backup<'a>(kit: &Kit<'a>) -> Made<'a> {
    let safe = yes(&kit.app.status, "backed_up");
    let text = "You are safe with two keys that you cannot lose together: a passkey and a second device, passkeys from two providers, or one of them and a recovery file. You can add a passkey in the app on your phone.";
    let mut body =
        vec![kit.group("", vec![kit.item(if safe { "Backed up" } else { "Not backed up" }, text, None)], "")];
    if s(&kit.app.status, "server").is_empty() {
        body.extend(connect(kit));
    }
    let recovery = kit.other("Save a recovery file", |app| {
        let title = "Save a file that can open everything?";
        app.ask(title, "Do not store it next to a backup.", "Save the recovery file", false, None, |app, _| {
            // The file counts only when it can be read back from where the person put it.
            let then = |app: &mut App, path: std::path::PathBuf| {
                app.write(
                    move |h| {
                        save_new(&path, &Zeroizing::new(h.new_recovery()?))?;
                        Ok(h.add_recovery(load_file(&path)?.to_vec())?)
                    },
                    |_, ()| {},
                );
            };
            app.effect(Effect::SaveFile("Save the recovery file", "recovery.json", Box::new(then)));
        });
    });
    let about = kit.note("Whoever has this file and a copy of your data can open everything. Keep it away from the backup, for example on a stick in a drawer.");
    body.push(column![recovery, about].spacing(6).into());
    let backup = kit.other("Save a backup", |app| {
        let then = |app: &mut App, path: std::path::PathBuf| {
            app.with(move |h| Ok(h.save_backup(path.to_string_lossy().into_owned())?), said);
        };
        app.effect(Effect::SaveFile("Save a backup", "backup.hlbackup", Box::new(then)));
    });
    let about = kit.note("It is encrypted and useless without one of your keys.");
    body.push(column![backup, about].spacing(6).into());
    body.push(kit.note("If every key is lost, the records are gone. Nobody can bring them back, and neither can we."));
    Made::new("Backup and recovery", body)
}
fn reminders<'a>(kit: &Kit<'a>, c: &Json) -> Made<'a> {
    let app = kit.app;
    let rows = app.list().iter().filter(|p| !yes(p, "pending")).map(|p| {
        let (person, on) = (id(p), yes(c, s(p, "id")));
        let act = run(move |app| {
            let person = person.clone();
            app.write(move |h| Ok(h.set_reminders(person, !on)?), |_, ()| {});
        });
        kit.toggle(s(p, "name"), "", on, Some(act))
    });
    let names = app.settings.names_medicines;
    let act = run(move |app| app.save_settings(Settings { names_medicines: !names, ..app.settings }));
    let body = vec![
        kit.group(
            "",
            vec![kit.alarm(
                "This computer reminds you only while this app is open.",
                "Use the app on your phone for reminders that you rely on.",
            )],
            "",
        ),
        kit.group("Remind me of the doses of", rows.collect(), ""),
        kit.group(
            "",
            vec![kit.toggle("Name the medicines", "", names, Some(act))],
            "Off: a notification shows only the person and the time.",
        ),
    ];
    Made::new("Reminders", body)
}
fn about<'a>(kit: &Kit<'a>) -> Made<'a> {
    Made::new(
        "About",
        vec![
            kit.group("", vec![kit.say("This app keeps health records. It shows what people wrote down. It does not check doses, warn about interactions or say what a result means. Ask a doctor or pharmacist about that.")], ""),
            kit.group("", vec![kit.say("Everything is encrypted on this computer before it leaves it. The server stores what it cannot read.")], ""),
            kit.group("", vec![kit.say("We cannot read your health records. When you use the built-in chat, the records it needs are decrypted inside a verified enclave run by Tinfoil. When you connect another AI, that AI's provider sees what it reads.")], ""),
            kit.note("The whole app works with the keyboard: Tab and Shift-Tab move, Enter or the space bar chooses, Escape goes back. Ctrl or Command with + and - changes the size of the text."),
        ],
    )
}

// ---- the first start ----

fn start<'a>(kit: &Kit<'a>) -> Made<'a> {
    Made::new(
        "Anamnesis",
        vec![
            kit.title("Health records for you and the people you care for"),
            kit.plain("Everything is encrypted on this computer. We cannot read it, and we cannot bring it back if every key is lost."),
            kit.note("It keeps records. It does not give medical advice."),
            column![
                kit.main("Connect with your phone or another device", to(Route::Pair)),
                kit.other("Start a new record here", to(Route::Create)),
                kit.other("Restore from a backup", to(Route::Restore)),
            ]
            .spacing(4)
            .into(),
        ],
    )
}
fn create<'a>(kit: &Kit<'a>) -> Made<'a> {
    let warning = "Until you add a second device or a recovery file, this computer has the only key. If you lose it, the records are gone. Nobody can reset this, and neither can we.";
    Made::new(
        "New record",
        vec![
            kit.plain("If you use the app on your phone already, go back and connect with it instead."),
            kit.group("", vec![kit.alarm(warning, "")], ""),
            kit.main("Start a new record", |app| app.enter(|place| Ok(place.create()?))),
        ],
    )
}
fn restore<'a>(kit: &Kit<'a>) -> Made<'a> {
    let pick = |title: &'static str, name: &'static str| {
        let chosen = kit.app.get(name).as_str().map_or("Choose the file".into(), |p| {
            File::new(p).file_name().map_or("Chosen".into(), |n| n.to_string_lossy().into_owned())
        });
        kit.go(title, &chosen, move |app| {
            let then = move |app: &mut App, path: std::path::PathBuf| app.set(&vec![name.into()], json!(path));
            app.effect(Effect::OpenFile(title, &[], Box::new(then)));
        })
    };
    let text = "Then this computer connects again and gets what was written since the backup.";
    let rows = vec![
        pick("Backup", "backup"),
        pick("Recovery file", "recovery"),
        kit.switch("connected", "It was connected to our server", text),
    ];
    let go = kit.main("Restore", |app| {
        let (backup, recovery) = (app.text("backup"), app.text("recovery"));
        let connected = app.get("connected") == &json!(true);
        if backup.is_empty() || recovery.is_empty() {
            app.problem = Some(Problem::new("Choose both files", "The backup is useless without the recovery file that opens it."));
            return;
        }
        if app.busy {
            return;
        }
        app.busy = true;
        let setup = app.setup.clone();
        let job = move || -> Result<_> {
            let (backup, recovery) = (load_file(File::new(&backup))?, load_file(File::new(&recovery))?);
            Ok(setup.place()?.restore(backup.to_vec(), recovery.to_vec(), connected)?)
        };
        app.work(move || crate::app::safely(job), |app, done| {
            app.busy = false;
            match done {
                Err(p) => app.problem = Some(p),
                Ok(done) => {
                    app.begin(done.health);
                    let mut words = vec![];
                    if done.damaged {
                        words.push("Part of the backup is damaged. Everything before the damage was restored. Keep the backup file.".to_owned());
                    }
                    if let Some(why) = done.problem {
                        words.push(format!("This computer could not connect to the server: {why}. The records are here. To try again, clear this computer and restore once more."));
                    }
                    if !words.is_empty() {
                        app.problem = Some(Problem::new("Restored, but not completely", &words.join("\n\n")));
                    }
                }
            }
        });
    });
    Made::new(
        "Restore",
        vec![
            kit.plain("You need both files: the backup, and the recovery file that opens it."),
            kit.group("", rows, ""),
            go,
        ],
    )
}

/// Shows a code that a device of the account scans, and waits for it.
fn new_code(app: &mut App) {
    let Some(page) = app.page().map(|p| p.id) else { return };
    let setup = app.setup.clone();
    app.work(
        move || -> Result<_> { Ok(setup.place()?.start_pairing()?) },
        move |app, made| {
            let Some(p) = app.stack.iter_mut().find(|p| p.id == page) else { return };
            match made {
                Ok(device) => {
                    p.inputs = json!({"code": device.code()});
                    p.code = qr_code::Data::new(device.code()).ok();
                    wait_for(app, page, device, 150);
                }
                Err(why) => p.inputs = json!({"problem": why.text}),
            }
        },
    );
}
fn wait_for(app: &mut App, page: u64, device: Arc<hl_mobile::NewDevice>, left: u32) {
    let setup = app.setup.clone();
    let job = move || -> Result<_> {
        std::thread::sleep(std::time::Duration::from_secs(2));
        let done = match setup.place()?.finish_pairing(&device) {
            Err(hl_mobile::Failure::Offline { .. }) => None,
            other => other?,
        };
        Ok((done, device))
    };
    app.work(job, move |app, done| {
        if !app.stack.iter().any(|p| p.id == page) && !matches!(done, Ok((Some(_), _))) {
            return;
        }
        let why = match done {
            // Also when the page was just closed: this computer is a device of the account now.
            Ok((Some(health), _)) => return app.begin(health),
            Ok((None, device)) if left > 1 => return wait_for(app, page, device, left - 1),
            Ok(_) => "The code has expired.".to_owned(),
            Err(p) => p.text,
        };
        if let Some(p) = app.stack.iter_mut().find(|p| p.id == page) {
            p.code = None;
            p.inputs = json!({"problem": why});
        }
    });
}
fn pair<'a>(kit: &Kit<'a>, page: &'a Page) -> Made<'a> {
    let mut body =
        vec![kit.plain("On your phone, open Settings, Devices, and choose “Add a device”. Then scan this code.")];
    if let Some(why) = page.inputs["problem"].as_str() {
        body.push(kit.group("", vec![kit.alarm(why, "")], ""));
        body.push(kit.main("New code", |app| {
            if let Some(p) = app.page_mut() {
                p.inputs = json!({});
            }
            new_code(app);
        }));
    } else if let Some(text) = page.inputs["code"].as_str() {
        body.extend(code(kit, page, text));
    } else {
        body.push(kit.note("One moment …"));
    }
    body.push(kit.note("The code works once, for five minutes. Whoever scans it with their own device gets this computer into their account, so show it to nobody else."));
    Made::new("Connect", body)
}
