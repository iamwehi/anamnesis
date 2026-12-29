//! Compares what can be seen on a PDF page with the text inside the file.
//!
//! The visible page is the source. The text layer never adds anything: it can only show that the
//! file holds more than the page does, or that a number was misread.
use crate::text::{UNREADABLE, is_unit, number_word, spaceless};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use unicode_normalization::UnicodeNormalization;

/// No page shows more words than this. The rest of a longer layer is not compared.
const MOST_WORDS: usize = 20_000;

pub struct Checked {
    /// The visible text, with `[unreadable]` for each number that the layer contradicts.
    pub text: String,
    /// The layer holds text that the page does not show.
    pub hidden: bool,
    /// A number was left empty.
    pub differs: bool,
}

#[derive(Clone)]
struct Token {
    text: String,
    is_number: bool,
    at: Range<usize>,
}

/// Words and numbers in a comparable form. Scripts without spaces give one token for each letter.
fn tokens(text: &str) -> Vec<Token> {
    let mut chars = vec![];
    for (i, c) in text.char_indices() {
        let at = i..i + c.len_utf8();
        chars.extend(std::iter::once(c).nfkc().flat_map(char::to_lowercase).map(|n| (n, at.clone())));
    }
    let digit = |i: usize| chars.get(i).is_some_and(|c| c.0.is_numeric());
    let mut out: Vec<Token> = vec![];
    // Whether the last token can still grow.
    let mut open = false;
    for (i, (c, at)) in chars.iter().enumerate() {
        // Accents and tone marks are where readings differ without a difference in meaning.
        if matches!(*c as u32, 0x300..=0x36f | 0xe47..=0xe4e) {
            continue;
        }
        let point = matches!(c, '.' | ',') && digit(i + 1) && (*c == '.' || (i > 0 && digit(i - 1)));
        let is_number = c.is_numeric() || point;
        if !is_number && !c.is_alphabetic() {
            open = false;
            continue;
        }
        match out.last_mut() {
            Some(last) if open && last.is_number == is_number && !spaceless(*c) => {
                last.text.push(*c);
                last.at.end = at.end;
            }
            _ => out.push(Token { text: c.to_string(), is_number, at: at.clone() }),
        }
        open = !spaceless(*c);
    }
    for t in &mut out {
        if let Some(n) = number_word(&t.text).filter(|_| !t.is_number) {
            (t.text, t.is_number) = (n.into(), true);
        }
    }
    out
}

/// A number with the words around it. Words are numbered, so that comparing is cheap.
struct Slot {
    value: String,
    unit: Option<String>,
    /// Nearest first; 0 stands for none.
    before: [usize; 2],
    after: [usize; 2],
    at: Range<usize>,
}
impl Slot {
    fn agrees(&self, other: &Slot) -> bool {
        // A unit may stand in another column in one of the two.
        self.value == other.value && (self.unit.is_none() || other.unit.is_none() || self.unit == other.unit)
    }
    /// How much the surroundings are alike, from 0 to 5.
    fn likeness(&self, other: &Slot) -> u32 {
        let same = |a: usize, b: usize| u32::from(a != 0 && a == b);
        2 * same(self.before[0], other.before[0]) + same(self.before[1], other.before[1]) + same(self.after[0], other.after[0]) + same(self.after[1], other.after[1])
    }
}

fn slots(tokens: &[Token], ids: &mut HashMap<String, usize>) -> Vec<Slot> {
    let words: Vec<usize> = tokens
        .iter()
        .map(|t| {
            let next = ids.len() + 1;
            if t.is_number { 0 } else { *ids.entry(t.text.clone()).or_insert(next) }
        })
        .collect();
    let mut after = vec![[0; 2]; tokens.len()];
    let mut near = [0; 2];
    for i in (0..tokens.len()).rev() {
        after[i] = near;
        if words[i] != 0 {
            near = [words[i], near[0]];
        }
    }
    let (mut near, mut out) = ([0; 2], vec![]);
    for (i, t) in tokens.iter().enumerate() {
        if words[i] != 0 {
            near = [words[i], near[0]];
            continue;
        }
        let unit = tokens.get(i + 1).filter(|n| !n.is_number && is_unit(&n.text)).map(|n| n.text.trim_end_matches('s').to_string());
        out.push(Slot { value: t.text.clone(), unit, before: near, after: after[i], at: t.at.clone() });
    }
    out
}

