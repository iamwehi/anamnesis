//! Finds what a model quotes in the text it was given, and reads numbers from the text itself.
//! Models only point at words; every number in a record is parsed here.
use crate::{AiError, Result};
use anamnesis_core::model::{Comparator, Quantity};
use std::fmt::Write;
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;

/// Marks what a reader could not make out. Our transcription prompt asks for it.
pub const UNREADABLE: &str = "[unreadable]";

/// A boundary that untrusted text cannot contain, because it is made after the text.
pub fn nonce() -> Result<String> {
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).map_err(|_| AiError::Service("no secure random numbers".into()))?;
    let mut out = String::new();
    for b in bytes {
        let _ = write!(out, "{b:02x}");
    }
    Ok(out)
}

/// Text with a form for matching: NFKC, lower case, single spaces, no Markdown marks, nothing invisible.
pub struct Text {
    original: String,
    norm: String,
    /// For each byte of `norm`, the bytes of `original` it came from.
    from: Vec<(usize, usize)>,
}

/// Scripts written without spaces between words.
pub fn spaceless(c: char) -> bool {
    matches!(c as u32, 0x0e00..=0x0eff | 0x1000..=0x109f | 0x1780..=0x17ff | 0x3040..=0x30ff | 0x3400..=0x9fff)
}
/// A letter of a script with spaces, so that a neighbour of the same sort belongs to the same word.
fn is_letter(c: char) -> bool {
    c.is_alphabetic() && !spaceless(c)
}
/// Marks drawn over the character before them, such as a line through a digit.
fn is_overlay(c: char) -> bool {
    matches!(c as u32, 0x300..=0x36f | 0x20d0..=0x20ff)
}
fn is_dash(c: char) -> bool {
    matches!(c, '-' | '‒' | '–' | '—' | '―' | '−')
}
fn is_joiner(c: char) -> bool {
    matches!(c, '\u{200c}' | '\u{200d}')
}
/// Takes up no space on paper, so a reader cannot know that it is there.
fn is_invisible(c: char) -> bool {
    matches!(c as u32,
        0xad | 0x34f | 0x61c | 0x115f | 0x1160 | 0x17b4 | 0x17b5 | 0x180b..=0x180f | 0x200b..=0x200f | 0x202a..=0x202e | 0x2060..=0x206f
        | 0x2800 | 0x3164 | 0xfe00..=0xfe0f | 0xfeff | 0xffa0 | 0xfff9..=0xfffb | 0x1d173..=0x1d17a | 0xe0000..=0xe0fff)
}
/// Text without what a reader cannot see. Joiners stay, because some scripts need them.
pub fn visible(text: &str) -> String {
    text.chars()
        .filter(|c| !is_invisible(*c) || is_joiner(*c))
        .map(|c| match c {
            '\n' | '\t' => c,
            '\u{b}' | '\u{c}' | '\u{85}' | '\u{2028}' | '\u{2029}' => '\n',
            c if c.is_control() => ' ',
            c => c,
        })
        .collect()
}
/// Characters that have no business in a medical document and can hide or reorder text.
pub fn hides_something(text: &str) -> bool {
    text.chars().any(|c| matches!(c as u32, 0x202a..=0x202e | 0x2060..=0x206f | 0xe0000..=0xe0fff))
}
pub fn one_line(text: &str) -> String {
    visible(text).split_whitespace().collect::<Vec<_>>().join(" ")
}
/// Someone else's words inside a sentence of ours: short, on one line, and unable to end the quotation.
pub fn cited(text: &str) -> String {
    const MOST: usize = 80;
    let line = one_line(text);
    let mut out: String = line.chars().take(MOST).collect();
    if out.len() < line.len() {
        out.push('…');
    }
    quoted(&out)
}
/// The same without a limit, for words that must stay whole.
pub fn quoted(text: &str) -> String {
    let inner: String = one_line(text).chars().map(|c| if matches!(c, '"' | '“' | '”' | '„' | '«' | '»' | '＂' | '″' | '〝' | '〞') { '\'' } else { c }).collect();
    format!("\"{inner}\"")
}
/// Letters of different alphabets in one word, such as a Cyrillic "е" in "Metformin".
pub fn is_disguised(text: &str) -> bool {
    // Single Greek letters are normal in medicine: µg, IFN-γ, TNFα.
    let foreign = |c: char| {
        matches!(c as u32, 0x250..=0x2af | 0x400..=0x52f | 0x530..=0x58f | 0x13a0..=0x13ff | 0x1d00..=0x1dbf | 0x2c80..=0x2cff | 0xa4d0..=0xa4ff | 0xab30..=0xabbf)
            || matches!(c, 'ο' | 'ν' | 'ρ' | 'ι' | 'υ' | 'τ' | 'χ' | 'Α' | 'Β' | 'Ε' | 'Ζ' | 'Η' | 'Ι' | 'Κ' | 'Μ' | 'Ν' | 'Ο' | 'Ρ' | 'Τ' | 'Υ' | 'Χ')
    };
    let text: String = text.nfkc().filter(|c| !is_invisible(*c)).collect();
    text.split(|c: char| !c.is_alphabetic()).any(|w| w.contains(|c: char| c.is_ascii_alphabetic()) && w.contains(foreign))
}

