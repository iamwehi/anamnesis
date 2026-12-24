//! One plain statement: a sentence, list item or table row that holds nothing but what it states.
//!
//! What a page may say around a name cannot be listed: "no asthma since the inhaler", "ruled out in 2010
//! but diagnosed later". So nothing is searched for here. The whole sentence has to have a known form,
//! and so do the label and the headings over it; everything else is no statement.
use crate::backing::{has, tokens};
use crate::text::Text;
use crate::whose;
use std::ops::Range;

/// Headings and labels made of these words change nothing about what stands below them.
const HEADINGS: &[&str] = &[
    "diagnosis", "diagnoses", "problem", "problems", "list", "medical", "condition", "conditions", "disease", "diseases", "history", "past", "assessment", "impression", "conclusion", "conclusions", "finding",
    "findings", "summary", "result", "results", "status", "state", "current", "medicine", "medicines", "medication", "medications", "drug", "drugs", "allergy", "allergies", "change", "changes", "to", "your", "the", "and", "of",
    "plan", "discharge", "clinical", "letter", "report", "notes", "treatment", "name", "main", "other", "secondary", "primary", "date", "patient", "doctor", "clinic",
    "diagnosa", "daftar", "masalah", "riwayat", "penyakit", "medis", "kesimpulan", "kesan", "hasil", "pemeriksaan", "ringkasan", "obat", "obat-obatan", "alergi", "perubahan", "terapi", "pengobatan", "saat", "ini", "dan",
    "utama", "kondisi", "nama", "pulang", "tanggal", "pasien", "dokter", "klinik",
    "chẩn", "đoán", "danh", "sách", "vấn", "đề", "tiền", "sử", "bệnh", "lý", "kết", "luận", "quả", "khám", "tóm", "tắt", "đánh", "giá", "thuốc", "dị", "ứng", "thay", "đổi", "điều", "trị", "hiện", "tại", "và", "tình", "trạng",
    "tên", "chính", "xuất", "viện", "đơn", "phòng", "khoa", "ngày", "bác", "sĩ", "nhân",
];

pub struct Statement {
    /// Its words before the place, without a list mark and a harmless label.
    pub before: Vec<String>,
    pub after: Vec<String>,
    /// All its words, with the label.
    pub words: Vec<String>,
    /// Nothing else stands on its lines after it.
    pub alone: bool,
}

fn blank(line: &str) -> bool {
    line.trim().is_empty()
}
fn closed(line: &str) -> bool {
    line.trim_end().ends_with(['.', '!', '?'])
}
fn goes_on(line: &str) -> bool {
    line.trim_start().starts_with(|c: char| c.is_lowercase() || matches!(c, '(' | ',' | ';' | '/' | '&'))
}
fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}
/// Only words that a heading may have, and a number only in front: "2. Diagnosis", not "Diagnosis 2010".
fn harmless(words: &[String]) -> bool {
    let number = |t: &String| t.chars().all(|c| c.is_ascii_digit());
    let first = words.iter().take_while(|t| *t == "|").count();
    let words = &words[first + usize::from(words.get(first).is_some_and(number) && words.get(first + 1).is_some_and(|t| t == "." || t == ")"))..];
    // "Medicines on discharge", but not "On treatment".
    let on = |i: usize| i > 0 && words[i] == "on" && words.get(i + 1).is_some_and(|t| t == "discharge" || t == "admission");
    let mut spoken = (0..words.len()).filter(|&i| words[i].contains(char::is_alphanumeric) && !on(i)).peekable();
    spoken.peek().is_some() && spoken.all(|i| has(HEADINGS, &words[i]) || (i > 1 && on(i - 1)))
}
/// "Weight: 70 kg"
fn labelled(line: &str) -> bool {
    line.split_once(':').is_some_and(|(label, _)| (1..=3).contains(&label.split_whitespace().count()) && !label.contains(|c: char| c.is_ascii_digit()))
}

