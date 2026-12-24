//! Whose words these are: about the patient as they are now, or about a relative, a condition or the past.
//!
//! "Mother: anaphylaxis" says nothing about the patient, and "in case of anaphylaxis" not that it happened.
//! When in doubt, the words support nothing.
use crate::backing::{ends_sentence, holds, starts_with, tokens};
use crate::text::Text;
use std::ops::Range;

/// Relatives and other people. In Indonesian and Vietnamese some of these also address the patient;
/// then the user gets a note too many, which is better than one too few.
const OTHERS: &[&str] = &[
    "family", "familial", "relative", "relatives", "mother", "father", "mum", "mom", "dad", "parent", "parents", "brother", "brothers", "sister", "sisters", "sibling", "siblings", "son", "sons", "daughter",
    "daughters", "child", "children", "wife", "husband", "spouse", "partner", "uncle", "uncles", "aunt", "aunts", "cousin", "cousins", "grandmother", "grandfather", "grandparent", "grandparents", "grandson",
    "granddaughter", "maternal", "paternal", "nephew", "niece", "twin", "stepmother", "stepfather", "fh", "fhx", "neighbour", "neighbor", "friend", "donor", "roommate", "people", "someone", "anyone",
    "another patient", "another person", "other patient", "other patients",
    "keluarga", "famili", "kerabat", "ibu", "bapak", "ayah", "orangtua", "orang tua", "saudara", "saudari", "kakak", "adik", "anak", "istri", "isteri", "suami", "kakek", "nenek", "paman", "bibi", "tante",
    "sepupu", "mertua", "cucu", "keponakan", "kembaran", "tetangga", "teman", "pasien lain", "orang lain",
    "gia đình", "cha", "mẹ", "bố", "anh trai", "anh ruột", "chị gái", "chị ruột", "em trai", "em gái", "em ruột", "anh em", "chị em", "anh chị", "con trai", "con gái", "con ruột", "vợ", "chồng", "ông nội",
    "ông ngoại", "bà nội", "bà ngoại", "ông bà", "cô ruột", "chú ruột", "bác ruột", "dì", "cậu ruột", "anh họ", "chị họ", "em họ", "họ hàng", "người thân", "người nhà", "người khác", "bệnh nhân khác",
    "hàng xóm", "bạn bè", "anh :", "chị :", "em :", "ông :", "bà :", "con :", "cô :", "chú :", "bác :",
    "familia", "familiar", "familiares", "madre", "padre", "padres", "hermano", "hermana", "hermanos", "hermanas", "hijo", "hija", "hijos", "hijas", "abuelo", "abuela", "abuelos", "tío", "tía", "primo",
    "prima", "esposo", "esposa",
];
/// These hold a word from above and are not about another person.
const NOT_OTHERS: &[&str] = &[
    "family medicine", "family doctor", "family physician", "family practice", "family clinic", "family health", "reach of children", "away from children", "child health", "dokter keluarga", "dokter anak",
    "spesialis anak", "poli anak", "klinik anak", "jangkauan anak", "jangkauan anak-anak", "bác sĩ gia đình", "child-pugh",
];
const CONDITIONAL: &[&str] = &[
    "if", "unless", "in case", "in the event", "should you", "should there", "whenever", "when", "provided", "suppose", "jika", "jikalau", "bila", "apabila", "kalau", "seandainya", "andai", "ketika", "dalam hal", "nếu",
    "khi", "trong trường hợp", "giả sử", "trừ phi", "si", "en caso", "cuando",
];
/// What was so once and may not be so now.
const PAST: &[&str] = &[
    "previously", "formerly", "initially", "originally", "at first", "in the past", "used to", "sebelumnya", "awalnya", "semula", "mulanya", "dulu", "dulunya", "dahulu", "trước đây", "trước đó", "trước kia", "ban đầu",
    "lúc đầu", "anteriormente", "previamente", "inicialmente", "al principio",
];

fn is_other(words: &[String]) -> bool {
    let bare = |t: &String| {
        let t = t.strip_suffix("'s").or(t.strip_suffix('\'')).unwrap_or(t);
        t.strip_suffix("nya").filter(|r| r.len() > 2).unwrap_or(t).to_string()
    };
    let plain: Vec<String> = words.iter().map(bare).collect();
    let mut i = 0;
    while i < words.len() {
        if let Some(n) = NOT_OTHERS.iter().filter_map(|p| starts_with(&words[i..], p)).max() {
            i += n;
            continue;
        }
        // "half-brother", "mother/father"
        let part = plain[i].split(['-', '/']).any(|w| OTHERS.contains(&w));
        if part || OTHERS.iter().any(|p| starts_with(&plain[i..], p).is_some()) {
            return true;
        }
        i += 1;
    }
    false
}
fn is_conditional(words: &[String]) -> bool {
    // "Once stable", but not "once daily".
    let once = (0..words.len()).any(|i| {
        let next = words.get(i + 1).map_or("", String::as_str);
        words[i] == "once" && next.starts_with(char::is_alphabetic) && !matches!(next, "daily" | "a" | "per" | "every" | "each" | "weekly" | "monthly" | "nightly" | "in" | "at" | "or" | "and" | "only")
    });
    once || CONDITIONAL.iter().any(|p| holds(words, p))
}