impl Text {
    pub fn new(text: &str) -> Self {
        let original: String = text.nfc().collect();
        let (mut norm, mut from) = (String::new(), Vec::new());
        for (at, c) in original.char_indices().filter(|(_, c)| !is_invisible(*c)) {
            let source = (at, at + c.len_utf8());
            let mut push = |c: char| {
                let c = if c.is_whitespace() || matches!(c, '|' | '*' | '`' | '#' | '_') { ' ' } else { c };
                if c == ' ' && (norm.is_empty() || norm.ends_with(' ')) {
                    return;
                }
                norm.push(c);
                from.extend(std::iter::repeat_n(source, c.len_utf8()));
            };
            // "1½" must not become "11/2".
            if matches!(c, '¼' | '½' | '¾' | '⅓' | '⅔') {
                push(' ');
            }
            for k in std::iter::once(c).nfkc() {
                for l in k.to_lowercase() {
                    push(match l {
                        '⁄' => '/',
                        '\u{2010}' => '-',
                        l => l,
                    });
                }
            }
        }
        if norm.ends_with(' ') {
            norm.pop();
            from.pop();
        }
        Self { original, norm, from }
    }
    pub fn norm(&self) -> &str {
        &self.norm
    }
    pub fn whole(&self) -> Range<usize> {
        0..self.norm.len()
    }
    /// The original wording of a match, on one line and without Markdown marks.
    pub fn original(&self, at: &Range<usize>) -> String {
        if at.is_empty() {
            return String::new();
        }
        let slice = &self.original[self.from[at.start].0..self.from[at.end - 1].1];
        let plain: String = slice.chars().map(|c| if matches!(c, '|' | '*' | '`' | '#') { ' ' } else { c }).collect();
        plain.split_whitespace().collect::<Vec<_>>().join(" ")
    }
    /// The original with its marks and line breaks.
    pub fn raw(&self, at: &Range<usize>) -> &str {
        if at.is_empty() { "" } else { &self.original[self.from[at.start].0..self.from[at.end - 1].1] }
    }
    /// The bytes of the original that a match came from, as positions in `lines` joined again.
    pub fn source(&self, at: &Range<usize>) -> Range<usize> {
        if at.is_empty() { 0..0 } else { self.from[at.start].0..self.from[at.end - 1].1 }
    }
    /// The lines of the original, with their marks.
    pub fn lines(&self) -> Vec<&str> {
        self.original.split('\n').collect()
    }
    /// The line of `lines` that holds the character at this place.
    pub fn line_number(&self, at: usize) -> usize {
        self.from.get(at).map_or(0, |&(start, _)| self.original[..start].matches('\n').count())
    }
    /// Start of the line that holds this place.
    pub fn line_start(&self, at: usize) -> usize {
        let Some(&(original, _)) = self.from.get(at) else { return at };
        let line = self.original[..original].rfind('\n').map_or(0, |i| i + 1);
        self.from.partition_point(|&(start, _)| start < line)
    }

    /// End of the line that holds this place.
    pub fn line_end(&self, at: usize) -> usize {
        let Some(&(original, _)) = self.from.get(at) else { return self.norm.len() };
        let line = self.original[original..].find('\n').map_or(self.original.len(), |i| original + i);
        self.from.partition_point(|&(start, _)| start < line)
    }
    /// The words around a place, up to `most` on each side, within its sentence and line.
    pub fn around(&self, at: &Range<usize>, most: usize) -> (Vec<&str>, Vec<&str>) {
        let before = &self.norm[self.line_start(at.start).min(at.start)..at.start];
        let before = [". ", "; "].iter().filter_map(|e| before.rfind(e)).max().map_or(before, |i| &before[i + 2..]);
        let after = &self.norm[at.end..self.line_end(at.end.saturating_sub(1)).max(at.end)];
        let after = [". ", "; "].iter().filter_map(|e| after.find(e)).min().map_or(after, |i| &after[..i]);
        let mut left: Vec<&str> = before.split_whitespace().rev().take(most).collect();
        left.reverse();
        (left, after.split_whitespace().take(most).collect())
    }

