//! Every form is made from the type table in the core. It edits the data as JSON, so what it does not know stays.
use crate::{
    app::{App, run},
    json::{Path, at, list, n, s, yes},
    kit::{El, Kit, icon},
};
use serde_json::{Value as Json, json};

pub const UNITS: [&str; 13] = ["mg", "g", "µg", "mL", "IU", "%", "°C", "kg", "cm", "mmHg", "/min", "mmol/L", "mg/dL"];
/// Texts that are often longer than one line.
const LONG: [&str; 9] =
    ["text", "note", "summary", "findings", "details", "instructions", "description", "reaction", "result"];

pub fn now() -> (String, String) {
    let now = jiff::ZonedDateTime::now();
    (now.strftime("%Y-%m-%d").to_string(), now.strftime("%H:%M").to_string())
}
pub fn child(path: &Path, step: &str) -> Path {
    path.iter().cloned().chain([step.to_owned()]).collect()
}

/// What a new form begins with: today for a date that is needed, one line for a list that needs one.
pub fn blank(f: &Json) -> Json {
    let must = yes(f, "required");
    match s(f, "kind") {
        "date" if must => json!(now().0),
        "moment" if must => json!(format!("{}T{}", now().0, now().1)),
        "list" if n(f, "min") > 0 => json!([item(&f["item"])]),
        "group" if must || f["name"].is_null() => Json::Object(
            list(f, "fields")
                .iter()
                .map(|p| (s(p, "name").to_owned(), blank(p)))
                .filter(|(_, v)| !v.is_null())
                .collect(),
        ),
        _ => Json::Null,
    }
}
fn item(f: &Json) -> Json {
    match s(f, "kind") {
        "group" => blank(f),
        _ => json!(""),
    }
}
/// The fields of a form that get more than one line.
pub fn long(form: &Json) -> Vec<String> {
    let is = |f: &&Json| s(f, "kind") == "text" && LONG.contains(&s(f, "name"));
    list(form, "fields").iter().filter(is).map(|f| s(f, "name").to_owned()).collect()
}
/// All kinds of entries that a form points to, wherever in it.
pub fn points_to(f: &Json, out: &mut Vec<Vec<String>>) {
    if s(f, "kind") == "record" {
        out.push(crate::json::strings(f, "types"));
    }
    points_to_in(&f["item"], out);
    for part in list(f, "fields") {
        points_to(part, out);
    }
}
fn points_to_in(f: &Json, out: &mut Vec<Vec<String>>) {
    if !f.is_null() {
        points_to(f, out);
    }
}

/// A decimal comma is what many people type. One that can also stand for a thousand stays, and the core refuses it.
pub fn number(text: &str) -> String {
    let text = text.trim();
    if hl_mobile::is_unclear(text.into()) { text.replace('.', ",") } else { text.replace(',', ".") }
}

