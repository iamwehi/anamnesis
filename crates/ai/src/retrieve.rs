//! Picks the records that matter for a question, on the device, and writes them compactly for the model.
use crate::config::MAX_RECORD_BYTES;
use crate::dates;
use crate::text::{self, Text, spaceless};
use anamnesis_core::model::*;
use anamnesis_core::rules::RecordView;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

/// Confirmed records only: nothing else is a fact.
pub struct Facts<'a> {
    pub all: Vec<&'a Record>,
    by_id: HashMap<&'a str, usize>,
    /// Records that each record mentions.
    links: Vec<Vec<usize>>,
}

impl<'a> Facts<'a> {
    pub fn new(records: &'a [Record]) -> Self {
        let all: Vec<&Record> = records.iter().filter(|r| r.envelope.state == RecordState::Confirmed).collect();
        let by_id: HashMap<&str, usize> = all.iter().enumerate().map(|(i, r)| (r.envelope.id.as_str(), i)).collect();
        let links = all
            .iter()
            .map(|r| {
                let mut found = vec![];
                strings(&serde_json::to_value(&r.body).unwrap_or_default(), &mut |s| found.extend(by_id.get(s)));
                found
            })
            .collect();
        Self { all, by_id, links }
    }
    pub fn find(&self, id: &str) -> Option<&'a Record> {
        self.index(id).map(|i| self.all[i])
    }
    pub fn index(&self, id: &str) -> Option<usize> {
        self.by_id.get(id).copied()
    }
}
impl RecordView for Facts<'_> {
    fn get(&self, id: &str) -> Option<Record> {
        self.find(id).cloned()
    }
    fn list(&self, kind: RecordKind) -> Vec<Record> {
        self.all.iter().filter(|r| r.body.kind() == kind).map(|r| (*r).clone()).collect()
    }
}

fn strings(value: &Value, f: &mut impl FnMut(&str)) {
    match value {
        Value::String(s) => f(s),
        Value::Array(a) => a.iter().for_each(|v| strings(v, f)),
        Value::Object(o) => o.values().for_each(|v| strings(v, f)),
        _ => {}
    }
}

/// The date something happened, for ordering and for questions about a month.
pub fn date_of(body: &Body) -> Option<&str> {
    let date = match body {
        Body::Regimen { value } => Some(&value.effective_from),
        Body::Intake { value } => Some(&value.happened_at),
        Body::Appointment { value } => value.planned_for.as_ref(),
        Body::Visit { value } => Some(&value.happened_at),
        Body::Recommendation { value } => value.due.as_ref(),
        Body::Allergy { value } => value.first_seen.as_ref(),
        Body::Condition { value } => value.began.as_ref(),
        Body::Symptom { value } => value.began.as_ref(),
        Body::SymptomEntry { value } => Some(&value.happened_at),
        Body::LabResult { value } => value.taken_at.as_ref().or(value.reported_at.as_ref()),
        Body::Measurement { value } => Some(&value.happened_at),
        Body::Vaccination { value } => Some(&value.given_at),
        Body::Procedure { value } => Some(&value.happened_at),
        Body::Imaging { value } => Some(&value.happened_at),
        Body::Implant { value } => value.placed_at.as_ref(),
        Body::Habit { value } => value.from.as_ref(),
        Body::Document { value } => value.issued_at.as_ref(),
        Body::DeviceAlert { value } => Some(&value.happened_at),
        Body::DailySummary { value } => return Some(&value.day),
        _ => None,
    };
    date.and_then(|d| d.start.as_deref())
}

/// Always sent, whatever the question.
pub fn is_allergy(r: &Record) -> bool {
    match &r.body {
        Body::Allergy { .. } => true,
        Body::SectionStatus { value } => value.section == RecordKind::Allergy,
        _ => false,
    }
}
/// Many and small, or long: sent only when the question points at them.
fn is_bulk(kind: RecordKind) -> bool {
    use RecordKind::*;
    matches!(kind, Intake | SymptomEntry | Measurement | DailySummary | Session | Stream | DeviceAlert | Document)
}