    /// Every place where `quote` stands as whole words and whole numbers, and is not struck out.
    pub fn find(&self, quote: &str, within: &Range<usize>) -> Vec<Range<usize>> {
        let needle = Text::new(quote).norm;
        if needle.is_empty() || within.end > self.norm.len() || within.start > within.end {
            return vec![];
        }
        self.norm[within.clone()]
            .match_indices(&needle)
            .map(|(i, m)| within.start + i..within.start + i + m.len())
            .filter(|r| self.stands_alone(r) && !self.struck_out(r.start))
            .collect()
    }
    pub fn find_first(&self, quote: &str, within: &[Range<usize>]) -> Option<Range<usize>> {
        self.find_where(quote, within, |_| true)
    }
    pub fn find_where(&self, quote: &str, within: &[Range<usize>], fits: impl Fn(&Range<usize>) -> bool) -> Option<Range<usize>> {
        within.iter().find_map(|w| self.find(quote, w).into_iter().find(&fits))
    }
    /// The whole word as printed: "co-codamol" and "non-HDL cholesterol", not only their last part.
    pub fn whole_word(&self, at: &Range<usize>) -> Range<usize> {
        let (mut start, mut end) = (at.start, at.end);
        let part = |c: char| c == '-' || is_letter(c);
        if self.norm[start..].starts_with(is_letter)
            && let Some(rest) = self.norm[..start].strip_suffix('-').filter(|r| r.ends_with(is_letter))
        {
            start = rest.trim_end_matches(part).len();
        }
        if self.norm[..end].ends_with(is_letter)
            && let Some(rest) = self.norm[end..].strip_prefix('-').filter(|r| r.starts_with(is_letter))
        {
            end = self.norm.len() - rest.trim_start_matches(part).len();
        }
        start..end
    }
    /// The unit goes on beyond this place: "0.5 mg" in "0.5 mg/kg", or "250 mg" in "250 mg/5 ml".
    pub fn cuts_unit(&self, at: &Range<usize>) -> bool {
        const PER: [&str; 12] = ["kg", "m2", "hour", "hr", "h", "min", "minute", "ml", "l", "litre", "liter", "dl"];
        let after = self.norm[at.end..].trim_start();
        after.starts_with(['/', '^', '⋅', '·'])
            || after.strip_prefix("per ").is_some_and(|r| PER.contains(&r.split(|c: char| !c.is_alphanumeric()).next().unwrap_or("")))
            || self.norm[..at.start].trim_end().ends_with('/')
    }
    /// Inside Markdown's `~~`, which our transcription asks for where text is crossed out.
    fn struck_out(&self, at: usize) -> bool {
        let start = self.from[at].0;
        let line = self.original[..start].rfind('\n').map_or(0, |i| i + 1);
        self.original[line..start].matches("~~").count() % 2 == 1
    }

    /// What the original has between two neighbouring characters of `norm`.
    fn gap(&self, end: usize, start: usize) -> &str {
        if end == 0 || start >= self.from.len() {
            return " ";
        }
        self.original.get(self.from[end - 1].1..self.from[start].0).unwrap_or("")
    }
    /// Two digits that a reader sees as one number, although `norm` has a space between them:
    /// "5**0**", or "10 000" when the second part is a group of three.
    fn one_number(&self, end: usize, start: usize, group_of_three: bool) -> bool {
        let gap = self.gap(end, start);
        let mut chars = gap.chars();
        let single_space = chars.next().is_some_and(|c| c.is_whitespace() && c != '\n') && chars.next().is_none();
        (!gap.contains(char::is_whitespace) && !gap.contains('|')) || (single_space && group_of_three)
    }

    fn stands_alone(&self, at: &Range<usize>) -> bool {
        let needle = &self.norm[at.clone()];
        let (before, after) = (&self.norm[..at.start], &self.norm[at.end..]);
        let (Some(first), Some(last)) = (needle.chars().next(), needle.chars().next_back()) else { return false };
        let touching = before.chars().next_back();
        let digits_at_end = |s: &str| s.len() - s.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        let digits_at_start = |s: &str| s.len() - s.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        // "." "," "·" "'" ":" "/" and so on, but no letter, space or bracket.
        let links = |c: char| !(c.is_whitespace() || c.is_alphabetic() || c.is_numeric() || matches!(c, '(' | ')' | '|'));
        if after.starts_with(is_overlay) {
            return false;
        }
        if first.is_ascii_digit() || matches!(first, '.' | ',') {
            // Not the tail of "25", "2.5", ".5", "1/2", "1-2", "1 to 2", "<5", "1 500" or "[unreadable]5".
            let trimmed = before.trim_end();
            let ends_in_digit = |s: &str| s.trim_end().ends_with(char::is_numeric);
            let cut = |s: &'_ str, word: &str| s.strip_suffix(word).is_some_and(ends_in_digit);
            if touching.is_some_and(|c| c.is_numeric() || matches!(c, ']' | '.' | ',' | '·' | '٫' | '˙' | '‧') || is_overlay(c))
                || trimmed.ends_with(['<', '>', '≤', '≥'])
                || touching.is_some_and(|c| links(c) && before[..before.len() - c.len_utf8()].ends_with(char::is_numeric))
                || trimmed.chars().next_back().filter(|c| is_dash(*c)).is_some_and(|c| ends_in_digit(&trimmed[..trimmed.len() - c.len_utf8()]))
                || [" to", " or"].iter().any(|w| cut(trimmed, w))
            {
                return false;
            }
            let earlier = digits_at_end(trimmed);
            let after_letter = trimmed[..trimmed.len() - earlier].ends_with(char::is_alphabetic);
            if touching == Some(' ') && earlier > 0 && self.one_number(trimmed.len(), at.start, digits_at_start(needle) == 3 && earlier <= 3 && !after_letter) {
                return false;
            }
        } else if is_letter(first) && touching.is_some_and(|c| is_letter(c) || is_overlay(c)) {
            return false;
        }
        if !last.is_ascii_digit() {
            return !(is_letter(last) && after.starts_with(is_letter));
        }
        let mut next = after.chars();
        if let Some(c) = next.next()
            && (c.is_numeric() || c == '[' || (links(c) && next.next().is_some_and(char::is_numeric)))
        {
            return false;
        }
        // Not "10" of "10 000", nor "1" of "1 - 2 tablets" or "1 to 2".
        let rest = after.trim_start();
        let start = self.norm.len() - rest.len();
        if !(first.is_ascii_digit() || matches!(first, '<' | '>' | '≤' | '≥')) || rest.is_empty() || rest.len() == after.len() {
            return true;
        }
        let more = digits_at_start(rest);
        let same_number = more > 0 && self.one_number(at.end, start, more == 3 && digits_at_end(needle) <= 3);
        !same_number && (self.gap(at.end, start).contains(['|', '\n']) || !starts_range(rest))
    }
}