impl<'a> Kit<'a> {
    fn value(&self, path: &Path) -> &'a Json {
        let app: &'a App = self.app;
        app.page().map_or(&Json::Null, |p| at(&p.inputs, path))
    }

    /// `records`: what can be pointed to, by the names of the types.
    pub fn field(&self, f: &Json, path: &Path, records: &Json) -> Vec<El<'a>> {
        let (kind, label) = (s(f, "kind"), s(f, "label"));
        let needed = yes(f, "required") || kind == "bool" || label.is_empty();
        let title = if needed { label.to_owned() } else { format!("{label} (optional)") };
        let value = self.value(path);
        let text = value.as_str().unwrap_or_default();
        let to = path.clone();
        let choices = || -> Vec<(String, String)> {
            list(f, "choices").iter().map(|c| (s(c, "value").to_owned(), s(c, "label").to_owned())).collect()
        };
        vec![match kind {
            "text" => self.long(path, &title),
            "unit" => self.suggested(path, &title, UNITS.iter().map(|u| ((*u).into(), (*u).into())).collect()),
            "open" => self.suggested(path, &title, choices()),
            "decimal" => self.decimal(path, &title),
            "whole" => self.whole(path, &title),
            "bool" => {
                let on = value == &Json::Bool(true);
                self.toggle(&title, "", on, Some(run(move |app| app.set(&to, json!(!on)))))
            }
            "choice" => self.pick(path, &title, choices(), needed),
            "date" => self.line(path, &title, "Year, month and day: 2027-04-30"),
            "time" => self.line(path, &title, "Hours and minutes: 08:00"),
            "partial_date" => self.line(path, &title, "A year, a month or a day: 2019, 2019-04 or 2019-04-27"),
            "moment" => return self.moment(path, &title),
            "record" => {
                let key = crate::json::strings(f, "types").join("+");
                let found = list(records, &key).iter();
                let found = found.map(|r| (s(&r["record"], "id").to_owned(), s(r, "line").to_owned())).collect();
                self.pick(path, &title, found, needed)
            }
            "group" => {
                let mut all = vec![];
                if !label.is_empty() {
                    all.push(self.part(&title));
                }
                for part in list(f, "fields") {
                    all.extend(self.field(part, &child(path, s(part, "name")), records));
                }
                return all;
            }
            "list" => return self.many(f, path, &title, records),
            "schedule" => return self.schedule(path),
            // No form has one, and a test in the core makes sure of it.
            _ => self.labelled(&title, text),
        }]
    }
    fn part(&self, title: &str) -> El<'a> {
        iced::widget::container(self.heading(title)).padding([10, 10]).into()
    }
    fn pick(&self, path: &Path, title: &str, mut options: Vec<(String, String)>, needed: bool) -> El<'a> {
        let empty = if needed { "Choose" } else { "Not said" };
        if !needed {
            options.insert(0, (String::new(), empty.into()));
        }
        let (to, value) = (path.clone(), self.value(path).as_str().unwrap_or_default());
        self.choice(title, value, &options, empty, move |app, v| {
            app.set(&to, if v.is_empty() { Json::Null } else { json!(v) });
        })
    }
    /// Suggestions, and any other word.
    fn suggested(&self, path: &Path, title: &str, options: Vec<(String, String)>) -> El<'a> {
        let to = path.clone();
        let line = self.line(path, title, "Choose one below, or write your own.");
        let pick = self.choice("Suggestions", "", &options, "Show them", move |app, v| app.set(&to, json!(v)));
        iced::widget::column![line, pick].into()
    }
    fn decimal(&self, path: &Path, title: &str) -> El<'a> {
        let value = self.value(path).as_str().unwrap_or_default();
        let hint = if value.contains(',') && hl_mobile::is_unclear(value.into()) {
            let whole: String = value.chars().filter(char::is_ascii_digit).collect();
            format!("This can mean two numbers. Write {whole}, or {}0 for the smaller one.", value.replace(',', "."))
        } else {
            String::new()
        };
        let to = path.clone();
        let change = move |t: String| crate::kit::set_text(&to, number(&t));
        self.line_with(&path.join("/"), title, &hint, value, change, None)
    }
    fn whole(&self, path: &Path, title: &str) -> El<'a> {
        let value = self.value(path).as_u64().map(|n| n.to_string()).unwrap_or_default();
        let to = path.clone();
        let change = move |t: String| {
            let (to, new) = (to.clone(), t.trim().parse::<u32>().ok());
            let empty = t.trim().is_empty();
            // Letters change nothing.
            run(move |app| match new {
                Some(new) => app.set(&to, json!(new)),
                None if empty => app.set(&to, Json::Null),
                None => {}
            })
        };
        self.line_with(&path.join("/"), title, "", &value, change, None)
    }
    /// A stored moment has more than the local time. It stays whole unless it is changed here.
    fn moment(&self, path: &Path, title: &str) -> Vec<El<'a>> {
        let value = self.value(path);
        let local = value.as_str().or(value["local"].as_str()).unwrap_or_default();
        let (day, hour) = local.split_once('T').unwrap_or((local, ""));
        let (day, hour) = (day.to_owned(), hour.get(..5).unwrap_or(hour).to_owned());
        let join = |to: Path, day: String, hour: String| {
            let empty = day.is_empty() && hour.is_empty();
            run(move |app| app.set(&to, if empty { Json::Null } else { json!(format!("{day}T{hour}")) }))
        };
        let (a, b, d, h) = (path.clone(), path.clone(), day.clone(), hour.clone());
        let id = path.join("/");
        vec![
            self.line_with(
                &format!("{id}/day"),
                title,
                "Year, month and day: 2027-04-30",
                &day,
                move |t| join(a.clone(), t, h.clone()),
                None,
            ),
            self.line_with(
                &format!("{id}/hour"),
                &format!("{title}: time"),
                "Hours and minutes: 08:00",
                &hour,
                move |t| join(b.clone(), d.clone(), t),
                None,
            ),
        ]
    }
    /// "It was at another time": two lines, once it is switched on.
    pub fn other_time(&self, title: &str) -> Vec<El<'a>> {
        let on = self.app.get("other") == &Json::Bool(true);
        let act = run(move |app| {
            let (day, hour) = now();
            app.set(&vec!["other".into()], json!(!on));
            app.set(&vec!["at".into()], if on { Json::Null } else { json!(format!("{day}T{hour}")) });
        });
        let mut all = vec![self.toggle(title, "", on, Some(act))];
        if on {
            all.extend(self.moment(&vec!["at".into()], "Day"));
        }
        all
    }
    fn many(&self, f: &Json, path: &Path, title: &str, records: &Json) -> Vec<El<'a>> {
        let mut all = vec![self.part(title)];
        let items = self.value(path).as_array().map_or(0, Vec::len);
        for i in 0..items {
            all.extend(self.field(&f["item"], &child(path, &i.to_string()), records));
            if items as u64 > n(f, "min") {
                let to = path.clone();
                all.push(self.foot(vec![self.serious(&format!("Remove number {}", i + 1), move |app| {
                    let mut items = app.input(&to).as_array().cloned().unwrap_or_default();
                    if i < items.len() {
                        items.remove(i);
                    }
                    app.set(&to, if items.is_empty() { Json::Null } else { Json::Array(items) });
                })]));
            }
        }
        let (to, new) = (path.clone(), item(&f["item"]));
        // An empty group is taken out when it is saved, so it needs a value to stay here.
        let new = if new.is_null() { json!({}) } else { new };
        all.push(self.foot(vec![self.small_with(icon::ADD, "Add one more", move |app| {
            let mut items = app.input(&to).as_array().cloned().unwrap_or_default();
            items.push(new.clone());
            app.set(&to, Json::Array(items));
        })]));
        all
    }

    /// When a medicine is taken. The core turns it into slots.
    fn schedule(&self, path: &Path) -> Vec<El<'a>> {
        let value = self.value(path);
        let (rule, times) = (&value["rule"], value["times"].as_array().cloned().unwrap_or_default());
        let kind = s(rule, "kind").to_owned();
        // If it is not known, the core refuses the plan instead of guessing.
        let zone = self.app.setup.zone().unwrap_or_default();
        let base = if value.is_object() { value.clone() } else { json!({"zone": zone, "follow": "zone", "times": []}) };
        let kinds = [
            ("daily", "Every day"),
            ("weekdays", "On some weekdays"),
            ("every_n_days", "Every few days"),
            ("as_needed", "When needed"),
        ];
        let words = |l: &[(&str, &str)]| -> Vec<(String, String)> {
            l.iter().map(|(a, b)| ((*a).into(), (*b).into())).collect()
        };
        let to = path.clone();
        let mut all = vec![self.choice("How often", &kind, &words(&kinds), "Choose", move |app, new| {
            let mut base = base.clone();
            base["rule"] = match new.as_str() {
                "weekdays" => json!({"kind": new, "days": []}),
                "every_n_days" => json!({"kind": new, "n": 2, "anchor": now().0}),
                _ => json!({"kind": new}),
            };
            if new == "as_needed" {
                base["times"] = json!([]);
            } else if list(&base, "times").is_empty() {
                base["times"] = json!([{"at": "08:00"}]);
            }
            app.set(&to, base);
        })];
        let rule_path = child(path, "rule");
        match kind.as_str() {
            "weekdays" => {
                let days: Vec<u64> = list(rule, "days").iter().filter_map(Json::as_u64).collect();
                let names = ["Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday", "Sunday"];
                for (day, name) in (1u64..).zip(names) {
                    let (on, to) = (days.contains(&day), child(&rule_path, "days"));
                    let mut new: Vec<u64> = days.iter().copied().filter(|d| *d != day).collect();
                    if !on {
                        new.push(day);
                        new.sort_unstable();
                    }
                    all.push(self.toggle(name, "", on, Some(run(move |app| app.set(&to, json!(new))))));
                }
            }
            "every_n_days" => {
                all.push(self.whole(&child(&rule_path, "n"), "Every how many days"));
                all.push(self.line(&child(&rule_path, "anchor"), "Counted from", "Year, month and day: 2027-04-30"));
            }
            "as_needed" => {
                all.push(
                    self.decimal(&child(&rule_path, "max_per_day"), "At most so many a day, as prescribed (optional)"),
                );
            }
            _ => {}
        }
        if kind.is_empty() || kind == "as_needed" {
            return all;
        }
        let times_path = child(path, "times");
        for i in 0..times.len() {
            all.push(self.line(&child(&child(&times_path, &i.to_string()), "at"), "Time", "Hours and minutes: 08:00"));
            if times.len() > 1 {
                let (to, mut rest) = (times_path.clone(), times.clone());
                rest.remove(i);
                all.push(
                    self.foot(vec![
                        self.serious(&format!("Remove time {}", i + 1), move |app| app.set(&to, json!(rest))),
                    ]),
                );
            }
        }
        let (to, mut more) = (times_path, times);
        more.push(json!({"at": "20:00"}));
        all.push(self.foot(vec![self.small_with(icon::ADD, "Add a time", move |app| app.set(&to, json!(more)))]));
        let travel = words(&[("zone", "Keep the times of home"), ("traveller", "Use the local time")]);
        all.push(self.pick(&child(path, "follow"), "When travelling", travel, true));
        all
    }
}