/// Numbers of the page that stand between the same words as another number in the layer.
fn contradicted(page: &[Token], layer: &[Token]) -> Vec<Range<usize>> {
    /// The word right before a number, or both words after it.
    const SAME_PLACE: u32 = 2;
    let mut ids = HashMap::new();
    let (page, layer) = (slots(page, &mut ids), slots(layer, &mut ids));
    // (slot, likeness of the best place, likeness of the best place with this number)
    let placed: Vec<(&Slot, u32, Option<u32>)> = page
        .iter()
        .filter_map(|p| {
            let best = layer.iter().map(|l| p.likeness(l)).max().filter(|b| *b >= SAME_PLACE)?;
            Some((p, best, layer.iter().filter(|l| p.agrees(l)).map(|l| p.likeness(l)).max()))
        })
        .collect();
    let mut out = vec![];
    for (p, best, own) in &placed {
        let Some(own) = own else {
            out.push(p.at.clone());
            continue;
        };
        // "10 … 10" on the page and "100 … 10" in the layer: the number is there, but not twice.
        let same: Vec<_> = placed.iter().filter(|(o, ..)| o.value == p.value).collect();
        let too_many = same.len() > layer.iter().filter(|l| l.value == p.value).count();
        let misplaced = own < best;
        if own + 2 < *best || (too_many && (misplaced || !same.iter().any(|(_, b, o)| o.is_some_and(|o| o < *b)))) {
            out.push(p.at.clone());
        }
    }
    out
}

/// The whole of a written number: "1-2", "10/03/2026" and "10 000" are left empty together.
fn whole_number(text: &str, at: &Range<usize>) -> Range<usize> {
    let part = |c: char| c.is_numeric() || matches!(c, '.' | ',' | ' ' | '-' | '‒' | '–' | '—' | '−' | '/' | '⁄' | ':' | '~');
    let end = at.end + text[at.end..].find(|c| !part(c)).unwrap_or(text.len() - at.end);
    let start = text[..at.start].rfind(|c| !part(c)).map_or(0, |i| i + text[i..].chars().next().map_or(0, char::len_utf8));
    // Without the spaces and marks at its ends. A leading point belongs to the number.
    let end = text[at.end..end].char_indices().rfind(|(_, c)| c.is_numeric()).map_or(at.end, |(i, c)| at.end + i + c.len_utf8());
    let start = text[start..at.start].find(char::is_numeric).map_or(at.start, |i| start + i);
    start..end
}

/// Whether the layer holds a phrase that the page does not show. One or two different words are a
/// misreading, not a hidden text.
fn holds_more(page: &[Token], layer: &[Token], has_gaps: bool) -> bool {
    fn count(tokens: &[Token]) -> HashMap<&str, usize> {
        let mut out = HashMap::new();
        tokens.iter().for_each(|t| *out.entry(t.text.as_str()).or_default() += 1);
        out
    }
    let squeezed = |tokens: &[Token]| tokens.iter().map(|t| t.text.as_str()).collect::<String>();
    let (on_page, in_layer) = (count(page), count(layer));
    let pairs: HashSet<(&str, &str)> = page.windows(2).map(|w| (w[0].text.as_str(), w[1].text.as_str())).collect();
    let pair = |i: usize| layer.get(i + 1).is_some_and(|next| pairs.contains(&(layer[i].text.as_str(), next.text.as_str())));
    let missing: Vec<bool> = (0..layer.len())
        .map(|i| {
            let word = layer[i].text.as_str();
            in_layer[word] > on_page.get(word).copied().unwrap_or(0) && !pair(i) && !(i > 0 && pair(i - 1))
        })
        .collect();
    let all = squeezed(page);
    let mut i = 0;
    while i < layer.len() {
        let run = missing[i..].iter().take_while(|m| **m).count();
        let part = &layer[i..i + run];
        i += run + 1;
        // Letters of a script without spaces are less than words.
        let weight: usize = part.iter().map(|t| if t.text.chars().all(spaceless) { 1 } else { 3 }).sum();
        let enough = match has_gaps {
            // What could not be read is missing too.
            true => 18,
            false if part.iter().any(|t| t.is_number) => 6,
            false => 9,
        };
        // "P R E S C R I P T I O N" is on the page as one word.
        if weight >= enough && !all.contains(&squeezed(part)) {
            return true;
        }
    }
    false
}

pub fn check(page: &str, layer: &str) -> Checked {
    let (seen, mut inside) = (tokens(page), tokens(layer));
    let too_long = inside.len() > MOST_WORDS;
    inside.truncate(MOST_WORDS);
    let hidden = too_long || holds_more(&seen, &inside, page.contains(UNREADABLE));

    let mut wrong: Vec<Range<usize>> = contradicted(&seen, &inside).iter().map(|at| whole_number(page, at)).collect();
    wrong.sort_by_key(|at| at.start);
    let (mut text, mut done) = (String::with_capacity(page.len()), 0);
    for at in &wrong {
        // Two parts of one written number give the same range.
        if at.start >= done {
            text.push_str(&page[done..at.start]);
            text.push_str(UNREADABLE);
            done = at.end;
        }
    }
    text.push_str(&page[done..]);
    Checked { text, hidden, differs: !wrong.is_empty() }
}