/// A number and unit as written.
#[derive(Debug, Clone, PartialEq)]
pub struct Amount {
    pub quantity: Quantity,
    /// "1.000" could be one or a thousand, depending on the country.
    pub check_separator: bool,
}

pub fn number_word(word: &str) -> Option<&'static str> {
    Some(match word {
        "one" | "satu" | "một" | "un" | "una" | "uno" | "isa" | "isang" => "1",
        "two" | "dua" | "hai" | "dos" | "dalawa" | "dalawang" => "2",
        "three" | "tiga" | "tres" | "tatlo" | "tatlong" => "3",
        "four" | "empat" | "bốn" | "cuatro" | "apat" => "4",
        "half" | "setengah" | "nửa" | "media" | "medio" | "kalahati" => "0.5",
        _ => return None,
    })
}

/// A decimal with a point, from digits and separators. None when "1,000" could mean two things.
fn decimal(token: &str) -> Option<(String, bool)> {
    let token = token.trim_end_matches(['.', ',']);
    let (dots, commas) = (token.matches('.').count(), token.matches(',').count());
    let grouped = |sep: char| {
        let mut parts = token.split(sep);
        parts.next().is_some_and(|p| (1..=3).contains(&p.len()) && p != "0") && parts.all(|p| p.len() == 3)
    };
    let (text, check) = match (dots, commas) {
        (0, 0) => (token.to_string(), false),
        (1, 0) => (token.to_string(), grouped('.')),
        (0, 1) if grouped(',') => return None,
        (0, 1) => (token.replace(',', "."), false),
        (0, _) if grouped(',') => (token.replace(',', ""), false),
        (_, 0) if grouped('.') => (token.replace('.', ""), false),
        (1, _) if token.rfind(',') < token.find('.') => (token.replace(',', ""), false),
        (_, 1) if token.rfind('.') < token.find(',') => (token.replace('.', "").replace(',', "."), false),
        _ => return None,
    };
    let text = if text.starts_with('.') { format!("0{text}") } else { text };
    text.starts_with(|c: char| c.is_ascii_digit()).then_some((text, check))
}

/// Splits a leading number off `s`: digits, a simple fraction, or a number word.
fn leading_number(s: &str) -> Option<(String, bool, usize)> {
    let len = s.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ','))).unwrap_or(s.len());
    if len == 0 {
        let word_end = s.find(|c: char| !c.is_alphabetic()).unwrap_or(s.len());
        return number_word(&s[..word_end]).map(|n| (n.to_string(), false, word_end));
    }
    let fraction = |s: &str| {
        let part = match s.get(..3)? {
            "1/2" => "5",
            "1/4" => "25",
            "3/4" => "75",
            _ => return None,
        };
        // Not "1/25" or "1/2/2026".
        (!s[3..].starts_with(|c: char| c.is_ascii_digit() || matches!(c, '/' | '.' | ','))).then_some(part)
    };
    if let Some(part) = fraction(s) {
        return Some((format!("0.{part}"), false, 3));
    }
    let (value, check) = decimal(&s[..len])?;
    let rest = &s[len..];
    if rest.starts_with('/') && rest[1..].starts_with(|c: char| c.is_ascii_digit()) {
        return None;
    }
    // "1 1/2"
    if let Some(part) = rest.strip_prefix(' ').and_then(fraction) {
        return (!value.contains('.')).then(|| (format!("{value}.{part}"), false, len + 4));
    }
    Some((value, check, len))
}

/// "-2 tablets", "to 3": the number before it was only the start of a range.
pub fn starts_range(rest: &str) -> bool {
    let rest = rest.trim_start();
    let tail = ["to ", "or ", "sampai ", "đến ", "a "].iter().find_map(|w| rest.strip_prefix(w)).or_else(|| {
        let c = rest.chars().next()?;
        is_dash(c).then(|| &rest[c.len_utf8()..])
    });
    tail.is_some_and(|t| leading_number(t.trim_start()).is_some())
}