/// Words that point at a kind of record, in English and a few words from other likely languages.
const HINTS: &[(&[&str], &[RecordKind])] = {
    use RecordKind::*;
    &[
        (
            &[
                "medicine", "medicines", "medication", "medications", "drug", "drugs", "dose", "doses", "dosage", "pill", "pills", "tablet", "tablets", "prescription", "prescribed", "taking",
                "obat", "dosis", "thuốc", "medicina", "medicamento", "gamot",
            ],
            &[Course, Regimen, Product],
        ),
        (&["took", "take", "taken", "skip", "skipped", "missed"], &[Intake, Course, Regimen]),
        (&["result", "results", "lab", "labs", "blood", "test", "tests", "hasil", "xét", "análisis"], &[LabResult, Measurement]),
        (&["symptom", "symptoms", "pain", "ache", "feel", "gejala", "triệu", "síntoma"], &[Symptom, SymptomEntry]),
        (&["appointment", "appointments", "booked"], &[Appointment]),
        (&["visit", "visits", "doctor", "doctors", "clinic", "hospital", "dokter", "bác"], &[Visit, Provider, Appointment]),
        (&["advice", "advised", "recommend", "recommended", "recommendation", "recommendations", "told", "should", "back"], &[Recommendation]),
        (&["vaccine", "vaccines", "vaccination", "vaccinations", "vaccinated", "shot", "shots", "vaksin"], &[Vaccination]),
        (&["condition", "conditions", "diagnosis", "diagnosed", "disease", "penyakit", "bệnh"], &[Condition]),
        (&["surgery", "operation", "procedure", "procedures"], &[Procedure]),
        (&["scan", "xray", "mri", "ct", "ultrasound", "imaging"], &[Imaging, Implant]),
        (&["family", "mother", "father", "brother", "sister"], &[FamilyHistory]),
        (&["steps", "sleep", "heart", "weight", "pressure"], &[DailySummary, Measurement, Session]),
        (&["document", "documents", "letter", "paper"], &[Document]),
    ]
};
const STOP: &[&str] = &[
    "the", "and", "was", "were", "why", "what", "when", "which", "who", "how", "did", "does", "for", "are", "have", "has", "had", "with", "from", "that", "this", "any", "still", "there", "about",
    "many", "much", "you", "your", "been", "into", "than", "then", "can", "could", "would", "will", "since", "last",
];

/// Words of a question: stems of up to five letters, or pairs of letters for scripts without spaces.
pub fn terms(question: &str) -> HashSet<String> {
    let norm = Text::new(question);
    let mut out = HashSet::new();
    for word in norm.norm().split(|c: char| !(c.is_alphanumeric() || spaceless(c))).filter(|w| !w.is_empty()) {
        let chars: Vec<char> = word.chars().collect();
        if spaceless(chars[0]) {
            out.extend(chars.windows(2).map(|w| w.iter().collect::<String>()));
        } else if chars.len() >= 3 && !STOP.contains(&word) {
            out.insert(chars.iter().take(5).collect());
        }
    }
    out
}
fn holds(text: &str, term: &str) -> bool {
    let anywhere = term.starts_with(spaceless);
    text.match_indices(term).any(|(i, _)| anywhere || !text[..i].ends_with(char::is_alphanumeric))
}

