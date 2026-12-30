//! Short descriptions in plain words, shared by the command line, the desktop app and the tools.
use crate::{Record, State};
use hl_log::{Dose, Schedule};
use hl_schema::{Id, id_hex, parse_id};
use serde_json::Value as Json;

/// `DoseTaken` as "Dose taken".
pub fn type_title(kind: &str) -> String {
    let mut out = String::new();
    for (i, c) in kind.chars().enumerate() {
        if i > 0 && c.is_uppercase() {
            out.push(' ');
            out.extend(c.to_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

pub fn dose(d: &Dose) -> String {
    clean(&format!("{} {}", d.amount, unit(&d.unit)))
}

/// Codes of UCUM that people write in another way. They mean exactly the same.
const UNITS: [(&str, &str); 4] = [("[iU]", "IU"), ("mm[Hg]", "mmHg"), ("Cel", "°C"), ("ug", "µg")];
/// A unit as people read it.
pub fn unit(code: &str) -> &str {
    UNITS.iter().find(|(c, _)| *c == code).map_or(code, |(_, text)| text)
}
/// The code for a unit as people type it.
pub(crate) fn unit_code(text: &str) -> &str {
    UNITS.iter().find(|(_, t)| *t == text).map_or(text, |(code, _)| code)
}

const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];

/// A schedule as entered: "daily at 08:00, 20:00", with its zone if the device is in another one.
pub fn schedule(s: &Schedule, device_zone: &str) -> String {
    let rule = &s.0["rule"];
    let when = match rule["kind"].as_str() {
        Some("daily") => "daily".into(),
        Some("weekdays") => {
            let days = rule["days"].as_array().into_iter().flatten().filter_map(Json::as_u64);
            let names: Vec<_> = days.filter_map(|d| DAYS.get((d as usize).checked_sub(1)?).copied()).collect();
            names.join(", ")
        }
        Some("every_n_days") => format!("every {} days from {}", rule["n"], rule["anchor"].as_str().unwrap_or("?")),
        Some("as_needed") => {
            return match rule["max_per_day"].as_str() {
                Some(max) => format!("as needed, entered maximum {max} a day"),
                None => "as needed".into(),
            };
        }
        _ => return "a schedule this version does not know".into(),
    };
    let times: Vec<String> = s.0["times"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let at = t["at"].as_str()?;
            Some(match t["amount"].as_str() {
                Some(a) => format!("{at} ({a})"),
                None => at.into(),
            })
        })
        .collect();
    let follow = match s.0["zone"].as_str() {
        _ if s.0["follow"] == "traveller" => ", local time while travelling".into(),
        Some(z) if z != device_zone => format!(" in {}", clean(z)),
        _ => String::new(),
    };
    format!("{when} at {}{follow}", times.join(", "))
}

/// Characters that nobody sees and that turn the text after them around. Letters of right-to-left languages need none.
pub fn is_trick(c: char) -> bool {
    matches!(c,
        '\u{61c}' | '\u{180e}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
        | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{feff}' | '\u{e0000}'..='\u{e007f}')
}
/// A text without line breaks and control characters, so that a stored text cannot look like something else.
pub fn clean(s: &str) -> String {
    let s: String = s.chars().filter(|c| !is_trick(*c)).collect();
    s.split(|c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// A text for a card that asks for a yes: what is saved, with nothing hidden in it. Its lines stay, but none of them can
/// look like another field.
pub fn in_full(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        match c {
            '\r' => {}
            '\n' | '\u{85}' | '\u{2028}' | '\u{2029}' => out.push_str("\n↵ "),
            c if is_trick(c) || c.is_control() && c != '\t' => out += &format!("[U+{:04X}]", c as u32),
            c => out.push(c),
        }
    }
    out
}

/// How far a label follows links, such as from a moved appointment to the appointment. No honest entry needs more, and
/// one of a changed client can point to itself.
const LINKS: usize = 4;

/// Turns entries into words.
#[derive(Clone, Copy)]
pub struct Words<'a> {
    pub state: &'a State,
    /// Zone of the device.
    pub zone: &'a str,
    /// Whether private entries may be named.
    pub private: bool,
    /// On a card that asks for a yes, another entry is described so that nobody can confuse it with a similar one.
    /// Then this is today.
    pub exact: Option<jiff::civil::Date>,
}

const NAMES: [&str; 13] = [
    "name",
    "substance",
    "vaccine",
    "device",
    "condition",
    "title",
    "summary",
    "place",
    "purpose",
    "text",
    "kind",
    "status",
    "accessor",
];

impl Words<'_> {
    /// The one thing that names an entry, such as the medicine or the substance. All versions during a conflict.
    pub fn label(&self, r: &Record) -> String {
        self.label_within(r, LINKS)
    }
    fn label_within(&self, r: &Record, links: usize) -> String {
        let mut out: Vec<String> = Vec::new();
        for d in versions(r) {
            let label = self.label_of(d, links);
            if !out.contains(&label) {
                out.push(label);
            }
        }
        out.join(" / ")
    }
    fn label_of(&self, d: &Json, links: usize) -> String {
        let named = |name: Option<String>| name.map_or_else(|| "unknown medicine".to_owned(), |n| clean(&n));
        if let Some(m) = d["medicine"].as_str() {
            return named(parse_id(m).and_then(|id| self.state.medicine_name(&id)));
        }
        if let Some((id, _)) = d["slot"].as_str().and_then(hl_schema::time::slot) {
            return named(self.state.regimen(&id).and_then(|r| r.medicine_name));
        }
        const FIELDS: [&str; 8] =
            ["regimen", "symptom", "appointment", "diagnosis", "allergy", "implant", "recommendation", "target"];
        if let Some(id) = FIELDS.iter().find_map(|f| parse_id(d[*f].as_str()?)) {
            return self.reference_within(&id, links.saturating_sub(1));
        }
        clean(NAMES.iter().find_map(|n| d[*n].as_str()).unwrap_or_default())
    }

    /// Everything that tells this entry from another one like it, as it is now.
    fn described(&self, id: &Id, today: jiff::civil::Date) -> String {
        let Some(r) = self.state.record(id).filter(|r| self.private || !hl_schema::is_private(&r.collection)) else {
            return self.reference(id);
        };
        if let Some(plan) = self.state.regimen(id) {
            let now = plan.on(today).or(plan.versions.last()).filter(|_| plan.conflict.is_none());
            let versions: Vec<_> = now.map_or_else(|| plan.versions.iter().collect(), |v| vec![v]);
            let words = versions.iter().map(|v| format!("{}, {}", dose(&v.dose), schedule(&v.schedule, self.zone)));
            let name = clean(plan.medicine_name.as_deref().unwrap_or("unknown medicine"));
            return format!("{name}, {}, since {}", words.collect::<Vec<_>>().join(" / "), clean(&plan.start));
        }
        let own = Some(id_hex(id));
        if let Some(a) = self.state.appointments().iter().find(|a| a["appointment"]["id"].as_str() == own.as_deref()) {
            let starts = a["starts"].as_array().into_iter().flatten().map(moment).collect::<Vec<_>>().join(" / ");
            let data = &a["appointment"]["data"];
            let more = [&data["clinician"]["name"], &data["clinician"]["specialty"], &data["purpose"]];
            let more: String = more.iter().filter_map(|v| v.as_str()).map(|v| format!(", {}", clean(v))).collect();
            return format!("{starts}{more}");
        }
        self.short_line(&r)
    }

    /// Another entry in words; "unknown" if it is missing.
    pub fn reference(&self, id: &Id) -> String {
        self.reference_within(id, LINKS)
    }
    fn reference_within(&self, id: &Id, links: usize) -> String {
        match self.state.record(id) {
            Some(r) if hl_schema::is_private(&r.collection) && !self.private => "private entry".into(),
            Some(_) if links == 0 => format!("entry {}", &id_hex(id)[..8]),
            Some(r) => self.label_within(&r, links),
            None => format!("unknown entry {}", &id_hex(id)[..8]),
        }
    }

    /// The fields of one version, in the order of the type. Values can have several lines.
    pub fn details(&self, kind: &str, data: &Json) -> Vec<(String, String)> {
        let known = hl_schema::type_def(kind).map(|t| t.fields).unwrap_or_default();
        let empty = serde_json::Map::new();
        let data = data.as_object().unwrap_or(&empty);
        let mut names: Vec<&str> = known.iter().map(|f| f.name).filter(|n| data.contains_key(*n)).collect();
        names.extend(data.keys().map(String::as_str).filter(|k| !known.iter().any(|f| f.name == *k)));
        let shown = names.into_iter().filter(|n| !matches!(*n, "key" | "sha256" | "blob" | "places"));
        let value = |v: &Json| match v {
            Json::String(_) | Json::Array(_) => self.value(v),
            // Texts inside a group.
            _ if self.exact.is_some() => in_full(&self.value(v)),
            _ => self.value(v),
        };
        shown.map(|n| (clean(n).replace('_', " "), value(&data[n]))).collect()
    }

    fn value(&self, v: &Json) -> String {
        match v {
            Json::String(s) => match (parse_id(s), hl_schema::time::slot(s)) {
                (Some(id), _) => self.exact.map_or_else(|| self.reference(&id), |today| self.described(&id, today)),
                (None, Some((plan, planned))) => {
                    let planned = planned.strftime("%Y-%m-%d %H:%M");
                    let name = self.exact.and_then(|_| self.state.regimen(&plan)?.medicine_name);
                    name.map_or_else(|| planned.to_string(), |n| format!("{}, planned for {planned}", clean(&n)))
                }
                _ if self.exact.is_some() => in_full(s),
                _ => s.clone(),
            },
            Json::Array(a) => a.iter().map(|v| self.value(v)).collect::<Vec<_>>().join("; "),
            Json::Object(o) if o.contains_key("instant") => moment(v),
            Json::Object(o) if o.contains_key("rule") => schedule(&Schedule(v.clone()), self.zone),
            Json::Object(o) if o.contains_key("amount") && o.contains_key("unit") => {
                format!("{} {}", plain(&o["amount"]), unit(&plain(&o["unit"])))
            }
            // Test values and measurements, with the reference as the laboratory printed it.
            Json::Object(o) if o.contains_key("name") && o.contains_key("value") => {
                let mut out = format!("{} {}", plain(&o["name"]), plain(&o["value"]));
                out.extend(o.get("unit").map(plain).filter(|u| !u.is_empty()).map(|u| format!(" {}", unit(&u))));
                out.extend(o.get("reference").map(|r| format!(" [{}]", plain(r))));
                out
            }
            Json::Object(o) => o.values().map(plain).collect::<Vec<_>>().join(", "),
            other => plain(other),
        }
    }

    /// One line for a list. During a conflict it has every version.
    pub fn line(&self, r: &Record) -> String {
        let what = self.short_line(r);
        let title = type_title(&r.kind);
        let line = match what.as_str() {
            "" => title,
            w if w.starts_with('(') => format!("{title} {w}"),
            w => format!("{title}: {w}"),
        };
        line + marks(r)
    }
    /// The same without the type, for lists that show it elsewhere.
    pub fn short_line(&self, r: &Record) -> String {
        let label = self.label(r);
        let mut variants: Vec<String> = Vec::new();
        for data in versions(r) {
            let mut rest = Vec::new();
            // The unit stands behind its number.
            let counted = |name: &str| matches!(name, "amount" | "left");
            let has_number = ["amount", "left"].iter().any(|n| data[*n].is_string());
            for (name, v) in self.details(&r.kind, data) {
                let v = clean(&v);
                if v != label && !matches!(name.as_str(), "medicine" | "target") && (name != "unit" || !has_number) {
                    rest.push(match name.as_str() {
                        n if counted(n) => {
                            let v = clean(&format!("{v} {}", unit(data["unit"].as_str().unwrap_or_default())));
                            if n == "left" { format!("left: {}", v.trim()) } else { v }
                        }
                        "slot" => format!("planned for {v}"),
                        _ => format!("{name}: {v}"),
                    });
                }
            }
            let text = rest.join(", ");
            if !variants.contains(&text) {
                variants.push(text);
            }
        }
        let rest = variants.join(" / ");
        match (label.is_empty(), rest.is_empty()) {
            (_, true) => label,
            (true, false) => format!("({rest})"),
            (false, false) => format!("{label} ({rest})"),
        }
    }
}

/// Every version that counts: one, or several during a conflict.
pub fn versions(r: &Record) -> Vec<&Json> {
    if r.versions.is_empty() { vec![&r.data] } else { r.versions.iter().collect() }
}

/// What a reader must know about an entry besides its data.
pub fn marks(r: &Record) -> &'static str {
    match r {
        _ if r.set_aside => " [does not count, see `hl history`]",
        _ if !r.versions.is_empty() => " [conflict]",
        _ if r.corrected => " [corrected]",
        _ => "",
    }
}

fn plain(v: &Json) -> String {
    match v {
        Json::String(s) => s.clone(),
        Json::Object(o) => o.values().map(plain).collect::<Vec<_>>().join(" "),
        other => other.to_string(),
    }
}

/// Local time and zone, as it was on the clock.
pub fn moment(v: &Json) -> String {
    let local = clean(v["local"].as_str().unwrap_or("?")).replace('T', " ");
    format!("{} ({})", local.get(..16).unwrap_or(&local), clean(v["zone"].as_str().unwrap_or("?")))
}