/// Reads "1 tablet", "0,5 mg", "½ tab", "< 0.5 mg/L". None for ranges, unclear separators and anything else.
/// The unit keeps its original letters and is empty when there is none.
pub fn amount(span: &str) -> Option<Amount> {
    let text = Text::new(span);
    let norm = text.norm();
    if norm.contains('[') || span.contains("~~") || is_disguised(span) || joins_numbers(span) {
        return None;
    }
    let (comparator, skip) = [
        ("<=", Comparator::LessOrEqual),
        ("≤", Comparator::LessOrEqual),
        (">=", Comparator::GreaterOrEqual),
        ("≥", Comparator::GreaterOrEqual),
        ("<", Comparator::Less),
        (">", Comparator::Greater),
    ]
    .into_iter()
    .find(|(sign, _)| norm.starts_with(sign))
    .map_or((None, 0), |(sign, c)| (Some(c), sign.len()));
    let mut at = skip + norm[skip..].len() - norm[skip..].trim_start().len();
    let (value, check_separator, used) = leading_number(&norm[at..])?;
    at += used;
    if starts_range(&norm[at..]) {
        return None;
    }
    let rest = &norm[at..];
    let end = rest.find(['(', ',', ';']).unwrap_or(rest.len());
    let start = rest.len() - rest.trim_start_matches([' ', '-']).len();
    let unit = if start < end {
        let mut unit = rest[start..end].trim_end_matches([' ', '.']);
        let has_digit = |s: &str| s.contains(|c: char| c.is_ascii_digit());
        // Up to three words such as "film coated tablet"; "mg/5 ml" is one unit.
        if (has_digit(unit) && !unit.contains(['/', '^'])) || unit.split(' ').count() > 3 {
            unit = unit.split(' ').next().unwrap_or("");
        }
        // "5 0 mg" and "10 000 IU" are not 5 or 10; "5Omg" and "1l mg" hold letters that look like digits.
        let names_a_unit = unit.contains(|c: char| c.is_alphabetic() || matches!(c, '%' | '°'));
        let looks_like_digit = unit.strip_prefix(['o', 'l', 'i']).is_some_and(|r| r.starts_with(' ') || (start == 0 && is_unit(r)));
        if !names_a_unit || looks_like_digit || (unit.starts_with(|c: char| c.is_ascii_digit()) && !unit.contains(['/', '^'])) {
            return None;
        }
        let from = at + start;
        text.original(&(from..from + unit.len()))
    } else {
        String::new()
    };
    Some(Amount { quantity: Quantity { value, unit, comparator }, check_separator })
}

/// Digits on both sides of a table border or a line break are two numbers, however they look when joined.
fn joins_numbers(span: &str) -> bool {
    let (mut after_digit, mut border) = (false, false);
    for c in span.chars() {
        if c.is_ascii_digit() {
            if after_digit && border {
                return true;
            }
            (after_digit, border) = (true, false);
        } else if matches!(c, '|' | '\n') {
            border = true;
        } else if !c.is_whitespace() {
            after_digit = false;
        }
    }
    false
}

const UNITS: &[&str] = &[
    "mg", "g", "kg", "ug", "ng", "pg", "ml", "l", "dl", "iu", "u", "miu", "unit", "mmol", "umol", "nmol", "pmol", "mol", "meq", "mmhg", "kpa", "bpm", "kcal", "%", "tablet", "tab", "capsule", "cap",
    "drop", "puff", "spray", "teaspoon", "tablespoon", "ampoule", "vial", "patch", "sachet", "suppository",
];
/// One spelling for a unit: "mcg" and "µg" are "ug", "tablets" is "tablet".
fn plain_unit(unit: &str) -> String {
    let unit = unit.trim_end_matches(['.', ',']).replace('μ', "u").replace("mcg", "ug");
    let base = unit.split('/').next().unwrap_or("");
    match base.strip_suffix('s').filter(|b| b.len() > 2 && UNITS.contains(b)) {
        Some(single) => format!("{single}{}", &unit[base.len()..]),
        None => unit,
    }
}
/// A common unit, alone or with a "per" part.
pub fn is_unit(word: &str) -> bool {
    let unit = plain_unit(Text::new(word).norm());
    UNITS.contains(&unit.split('/').next().unwrap_or(""))
}

/// Every number with the unit that follows it, for checking answers: "10 mg" must not become "10 g".
pub fn measured(text: &str) -> Vec<(Vec<String>, String)> {
    let text = Text::new(text);
    let norm = text.norm();
    let mut out = vec![];
    let mut at = 0;
    while let Some(i) = norm[at..].find(|c: char| c.is_ascii_digit()) {
        let start = at + i;
        let end = norm[start..].find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ','))).map_or(norm.len(), |e| start + e);
        let rest = norm[end..].trim_start_matches([' ', '-']);
        let word = rest.split(|c: char| !(c.is_alphanumeric() || matches!(c, '/' | '%' | '^'))).next().unwrap_or("");
        if is_unit(word)
            && !norm[start..end].ends_with(['.', ','])
            && let Some(number) = numbers(&norm[start..end]).into_iter().next()
        {
            out.push((number, plain_unit(word)));
        }
        at = end;
    }
    // "Ten tablets" is held to the same rule. Before a unit, "one" is a number too.
    let words: Vec<&str> = norm.split([' ', '-']).collect();
    for pair in words.windows(2) {
        let number = pair[0].trim_start_matches(|c: char| !c.is_alphanumeric());
        let unit = pair[1].split(|c: char| !(c.is_alphanumeric() || matches!(c, '/' | '%' | '^'))).next().unwrap_or("");
        if let Some(n) = spelled_word(number).or_else(|| (number == "one").then(|| "1".into()))
            && is_unit(unit)
        {
            out.push((vec![n], plain_unit(unit)));
        }
    }
    out
}

const NUMBER_WORDS: [(&str, &str); 30] = [
    ("half", "0.5"), ("two", "2"), ("three", "3"), ("four", "4"), ("five", "5"), ("six", "6"), ("seven", "7"), ("eight", "8"), ("nine", "9"), ("ten", "10"),
    ("eleven", "11"), ("twelve", "12"), ("thirteen", "13"), ("fourteen", "14"), ("fifteen", "15"), ("sixteen", "16"), ("seventeen", "17"), ("eighteen", "18"), ("nineteen", "19"), ("twenty", "20"),
    ("thirty", "30"), ("forty", "40"), ("fifty", "50"), ("sixty", "60"), ("seventy", "70"), ("eighty", "80"), ("ninety", "90"), ("hundred", "100"), ("thousand", "1000"), ("million", "1000000"),
];
fn spelled_word(word: &str) -> Option<String> {
    NUMBER_WORDS.iter().find(|(n, _)| *n == word).map(|(_, d)| (*d).to_string())
}
/// English number words from "two", as digits. "One" is too often a pronoun.
pub fn spelled(text: &str) -> Vec<String> {
    Text::new(text).norm.split(|c: char| !c.is_alphabetic()).filter_map(spelled_word).collect()
}