pub struct Shown {
    pub id: Id,
    /// "r1", "r2"...: short, and easy to check.
    pub alias: String,
    /// What the model saw of it: JSON objects, one on each line.
    pub text: String,
    /// Warning signs of a clinician, which are shown word for word.
    pub warning: Option<String>,
    /// Why this is not a plain fact, such as "not confirmed".
    pub label: Option<&'static str>,
}
pub fn warning_of(body: &Body) -> Option<String> {
    match body {
        Body::Recommendation { value } if value.kind == RecommendationKind::ReturnIf => Some(value.text.text.clone()),
        _ => None,
    }
}
/// The numbers that records hold, apart from aliases and links.
#[derive(Default)]
pub struct Numbers {
    plain: HashSet<String>,
    with_unit: HashSet<(String, String)>,
}
impl Numbers {
    pub fn add(&mut self, shown: &Shown) {
        shown.text.lines().for_each(|l| self.walk(&serde_json::from_str(l).unwrap_or_default()));
    }
    fn walk(&mut self, value: &Value) {
        let is_alias = |s: &str| s.strip_prefix('r').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        match value {
            Value::String(s) if !is_alias(s) => self.text(s),
            Value::Number(n) => self.text(&n.to_string()),
            Value::Array(a) => a.iter().for_each(|v| self.walk(v)),
            Value::Object(o) => {
                if let (Some(v), Some(u)) = (o.get("value").and_then(Value::as_str), o.get("unit").and_then(Value::as_str)) {
                    self.text(&format!("{v} {u}"));
                }
                o.values().for_each(|v| self.walk(v));
            }
            _ => {}
        }
    }
    fn text(&mut self, text: &str) {
        self.plain.extend(text::numbers(text).into_iter().flatten());
        self.plain.extend(text::spelled(text));
        self.with_unit.extend(text::measured(text).into_iter().flat_map(|(n, u)| n.into_iter().map(move |n| (n, u.clone()))));
    }
    /// Every number in `text` is here, with the same unit.
    pub fn support(&self, text: &str) -> bool {
        text::numbers(text).iter().all(|n| n.iter().any(|n| self.plain.contains(n)))
            && text::spelled(text).iter().all(|n| self.plain.contains(n))
            && text::measured(text).iter().all(|(n, u)| n.iter().any(|n| self.with_unit.contains(&(n.clone(), u.clone()))))
    }
}
pub struct Selection {
    /// Allergies first, then by date.
    pub shown: Vec<Shown>,
    /// Something that looked relevant did not fit.
    pub left_out: bool,
}
impl Selection {
    pub fn get(&self, alias: &str) -> Option<&Shown> {
        self.shown.iter().find(|s| s.alias == alias)
    }
    pub fn prompt(&self) -> String {
        self.shown.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n")
    }
}