pub(crate) fn is_item(line: &str) -> bool {
    let line = line.trim_start();
    let number = line.trim_start_matches(|c: char| c.is_ascii_digit());
    line.starts_with(['-', '•', '|', '#', '–', '+']) || line.starts_with("* ") || (number.len() < line.len() && number.starts_with(['.', ')']))
}
/// Rank of a heading: 1 to 6 for "#", 7 for a line in bold, 8 for "Medicines:".
pub(crate) fn heading(line: &str) -> Option<usize> {
    let line = line.trim();
    let marks = line.len() - line.trim_start_matches('#').len();
    let inner = line.trim_matches(['*', '_', ' ']);
    if marks > 0 {
        Some(marks.min(6))
    } else if line.len() > 4 && line.starts_with("**") && line.ends_with("**") && !line[2..line.len() - 2].contains("**") {
        Some(7)
    } else if inner.ends_with(':') && !line.starts_with('|') {
        Some(8)
    } else {
        // "Family history" or "Brother" on a line of its own.
        let words = tokens(line);
        let short = words.len() <= 4 && !is_item(line) && !words.iter().any(|t| ends_sentence(t) || matches!(t.as_str(), ":" | ","));
        (short && is_other(&words)).then_some(8)
    }
}

/// What has to be read together with one place in a text.
pub struct Place {
    /// Its lines and those that they run on from or into.
    lines: Vec<String>,
    /// Its own sentence, up to the place and after it.
    before: Vec<String>,
    after: Vec<String>,
    /// The headings above it, and the first row of a table.
    headings: Vec<Vec<String>>,
}
impl Place {
    pub fn new(text: &Text, at: &Range<usize>) -> Self {
        let all = text.lines();
        let (first, last) = (text.line_number(at.start), text.line_number(at.end.saturating_sub(1)));
        let blank = |i: usize| all[i].trim().is_empty();
        // Line `i + 1` goes on from line `i`.
        let runs_on = |i: usize| !blank(i) && !blank(i + 1) && !is_item(all[i + 1]) && !all[i].trim_end().ends_with(['.', ';', '!', '?']);
        let mut start = first;
        while start > 0 && first - start < 2 && runs_on(start - 1) {
            start -= 1;
        }
        let mut end = last;
        while end + 1 < all.len() && end - last < 2 && runs_on(end) {
            end += 1;
        }
        // A new line with a capital is most often a new sentence.
        let mut same = last;
        while same < end && (all[same].trim_end().ends_with(',') || all[same + 1].trim_start().starts_with(char::is_lowercase)) {
            same += 1;
        }
        let (own_start, own_end) = (text.line_start(at.start), text.line_end(at.end.saturating_sub(1)).max(at.end));
        let mut before = tokens(&all[start..first].join("\n"));
        before.extend(tokens(text.raw(&(own_start.min(at.start)..at.start))));
        before.drain(..before.iter().rposition(|t| ends_sentence(t)).map_or(0, |i| i + 1));
        let mut after = tokens(text.raw(&(at.end..own_end)));
        after.extend(tokens(&all[last + 1..=same].join("\n")));
        after.truncate(after.iter().position(|t| ends_sentence(t)).unwrap_or(after.len()));

        let mut headings = vec![];
        // `gap`: a blank line below some content, which ends a paragraph. Right below a heading it does not.
        let (mut rank, mut empty, mut gap) = (usize::MAX, false, false);
        for i in (0..first).rev() {
            if blank(i) {
                empty = true;
                continue;
            }
            let words = tokens(all[i]);
            let rank_here = heading(all[i]);
            gap |= empty && rank_here.is_none();
            match rank_here {
                // "Medicines:" ends with its paragraph, "## Medicines" does not.
                Some(r) if r < rank => {
                    if r < 8 || !gap {
                        headings.push(words);
                    }
                    rank = r;
                }
                Some(_) => {}
                None => {}
            }
        }
        if all[first].contains('|') {
            let top = (0..first).rev().take_while(|&i| all[i].contains('|')).last();
            headings.extend(top.map(|i| tokens(all[i])));
        }
        let lines = all[start..=end].iter().map(|l| l.to_string()).collect();
        Self { lines, before, after, headings }
    }

    /// About a relative or another person, or on one line with them.
    pub fn is_about_others(&self) -> bool {
        is_other(&tokens(&self.lines.join("\n"))) || self.headings.iter().any(|h| is_other(h))
    }
    pub fn is_conditional(&self) -> bool {
        is_conditional(&self.before) || is_conditional(&self.after) || self.headings.iter().any(|h| is_conditional(h))
    }
    pub fn is_past(&self) -> bool {
        PAST.iter().any(|p| holds(&self.before, p) || holds(&self.after, p))
    }
}

/// The words at this place may be about somebody else.
pub fn others(text: &Text, at: &Range<usize>) -> bool {
    Place::new(text, at).is_about_others()
}