/// Every number in a text, without leading or trailing zeros, for checking answers.
pub fn numbers(text: &str) -> Vec<Vec<String>> {
    let norm: String = text.nfkc().collect();
    norm.split(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | ',')))
        .map(|t| t.trim_matches(['.', ',']))
        .filter(|t| !t.is_empty())
        .map(|t| {
            let plain = |s: &str| {
                let s = if s.contains('.') { s.trim_end_matches('0').trim_end_matches('.') } else { s };
                let s = s.trim_start_matches('0');
                if s.is_empty() || s.starts_with('.') { format!("0{s}") } else { s.to_string() }
            };
            match decimal(t) {
                Some((d, _)) => vec![plain(&d)],
                // "1,000": accept either reading. Lists such as "1,2,3" are split.
                None if t.matches(',').count() == 1 => vec![plain(&t.replace(',', "")), plain(&t.replace(',', "."))],
                None => t.split([',', '.']).map(plain).collect(),
            }
        })
        .collect()
}

/// How often a day, from the words themselves. None when they do not say, or doses differ ("2-0-1").
pub fn times_per_day(span: &str) -> Option<u32> {
    let norm = Text::new(span).norm;
    let words: Vec<&str> = norm.split(|c: char| !(c.is_alphanumeric() || c == '.' || c == '-')).filter(|w| !w.is_empty()).collect();
    for w in &words {
        let parts: Vec<u32> = w.split('-').map_while(|p| p.parse().ok()).collect();
        if (3..=4).contains(&parts.len()) && parts.len() == w.split('-').count() {
            let taken: Vec<u32> = parts.into_iter().filter(|n| *n > 0).collect();
            return taken.windows(2).all(|p| p[0] == p[1]).then_some(taken.len() as u32).filter(|n| *n > 0);
        }
    }
    // Ranges ("2-3 times", "2 to 3 times") and schedules that are not daily.
    let range = |w: &str| w.split(is_dash).filter(|p| p.parse::<u32>().is_ok()).count() == 2;
    let joined = |w: &[&str]| matches!(w[1], "to" | "or" | "sampai" | "đến") && [w[0], w[2]].iter().all(|n| n.parse::<u32>().is_ok() || number_word(n).is_some());
    const NOT_DAILY: &[&str] = &["other", "alternate", "alternating", "days", "week", "weeks", "weekly", "month", "months", "monthly", "hours", "hour"];
    if words.iter().any(|w| range(w) || NOT_DAILY.contains(w)) || words.windows(3).any(joined) {
        return None;
    }
    const COUNT: &[&str] = &["x", "×", "times", "time", "kali", "lần", "veces", "vez", "beses", "dd"];
    for (i, w) in words.iter().enumerate() {
        // "3x", "3x1", "3 times", "three times", "3 x 1"
        let digits = w.find(|c: char| !c.is_ascii_digit()).unwrap_or(w.len());
        let number = if digits > 0 { w[..digits].parse().ok() } else { number_word(w).and_then(|n| n.parse().ok()) };
        let tail = if digits > 0 { &w[digits..] } else { "" };
        let unit = if tail.is_empty() { words.get(i + 1).copied().unwrap_or("") } else { tail };
        let unit = unit.trim_end_matches(|c: char| c.is_ascii_digit());
        if let Some(n) = number.filter(|n| (1..=12).contains(n))
            && COUNT.contains(&unit)
        {
            return Some(n);
        }
    }
    let has = |list: &[&str]| words.iter().any(|w| list.contains(&w.trim_end_matches('.')));
    if has(&["qid", "q.i.d", "qds"]) {
        return Some(4);
    }
    if has(&["tid", "t.i.d", "tds", "thrice"]) {
        return Some(3);
    }
    if has(&["bid", "b.i.d", "bd", "twice"]) {
        return Some(2);
    }
    if has(&["once"]) {
        return Some(1);
    }
    match day_parts(span).len() as u32 {
        0 => has(&["daily", "od", "o.d", "qd", "day", "sehari", "harian", "hari", "ngày", "diario", "día", "araw"]).then_some(1),
        n => Some(n),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DayPart {
    Morning,
    Noon,
    Evening,
    Bedtime,
}
pub fn day_parts(span: &str) -> Vec<DayPart> {
    let norm = Text::new(span).norm;
    let has = |list: &[&str]| norm.split(|c: char| !c.is_alphabetic()).any(|w| list.contains(&w));
    let mut parts = vec![];
    if has(&["morning", "mornings", "breakfast", "pagi", "sáng", "desayuno", "umaga"]) {
        parts.push(DayPart::Morning);
    }
    if has(&["noon", "midday", "lunch", "siang", "trưa", "almuerzo", "tanghali"]) {
        parts.push(DayPart::Noon);
    }
    if has(&["evening", "evenings", "dinner", "supper", "sore", "chiều", "cena", "hapon"]) {
        parts.push(DayPart::Evening);
    }
    if has(&["bedtime", "bed", "night", "nightly", "malam", "tối", "noche", "gabi"]) {
        parts.push(DayPart::Bedtime);
    }
    parts
}

/// "08:00", "8:30". Nothing is made up for "8 in the morning".
pub fn clock_times(span: &str) -> Vec<String> {
    let norm = Text::new(span).norm;
    norm.split(|c: char| !(c.is_ascii_digit() || c == ':'))
        .filter_map(|t| {
            let (h, m) = t.split_once(':')?;
            let (hour, minute): (u32, u32) = (h.parse().ok()?, m.parse().ok()?);
            (hour < 24 && minute < 60 && m.len() == 2).then(|| format!("{hour:02}:{minute:02}"))
        })
        .collect()
}

/// The first whole number, and what follows it. "q8h" and "every 4-6 hours" give 8 and 4.
pub fn first_number(span: &str) -> Option<(u32, String)> {
    let norm = Text::new(span).norm;
    if let Some(at) = norm.find(|c: char| c.is_ascii_digit()) {
        let rest = &norm[at..];
        let end = rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len());
        if rest[end..].starts_with(['.', ',', '/']) && rest[end + 1..].starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        return Some((rest[..end].parse().ok()?, rest[end..].to_string()));
    }
    let words: Vec<&str> = norm.split(' ').collect();
    let i = words.iter().position(|w| number_word(w).is_some_and(|n| n != "0.5"))?;
    Some((number_word(words[i])?.parse().ok()?, words[i + 1..].join(" ")))
}

pub fn has_word(span: &str, list: &[&str]) -> bool {
    let norm = Text::new(span).norm;
    norm.split(|c: char| !c.is_alphabetic()).any(|w| list.contains(&w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(text: &str, quote: &str) -> bool {
        let t = Text::new(text);
        !t.find(quote, &t.whole()).is_empty()
    }
    fn read(s: &str) -> Option<(String, String)> {
        amount(s).map(|a| (a.quantity.value, a.quantity.unit))
    }
    fn pair(v: &str, u: &str) -> Option<(String, String)> {
        Some((v.into(), u.into()))
    }

    #[test]
    fn a_quote_must_be_whole_words_and_numbers() {
        let text = "| Metformin | 25 mg | 2.5 ml | 1-2 tablets | <0.5 | [unreadable]5 mg";
        assert!(found(text, "metformin 25 mg"));
        for part in ["5 mg", "5 ml", "2 tablets", "0.5", "metform", "2"] {
            assert!(!found(text, part), "{part}");
        }
        assert!(found("take 500mg", "500mg"));
        assert!(!found("1 to 2 tablets", "2 tablets"));
        assert!(!found("take 5[unreadable] mg", "5"));
        // Decomposed Vietnamese matches composed.
        assert!(found("ng\u{0061}\u{0300}y", "ngày"));
        assert!(found("กินยาพารา", "ยา"));
    }

    #[test]
    fn a_part_of_a_number_or_unit_is_not_a_quote() {
        for (text, part) in [
            (".5 mg", "5 mg"), ("0·5 mg", "5 mg"), ("0٫5 mg", "5 mg"), ("1,5 mg", "5 mg"), ("1,5 mg", "1"), ("10 000 IU", "10"), ("1 500 mg", "500 mg"), ("1\u{a0}500 mg", "500 mg"),
            ("1'000 mg", "1"), ("5**0** mg", "5"), ("**5**0 mg", "0 mg"), ("1 - 2 tablets", "1"), ("1 to 2 tablets", "1"), ("๑5 mg", "5 mg"), ("5\u{336}0 mg", "5"),
            ("~~20 mg~~ 10 mg", "20 mg"), ("5\u{200b}0 mg", "5"), ("1\u{2060}0 mg", "0 mg"), ("3:15", "15"),
        ] {
            assert!(!found(text, part), "{part} in {text}");
        }
        // Neighbours that are other numbers.
        for (text, part) in [("| 5 | 120 |", "5"), ("| 5 | 120 |", "120"), ("Humulin 70/30 100 IU", "Humulin 70/30"), ("B12 100 mg", "100 mg"), ("~~20 mg~~ 10 mg", "10 mg"), ("5\u{200b}0 mg", "50 mg"), ("5. 10 mg", "10 mg")] {
            assert!(found(text, part), "{part} in {text}");
        }
        let cut = |text: &str, part: &str| {
            let t = Text::new(text);
            t.cuts_unit(&t.find(part, &t.whole())[0])
        };
        assert!(cut("0.5 mg/kg", "0.5 mg") && cut("0.5 mg per kg", "0.5 mg") && cut("250 mg / 5 ml", "250 mg") && cut("5 mmol/L", "L"));
        assert!(!cut("5 mg per day", "5 mg") && !cut("5 mg daily", "5 mg"));
    }

    #[test]
    fn names_are_whole_words() {
        let whole = |text: &str, part: &str| {
            let t = Text::new(text);
            t.original(&t.whole_word(&t.find(part, &t.whole())[0]))
        };
        assert_eq!(whole("Take Co-codamol now", "codamol"), "Co-codamol");
        assert_eq!(whole("non\u{2011}HDL cholesterol 3", "hdl cholesterol"), "non\u{2011}HDL cholesterol");
        assert_eq!(whole("- Testamol - daily", "testamol"), "Testamol");
        assert_eq!(whole("Testamol-5 mg", "testamol"), "Testamol");
        // A look-alike letter is still a letter.
        assert!(!found("Testam\u{43e}l", "Testam"));
        assert!(is_disguised("Testam\u{43e}l") && is_disguised("m\u{261}"));
        assert!(!is_disguised("µg IFN-γ TNFα ยาTestamol Аспирин Testamol"));
    }

    #[test]
    fn unclear_amounts_are_refused() {
        for s in ["10 000 IU", "5 0 mg", "5Omg", "5O mg", "1l mg", "1/25 mg", "5 m\u{261}", "5 \u{43c}g", "1 | 1/2 tablets", "1\n500 mg", "~~5 mg"] {
            assert_eq!(read(s), None, "{s}");
        }
        assert_eq!(read("1,5 mg"), pair("1.5", "mg"));
        assert_eq!(read("5\u{200b}0 mg"), pair("50", "mg"));
        assert_eq!(read("5 µg"), pair("5", "µg"));
        assert_eq!(read("5 L"), pair("5", "L"));
        assert_eq!(read("5 IU"), pair("5", "IU"));
    }

    #[test]
    fn quotations_cannot_break_out() {
        assert_eq!(cited("a\" b\n“c”\u{202e}d"), "\"a' b 'c'd\"");
        assert_eq!(cited(&"x".repeat(500)).chars().count(), 83);
    }

    #[test]
    fn numbers_keep_their_units() {
        let one = |n: &str, u: &str| (vec![n.to_string()], u.to_string());
        assert_eq!(measured("10 mg, 5µg, 5 mcg and 2 tablets on 3 days, 7 mmol/L"), [one("10", "mg"), one("5", "ug"), one("5", "ug"), one("2", "tablet"), one("7", "mmol/l")]);
        assert_eq!(measured("Take (ten) TABLETS, one tablet, twenty-five mg, one of two"), [one("1", "tablet"), one("5", "mg")]);
        assert_eq!(measured("ten tablets"), measured("10 tablets"));
        assert_eq!(spelled("Fifteen mg for one of two days"), ["15", "2"]);
    }

    #[test]
    fn original_wording_survives() {
        let t = Text::new("**Take** ONE  tablet\nof Metformin");
        let r = t.find("take one tablet of", &t.whole()).remove(0);
        assert_eq!(t.original(&r), "Take ONE tablet of");
    }

    #[test]
    fn amounts_come_from_the_text() {
        assert_eq!(read("1 tablet"), pair("1", "tablet"));
        assert_eq!(read("500mg"), pair("500", "mg"));
        assert_eq!(read("0,5 mL"), pair("0.5", "mL"));
        assert_eq!(read("½ tab"), pair("0.5", "tab"));
        assert_eq!(read("1½ tablets"), pair("1.5", "tablets"));
        assert_eq!(read("ONE tablet"), pair("1", "tablet"));
        assert_eq!(read("250 mg/5 ml"), pair("250", "mg/5 ml"));
        assert_eq!(read("10 ml (2 teaspoons)"), pair("10", "ml"));
        assert_eq!(read("0.50"), pair("0.50", ""));
        assert_eq!(read("5 mg 2 times"), pair("5", "mg"));
        assert_eq!(read("5.2 10⁹/L"), pair("5.2", "10⁹/L"));
        assert_eq!(amount("< 0.5 mg/L").unwrap().quantity.comparator, Some(Comparator::Less));
        for unclear in ["1-2 tablets", "1 to 2 tablets", "1,000 mg", "[unreadable] mg", "500/125 mg", "tablet", ""] {
            assert_eq!(amount(unclear), None, "{unclear}");
        }
        assert!(amount("1.000 mg").unwrap().check_separator);
        assert!(!amount("0.125 mg").unwrap().check_separator);
        assert_eq!(read("1.234,5 IU"), pair("1234.5", "IU"));
    }

    #[test]
    fn frequency_words() {
        for (s, n) in [
            ("twice daily", 2), ("BID", 2), ("3x1", 3), ("3 x sehari", 3), ("three times a day", 3), ("once a day", 1),
            ("daily", 1), ("1-0-1", 2), ("morning and evening", 2), ("at night", 1), ("ngày 2 lần", 2), ("t.i.d.", 3),
        ] {
            assert_eq!(times_per_day(s), Some(n), "{s}");
        }
        for s in ["2-0-1", "as directed", "2-3 times daily", "take 2 to 3 times a day", "every other day", "every 2 days", "once a week", "[unreadable]"] {
            assert_eq!(times_per_day(s), None, "{s}");
        }
        assert_eq!(first_number("every 8 hours").unwrap().0, 8);
        assert_eq!(first_number("q6h").unwrap().0, 6);
        assert_eq!(clock_times("at 8:00 and 20:00"), ["08:00", "20:00"]);
    }

    #[test]
    fn numbers_ignore_formatting() {
        assert_eq!(numbers("on 2026-03-05, 0.50 mg."), [["2026"], ["3"], ["5"], ["0.5"]]);
        assert_eq!(numbers("1,000"), [["1000", "1"]]);
        assert_eq!(numbers("100"), [["100"]]);
    }
}