/// `first` are records the caller needs whatever the words say, best first.
pub fn select(facts: &Facts, question: &str, first: &[usize]) -> Selection {
    let terms = terms(question);
    let texts: Vec<String> = facts.all.iter().map(|r| Text::new(&plain(r)).norm().to_string()).collect();
    let frequency: HashMap<&str, usize> = terms.iter().map(|t| (t.as_str(), texts.iter().filter(|x| holds(x, t)).count())).collect();
    let hinted: HashSet<RecordKind> = HINTS.iter().filter(|(words, _)| text::has_word(question, words)).flat_map(|(_, kinds)| kinds.iter().copied()).collect();
    let month = dates::month_named(question).map(|m| format!("{m:02}"));
    let year = text::numbers(question).into_iter().flatten().find(|n| n.len() == 4 && (n.starts_with("19") || n.starts_with("20")));
    let score = |i: usize| {
        let body = &facts.all[i].body;
        let date = date_of(body);
        let mut score: f64 = terms.iter().filter(|t| holds(&texts[i], t)).map(|t| 1.0 / (frequency[t.as_str()] as f64).sqrt()).sum();
        if hinted.contains(&body.kind()) {
            score += 0.5;
        }
        if month.is_some() && date.and_then(|d| d.get(5..7)) == month.as_deref() {
            score += 1.0;
        }
        if year.as_ref().is_some_and(|y| date.is_some_and(|d| d.starts_with(y.as_str()))) {
            score += 0.5;
        }
        score
    };
    let newest = |a: &usize, b: &usize| date_of(&facts.all[*b].body).cmp(&date_of(&facts.all[*a].body));
    let mut scores: Vec<(f64, usize)> = (0..facts.all.len()).map(|i| (score(i), i)).filter(|(s, _)| *s > 0.0).collect();
    scores.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| newest(&a.1, &b.1)));

    // Relevant: allergies, what the caller asked for, matches, and what those link to.
    let mut linked_from: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for (i, links) in facts.links.iter().enumerate() {
        for to in links {
            linked_from.entry(*to).or_default().push(i);
        }
    }
    let mut order: Vec<usize> = (0..facts.all.len()).filter(|i| is_allergy(facts.all[*i])).collect();
    order.extend(first);
    for i in first.iter().copied().chain(scores.iter().map(|(_, i)| *i)) {
        order.push(i);
        order.extend(&facts.links[i]);
        // The regimens of a course explain it; the hundreds of intakes of a medicine do not.
        order.extend(linked_from.get(&i).into_iter().flatten().filter(|j| !is_bulk(facts.all[**j].body.kind())));
    }
    let relevant = order.len();
    // Background, newest first: helps when the question and the records use different words or languages.
    let mut rest: Vec<usize> = (0..facts.all.len()).filter(|i| !is_bulk(facts.all[*i].body.kind())).collect();
    rest.sort_by(newest);
    order.extend(rest);

    let (mut chosen, mut seen, mut used, mut left_out) = (vec![], HashSet::new(), 0, false);
    for (n, i) in order.into_iter().enumerate() {
        if !seen.insert(i) {
            continue;
        }
        let size = render(facts.all[i], &HashMap::new(), &terms).len() + 32;
        if used + size > MAX_RECORD_BYTES && !is_allergy(facts.all[i]) {
            left_out |= n < relevant;
            continue;
        }
        used += size;
        chosen.push(i);
    }
    chosen.sort_by_key(|i| (!is_allergy(facts.all[*i]), date_of(&facts.all[*i].body), *i));
    let id = |i: usize| facts.all[i].envelope.id.as_str();
    let aliases: HashMap<&str, String> = chosen.iter().enumerate().map(|(n, i)| (id(*i), format!("r{}", n + 1))).collect();
    let shown = chosen.iter().map(|i| Shown { id: id(*i).into(), alias: aliases[id(*i)].clone(), text: render(facts.all[*i], &aliases, &terms), warning: warning_of(&facts.all[*i].body), label: None }).collect();
    Selection { shown, left_out }
}

/// The words of a record, for matching.
fn plain(r: &Record) -> String {
    let mut words = String::new();
    strings(&serde_json::to_value(&r.body).unwrap_or_default(), &mut |s| {
        words.push_str(s);
        words.push('\n');
    });
    words.push_str(r.envelope.note.as_deref().unwrap_or(""));
    words
}

fn render(r: &Record, aliases: &HashMap<&str, String>, terms: &HashSet<String>) -> String {
    let own = aliases.get(r.envelope.id.as_str()).cloned().unwrap_or_default();
    line(r, &own, &Style { alias: &|id| aliases.get(id).cloned(), terms, most: 4_000, unknown: Some("(a record not shown)") }, &[], vec![])
}

pub struct Style<'a> {
    pub alias: &'a dyn Fn(&str) -> Option<String>,
    /// Long text is cut to the part around these words.
    pub terms: &'a HashSet<String>,
    /// Bytes of one text.
    pub most: usize,
    /// What stands for a link to a record that has no alias. None: nothing shows that there is a link.
    pub unknown: Option<&'static str>,
}

/// Stands where a daily summary has no coverage. Without it the model would take the day for complete.
pub const COVERAGE_UNKNOWN: &str = "The source does not say how much of the day was measured";

/// One JSON object on one line: aliases for ids, no empty fields, readable times.
pub fn line(r: &Record, alias: &str, style: &Style, without: &[&str], extra: Vec<(&str, Value)>) -> String {
    let mut out = Map::new();
    out.insert("id".into(), Value::from(alias));
    out.insert("record".into(), serde_json::to_value(r.body.kind()).unwrap_or_default());
    let mut body = serde_json::to_value(&r.body).unwrap_or_default();
    if let Value::Object(fields) = tidy(body["data"]["value"].take(), style) {
        out.extend(fields.into_iter().filter(|(k, _)| k != "files" && !without.contains(&k.as_str())));
    }
    if let Body::DailySummary { value } = &r.body {
        let words = value.coverage.map_or(COVERAGE_UNKNOWN.to_string(), |c| format!("{c} % of the day was measured"));
        out.insert("coverage".into(), Value::from(words));
    }
    out.insert("source".into(), serde_json::to_value(r.envelope.source.kind).unwrap_or_default());
    if let Some(note) = &r.envelope.note {
        out.insert("note".into(), tidy(Value::from(note.clone()), style));
    }
    out.extend(extra.into_iter().map(|(k, v)| (k.to_string(), v)));
    Value::Object(out).to_string()
}