impl Statement {
    pub fn at(text: &Text, at: &Range<usize>) -> Option<Self> {
        if whose::others(text, at) {
            return None;
        }
        let all = text.lines();
        let (mut top, mut bottom) = (text.line_number(at.start), text.line_number(at.end.saturating_sub(1)));
        // A sentence that goes on in the next line.
        let wraps = |i: usize| !blank(all[i]) && !closed(all[i]) && !all[i].trim_start().starts_with('#') && goes_on(all[i + 1]) && !whose::is_item(all[i + 1]);
        while top > 0 && wraps(top - 1) {
            top -= 1;
        }
        while bottom + 1 < all.len() && wraps(bottom) {
            bottom += 1;
        }
        let offset: usize = all[..top].iter().map(|l| l.len() + 1).sum();
        let whole = all[top..=bottom].join(" ");
        let source = text.source(at);
        let (from, to) = (source.start - offset, source.end - offset);
        let to = from + whole[from..to].trim_end_matches(|c: char| c.is_whitespace() || matches!(c, '.' | '!')).len();

        // A sentence ends where the next one starts with a capital.
        let ends: Vec<usize> = whole
            .match_indices(['.', '!', '?'])
            .map(|(i, _)| i)
            .filter(|&i| {
                let rest = &whole[i + 1..];
                blank(rest) || (rest.starts_with(char::is_whitespace) && rest.trim_start().starts_with(char::is_uppercase))
            })
            .collect();
        let start = ends.iter().rev().find(|&&i| i < from).map_or(0, |i| i + 1);
        let end = ends.iter().find(|&&i| i >= to).copied();
        let sentence = &whole[start..end.unwrap_or(whole.len())];
        if sentence.contains("~~") || end.is_some_and(|i| whole[i..].starts_with('?')) {
            return None;
        }
        let alone = end.is_none_or(|i| blank(&whole[i + 1..]));
        let item = whose::is_item(all[top]);
        if let Some(next) = all.get(bottom + 1).filter(|l| alone && !blank(l)) {
            let new = whose::is_item(next) || labelled(next) || harmless(&tokens(next));
            if goes_on(next) && !whose::is_item(next) || (end.is_none() && !new) {
                return None;
            }
        }
        if !fits_under(&all, top, item, start == 0) {
            return None;
        }

        let mut before = tokens(&whole[start..from]);
        let mark = before.iter().take_while(|t| matches!(t.as_str(), "-" | "–" | "•" | "+" | "|")).count();
        before.drain(..mark);
        if before.len() >= 2 && before[0].chars().all(|c| c.is_ascii_digit()) && matches!(before[1].as_str(), "." | ")") {
            before.drain(..2);
        }
        if let Some(i) = before.iter().rposition(|t| t == ":")
            && harmless(&before[..i])
            && before[..i].iter().all(|t| t != ":")
        {
            before.drain(..=i);
        }
        Some(Self { before, after: tokens(&whole[to..end.unwrap_or(whole.len())]), words: tokens(sentence), alone })
    }
}

/// What stands above changes nothing: headings are harmless, and no sentence runs into this one.
fn fits_under(all: &[&str], top: usize, item: bool, begins: bool) -> bool {
    let Some(title) = all.iter().position(|l| !blank(l)).filter(|t| *t < top) else { return true };
    // The first line is most often a name: "Harbour Clinic", but not "At birth".
    let named = |line: &str| !line.trim_end().ends_with(':') && line.split_whitespace().all(|w| !w.starts_with(char::is_lowercase) || harmless(&tokens(w)));
    let fits = |i: usize| harmless(&tokens(all[i])) || (i == title && named(all[i]));
    let row = all[top].contains('|');
    if row && let Some(head) = (0..top).rev().take_while(|&i| all[i].contains('|')).last()
        && !harmless(&tokens(all[head]))
    {
        return false;
    }
    // `apart`: a blank line is between. `open`: no heading of a lower rank was found yet.
    let (mut rank, mut near, mut apart, mut open) = (usize::MAX, true, false, true);
    for i in (title..top).rev() {
        let line = all[i];
        if blank(line) {
            apart = true;
            continue;
        }
        if item && whose::is_item(line) && !line.trim_start().starts_with('#') && indent(line) >= indent(all[top]) {
            continue;
        }
        let short = !closed(line) && !line.contains(':') && !line.trim_end().ends_with(',') && line.split_whitespace().count() <= 6;
        match whose::heading(line) {
            Some(r) if r < 8 => {
                if r < rank && !fits(i) {
                    return false;
                }
                rank = rank.min(r);
                open = false;
            }
            _ if !open => {}
            // "Family history", "In 2010:", or the line that a list belongs to.
            Some(_) => {
                if !fits(i) {
                    return false;
                }
                open = false;
            }
            None if (short && (near || !apart)) || (near && item) => {
                if !fits(i) {
                    return false;
                }
                open = false;
            }
            // "Family history: father had a stroke." may go on in the next line.
            None if !apart && labelled(line) && !labelled(all[top]) && !row && !fits(i) && !line.split_once(':').is_some_and(|(label, _)| harmless(&tokens(label))) => return false,
            None if near && !apart && begins && !closed(line) && !labelled(line) && i != title => return false,
            None => {}
        }
        near = false;
    }
    true
}