fn tidy(value: Value, style: &Style) -> Value {
    let empty = |v: &Value| match v {
        Value::Null => true,
        Value::Array(a) => a.is_empty(),
        Value::Object(o) => o.is_empty(),
        Value::String(s) => s.is_empty(),
        _ => false,
    };
    match value {
        Value::Object(mut o) if o.contains_key("value") && o.get("unit").and_then(Value::as_str) == Some("1") => {
            // "1" stands for "no unit".
            o.remove("unit");
            tidy(Value::Object(o), style)
        }
        // {"kind":"symptom","id":...}: the kind alone would still tell that there is one.
        Value::Object(o) if style.unknown.is_none() && o.get("id").and_then(Value::as_str).is_some_and(|id| is_uuid(id) && (style.alias)(id).is_none()) => Value::Null,
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, tidy(v, style))).filter(|(_, v)| !empty(v)).collect()),
        Value::Array(a) => Value::Array(a.into_iter().map(|v| tidy(v, style)).filter(|v| !empty(v)).collect()),
        // Timestamps; no other number in the schema is this large.
        Value::Number(n) if n.as_i64().is_some_and(|n| n.abs() > 100_000_000_000) => Value::from(dates::from_millis(n.as_i64().unwrap_or(0))),
        Value::String(s) => match (style.alias)(&s) {
            Some(alias) => Value::from(alias),
            None if is_uuid(&s) => style.unknown.map_or(Value::Null, Value::from),
            // Hidden characters could carry instructions that the user never saw.
            None => Value::from(clip(&text::visible(&s), style.terms, style.most)),
        },
        v => v,
    }
}
fn is_uuid(s: &str) -> bool {
    s.len() == 36 && s.bytes().enumerate().all(|(i, b)| if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() })
}

/// Long text, such as a scanned letter, is cut to the part around the first match.
fn clip(s: &str, terms: &HashSet<String>, most: usize) -> String {
    if s.len() <= most {
        return s.to_string();
    }
    let lower = s.to_lowercase();
    let hit = terms.iter().filter_map(|t| lower.find(t.as_str())).min().unwrap_or(0).min(s.len());
    let start = break_before(s, hit.saturating_sub(most / 4));
    let end = break_before(s, (start + most).min(s.len()));
    format!("{}{}{}", if start > 0 { "[cut] " } else { "" }, &s[start..end], if end < s.len() { " [cut]" } else { "" })
}

/// The last place up to `at` where text can be cut without changing a number: half of "150 mg" is "50 mg".
pub fn break_before(s: &str, at: usize) -> usize {
    if at >= s.len() {
        return s.len();
    }
    let part_of_number = |c: char| c.is_numeric() || matches!(c, '.' | ',' | '/' | '-' | '\u{2013}' | '\u{2212}' | '<' | '>' | '=' | '\u{2264}' | '\u{2265}' | '%' | '\u{d7}');
    let fits = |i: &usize| {
        let (before, after) = s.split_at(*i);
        let (Some(last), Some(next)) = (before.trim_end().chars().next_back(), after.trim_start().chars().next()) else { return true };
        let apart = before.ends_with(char::is_whitespace) || spaceless(last) || spaceless(next);
        apart && !part_of_number(next) && (!part_of_number(last) || before.ends_with('\n') || (last == '.' && before.ends_with(' ')))
    };
    (0..=at).rev().filter(|i| s.is_char_boundary(*i)).find(fits).unwrap_or(0)
}
